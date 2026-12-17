use super::*;
use std::io;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

fn send(v: &Value) -> bool {
    let mut lock = io::stdout().lock();
    writeln!(lock, "{v}").and_then(|_| lock.flush()).is_ok()
}
fn listen(
    h: Handler,
    msg: Value,
    alive: Arc<AtomicBool>,
    mut write: impl FnMut(Option<Value>) -> bool,
) {
    let filter = &msg["params"]["notifications"];
    let meta = json!({"io.modelcontextprotocol/subscriptionId":msg["id"]});
    let mut requested = BTreeMap::new();
    for uri in filter["resourceSubscriptions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .take(64)
    {
        if let Ok(data) = h.read(uri) {
            requested.insert(uri.to_owned(), digest(data.to_string()));
        }
    }
    let mut tasks = BTreeMap::new();
    for id in filter["taskIds"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        if let Ok(j) = h.load(id) {
            if j["inline"] != true {
                tasks.insert(id.to_string(), j["task"]["status"].clone());
            }
        }
    }
    let list = filter["resourcesListChanged"] == true;
    let mut last = h.resources().unwrap_or_default();
    let mut ack = json!({"resourceSubscriptions":requested.keys().collect::<Vec<_>>(),"resourcesListChanged":list});
    if filter.get("taskIds").is_some() {
        ack["taskIds"] = json!(tasks.keys().collect::<Vec<_>>());
    }
    if !write(Some(
        json!({"jsonrpc":"2.0","method":"notifications/subscriptions/acknowledged","params":{"_meta":meta,"notifications":ack}}),
    )) {
        return;
    }
    let mut cycle = 0;
    while alive.load(Ordering::Relaxed) {
        thread::sleep(Duration::from_millis(350));
        cycle += 1;
        if !alive.load(Ordering::Relaxed) {
            break;
        }
        if list {
            let now = h.resources().unwrap_or_default();
            if now != last {
                last = now;
                if !write(Some(
                    json!({"jsonrpc":"2.0","method":"notifications/resources/list_changed","params":{"_meta":meta}}),
                )) {
                    break;
                }
            }
        }
        for (uri, prior) in &mut requested {
            let new = digest(h.read(uri).unwrap_or_default().to_string());
            if *prior != new {
                *prior = new;
                if !write(Some(
                    json!({"jsonrpc":"2.0","method":"notifications/resources/updated","params":{"uri":uri,"_meta":meta}}),
                )) {
                    return;
                }
            }
        }
        for (id, prior) in &mut tasks {
            if let Ok(j) = h.load(id) {
                if j["task"]["status"] != *prior {
                    *prior = j["task"]["status"].clone();
                    let mut params = Handler::detail(&j);
                    params["_meta"] = meta.clone();
                    if !write(Some(
                        json!({"jsonrpc":"2.0","method":"notifications/tasks","params":params}),
                    )) {
                        return;
                    }
                }
            }
        }
        if cycle % 5 == 0 && !write(None) {
            break;
        }
    }
}
fn subscription(v: &Value) -> bool {
    v["jsonrpc"] == "2.0"
        && v["method"] == "subscriptions/listen"
        && (v["id"].is_i64() || v["id"].is_string())
        && v["params"]["_meta"]["io.modelcontextprotocol/clientCapabilities"].is_object()
        && [
            "toolsListChanged",
            "promptsListChanged",
            "resourcesListChanged",
        ]
        .iter()
        .all(|k| {
            v["params"]["notifications"]
                .get(*k)
                .is_none_or(Value::is_boolean)
        })
        && ["resourceSubscriptions", "taskIds"].iter().all(|k| {
            v["params"]["notifications"].get(*k).is_none_or(|values| {
                values
                    .as_array()
                    .is_some_and(|x| x.len() <= 64 && x.iter().all(Value::is_string))
            })
        })
        && v["params"]["notifications"].is_object()
        && v["params"]["_meta"]["io.modelcontextprotocol/protocolVersion"] == VERSION
}
pub(super) fn stdio(h: Handler) -> Result<()> {
    let mut lines = io::stdin().lock();
    let mut legacy = false;
    let mut subscriptions = BTreeMap::<String, Arc<AtomicBool>>::new();
    loop {
        let mut b = vec![];
        let len = lines
            .by_ref()
            .take((SIZE + 1) as u64)
            .read_until(b'\n', &mut b)?;
        if len == 0 {
            break;
        }
        if len > SIZE {
            send(&error(&Value::Null, -32600, "Message exceeds 1 MiB"));
            if b.last() != Some(&b'\n') {
                lines.skip_until(b'\n')?;
            }
            continue;
        }
        let Ok(v) = serde_json::from_slice::<Value>(&b) else {
            send(&error(&Value::Null, -32700, "Parse error"));
            continue;
        };
        if v["method"] == "initialize" {
            legacy = true;
        }
        if !legacy
            && v.get("id").is_some()
            && v["method"].is_string()
            && v["params"]["_meta"]["io.modelcontextprotocol/protocolVersion"].is_null()
        {
            send(&error(&v["id"], -32602, "Missing request metadata"));
            continue;
        }
        if subscription(&v) {
            if subscriptions.len() >= 16 {
                send(&error(&v["id"], -32602, "Too many subscriptions"));
                continue;
            }
            let alive = Arc::new(AtomicBool::new(true));
            if let Some(old) = subscriptions.insert(v["id"].to_string(), alive.clone()) {
                old.store(false, Ordering::Relaxed);
            }
            let handler = h.clone();
            thread::spawn(move || {
                listen(handler, v, alive, |event| event.is_none_or(|m| send(&m)))
            });
            continue;
        }
        if v["method"] == "notifications/cancelled" {
            if let Some(a) = subscriptions.remove(&v["params"]["requestId"].to_string()) {
                a.store(false, Ordering::Relaxed);
            }
            continue;
        }
        if let Some(response) = h.dispatch(&v) {
            if !send(&response) {
                break;
            }
        }
    }
    Ok(())
}
fn header(k: &str, v: &str) -> Header {
    Header::from_bytes(k.as_bytes(), v.as_bytes()).unwrap()
}
fn reply(r: Request, status: u16, body: Value) {
    let _ = r.respond(
        Response::from_string(if body.is_null() {
            String::new()
        } else {
            body.to_string()
        })
        .with_status_code(status)
        .with_header(header("Content-Type", "application/json"))
        .with_header(header("MCP-Protocol-Version", VERSION)),
    );
}
fn review(h: &Handler, req: Request, addr: &str, origin: &str) -> Result<()> {
    let _s = h.serial.lock().unwrap();
    let _guard = h.job_lock()?;
    let id = req.url().split('/').nth(2).context("Missing review")?;
    let mut j: Value = serde_json::from_slice(&bounded(&h.taskpath(id)?, SIZE)?)?;
    ensure!(
        j["task"]["status"] == "input_required"
            && j["expires"].as_u64().is_some_and(|v| v > epoch())
            && j["approved"] != true,
        "Expired review"
    );
    ensure!(
        j["inputRequests"]["review"]["params"]["url"] == format!("http://{addr}{}", req.url()),
        "Invalid review path"
    );
    let name = arg(&j["args"], "name")?;
    valid(name)?;
    let page=match req.method().as_str(){
        "GET"=>format!("<!doctype html><html lang='en'><meta charset='utf-8'><title>TwinFork review</title><h1>TwinFork</h1><p>Allow a reduced copy of the recorded trace for <strong>{name}</strong> to be written to the local bundles directory?</p><form method='post'><button>Approve local reduction</button></form></html>"),
        "POST" if origin==format!("http://{addr}")=>{j["approved"]=json!(true);h.save(&j)?;"Approved. Return to the MCP client.".into()},
        _=>{reply(req,403,Value::Null);return Ok(())}
    };
    req.respond(
        Response::from_string(page)
            .with_header(header("content-type", "text/html; charset=utf-8"))
            .with_header(header("cache-control", "no-store"))
            .with_header(header("referrer-policy", "no-referrer"))
            .with_header(header(
                "content-security-policy",
                "default-src 'none'; form-action 'self'; frame-ancestors 'none'",
            )),
    )?;
    Ok(())
}
fn handle(mut h: Handler, mut req: Request, origin: &str, addr: &str, auth: &auth::Auth) {
    let mut headers = BTreeMap::new();
    for h in req.headers() {
        let k = h.field.to_string().to_ascii_lowercase();
        if headers.insert(k, h.value.to_string()).is_some() {
            let status = if h.field.equiv("origin") { 403 } else { 400 };
            return reply(req, status, Value::Null);
        }
    }
    let get = |key: &str| headers.get(key).map_or("", String::as_str);
    if get("host") != addr {
        return reply(req, 403, Value::Null);
    }
    if h.review.is_some() && req.url().starts_with("/review/") {
        if headers
            .get("origin")
            .is_some_and(|v| v != &format!("http://{addr}"))
        {
            return reply(req, 403, Value::Null);
        }
        let _ = review(&h, req, addr, get("origin"));
        return;
    }
    if headers.get("origin").is_some_and(|v| v != origin) {
        return reply(req, 403, Value::Null);
    }
    if req.method().as_str() == "GET"
        && matches!(
            req.url(),
            "/.well-known/oauth-protected-resource/mcp" | "/.well-known/oauth-protected-resource"
        )
    {
        if let Some(metadata) = auth.metadata() {
            return reply(req, 200, metadata);
        }
    }
    if req.url() != "/mcp" {
        return reply(req, 404, Value::Null);
    }
    if req.method().as_str() != "POST" {
        return reply(req, 405, Value::Null);
    }
    let Ok((who, expiry)) = auth.validate(get("authorization")) else {
        let challenge = if auth.metadata().is_some() {
            format!(
                r#"Bearer resource_metadata="http://{addr}/.well-known/oauth-protected-resource/mcp", scope="twinfork""#
            )
        } else {
            "Bearer".into()
        };
        let _ = req.respond(
            Response::from_string("")
                .with_status_code(401)
                .with_header(header("WWW-Authenticate", &challenge))
                .with_header(header("MCP-Protocol-Version", VERSION)),
        );
        return;
    };
    h.owner = who;
    let accepts = |want: &str| {
        get("accept").split(',').any(|item| {
            let mut parts = item.split(';');
            parts
                .next()
                .is_some_and(|s| s.trim().eq_ignore_ascii_case(want))
                && parts.all(|p| {
                    p.trim()
                        .strip_prefix("q=")
                        .is_none_or(|q| q.parse::<f32>().is_ok_and(|n| n > 0.0 && n <= 1.0))
                })
        })
    };
    if !accepts("application/json") || !accepts("text/event-stream") {
        return reply(req, 406, Value::Null);
    }
    if !get("content-type")
        .split(';')
        .next()
        .is_some_and(|s| s.trim().eq_ignore_ascii_case("application/json"))
    {
        return reply(req, 415, Value::Null);
    }
    let mut b = vec![];
    if req
        .as_reader()
        .take(SIZE as u64 + 1)
        .read_to_end(&mut b)
        .is_err()
        || b.len() > SIZE
    {
        return reply(req, 413, Value::Null);
    }
    let Ok(v) = serde_json::from_slice::<Value>(&b) else {
        return reply(req, 400, error(&Value::Null, -32700, "Parse error"));
    };
    let Some(method) = v["method"].as_str().filter(|_| {
        v["jsonrpc"] == "2.0" && v.get("id").is_none_or(|id| id.is_i64() || id.is_string())
    }) else {
        return reply(req, 400, error(&Value::Null, -32600, "Invalid request"));
    };
    let legacy = v["params"]["_meta"]["io.modelcontextprotocol/protocolVersion"].is_null()
        && (method == "initialize" || get("mcp-protocol-version") == "2025-11-25");
    if legacy {
        let result = h.dispatch(&v);
        let status = if result.is_some() { 200 } else { 202 };
        let _ = req.respond(
            Response::from_string(result.map(|v| v.to_string()).unwrap_or_default())
                .with_status_code(status)
                .with_header(header("Content-Type", "application/json"))
                .with_header(header("MCP-Protocol-Version", "2025-11-25")),
        );
        return;
    }
    let name = match method {
        "tools/call" | "prompts/get" => Some(&v["params"]["name"]),
        "resources/read" => Some(&v["params"]["uri"]),
        _ => None,
    };
    let raw = get("mcp-name");
    let decoded = match raw
        .strip_prefix("=?base64?")
        .and_then(|s| s.strip_suffix("?="))
    {
        Some(encoded) => {
            use base64::Engine as _;
            base64::engine::general_purpose::STANDARD
                .decode(encoded)
                .ok()
                .and_then(|bytes| String::from_utf8(bytes).ok())
        }
        None => Some(raw.to_owned()),
    };
    if get("mcp-protocol-version").is_empty()
        || get("mcp-protocol-version")
            != v["params"]["_meta"]["io.modelcontextprotocol/protocolVersion"]
        || get("mcp-method") != method
        || name.is_some_and(|n| {
            !headers.contains_key("mcp-name") || !n.is_string() || decoded.as_deref() != n.as_str()
        })
    {
        return reply(
            req,
            400,
            error(&v["id"], -32020, "Missing or mismatched protocol headers"),
        );
    }
    if get("mcp-protocol-version") != VERSION {
        let mut res = error(&v["id"], -32022, "Unsupported protocol version");
        res["error"]["data"] =
            json!({"supported":[VERSION,"2025-11-25"],"requested":get("mcp-protocol-version")});
        return reply(req, 400, res);
    }
    if subscription(&v) {
        // tiny_http's normal chunk encoder buffers short events. Flush each SSE record.
        let mut out = req.into_writer();
        if write!(out,"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\nMCP-Protocol-Version: {VERSION}\r\nTransfer-Encoding: chunked\r\n\r\n").is_err(){return;}
        listen(h, v, Arc::new(AtomicBool::new(true)), |event| {
            if expiry <= epoch() {
                return false;
            }
            let chunk = event
                .map(|v| format!("data: {v}\n\n"))
                .unwrap_or_else(|| ": keepalive\n\n".into());
            write!(out, "{:x}\r\n{chunk}\r\n", chunk.len())
                .and_then(|_| out.flush())
                .is_ok()
        });
        let _ = out.write_all(b"0\r\n\r\n");
        return;
    }
    match h.dispatch(&v) {
        Some(res) => reply(
            req,
            match res["error"]["code"].as_i64() {
                Some(-32601) => 404,
                Some(-32022 | -32600) => 400,
                _ => 200,
            },
            res,
        ),
        None => reply(req, 202, Value::Null),
    }
}
pub(super) fn http(mut h: Handler, port: u16, origin: Option<&str>) -> Result<()> {
    let server = Server::http(("127.0.0.1", port)).map_err(|e| anyhow::anyhow!("{e}"))?;
    let addr = server.server_addr().to_ip().unwrap().to_string();
    let auth = auth::Auth::new(&addr)?;
    if std::env::var("TWINFORK_MCP_REVIEW").as_deref() == Ok("1") {
        h.review = Some(addr.clone());
    }
    let origin = origin
        .map(str::to_owned)
        .unwrap_or_else(|| format!("http://{addr}"));
    eprintln!("TwinFork MCP at http://{addr}/mcp");
    let busy = Arc::new(AtomicUsize::new(0));
    for r in server.incoming_requests() {
        if busy.load(Ordering::Relaxed) >= 16 {
            reply(r, 503, Value::Null);
            continue;
        }
        busy.fetch_add(1, Ordering::Relaxed);
        let (handler, auth, addr, origin, counter) = (
            h.clone(),
            auth.clone(),
            addr.clone(),
            origin.clone(),
            busy.clone(),
        );
        thread::spawn(move || {
            handle(handler, r, &origin, &addr, &auth);
            counter.fetch_sub(1, Ordering::Relaxed);
        });
    }
    Ok(())
}
