//! Hermetic scenario machine. All observations, including errors, have a logical time.
use super::*;
use hmac::{Hmac, Mac};
use regex::Regex;
use rusqlite::{
    hooks::{AuthAction, AuthContext, Authorization},
    params_from_iter,
    types::{Value as SqlValue, ValueRef},
    Connection,
};
use std::sync::{
    atomic::{AtomicU32, Ordering},
    LazyLock,
};

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Faults {
    pub latency_ms: u64,
    pub drop_webhook: bool,
    pub fail_http: Option<String>,
    pub db_deadlock: bool,
    pub skew_ms: i64,
}
impl Faults {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.latency_ms <= 60000 && self.skew_ms.unsigned_abs() <= 315360000000,
            "Invalid latency or clock skew"
        );
        if let Some(s) = &self.fail_http {
            let (h, c) = s.rsplit_once(':').context("Expected host:status")?;
            ensure!(
                !h.is_empty() && (400..=599).contains(&c.parse::<u16>()?),
                "Expected host:400–599"
            );
        }
        Ok(())
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Step {
    pub kind: String,
    pub file: String,
    pub line: u32,
    pub sql: String,
    pub params: Vec<Value>,
    pub host: String,
    pub method: String,
    pub path: String,
    pub key: String,
    pub body: Value,
    pub expect: Option<Value>,
    pub status: Option<u16>,
    pub parent: Option<usize>,
    pub label: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Event {
    pub index: usize,
    pub at_ms: i64,
    pub input: Step,
    pub output: Value,
    pub plan: Vec<String>,
    pub error: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Finding {
    pub code: String,
    pub message: String,
    pub file: String,
    pub line: u32,
    pub counterexample: Value,
}
impl Finding {
    pub fn new(code: &str, m: impl ToString, s: &Step) -> Self {
        Self {
            code: code.into(),
            message: m.to_string(),
            file: s.file.clone(),
            line: s.line.max(1),
            counterexample: json!(s),
        }
    }
    pub fn signature(&self) -> String {
        format!(
            "{}|{}|{}|{}|{}",
            self.code, self.file, self.line, self.counterexample["kind"], self.message
        )
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct State {
    pub queues: BTreeMap<String, Vec<Value>>,
    pub offsets: BTreeMap<String, usize>,
    pub cache: BTreeMap<String, Value>,
    pub records: BTreeMap<String, Value>,
    pub receipts: BTreeMap<String, Value>,
    pub pending: Vec<Value>,
    pub hits: BTreeMap<String, u32>,
    pub tick: u64,
    pub serial: u64,
    pub writes: BTreeMap<String, Value>,
    pub history: Vec<Step>,
    pub observed: Vec<Event>,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Run {
    pub events: Vec<Event>,
    pub findings: Vec<Finding>,
    pub state: State,
    pub schema_hash: String,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Scenario {
    pub steps: Vec<Step>,
    pub setup: Vec<Step>,
    pub checks: Vec<Step>,
    pub routes: BTreeMap<String, Value>,
}
static REDACT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:bearer\s+\S+|(?:sk[-_]|gh[pousr]_|xox[baprs]-|AKIA)[A-Za-z0-9_-]{8,}|[a-z0-9_.+-]+@[a-z0-9.-]+\.[a-z]{2,})").unwrap()
});
static PRIVATE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)password|passwd|secret|authorization|cookie|access.?key|api.?key|token|card.?number|phone|e.?mail|address|private.?key|ssn").unwrap()
});
pub fn redact(s: &str) -> String {
    REDACT.replace_all(s, "[redacted]").to_string()
}
pub fn scrub(v: &mut Value) {
    match v {
        Value::Object(map) => {
            for (k, v) in map {
                if PRIVATE.is_match(k) {
                    *v = json!("[redacted]");
                } else {
                    scrub(v)
                }
            }
        }
        Value::Array(a) => a.iter_mut().for_each(scrub),
        Value::String(s) => *s = redact(s),
        _ => (),
    }
}
/// Additional contact fields are private in HTTP payloads. Apply before
/// storage, while keeping structural names in models and tool metadata intact.
pub fn scrub_payload(v: &mut Value) {
    scrub(v);
    fn people(x: &mut Value) {
        match x {
            Value::Object(map) => {
                for (k, v) in map {
                    match k.to_ascii_lowercase().as_str() {
                        "name" | "first_name" | "last_name" | "full_name" | "given_name"
                        | "family_name" | "birthdate" | "dob" | "ip" | "ip_address" | "card"
                        | "cvv" | "cvc" | "passport" | "tax_id" => *v = json!("[redacted]"),
                        _ => people(v),
                    }
                }
            }
            Value::Array(xs) => xs.iter_mut().for_each(people),
            _ => (),
        }
    }
    people(v)
}
pub fn scrubbed<T: Serialize + serde::de::DeserializeOwned>(x: &T) -> Result<T> {
    let mut v = serde_json::to_value(x)?;
    scrub(&mut v);
    Ok(serde_json::from_value(v)?)
}
pub fn db() -> Result<Connection> {
    let c = Connection::open_in_memory()?;
    c.execute_batch("PRAGMA foreign_keys=ON; PRAGMA temp_store=MEMORY; PRAGMA trusted_schema=OFF; PRAGMA max_page_count=8192;")?;
    c.set_limit(rusqlite::limits::Limit::SQLITE_LIMIT_LENGTH, 2_000_000);
    c.set_limit(rusqlite::limits::Limit::SQLITE_LIMIT_SQL_LENGTH, 1_000_000);
    c.set_limit(rusqlite::limits::Limit::SQLITE_LIMIT_ATTACHED, 0);
    c.authorizer(Some(|ctx: AuthContext<'_>| match ctx.action {
        AuthAction::Attach { .. }
        | AuthAction::Detach { .. }
        | AuthAction::Pragma { .. }
        | AuthAction::CreateVtable { .. }
        | AuthAction::DropVtable { .. } => Authorization::Deny,
        AuthAction::Function { function_name: n }
            if [
                "load_extension",
                "writefile",
                "readfile",
                "random",
                "randomblob",
                "current_time",
                "current_date",
                "current_timestamp",
                "datetime",
                "unixepoch",
                "julianday",
                "date",
                "time",
                "strftime",
            ]
            .contains(&n.to_lowercase().as_str()) =>
        {
            Authorization::Deny
        }
        _ => Authorization::Allow,
    }));
    let count = AtomicU32::new(0);
    c.progress_handler(
        1000,
        Some(move || count.fetch_add(1, Ordering::Relaxed) > 50_000),
    );
    Ok(c)
}
fn bind(v: &Value) -> SqlValue {
    match v {
        Value::Null => SqlValue::Null,
        Value::Bool(b) => SqlValue::Integer(*b as i64),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                SqlValue::Integer(i)
            } else {
                SqlValue::Real(n.as_f64().unwrap_or(0.0))
            }
        }
        Value::String(s) => SqlValue::Text(s.clone()),
        v => SqlValue::Text(v.to_string()),
    }
}
fn query(c: &Connection, s: &Step, plan: &mut Vec<String>) -> Result<Value> {
    let params: Vec<_> = s.params.iter().map(bind).collect();
    if let Ok(mut explain) = c.prepare(&format!("EXPLAIN QUERY PLAN {}", s.sql)) {
        if let Ok(rows) = explain.query_map(params_from_iter(&params), |r| r.get::<_, String>(3)) {
            *plan = rows.filter_map(Result::ok).take(50).collect();
        }
    }
    let mut stmt = c.prepare(&s.sql)?;
    if stmt.column_count() == 0 {
        return Ok(json!({"changes":stmt.execute(params_from_iter(&params))?}));
    }
    let names: Vec<String> = stmt
        .column_names()
        .into_iter()
        .map(str::to_string)
        .collect();
    let mut rows = stmt.query(params_from_iter(&params))?;
    let mut output = vec![];
    let mut size = 0;
    while let Some(row) = rows.next()? {
        ensure!(output.len() < 1000, "Limit a query to 1000 rows");
        let mut obj = json!({});
        for (i, k) in names.iter().enumerate() {
            obj[k] = match row.get_ref(i)? {
                ValueRef::Null => Value::Null,
                ValueRef::Integer(i) => json!(i),
                ValueRef::Real(f) => json!(f),
                ValueRef::Blob(b) => json!({"sha256":digest(b)}),
                ValueRef::Text(b) => json!(String::from_utf8_lossy(b)),
            };
        }
        size += obj.to_string().len();
        ensure!(size <= 2_000_000, "Query result too large");
        output.push(obj);
    }
    Ok(json!(output))
}
pub fn normalized(sql: &str) -> String {
    static LITERALS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"'(?:[^']|'')*'|\$\d+|\b\d+(?:\.\d+)?\b").unwrap());
    LITERALS
        .replace_all(&sql.to_lowercase(), "?")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}
fn api_key(host: &str, path: &str) -> String {
    format!(
        "{}{}",
        host.to_ascii_lowercase(),
        path.split('?')
            .next()
            .unwrap_or_default()
            .trim_end_matches('/')
    )
}
fn http(status: u16, body: Value) -> Value {
    json!({"status":status,"body":body})
}
fn route_match(pattern: &str, path: &str) -> bool {
    let a: Vec<_> = pattern.split('/').collect();
    let b: Vec<_> = path.split('/').collect();
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(k, v)| *k == v || (k.starts_with('{') && k.ends_with('}')))
}
pub fn request(
    st: &mut State,
    s: &Step,
    conf: &Config,
    f: &Faults,
    routes: &BTreeMap<String, Value>,
) -> Result<Value> {
    let host = s.host.to_ascii_lowercase();
    let path = s.path.split('?').next().unwrap_or("").trim_end_matches('/');
    ensure!(
        !host.is_empty() && path.starts_with('/'),
        "Supply a host and absolute path"
    );
    let method = if s.method.is_empty() {
        "GET".to_string()
    } else {
        s.method.to_ascii_uppercase()
    };
    let key = api_key(&host, path);
    if let Some((h, v)) = f.fail_http.as_ref().and_then(|v| v.rsplit_once(':')) {
        if h == host || h == "*" {
            return Ok(http(v.parse()?, json!({"error":"injected failure"})));
        }
    }
    let receipt = format!("{method} {key}:{}", s.key);
    let hash = digest(s.body.to_string());
    if !s.key.is_empty() && !matches!(method.as_str(), "GET" | "HEAD") {
        if let Some(old) = st.receipts.get(&receipt) {
            return Ok(if old["hash"] == hash {
                old["response"].clone()
            } else {
                http(
                    409,
                    json!({"error":"idempotency key reused for different payload"}),
                )
            });
        }
    }
    let window = st.tick / 60000;
    st.hits.retain(|k, _| k.ends_with(&format!(":{window}")));
    let count = st
        .hits
        .entry(format!("{}:{}", host, st.tick / 60000))
        .or_default();
    *count = count.saturating_add(1);
    if *count > conf.rate_limit {
        return Ok(http(
            429,
            json!({"error":"rate limited","retry_after":(60000 - st.tick%60000).div_ceil(1000)}),
        ));
    }
    if host == "sqs.local" {
        return Ok(match sqs::apply(st, s) {
            Ok(v) => http(200, v),
            Err(e) => http(
                400,
                json!({"__type":"InvalidParameterValue","message":e.to_string()}),
            ),
        });
    }
    let operation = format!("{method} {path}");
    let matched = routes
        .get_key_value(&operation)
        .or_else(|| routes.iter().find(|(k, _)| route_match(k, &operation)));
    let spec = matched.map(|(_, v)| v);
    if let Some((pattern, route)) = matched {
        if !openapi::validate(pattern, route, &operation, &s.body)? {
            return Ok(http(422, json!({"error":"request does not match OpenAPI"})));
        }
    }
    let builtin = matches!(
        host.as_str(),
        "api.stripe.com"
            | "api.github.com"
            | "slack.com"
            | "auth0.local"
            | "s3.amazonaws.com"
            | "api.openai.com"
            | "api.anthropic.com"
            | "webhook.local"
    );
    if !builtin && spec.is_none() && !st.records.contains_key(&key) {
        bail!("Unmocked destination {host}");
    }
    let mut result = if let Some(response) = providers::handle(st, s, conf, &method, path, &key)? {
        response
    } else {
        match method.as_str() {
            "GET" => {
                if let Some(v) = st.records.get(&key) {
                    http(200, v.clone())
                } else {
                    let prefix = format!("{key}/");
                    let records: Vec<_> = st
                        .records
                        .iter()
                        .filter(|(k, _)| k.starts_with(&prefix))
                        .map(|(_, v)| v)
                        .collect();
                    if !records.is_empty() {
                        http(200, json!({"data":records}))
                    } else {
                        http(404, json!({"error":"not found"}))
                    }
                }
            }
            "DELETE" => {
                if st.records.remove(&key).is_some() {
                    http(204, Value::Null)
                } else {
                    http(404, Value::Null)
                }
            }
            "POST" | "PUT" | "PATCH" => {
                st.serial = st.serial.saturating_add(1);
                let id = format!("tf_{:08}", st.serial);
                let mut body = s.body.clone();
                if !body.is_object() {
                    body = json!({"data":body});
                }
                if method == "POST" {
                    body["id"] = json!(id);
                }
                if method == "PATCH" {
                    if let Some(Value::Object(existing)) = st.records.get_mut(&key) {
                        existing.extend(body.as_object().unwrap().clone());
                        body = Value::Object(existing.clone());
                    } else {
                        return Ok(http(404, Value::Null));
                    }
                }
                let record = if method == "POST" {
                    format!("{key}/{id}")
                } else {
                    key.clone()
                };
                st.records.insert(record, body.clone());
                http(200, body)
            }
            _ => http(405, Value::Null),
        }
    };
    if let Some(example) = spec.and_then(|v| v.get("example")).filter(|v| !v.is_null()) {
        if result["status"] == 404 && method == "GET" {
            result = http(200, example.clone());
        } else if result["status"] == 200 && method == "POST" && example.is_object() {
            let mut merged = example.clone();
            if let Some(v) = result["body"].as_object() {
                merged.as_object_mut().unwrap().extend(v.clone());
            }
            result["body"] = merged.clone();
            if let Some(id) = merged["id"].as_str() {
                st.records.insert(format!("{key}/{id}"), merged);
            }
        }
    }
    if let Some(code) = spec.and_then(|v| v.get("status")) {
        if result["status"] == 200 {
            result["status"] = code.clone();
        }
    }
    if result["status"] == 204 {
        result["body"] = Value::Null;
    }
    let success = result["status"]
        .as_u64()
        .is_some_and(|n| (200..300).contains(&n))
        && result["body"]["ok"] != false;
    if success
        && !f.drop_webhook
        && matches!(method.as_str(), "POST" | "PUT" | "PATCH" | "DELETE")
        && !matches!(
            path,
            "/api/conversations.history"
                | "/api/conversations.list"
                | "/api/conversations.replies"
                | "/userinfo"
        )
    {
        let id = format!(
            "evt_{}",
            &digest(format!(
                "{host}:{key}:{method}:{}:{}:{hash}",
                st.tick, st.serial
            ))[..24]
        );
        let mut data = result["body"].clone();
        scrub_payload(&mut data);
        let payload = json!({"id":id,"source":host,"path":path,"method":method,"data":data,"due_ms":st.tick.saturating_add(1)});
        let mut mac = Hmac::<Sha256>::new_from_slice(format!("fixture-{}", conf.seed).as_bytes())?;
        mac.update(payload.to_string().as_bytes());
        st.pending.push(
            json!({"payload":payload,"signature":format!("{:x}",mac.finalize().into_bytes())}),
        );
    }
    if !s.key.is_empty() && success && !matches!(method.as_str(), "GET" | "HEAD") {
        st.receipts
            .insert(receipt, json!({"hash":hash,"response":result}));
    }
    Ok(result)
}
pub fn step(
    c: &Connection,
    st: &mut State,
    s: &Step,
    cfg: &Config,
    f: &Faults,
    scenario: &Scenario,
    plan: &mut Vec<String>,
) -> Result<Value> {
    match s.kind.as_str() {
        "migration" => {
            c.execute_batch(&s.sql)?;
            Ok(json!({"applied":true}))
        }
        "model_break" => bail!("{}", s.label),
        "compat" => {
            let stmt = c.prepare(&s.sql)?;
            // Legacy read queries run with captured parameters. Never repeat writes
            // against the candidate's data while checking an old caller.
            let read = stmt.readonly() && stmt.parameter_count() == s.params.len();
            drop(stmt);
            if read {
                let _ = query(c, s, plan)?;
            }
            Ok(json!({"compatible":true,"executed":read}))
        }
        "sql" | "assert" => {
            if f.db_deadlock && s.kind == "sql" {
                bail!("Simulated database deadlock");
            }
            query(c, s, plan)
        }
        "http" | "grpc" => request(st, s, cfg, f, &scenario.routes),
        "seed" if !s.sql.is_empty() => {
            ensure!(
                c.prepare(&s.sql)?.readonly() && s.path.contains("{id}"),
                "Use a read-only seed query and an {{id}} route"
            );
            let mut rows = query(c, s, plan)?;
            scrub_payload(&mut rows);
            let references = s
                .body
                .get("references")
                .map(|v| v.as_object().context("Expected field-to-route references"))
                .transpose()?;
            let mut staged = BTreeMap::new();
            for row in rows.as_array().context("Expected rows")? {
                let id = &row[s.key.as_str()];
                ensure!(
                    id.is_string() || id.is_number(),
                    "Missing reference column {}",
                    s.key
                );
                let id = id
                    .as_str()
                    .map(str::to_string)
                    .unwrap_or_else(|| id.to_string());
                ensure!(
                    !id.is_empty() && !id.contains(['?', '#', '/']) && id != "[redacted]",
                    "Invalid seed identifier"
                );
                let path = s.path.replace("{id}", &id);
                let mut record = row.clone();
                if let Some(links) = references {
                    for (field, template) in links {
                        let template = template
                            .as_str()
                            .filter(|s| s.contains("{id}"))
                            .context("Expected a provider route with an {id}")?;
                        let value = &record[field];
                        ensure!(
                            value.is_string() || value.is_number(),
                            "Missing foreign key {field}"
                        );
                        let foreign = value
                            .as_str()
                            .map(str::to_owned)
                            .unwrap_or_else(|| value.to_string());
                        ensure!(
                            !foreign.is_empty()
                                && !foreign.contains(['/', '?', '#'])
                                && foreign != "[redacted]",
                            "Invalid foreign key {field}"
                        );
                        let uri = template.replace("{id}", &foreign);
                        ensure!(
                            st.records.contains_key(&uri),
                            "Missing referenced provider record for {field}"
                        );
                    }
                }
                record["id"] = json!(id);
                ensure!(
                    staged.insert(api_key(&s.host, &path), record).is_none(),
                    "Duplicate reference"
                );
            }
            let count = staged.len();
            st.records.extend(staged);
            Ok(json!({"seeded":count}))
        }
        "seed" => {
            st.records.insert(api_key(&s.host, &s.path), s.body.clone());
            Ok(json!({"seeded":true}))
        }
        "enqueue" => {
            let q = st.queues.entry(s.key.clone()).or_default();
            q.push(s.body.clone());
            Ok(json!({"depth":q.len()}))
        }
        "dequeue" => {
            let i = st.offsets.entry(s.key.clone()).or_default();
            let item = st.queues.get(&s.key).and_then(|q| q.get(*i));
            if item.is_some() {
                *i += 1;
            }
            Ok(item.cloned().unwrap_or_default())
        }
        "set" => {
            st.cache.insert(s.key.clone(), s.body.clone());
            Ok(s.body.clone())
        }
        "get" => Ok(st.cache.get(&s.key).cloned().unwrap_or_default()),
        "write" => {
            ensure!(!excluded(&s.path), "Forbidden fixture path");
            st.writes.insert(s.path.clone(), s.body.clone());
            Ok(json!({"path":s.path}))
        }
        "webhook" => Ok(if f.drop_webhook || st.pending.is_empty() {
            Value::Null
        } else {
            st.pending.remove(0)
        }),
        "advance" => {
            let dt = s.body.as_u64().context("Expected milliseconds")?;
            ensure!(dt <= 86400000, "Advance at most 24 hours per step");
            st.tick = st.tick.saturating_add(dt);
            Ok(json!({"tick":st.tick}))
        }
        "schedule" => {
            let items: Vec<Step> = serde_json::from_value(s.body.clone())?;
            ensure!(
                (1..=64).contains(&items.len()),
                "Schedule 1 through 64 concurrent fixture requests"
            );
            let mut order: Vec<usize> = (0..items.len()).collect();
            order.sort_by_cached_key(|i| digest(format!("{}:{}:{i}", cfg.seed, st.tick)));
            let mut results = vec![];
            for idx in order {
                let item = &items[idx];
                ensure!(
                    matches!(item.kind.as_str(), "http" | "grpc"),
                    "Only local I/O requests can be scheduled"
                );
                st.tick = st.tick.saturating_add(f.latency_ms + 1);
                let response = request(st, item, cfg, f, &scenario.routes)?;
                let status = response["status"].as_u64().context("Missing status")?;
                ensure!(
                    item.status
                        .map_or(status < 400, |expected| status == expected as u64),
                    "Scheduled request {idx} returned {status}"
                );
                results.push(json!({"request":idx,"tick":st.tick,"response":response}));
            }
            Ok(Value::Array(results))
        }
        "random" => Ok(json!(
            digest(format!("{}:{}", cfg.seed, st.tick))[..16].to_string()
        )),
        "clock" => Ok(json!(cfg
            .epoch_ms
            .saturating_add(f.skew_ms)
            .saturating_add_unsigned(st.tick))),
        _ => bail!("Unknown scenario operation '{}'", s.kind),
    }
}
fn infer(st: &mut State, result: &Value) {
    if let Some(rows) = result.as_array() {
        for row in rows {
            for (k, h, p) in [
                ("stripe_customer_id", "api.stripe.com", "/v1/customers/"),
                ("auth0_sub", "auth0.local", "/api/v2/users/"),
                ("s3_key", "s3.amazonaws.com", "/"),
            ] {
                if let Some(id) = row[k]
                    .as_str()
                    .filter(|id| !id.is_empty() && !id.contains(['?', '#']) && *id != "[redacted]")
                {
                    st.records
                        .entry(format!("{h}{p}{id}"))
                        .or_insert(json!({"id":id,"seeded":true}));
                }
            }
        }
    }
}
pub fn run(conf: &Config, sc: &Scenario, initial: &State, f: &Faults) -> Result<Run> {
    f.validate()?;
    let c = db()?;
    let mut run = Run {
        state: initial.clone(),
        ..Default::default()
    };
    let mut size = 0;
    ensure!(
        sc.steps.len() + sc.setup.len() + sc.checks.len() + initial.history.len() <= 4096,
        "Limit scenarios to 4096 events"
    );
    for stmt in &initial.history {
        ensure!(
            matches!(stmt.kind.as_str(), "sql" | "migration"),
            "Invalid prestate"
        );
        step(
            &c,
            &mut State::default(),
            stmt,
            conf,
            &Faults::default(),
            sc,
            &mut vec![],
        )?;
    }
    for (i, s) in sc
        .setup
        .iter()
        .chain(&sc.steps)
        .chain(&sc.checks)
        .enumerate()
    {
        let st = &mut run.state;
        st.tick = st.tick.saturating_add(
            1 + if matches!(s.kind.as_str(), "http" | "grpc") {
                f.latency_ms
            } else {
                0
            },
        );
        let mut event = Event {
            index: i,
            at_ms: conf
                .epoch_ms
                .saturating_add(f.skew_ms)
                .saturating_add_unsigned(st.tick),
            input: s.clone(),
            output: Value::Null,
            plan: vec![],
            error: None,
        };
        let res = step(&c, st, s, conf, f, sc, &mut event.plan);
        let fail = match res {
            Ok(mut v) => {
                if matches!(s.kind.as_str(), "sql" | "migration") {
                    st.history.push(s.clone());
                    infer(st, &v);
                }
                scrub(&mut v);
                event.output = v.clone();
                if let Some(ex) = &s.expect {
                    if *ex != v {
                        Some(("invariant", format!("Expected {ex}, observed {v}")))
                    } else {
                        None
                    }
                } else if let Some(status) = v.get("status").and_then(Value::as_u64) {
                    if s.status.is_some_and(|e| e as u64 != status)
                        || (s.status.is_none() && status >= 400)
                    {
                        Some((
                            "http_status",
                            format!("{} {} returned {status}", s.host, s.path),
                        ))
                    } else {
                        None
                    }
                } else if s.kind == "assert" && v.as_array().is_some_and(|r| !r.is_empty()) {
                    Some(("invariant", format!("Counterexample {v}")))
                } else if v.as_array().is_some_and(|rows| {
                    rows.iter()
                        .any(|r| r["balance"].as_f64().is_some_and(|v| v < 0.0))
                }) {
                    Some(("invariant", "Observed a negative balance".into()))
                } else {
                    None
                }
            }
            Err(e) => {
                let m = redact(&e.to_string());
                Some((
                    match s.kind.as_str() {
                        "compat" | "model_break" => "schema_break",
                        "migration" => "migration_error",
                        "sql" if m.contains("constraint") => "invariant",
                        "sql" | "assert" => "sql_error",
                        "http" | "grpc" => "unmocked",
                        _ => "scenario_error",
                    },
                    m,
                ))
            }
        };
        if let Some((code, msg)) = fail {
            event.error = Some(msg.clone());
            let mut finding = Finding::new(code, msg, s);
            if code == "invariant" && event.output.is_array() {
                finding.counterexample["observed"] = event.output.clone();
            }
            run.findings.push(finding);
        }
        size += serde_json::to_vec(&event)?.len();
        ensure!(size < LIMIT, "Trace exceeds 32 MiB");
        run.events.push(event);
    }
    let mut schema = c.prepare("SELECT type,name,sql FROM sqlite_master ORDER BY 1,2")?;
    let items = schema
        .query_map([], |r| r.get::<_, Option<String>>(2))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    run.schema_hash = digest(serde_json::to_vec(&items)?);
    Ok(run)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn normalize_literal_and_parameter_forms() {
        assert_eq!(
            normalized("SELECT * FROM items WHERE id = 8"),
            normalized("select *  FROM items where id = $1")
        );
        assert_ne!(
            normalized("select a from items"),
            normalized("select b from items")
        );
    }
    #[test]
    fn reject_invalid_profiles() {
        for profile in [
            Faults {
                latency_ms: 60001,
                ..Default::default()
            },
            Faults {
                fail_http: Some("api.stripe.com:200".into()),
                ..Default::default()
            },
            Faults {
                fail_http: Some("no-status".into()),
                ..Default::default()
            },
        ] {
            assert!(profile.validate().is_err());
        }
    }
    #[test]
    fn nested_sensitive_fields_are_removed() {
        let mut value = json!({"a":[{"Authorization":"fixture", "email":"user@example.invalid","other":"keep"}]});
        scrub(&mut value);
        assert_eq!(
            value,
            json!({"a":[{"Authorization":"[redacted]","email":"[redacted]","other":"keep"}]})
        );
    }
}
