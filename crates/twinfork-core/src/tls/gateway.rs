//! A client-scoped HTTP CONNECT entry point for seven synthetic TLS servers.
//! No upstream connections, DNS lookups, external certificates or HTTP forwarding.
use super::*;
use openssl::ssl::{NameType, SniError, SslAcceptor, SslMethod, SslVersion};
use std::{
    net::{TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::Duration,
};

pub(super) const SERVICES: [(&str, &str); 7] = [
    ("stripe.twinfork.test", "api.stripe.com"),
    ("github.twinfork.test", "api.github.com"),
    ("slack.twinfork.test", "slack.com"),
    ("auth0.twinfork.test", "auth0.local"),
    ("s3.twinfork.test", "s3.amazonaws.com"),
    ("openai.twinfork.test", "api.openai.com"),
    ("anthropic.twinfork.test", "api.anthropic.com"),
];
pub(super) struct Gateway {
    pub url: String,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Drop for Gateway {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
fn headers(r: &mut impl Read) -> Result<(String, String, BTreeMap<String, String>)> {
    let mut buf = Vec::new();
    while !buf.ends_with(b"\r\n\r\n") {
        ensure!(buf.len() < 16384, "Oversized header");
        let mut b = [0];
        r.read_exact(&mut b)?;
        buf.push(b[0]);
    }
    let mut lines = std::str::from_utf8(&buf)?.split("\r\n");
    let mut first = lines.next().context("Missing request")?.split(' ');
    let method = first.next().context("Missing verb")?.to_owned();
    let dest = first.next().context("Missing destination")?.to_owned();
    ensure!(
        first.next() == Some("HTTP/1.1") && first.next().is_none(),
        "Expected HTTP/1.1"
    );
    let mut fields = BTreeMap::new();
    for line in lines.take_while(|v| !v.is_empty()) {
        let (key, v) = line.split_once(':').context("Bad field")?;
        ensure!(
            !key.is_empty()
                && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                && fields
                    .insert(key.to_ascii_lowercase(), v.trim().to_owned())
                    .is_none(),
            "Invalid header"
        );
    }
    ensure!(
        !fields.contains_key("transfer-encoding")
            && !fields.contains_key("upgrade")
            && !fields.contains_key("origin"),
        "Unsupported request"
    );
    Ok((method, dest, fields))
}
struct Listener {
    e: Engine,
    fork: Fork,
    ca: X509,
    key: PKey<Private>,
    servers: BTreeMap<usize, SslAcceptor>,
}
impl Listener {
    fn request(&mut self, mut sock: TcpStream) -> Result<()> {
        sock.set_read_timeout(Some(Duration::from_secs(3)))?;
        sock.set_write_timeout(Some(Duration::from_secs(3)))?;
        let (method, authority, outer) = headers(&mut sock)?;
        let Some(index) = SERVICES.iter().position(|(host, _)| {
            authority == format!("{host}:443")
                && method == "CONNECT"
                && outer.get("host") == Some(&authority)
                && !outer.contains_key("content-length")
        }) else {
            sock.write_all(
                b"HTTP/1.1 403 Forbidden\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
            )?;
            return Ok(());
        };
        let (alias, host) = SERVICES[index];
        if let std::collections::btree_map::Entry::Vacant(entry) = self.servers.entry(index) {
            let leaf_key = PKey::from_rsa(Rsa::generate(2048)?)?;
            let cert = certificate(&leaf_key, Some((&self.ca, &self.key)), Some(index))?;
            let mut ssl = SslAcceptor::mozilla_intermediate_v5(SslMethod::tls_server())?;
            ssl.set_min_proto_version(Some(SslVersion::TLS1_2))?;
            ssl.set_private_key(&leaf_key)?;
            ssl.set_certificate(&cert)?;
            ssl.check_private_key()?;
            ssl.set_servername_callback(move |client, _| {
                if client.servername(NameType::HOST_NAME) == Some(alias) {
                    Ok(())
                } else {
                    Err(SniError::ALERT_FATAL)
                }
            });
            entry.insert(ssl.build());
        }
        sock.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")?;
        let mut stream = self.servers[&index].accept(sock)?;
        ensure!(
            stream.ssl().servername(NameType::HOST_NAME) == Some(alias),
            "Wrong fixture"
        );
        let (verb, target, h) = headers(&mut stream)?;
        let get = |k: &str| h.get(k).map_or("", String::as_str);
        let port = self.fork.port.context("Not running")?;
        let data = (|| -> Result<(u16, Value)> {
            ensure!(
                matches!(
                    verb.as_str(),
                    "GET" | "HEAD" | "POST" | "PUT" | "PATCH" | "DELETE"
                ) && target.starts_with('/')
                    && !target.starts_with("//"),
                "Unknown operation"
            );
            ensure!(
                get("host") == alias || get("host") == authority,
                "Host mismatch"
            );
            ensure!(
                !h.contains_key("authorization")
                    && !h.contains_key("cookie")
                    && !h.contains_key("proxy-authorization"),
                "Use fixture leases only"
            );
            let size = h
                .get("content-length")
                .map(|s| s.parse::<usize>())
                .transpose()?
                .unwrap_or(0);
            ensure!(size <= 262144, "Payload too large");
            if get("expect").eq_ignore_ascii_case("100-continue") {
                stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n")?;
            }
            let mut bytes = vec![0; size];
            stream.read_exact(&mut bytes)?;
            let mut url = target.splitn(2, '?');
            let mut s = Step {
                kind: "http".into(),
                method: verb.clone(),
                path: url.next().unwrap().to_owned(),
                host: host.into(),
                key: h.get("idempotency-key").map(digest).unwrap_or_default(),
                ..Default::default()
            };
            proxy::decode(
                &mut s,
                &bytes,
                get("content-type").starts_with("application/x-www-form-urlencoded"),
                url.next(),
            )?;
            proxy::apply(
                &self.e,
                &self.fork.name,
                port,
                get("x-twinfork-lease"),
                matches!(get("x-twinfork-context"), "pr" | "web" | "mcp"),
                s,
            )
        })();
        let (code, body) =
            data.unwrap_or_else(|_| (400, json!({"error":"Invalid local test request"})));
        let text = if code == 204 || verb == "HEAD" {
            String::new()
        } else {
            body.to_string()
        };
        let retry = if code == 429 {
            "Retry-After: 60\r\n"
        } else {
            ""
        };
        write!(stream,"HTTP/1.1 {code} Fixture\r\n{retry}Content-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{text}",text.len())?;
        stream.flush()?;
        let _ = stream.shutdown();
        Ok(())
    }
}
pub(super) fn start(e: &Engine, f: &Fork, local: &Path, dir: &Path) -> Result<(Gateway, PathBuf)> {
    let key = PKey::from_rsa(Rsa::generate(2048)?)?;
    let ca = certificate(&key, None, None)?;
    let path = dir.join("client-ca.pem");
    let mut pem = bounded(local, 32768)?;
    pem.extend(ca.to_pem()?);
    atomic(&path, &pem)?;
    let mut server = Listener {
        e: e.clone(),
        fork: f.clone(),
        ca,
        key,
        servers: Default::default(),
    };
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let url = format!("http://{}", listener.local_addr()?);
    let stop = Arc::new(AtomicBool::new(false));
    let done = stop.clone();
    let worker = thread::spawn(move || {
        while !done.load(Ordering::Acquire) {
            match listener.accept() {
                Ok((socket, _)) => {
                    let _ = server.request(socket);
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(8))
                }
                Err(_) => break,
            }
        }
    });
    Ok((
        Gateway {
            url,
            stop,
            worker: Some(worker),
        },
        path,
    ))
}
