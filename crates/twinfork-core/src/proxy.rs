//! Loopback-only fixture endpoint. Never forwards requests or saves credentials.
use super::*;
use std::{
    process::Stdio,
    thread,
    time::{Duration, Instant},
};
use tiny_http::{Header, Request, Response, Server};

fn handle(e: &Engine, name: &str, port: u16, r: &mut Request) -> Result<(u16, Value)> {
    let header = |key: &'static str| {
        r.headers()
            .iter()
            .find(|h| h.field.equiv(key))
            .map(|h| h.value.as_str().to_string())
    };
    ensure!(
        header("Host")
            .is_some_and(|h| h == format!("127.0.0.1:{port}") || h == format!("localhost:{port}"))
            && header("Origin").is_none(),
        "Use loopback without a browser Origin"
    );
    if r.url() == "/health" {
        return Ok((200, json!({"ok":true,"fork":name})));
    }
    let lease_token = header("X-TwinFork-Lease").unwrap_or_default();
    let external =
        header("X-TwinFork-Context").is_some_and(|v| matches!(v.as_str(), "pr" | "web" | "mcp"));
    let key = header("Idempotency-Key").map(digest).unwrap_or_default();
    let sqs = header("X-Amz-Target").and_then(|v| v.strip_prefix("AmazonSQS.").map(str::to_owned));
    let (host, path) = if let Some(action) = &sqs {
        ("sqs.local", action.as_str())
    } else {
        r.url()
            .split('?')
            .next()
            .unwrap()
            .strip_prefix('/')
            .and_then(|p| p.split_once('/'))
            .context("Use /api.stripe.com/v1/customers")?
    };
    ensure!(
        host.len() < 128
            && host
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b".-".contains(&c)),
        "Invalid fixture host"
    );
    let s = Step {
        kind: "http".into(),
        host: host.to_owned(),
        path: runtime::redact(&format!("/{path}")),
        method: r.method().to_string(),
        key,
        ..Default::default()
    };
    let form =
        header("Content-Type").is_some_and(|v| v.starts_with("application/x-www-form-urlencoded"));
    let query = r.url().split_once('?').map(|(_, q)| q.to_string());
    let mut bytes = vec![];
    r.as_reader().take(262145).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 262144, "Fixture payload exceeds 256 KiB");
    let mut s = s;
    decode(&mut s, &bytes, form, query.as_deref())?;
    apply(e, name, port, &lease_token, external, s)
}

pub(crate) fn decode(s: &mut Step, bytes: &[u8], form: bool, query: Option<&str>) -> Result<()> {
    let fields = |b: &[u8]| -> Value {
        let mut obj = json!({});
        for (k, v) in url::form_urlencoded::parse(b) {
            if !k.is_empty() && k.len() < 128 && runtime::redact(&k) == k {
                obj[k.as_ref()] = if matches!(k.as_ref(), "amount" | "quantity" | "limit") {
                    v.parse::<i64>().map_or_else(|_| json!(v), |n| json!(n))
                } else {
                    json!(v)
                };
            }
        }
        obj
    };
    s.path = runtime::redact(
        &url::form_urlencoded::parse(
            format!("p={}", s.path.replace('&', "%26").replace('+', "%2B")).as_bytes(),
        )
        .next()
        .context("Invalid URL")?
        .1,
    );
    if form {
        s.body = fields(bytes);
    } else if !bytes.is_empty() {
        s.body = serde_json::from_slice(bytes).context("Expected a JSON fixture")?;
        if let Some(inner) = s.body["MessageBody"]
            .as_str()
            .and_then(|text| serde_json::from_str::<Value>(text).ok())
        {
            if inner.is_object() || inner.is_array() {
                let mut v = inner.clone();
                runtime::scrub_payload(&mut v);
                if v != inner {
                    s.body["MessageBody"] = json!(v.to_string());
                }
            }
        }
        if s.host == "sqs.local" {
            if let Some(url) = s.body["QueueUrl"].as_str() {
                s.body["QueueUrl"] = json!(url.rsplit('/').next().unwrap_or(""));
            }
        }
    }
    if let Some(q) = query {
        let parameters = fields(q.as_bytes());
        if s.host == "slack.com" && s.method == "GET" {
            for k in ["channel", "cursor", "limit", "ts"] {
                if let Some(v) = parameters.get(k) {
                    s.body[k] = v.clone();
                }
            }
        }
    }
    runtime::scrub_payload(&mut s.body);
    Ok(())
}
pub(crate) fn apply(
    e: &Engine,
    name: &str,
    port: u16,
    lease_token: &str,
    external: bool,
    s: Step,
) -> Result<(u16, Value)> {
    let sqs = s.host == "sqs.local";
    let (latency, mut v, tls) = {
        let _l = e.lock()?;
        let mut f = e.get(name)?;
        ensure!(f.port == Some(port), "Endpoint closed");
        if f.tls && !lease::Lease::authorized(e, &f, lease_token) {
            return Ok((403, json!({"error":"A live fork lease is required"})));
        }
        if external {
            f.tainted = true;
            e.save(&f)?;
        }
        let mut snap = e.snapshot(&f)?;
        let routes = e.fixture_routes(&f)?;
        snap.state.tick = snap.state.tick.saturating_add(1 + snap.faults.latency_ms);
        let resp = runtime::request(&mut snap.state, &s, &e.config, &snap.faults, &routes)?;
        let mut observed = resp.clone();
        runtime::scrub(&mut observed);
        snap.state.observed.push(Event {
            index: snap.state.observed.len(),
            at_ms: e
                .config
                .epoch_ms
                .saturating_add_unsigned(snap.state.tick)
                .saturating_add(snap.faults.skew_ms),
            input: s,
            output: observed,
            error: None,
            plan: vec![],
        });
        e.commit(&mut f, &snap)?;
        (snap.faults.latency_ms, resp, f.tls)
    };
    if sqs {
        if let Some(path) = v["body"]["QueueUrl"].as_str() {
            v["body"]["QueueUrl"] = json!(format!(
                "{}://127.0.0.1:{port}{path}",
                if tls { "https" } else { "http" }
            ));
        }
    }
    thread::sleep(Duration::from_millis(latency));
    Ok((
        v["status"].as_u64().unwrap_or(500) as u16,
        v["body"].clone(),
    ))
}
pub fn serve(
    e: &Engine,
    name: &str,
    generation: &str,
    https: bool,
    webhook_port: Option<u16>,
) -> Result<()> {
    let (server, port) = {
        let _lock = e.lock()?;
        let mut f = e.get(name)?;
        ensure!(
            f.generation == generation && f.port.is_none(),
            "Fork has changed"
        );
        let server = if https {
            Server::https("127.0.0.1:0", tls::start(e, &f)?)
        } else {
            Server::http("127.0.0.1:0")
        }
        .map_err(|e| anyhow::anyhow!("{e}"))?;
        f.tls = https;
        f.lease_epoch = f
            .lease_epoch
            .checked_add(1)
            .context("Lease epoch exhausted")?;
        let port = server.server_addr().to_ip().unwrap().port();
        ensure!(
            f.generation == generation && f.port.is_none(),
            "Fork was replaced or already listening"
        );
        f.port = Some(port);
        e.save(&f)?;
        (server, port)
    };
    if let Some(target) = webhook_port {
        let engine = e.clone();
        let name = name.to_owned();
        let generation = generation.to_owned();
        thread::spawn(move || {
            let mut delay = 50;
            while engine.get(&name).is_ok_and(|fork| {
                fork.port == Some(port) && fork.generation == generation && !fork.tainted
            }) {
                thread::sleep(Duration::from_millis(delay));
                delay = if deliver(&engine, &name, port, target).is_err() {
                    (delay * 2).min(5000)
                } else {
                    100
                };
            }
        });
    }
    loop {
        if !e
            .get(name)
            .is_ok_and(|f| f.generation == generation && f.port == Some(port))
        {
            break;
        }
        if let Some(mut req) = server.recv_timeout(Duration::from_millis(300))? {
            let (code, body) = handle(e, name, port, &mut req)
                .unwrap_or_else(|err| (400, json!({"error":runtime::redact(&err.to_string())})));
            let mut reply = Response::from_string(if code == 204 {
                String::new()
            } else {
                body.to_string()
            })
            .with_status_code(code)
            .with_header(Header::from_bytes("Content-Type", "application/json").unwrap());
            if code == 429 {
                reply.add_header(
                    Header::from_bytes(
                        "Retry-After",
                        body["retry_after"].as_u64().unwrap_or(60).to_string(),
                    )
                    .unwrap(),
                );
            }
            let _ = req.respond(reply);
        }
    }
    Ok(())
}
pub fn start(e: &Engine, name: &str, https: bool, webhook_port: Option<u16>) -> Result<Value> {
    ensure!(
        webhook_port.is_none_or(|n| n > 0),
        "Use a nonzero receiver port"
    );
    let f = {
        let _l = e.lock()?;
        let mut f = e.get(name)?;
        if let Some(p) = f.port {
            if std::net::TcpStream::connect(("127.0.0.1", p)).is_ok() {
                ensure!(
                    f.tls == https,
                    "Stop the current listener before changing transport"
                );
                return e.describe(name);
            }
            f.port = None;
            e.save(&f)?;
        }
        f
    };
    let mut child = Command::new(std::env::current_exe()?)
        .current_dir(&e.root)
        .env_clear()
        .args(["serve", name, &f.generation])
        .args(https.then_some("--https"))
        .args(
            webhook_port
                .into_iter()
                .flat_map(|v| ["--webhook-port".to_string(), v.to_string()]),
        )
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let now = Instant::now();
    loop {
        if e.get(name)?.port.is_some() {
            thread::spawn(move || {
                let _ = child.wait();
            });
            return e.describe(name);
        }
        if child.try_wait()?.is_some() || now.elapsed() > Duration::from_secs(5) {
            let _ = child.kill();
            let _ = child.wait();
            bail!("Loopback proxy could not start. Run up --offline for embedded services");
        }
        thread::sleep(Duration::from_millis(10));
    }
}
fn deliver(e: &Engine, name: &str, port: u16, target: u16) -> Result<()> {
    use std::{
        io::{BufRead, BufReader},
        net::{Ipv4Addr, SocketAddrV4, TcpStream},
    };
    let (item, lease_epoch) = {
        let _lock = e.lock()?;
        let f = e.get(name)?;
        ensure!(f.port == Some(port) && !f.tainted, "Delivery disabled");
        let snap = e.snapshot(&f)?;
        if snap.faults.drop_webhook {
            return Ok(());
        }
        let Some(item) = snap.state.pending.first() else {
            return Ok(());
        };
        (item.clone(), f.lease_epoch)
    };
    let payload = item["payload"].to_string();
    let signature = item["signature"].as_str().context("Missing signature")?;
    ensure!(
        signature.len() == 64 && signature.bytes().all(|v| v.is_ascii_hexdigit()),
        "Invalid signature"
    );
    let deadline = Duration::from_secs(2);
    let mut conn = TcpStream::connect_timeout(
        &SocketAddrV4::new(Ipv4Addr::LOCALHOST, target).into(),
        deadline,
    )?;
    conn.set_read_timeout(Some(deadline))?;
    conn.set_write_timeout(Some(deadline))?;
    // A reset or taint must not allow an old delivery to acknowledge a new outbox.
    let timestamp = e
        .config
        .epoch_ms
        .saturating_add_unsigned(item["payload"]["due_ms"].as_u64().unwrap_or(0))
        / 1000;
    let sign = |text: &str| -> Result<String> {
        use hmac::{Hmac, Mac};
        let mut mac =
            Hmac::<Sha256>::new_from_slice(format!("fixture-{}", e.config.seed).as_bytes())?;
        mac.update(text.as_bytes());
        Ok(format!("{:x}", mac.finalize().into_bytes()))
    };
    let extra = match item["payload"]["source"].as_str() {
        Some("api.github.com") => format!("X-Hub-Signature-256: sha256={signature}\r\n"),
        Some("api.stripe.com") => format!(
            "Stripe-Signature: t={timestamp},v1={}\r\n",
            sign(&format!("{timestamp}.{payload}"))?
        ),
        Some("slack.com") => format!(
            "X-Slack-Request-Timestamp: {timestamp}\r\nX-Slack-Signature: v0={}\r\n",
            sign(&format!("v0:{timestamp}:{payload}"))?
        ),
        _ => String::new(),
    };
    {
        let _lock = e.lock()?;
        let live = e.get(name)?;
        ensure!(
            live.port == Some(port) && live.lease_epoch == lease_epoch && !live.tainted,
            "Delivery no longer authorized"
        );
        write!(conn,"POST /webhook HTTP/1.1\r\nHost: 127.0.0.1:{target}\r\nContent-Type: application/json\r\n{extra}X-TwinFork-Signature: sha256={signature}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",payload.len())?;
    }
    let mut status = String::new();
    BufReader::new(conn.take(1024)).read_line(&mut status)?;
    ensure!(
        status
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse::<u16>().ok())
            .is_some_and(|n| (200..300).contains(&n)),
        "Receiver declined"
    );
    let _lock = e.lock()?;
    let mut f = e.get(name)?;
    let mut snap = e.snapshot(&f)?;
    if f.port == Some(port)
        && f.lease_epoch == lease_epoch
        && snap.state.pending.first() == Some(&item)
    {
        snap.state.pending.remove(0);
        e.commit(&mut f, &snap)?;
    }
    Ok(())
}
pub fn stop(e: &Engine, name: Option<&str>) -> Result<Value> {
    let _l = e.lock()?;
    let names = if let Some(n) = name {
        vec![n.to_string()]
    } else {
        e.names()?
    };
    for n in &names {
        let mut f = e.get(n)?;
        f.port = None;
        e.save(&f)?;
    }
    Ok(json!({"stopped":names}))
}
