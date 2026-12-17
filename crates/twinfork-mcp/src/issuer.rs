//! Opt-in loopback authorization server for integration tests with public clients.
//! Client metadata is pinned by the operator. Network input can never select a fetch URL.
use super::*;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine as _};
use openssl::{
    hash::MessageDigest,
    pkey::{PKey, Private},
    rsa::Rsa,
    sha::sha256,
    sign::Signer,
};
use url::{form_urlencoded, Url};

type Fields = BTreeMap<String, String>;
struct Grant {
    expires: u64,
    fields: Fields,
    approved: bool,
}
struct Authority {
    issuer: String,
    resource: String,
    clients: Value,
    key: PKey<Private>,
    grants: BTreeMap<String, Grant>,
    approval: String,
}
fn fields(data: &[u8]) -> Result<Fields> {
    ensure!(data.len() <= 16384, "Invalid size");
    let mut out = Fields::new();
    for (k, v) in form_urlencoded::parse(data) {
        ensure!(
            out.insert(k.to_string(), v.to_string()).is_none(),
            "Duplicate field"
        );
    }
    Ok(out)
}
fn field<'a>(params: &'a Fields, key: &str) -> Result<&'a str> {
    params
        .get(key)
        .filter(|v| !v.is_empty())
        .map(String::as_str)
        .context("Required parameter")
}
fn header(k: &str, v: &str) -> Header {
    Header::from_bytes(k.as_bytes(), v.as_bytes()).expect("static or serialized URL")
}
type Reply = (u16, String, Vec<Header>);
fn body(value: Value) -> Reply {
    (200, value.to_string(), vec![])
}
impl Authority {
    fn handle(&mut self, r: &mut Request) -> Result<Reply> {
        self.grants.retain(|_, g| g.expires > epoch());
        let mut headers = Fields::new();
        for h in r.headers() {
            ensure!(
                headers
                    .insert(
                        h.field.to_string().to_ascii_lowercase(),
                        h.value.to_string()
                    )
                    .is_none(),
                "Duplicate header"
            );
        }
        let i = &self.issuer;
        if format!("https://{}", field(&headers, "host")?) != *i
            || headers.get("origin").is_some_and(|o| o != i)
        {
            return Ok((403, String::new(), vec![]));
        }
        let (path, query) = r.url().split_once('?').unwrap_or((r.url(), ""));
        let path = path.to_string();
        let mut params = fields(query.as_bytes())?;
        if r.method().as_str() == "POST" {
            ensure!(
                params.is_empty()
                    && field(&headers, "content-type")?.split(';').next()
                        == Some("application/x-www-form-urlencoded"),
                "Use a form"
            );
            let mut data = Vec::new();
            r.as_reader().take(16385).read_to_end(&mut data)?;
            params = fields(&data)?;
        }
        let response = match (r.method().as_str(), path.as_str()) {
            ("GET", "/.well-known/oauth-authorization-server") => body(json!({
              "issuer":i,"authorization_endpoint":format!("{i}/authorize"),"token_endpoint":format!("{i}/token"),
              "jwks_uri":format!("{i}/jwks"),"response_types_supported":["code"],"scopes_supported":["twinfork"],
              "grant_types_supported":["authorization_code"],"token_endpoint_auth_methods_supported":["none"],
              "authorization_response_iss_parameter_supported":true,"client_id_metadata_document_supported":true,
              "code_challenge_methods_supported":["S256"]
            })),
            ("GET", "/jwks") => {
                let rsa = self.key.rsa()?;
                body(
                    json!({"keys":[{"kty":"RSA","alg":"RS256","kid":"local","use":"sig","n":B64.encode(rsa.n().to_vec()),"e":B64.encode(rsa.e().to_vec())}]}),
                )
            }
            ("GET", "/authorize") => {
                let client = field(&params, "client_id")?;
                let doc = &self.clients[client];
                let uri = field(&params, "redirect_uri")?;
                ensure!(
                    doc["client_id"] == client
                        && doc["redirect_uris"]
                            .as_array()
                            .is_some_and(|a| a.iter().any(|v| v == uri)),
                    "Unregistered redirect"
                );
                ensure!(
                    doc.get("token_endpoint_auth_method")
                        .is_none_or(|v| v == "none")
                        && doc.get("grant_types").is_none_or(|v| v
                            .as_array()
                            .is_some_and(|a| a.iter().any(|g| g == "authorization_code"))),
                    "Use a public client"
                );
                ensure!(
                    field(&params, "resource")? == self.resource
                        && field(&params, "response_type")? == "code"
                        && field(&params, "scope")? == "twinfork"
                        && field(&params, "code_challenge_method")? == "S256"
                        && B64.decode(field(&params, "code_challenge")?)?.len() == 32
                        && self.grants.len() < 128,
                    "Invalid request"
                );
                let txn = nonce()?;
                let client_display = client
                    .replace('&', "&amp;")
                    .replace('<', "&lt;")
                    .replace('>', "&gt;");
                self.grants.insert(
                    digest(&txn),
                    Grant {
                        expires: epoch() + 180,
                        fields: params,
                        approved: false,
                    },
                );
                let html = format!(
                    r#"<!doctype html><meta charset="utf-8"><title>TwinFork consent</title><h1>TwinFork</h1><p>Allow {client_display} to use this local test workspace for five minutes?</p><form method="post" action="/approve"><input type="hidden" name="txn" value="{txn}"><label>Local approval code <input type="password" name="approval" autocomplete="off"></label><button name="decision" value="allow">Allow</button><button name="decision" value="deny">Deny</button></form>"#
                );
                (
                    200,
                    html,
                    vec![
                        header("Content-Type", "text/html; charset=utf-8"),
                        header(
                            "Content-Security-Policy",
                            "default-src 'none'; frame-ancestors 'none'; form-action 'self'",
                        ),
                    ],
                )
            }
            ("POST", "/approve") => {
                ensure!(field(&headers, "origin")? == i, "Invalid origin");
                let mut grant = self
                    .grants
                    .remove(&digest(field(&params, "txn")?))
                    .filter(|g| !g.approved)
                    .context("Unknown request")?;
                let mut url = Url::parse(field(&grant.fields, "redirect_uri")?)?;
                url.query_pairs_mut().append_pair("iss", i);
                if let Some(state) = grant.fields.get("state") {
                    url.query_pairs_mut().append_pair("state", state);
                }
                if field(&params, "decision")? == "allow" {
                    ensure!(
                        openssl::memcmp::eq(
                            digest(field(&params, "approval")?).as_bytes(),
                            self.approval.as_bytes()
                        ),
                        "Missing approval"
                    );
                    let code = nonce()?;
                    grant.approved = true;
                    grant.expires = epoch() + 60;
                    self.grants.insert(digest(&code), grant);
                    url.query_pairs_mut().append_pair("code", &code);
                } else {
                    url.query_pairs_mut().append_pair("error", "access_denied");
                }
                (303, String::new(), vec![header("Location", url.as_str())])
            }
            ("POST", "/token") => {
                let grant = self
                    .grants
                    .remove(&digest(field(&params, "code")?))
                    .filter(|v| v.approved)
                    .context("Invalid grant")?;
                let verifier = field(&params, "code_verifier")?;
                ensure!(
                    field(&params, "grant_type")? == "authorization_code"
                        && (43..=128).contains(&verifier.len())
                        && verifier
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b))
                        && B64.encode(sha256(verifier.as_bytes()))
                            == field(&grant.fields, "code_challenge")?,
                    "Bad PKCE"
                );
                for k in ["resource", "client_id", "redirect_uri"] {
                    ensure!(
                        field(&params, k)? == field(&grant.fields, k)?,
                        "Grant mismatch"
                    );
                }
                let now = epoch();
                let claims = json!({"iss":i,"sub":"fixture-owner","aud":self.resource,"iat":now,"exp":now+300,"client_id":field(&params,"client_id")?,"scope":"twinfork","jti":nonce()?});
                let input = format!(
                    "{}.{}",
                    B64.encode(br#"{"alg":"RS256","typ":"at+jwt","kid":"local"}"#),
                    B64.encode(claims.to_string())
                );
                let mut signer = Signer::new(MessageDigest::sha256(), &self.key)?;
                signer.update(input.as_bytes())?;
                let jwt = format!("{input}.{}", B64.encode(signer.sign_to_vec()?));
                body(
                    json!({"access_token":jwt,"token_type":"Bearer","expires_in":300,"scope":"twinfork"}),
                )
            }
            _ => (404, String::new(), vec![]),
        };
        Ok(response)
    }
}
pub(super) fn serve(addr: &str, config: Value, clients: Vec<String>) -> Result<auth::Auth> {
    let ca = std::path::PathBuf::from(arg(&config, "test_ca_file")?);
    ensure!(
        ca.is_absolute() && !ca.exists() && !ca.is_symlink(),
        "Use a fresh absolute path for the local test CA"
    );
    let approval = std::env::var("TWINFORK_MCP_TEST_APPROVAL")
        .context("Set a random temporary TWINFORK_MCP_TEST_APPROVAL")?;
    ensure!(
        approval.len() >= 32,
        "Use a random test approval code of at least 32 characters"
    );
    let server = Server::https(("127.0.0.1", 0), twinfork_core::tls::loopback(&ca)?)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let issuer = format!("https://{}", server.server_addr().to_ip().unwrap());
    let resource = format!("http://{addr}/mcp");
    let key = PKey::from_rsa(Rsa::generate(2048)?)?;
    let auth = auth::Auth::OAuth {
        issuer: issuer.clone(),
        audience: resource.clone(),
        key: PKey::public_key_from_pem(&key.public_key_to_pem()?)?,
        clients,
    };
    let mut authority = Authority {
        issuer,
        resource,
        clients: config["clients"].clone(),
        key,
        grants: Default::default(),
        approval: digest(approval),
    };
    thread::spawn(move || {
        for mut r in server.incoming_requests() {
            let (status, text, mut headers) = authority.handle(&mut r).unwrap_or_else(|_| {
                (
                    400,
                    if r.url() == "/token" {
                        r#"{"error":"invalid_grant"}"#
                    } else {
                        r#"{"error":"invalid_request"}"#
                    }
                    .to_string(),
                    vec![],
                )
            });
            if !headers.iter().any(|h| h.field.equiv("Content-Type")) {
                headers.push(header("Content-Type", "application/json"));
            }
            let mut response = Response::from_string(text)
                .with_status_code(status)
                .with_header(header("Cache-Control", "no-store"))
                .with_header(header("Referrer-Policy", "no-referrer"));
            for h in headers {
                response.add_header(h);
            }
            let _ = r.respond(response);
        }
    });
    Ok(auth)
}
