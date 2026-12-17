//! Local MCP bindings. Stdout is used only by the JSON-RPC writer.
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    io::{BufRead, Read, Write},
    sync::{Arc, LazyLock, Mutex},
    thread,
    time::Duration,
};
use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;
use tiny_http::{Header, Request, Response, Server};
use twinfork_core::{atomic, bounded, digest, epoch, exec, nonce, valid, Bundle, Engine, LIMIT};

mod auth;
mod issuer;
const VERSION: &str = "2026-07-28";
const SIZE: usize = 1024 * 1024;
static TOOLS: LazyLock<Vec<Value>> =
    LazyLock::new(|| serde_json::from_str(include_str!("../tools.json")).unwrap());
fn success(id: &Value, result: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"result":result})
}
fn error(id: &Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}
fn tool_result(res: Result<Value>) -> Value {
    let data = match res {
        Ok(v) => v,
        Err(e) => json!({"ok":false,"error":format!("{e:#}")}),
    };
    let ok = data["ok"] != false;
    json!({"resultType":"complete","isError":!ok,"structuredContent":{"ok":ok,"data":data},"content":[{"type":"text","text":data.to_string()}]})
}
fn arg<'a>(p: &'a Value, key: &str) -> Result<&'a str> {
    p[key]
        .as_str()
        .with_context(|| format!("Missing string {key}"))
}
fn now() -> String {
    OffsetDateTime::now_utc().format(&Rfc3339).unwrap()
}
fn requested(p: &Value) -> bool {
    p["_meta"]["io.modelcontextprotocol/clientCapabilities"]["extensions"]
        ["io.modelcontextprotocol/tasks"]
        .is_object()
}
#[derive(Clone)]
struct Handler {
    owner: String,
    review: Option<String>,
    e: Engine,
    allow_exec: bool,
    serial: Arc<Mutex<()>>,
}
impl Handler {
    fn call(&self, name: &str, a: &Value) -> Result<Value> {
        let e = &self.e;
        let n = || arg(a, "name");
        let base = || arg(a, "base");
        let spec = TOOLS
            .iter()
            .find(|t| t["name"] == name)
            .context("Unknown tool")?;
        for (k, v) in a.as_object().context("Expected arguments object")? {
            let field = &spec["inputSchema"]["properties"][k];
            ensure!(!field.is_null(), "Unknown input field {k}");
            match field["type"].as_str() {
                Some("string") => valid(v.as_str().context("Expected a fork identifier")?)?,
                Some("boolean") => ensure!(v.is_boolean(), "Expected boolean"),
                Some("array") => ensure!(v.is_array(), "Expected an array"),
                Some("object") => ensure!(v.is_object(), "Expected object"),
                _ => (),
            }
        }
        for k in spec["inputSchema"]["required"].as_array().unwrap() {
            ensure!(a.get(k.as_str().unwrap()).is_some(), "Missing {k}");
        }
        match name {
            "fork_stack" => {
                ensure!(
                    e.get(a["from"].as_str().unwrap_or("base"))?
                        .live_brokers
                        .is_empty(),
                    "Branch live brokers from the CLI"
                );
                e.create(
                    n()?,
                    Some(a["from"].as_str().unwrap_or("base")),
                    a["ephemeral"] == true,
                    None,
                    false,
                )?;
                e.describe(n()?)
            }
            "discard_fork" => {
                ensure!(
                    e.get(n()?)?.native.is_none(),
                    "Manage native services from the CLI"
                );
                e.discard(n()?)
            }
            "run_in_twin" => {
                if let Some(argv) = a.get("argv") {
                    ensure!(self.allow_exec,"Command execution is disabled. Start a trusted stdio server with --allow-exec.");
                    let args: Vec<String> = serde_json::from_value(argv.clone())?;
                    e.taint(n()?)?;
                    exec(e, n()?, &args, a["deterministic"] == true)
                } else {
                    e.evaluate(n()?, None, false, false, None)
                }
            }
            "behavioral_diff" => e.diff(base()?, arg(a, "head")?, None),
            "verify_invariants" | "check_schema_compat" => {
                e.evaluate(n()?, a["base"].as_str(), true, false, None)
            }
            "rewind_and_replay" => {
                let b = Bundle::read(&e.bundle(n()?)?)?;
                if let Some(c) = a["checkpoint"].as_str() {
                    let fork = e.get(n()?)?;
                    ensure!(
                        fork.native.is_none()
                            && fork.live_brokers.is_empty()
                            && fork.volumes.is_empty(),
                        "Restore native checkpoints from the CLI"
                    );
                    e.reset(n()?, c)?;
                }
                b.replay()
            }
            "inject_fault" => e.fault(n()?, serde_json::from_value(a["faults"].clone())?),
            "inspect_twin_state" => {
                if let Some(n) = a["name"].as_str() {
                    let _l = e.lock()?;
                    e.describe(n)
                } else {
                    e.list()
                }
            }
            "shrink" => {
                Bundle::read(&e.bundle(n()?)?)?.shrink(&e.bundle(&format!("{}-min", n()?))?)
            }
            _ => bail!("Unknown tool"),
        }
    }
    fn resources(&self) -> Result<Vec<Value>> {
        let mut out = vec![];
        for n in self.e.names()? {
            for (uri, yes) in [
                (format!("twin://forks/{n}/state"), true),
                (
                    format!("twin://diffs/{n}"),
                    self.e.report_path(&format!("diff-{n}"))?.is_file(),
                ),
                (
                    format!("twin://bundles/{n}/trace"),
                    self.e.bundle(&n)?.is_file(),
                ),
            ] {
                if yes {
                    out.push(json!({"uri":uri,"name":uri,"mimeType":"application/json"}));
                }
            }
        }
        Ok(out)
    }
    fn read(&self, uri: &str) -> Result<Value> {
        let pieces: Vec<_> = uri
            .strip_prefix("twin://")
            .context("Use a twin:// resource")?
            .split('/')
            .collect();
        match &pieces[..] {
            ["forks", n, "state"] => {
                let _l = self.e.lock()?;
                self.e.describe(n)
            }
            ["diffs", n] => {
                valid(n)?;
                Ok(serde_json::from_slice(&bounded(
                    &self.e.report_path(&format!("diff-{n}"))?,
                    LIMIT,
                )?)?)
            }
            ["bundles", n, "trace"] => Ok(json!(Bundle::read(&self.e.bundle(n)?)?.events)),
            _ => bail!("Resource not found"),
        }
    }
    fn taskpath(&self, id: &str) -> Result<std::path::PathBuf> {
        valid(id)?;
        Ok(self.e.data.join("jobs").join(format!("{id}.json")))
    }
    fn load(&self, id: &str) -> Result<Value> {
        let v: Value = serde_json::from_slice(&bounded(&self.taskpath(id)?, LIMIT)?)?;
        ensure!(v["owner"] == self.owner, "Unknown task");
        ensure!(v["expires"].as_u64().unwrap_or(0) > epoch(), "Task expired");
        Ok(v)
    }
    fn save(&self, j: &Value) -> Result<()> {
        atomic(
            &self.taskpath(arg(&j["task"], "taskId")?)?,
            &serde_json::to_vec(j)?,
        )
    }
    fn detail(j: &Value) -> Value {
        let mut result = j["task"].clone();
        for field in ["inputRequests", "result", "error"] {
            if let Some(value) = j.get(field) {
                result[field] = value.clone()
            }
        }
        result
    }
    fn launch(&self, mut j: Value) -> Result<Value> {
        let missing = if j["name"] == "behavioral_diff" {
            "head"
        } else {
            "name"
        };
        let id = arg(&j["task"], "taskId")?.to_owned();
        if j["args"].get(missing).is_none() {
            ensure!(
                j["capabilities"]["form"].is_object(),
                "Client did not advertise form elicitation"
            );
            let names = self.e.names()?;
            ensure!(
                !names.is_empty(),
                "Create a fork before requesting a choice"
            );
            j["inputRequests"] = json!({"fork":{"method":"elicitation/create","params":{"mode":"form","message":"Choose the fork to inspect","requestedSchema":{"type":"object","properties":{"fork":{"type":"string","enum":names}},"required":["fork"]}}}});
        } else if let Some(addr) = self
            .review
            .as_ref()
            .filter(|_| j["name"] == "shrink" && j["approved"] != true)
        {
            ensure!(
                j["capabilities"]["url"].is_object(),
                "Client did not advertise URL elicitation"
            );
            let name = arg(&j["args"], "name")?.to_owned();
            valid(&name)?;
            // Bind consent to the actual bundle, even if a later run replaces the file.
            j["bundleHash"] = json!(digest(bounded(&self.e.bundle(&name)?, LIMIT)?));
            let token = nonce()?;
            j["inputRequests"] = json!({"review":{"method":"elicitation/create","params":{"mode":"url","url":format!("http://{addr}/review/{id}/{token}"),"message":format!("Review the trace reduction for {name} in TwinFork")}}});
        }
        let needs_input = j.get("inputRequests").is_some();
        j["task"]["status"] = json!(if needs_input {
            "input_required"
        } else {
            "working"
        });
        j["task"]["lastUpdatedAt"] = json!(now());
        let inline = j["inline"] == true;
        if needs_input && inline {
            j["state"] = json!(nonce()?);
            self.save(&j)?;
            return Ok(
                json!({"resultType":"input_required","requestState":format!("{id}.{}",arg(&j,"state")?),"inputRequests":j["inputRequests"]}),
            );
        }
        self.save(&j)?;
        if inline {
            return Ok(self.execute_job(&j));
        }
        let mut reply = j["task"].clone();
        reply["resultType"] = json!("task");
        if !needs_input {
            let handler = self.clone();
            thread::spawn(move || {
                let result = handler.execute_job(&j);
                let _l = handler.serial.lock().unwrap();
                let Ok(_guard) = handler.job_lock() else {
                    return;
                };
                if !handler
                    .load(&id)
                    .is_ok_and(|v| v["task"]["status"] == "working")
                {
                    return;
                }
                if result["isError"] == true {
                    j["task"]["status"] = json!("failed");
                    j["error"] =
                        json!({"code":-32603,"message":"Tool execution failed","data":result});
                } else {
                    j["task"]["status"] = json!("completed");
                    j["result"] = result;
                }
                j["task"]["lastUpdatedAt"] = json!(now());
                if let Err(e) = handler.save(&j) {
                    eprintln!("Task storage error {e}")
                }
            });
        }
        Ok(reply)
    }
    fn execute_job(&self, j: &Value) -> Value {
        tool_result((|| {
            if let Some(expected) = j.get("bundleHash") {
                let _lock = self.e.lock()?;
                let name = arg(&j["args"], "name")?;
                let file = self.e.bundle(name)?;
                ensure!(
                    j["approved"] == true && digest(bounded(&file, LIMIT)?) == *expected,
                    "Bundle changed after review"
                );
                return Bundle::read(&file)?.shrink(&self.e.bundle(&format!("{name}-min"))?);
            }
            self.call(arg(j, "name")?, &j["args"])
        })())
    }
    fn job_lock(&self) -> Result<std::fs::File> {
        let f = std::fs::File::open(self.e.data.join("jobs"))?;
        f.lock()?;
        Ok(f)
    }
    fn task(&self, method: &str, p: &Value) -> Result<Value> {
        let _s = self.serial.lock().unwrap();
        let _guard = self.job_lock()?;
        let caps = &p["_meta"]["io.modelcontextprotocol/clientCapabilities"]["elicitation"];
        let direct = method == "tools/call";
        let args = p.get("arguments").cloned().unwrap_or(json!({}));
        if direct && p.get("requestState").is_none() {
            ensure!(
                args.is_object() && p.get("inputResponses").is_none(),
                "Invalid initial arguments"
            );
            let t = now();
            let id = nonce()?;
            return self.launch(json!({"owner":self.owner,"expires":epoch()+3600,"task":{"taskId":id,"status":"working","createdAt":t,"lastUpdatedAt":t,"ttlMs":3600000,"pollIntervalMs":250},"name":p["name"],"args":args,"original":args,"inline":!requested(p),"capabilities":caps}));
        }
        let mut j = if direct {
            let (id, token) = arg(p, "requestState")?
                .split_once('.')
                .context("Invalid request state")?;
            let mut j = self.load(id)?;
            ensure!(
                j["inline"] == true
                    && j["state"] == token
                    && j["name"] == p["name"]
                    && j["original"] == args,
                "Mismatched request state"
            );
            j["capabilities"] = caps.clone();
            j
        } else {
            let j = self.load(arg(p, "taskId")?)?;
            ensure!(j["inline"] != true, "Unknown task");
            j
        };
        if method == "tasks/get" {
            return Ok(Self::detail(&j));
        }
        if method == "tasks/cancel" {
            if matches!(
                j["task"]["status"].as_str(),
                Some("working" | "input_required")
            ) {
                j["task"]["status"] = json!("cancelled");
                j["task"]["lastUpdatedAt"] = json!(now());
                j.as_object_mut().unwrap().remove("inputRequests");
                self.save(&j)?;
            }
            return Ok(json!({"resultType":"complete"}));
        }
        ensure!(
            j["task"]["status"] == "input_required",
            "Task is not awaiting input"
        );
        let kind = if j["inputRequests"].get("review").is_some() {
            "review"
        } else {
            "fork"
        };
        let inputs = p["inputResponses"]
            .as_object()
            .context("Missing inputResponses")?;
        ensure!(
            inputs.len() == 1 && inputs.contains_key(kind),
            "Unexpected input responses"
        );
        let response = &inputs[kind];
        j.as_object_mut().unwrap().remove("inputRequests");
        if matches!(response["action"].as_str(), Some("decline" | "cancel")) {
            j["task"]["status"] = json!("cancelled");
            j["task"]["lastUpdatedAt"] = json!(now());
            self.save(&j)?;
            return Ok(if direct {
                tool_result(Err(anyhow::anyhow!("User declined")))
            } else {
                json!({"resultType":"complete"})
            });
        }
        ensure!(
            response["action"] == "accept",
            "Expected an accepted response"
        );
        if kind == "review" {
            ensure!(
                response.get("content").is_none() && j["approved"] == true,
                "Complete out-of-band review first"
            );
        } else {
            let key = if j["name"] == "behavioral_diff" {
                "head"
            } else {
                "name"
            };
            let fork = arg(&response["content"], "fork")?;
            ensure!(self.e.names()?.iter().any(|v| v == fork), "Unknown fork");
            j["args"][key] = json!(fork);
        }
        let reply = self.launch(j)?;
        Ok(if direct {
            reply
        } else {
            json!({"resultType":"complete"})
        })
    }
    fn dispatch(&self, msg: &Value) -> Option<Value> {
        let id = &msg["id"];
        let p = &msg["params"];
        if msg["jsonrpc"] != "2.0"
            || !msg["method"].is_string()
            || (msg.get("id").is_some() && !id.is_string() && !id.is_i64())
            || msg.get("params").is_some_and(|p| !p.is_object())
        {
            return Some(error(&Value::Null, -32600, "Invalid Request"));
        }
        msg.get("id")?;
        let method = msg["method"].as_str().unwrap();
        let ver = &p["_meta"]["io.modelcontextprotocol/protocolVersion"];
        if method == "server/discover" && ver.is_null() {
            return Some(error(id, -32602, "Missing protocol version"));
        }
        if !ver.is_null() && ver != VERSION {
            let mut r = error(id, -32022, "Unsupported protocol version");
            r["error"]["data"] = json!({"supported":[VERSION],"requested":ver});
            return Some(r);
        }
        if ver == VERSION && !p["_meta"]["io.modelcontextprotocol/clientCapabilities"].is_object() {
            return Some(error(id, -32602, "Missing client capabilities"));
        }
        let info = json!({"name":"twinfork","version":env!("CARGO_PKG_VERSION")});
        let caps = json!({"tools":{},"resources":{"subscribe":true,"listChanged":true},"extensions":{"io.modelcontextprotocol/tasks":{}}});
        let r=match method{
            "server/discover"=>Ok(json!({"supportedVersions":[VERSION,"2025-11-25"],"capabilities":caps})),
            "initialize"=>Ok(json!({"protocolVersion":"2025-11-25","capabilities":{"tools":{},"resources":{}},"serverInfo":info})),
            "ping"=>Ok(json!({})),
            "tools/list"=>Ok(json!({"tools":*TOOLS})),
            "tools/call"=>{
                let n=p["name"].as_str().unwrap_or("");
                if !TOOLS.iter().any(|t|t["name"]==n){
                    return Some(error(id,-32602,"Unknown tool"));
                }
                let field=if n=="behavioral_diff"{"head"}else{"name"};
                let ask=ver==VERSION && (p.get("requestState").is_some() || p.get("inputResponses").is_some() ||
                  (p["arguments"].get(field).is_none() && p["_meta"]["io.modelcontextprotocol/clientCapabilities"]["elicitation"]["form"].is_object()));
                if n=="shrink" && self.review.is_some() && ver!=VERSION{return Some(error(id,-32602,"Use a review-capable client"))}
                if (ask || requested(p) || (n=="shrink" && self.review.is_some()))&&matches!(n,"behavioral_diff"|"verify_invariants"|"shrink"){
                    self.task(method,p)
                }else{
                    Ok(tool_result(self.call(n,p.get("arguments").unwrap_or(&json!({})))))
                }
            },
            "tasks/get"|"tasks/cancel"|"tasks/update" if ver==VERSION=>self.task(method,p),
            "subscriptions/listen" => Err(anyhow::anyhow!("Invalid subscription request")) ,
            "resources/list"=>self.resources().map(|r|json!({"resources":r})),
            "resources/templates/list"=>{
                let templates=["twin://forks/{id}/state","twin://diffs/{id}","twin://bundles/{id}/trace"];
                Ok(json!({"resourceTemplates":templates.map(|uri|json!({"name":uri,"uriTemplate":uri,"mimeType":"application/json"}))}))
            },
            "resources/read"=>self.read(p["uri"].as_str().unwrap_or("")).map(|v|json!({"contents":[{"uri":p["uri"],"text":v.to_string(),"mimeType":"application/json"}]})),
            _=>return Some(error(id,-32601,"Method not found"))
        };
        Some(match r {
            Ok(mut v) => {
                if method != "initialize" && (ver == VERSION || method == "server/discover") {
                    if v.get("resultType").is_none() {
                        v["resultType"] = json!("complete");
                    }
                    v["_meta"]["io.modelcontextprotocol/serverInfo"] = info;
                    if matches!(
                        method,
                        "server/discover"
                            | "tools/list"
                            | "resources/list"
                            | "resources/templates/list"
                            | "resources/read"
                    ) {
                        v["ttlMs"] = json!(0);
                        v["cacheScope"] = json!("private");
                    }
                }
                success(id, v)
            }
            Err(e) => error(
                id,
                if method == "resources/read" {
                    -32002
                } else {
                    -32602
                },
                &e.to_string(),
            ),
        })
    }
}
mod transport;
pub fn serve(e: Engine, http: Option<u16>, origin: Option<&str>, allow_exec: bool) -> Result<()> {
    let h = Handler {
        owner: "stdio".into(),
        review: None,
        e,
        allow_exec,
        serial: Default::default(),
    };
    if let Some(p) = http {
        ensure!(!allow_exec, "Use stdio for isolated command execution");
        transport::http(h, p, origin)
    } else {
        transport::stdio(h)
    }
}
