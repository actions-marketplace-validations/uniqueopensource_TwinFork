//! OAuth resource-server verifier. Trust anchors and client registrations are operator-supplied.
//! No token, redirect or client metadata is ever fetched from a request URL.
use super::*;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as URL64, Engine as _};
use openssl::{
    hash::MessageDigest,
    pkey::{PKey, Public},
    sign::Verifier,
};
use url::Url;

#[derive(Clone)]
pub enum Auth {
    Local(String),
    OAuth {
        issuer: String,
        audience: String,
        key: PKey<Public>,
        clients: Vec<String>,
    },
}
fn trusted(value: &str) -> Result<Url> {
    let u = Url::parse(value)?;
    ensure!(
        u.scheme() == "https"
            && u.has_host()
            && u.username().is_empty()
            && u.password().is_none()
            && u.fragment().is_none(),
        "Expected HTTPS metadata URL"
    );
    Ok(u)
}
// Fetch only a configured HTTPS client document at startup. Never use
// a token claim or authorization request as a network destination.
fn resolve_metadata(uri: &str, entry: &Value) -> Result<Value> {
    let registration = trusted(uri)?;
    ensure!(
        registration.path() != "/" && registration.query().is_none(),
        "Invalid client identifier"
    );
    let Some(pin) = entry.get("sha256") else {
        return Ok(entry.clone());
    };
    let sha = pin
        .as_str()
        .filter(|v| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()))
        .context("Expected a SHA-256 client metadata pin")?;
    let mut cmd = std::process::Command::new("curl");
    cmd.env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .args([
            "--disable",
            "--silent",
            "--fail",
            "--proto",
            "=https",
            "--max-time",
            "6",
            "--connect-timeout",
            "3",
            "--max-filesize",
            "65536",
            "--location",
            "--max-redirs",
            "0",
            "--header",
            "Accept: application/json",
        ]);
    if let Some(ca) = entry.get("ca_file") {
        let path = std::path::Path::new(ca.as_str().context("Invalid test CA")?);
        ensure!(
            matches!(registration.host_str(), Some("127.0.0.1" | "[::1]"))
                && path.is_absolute()
                && path.is_file()
                && !path.is_symlink(),
            "Custom trust is restricted to loopback"
        );
        cmd.arg("--cacert").arg(path);
    }
    let res = cmd
        .arg("--url")
        .arg(uri)
        .output()
        .context("Install curl to fetch configured client metadata")?;
    ensure!(
        res.status.success()
            && res.stdout.len() <= 65536
            && digest(&res.stdout).eq_ignore_ascii_case(sha),
        "CIMD download or integrity check failed"
    );
    Ok(serde_json::from_slice(&res.stdout)?)
}
impl Auth {
    pub fn new(addr: &str) -> Result<Self> {
        if let Some(path) = std::env::var_os("TWINFORK_MCP_OAUTH_CONFIG") {
            ensure!(
                std::env::var_os("TWINFORK_MCP_TOKEN").is_none(),
                "Choose one MCP authorization scheme"
            );
            let mut config: Value =
                serde_json::from_slice(&bounded(std::path::Path::new(&path), SIZE)?)?;
            let mut clients = vec![];
            for (uri, doc) in config["clients"]
                .as_object_mut()
                .context("Missing client documents")?
            {
                *doc = resolve_metadata(uri, doc)?;
                ensure!(
                    trusted(uri)?.path() != "/"
                        && trusted(uri)?.query().is_none()
                        && arg(doc, "client_id")? == uri,
                    "CIMD client_id must equal its HTTPS document URL"
                );
                ensure!(
                    !arg(doc, "client_name")?.trim().is_empty(),
                    "Missing client name"
                );
                let redirects = doc["redirect_uris"]
                    .as_array()
                    .context("Missing registered redirects")?;
                ensure!(!redirects.is_empty(), "No redirect URLs");
                for item in redirects {
                    let value = item.as_str().context("Invalid redirect URI")?;
                    let url = Url::parse(value)?;
                    ensure!(
                        !url.query_pairs()
                            .any(|(k, _)| matches!(k.as_ref(), "iss" | "state" | "code" | "error")),
                        "Redirect has reserved response fields"
                    );
                    if url.scheme() == "http" {
                        ensure!(
                            matches!(url.host_str(), Some("127.0.0.1" | "[::1]"))
                                && url.fragment().is_none()
                                && url.username().is_empty()
                                && url.password().is_none(),
                            "Only loopback HTTP is permitted"
                        );
                    } else {
                        trusted(value)?;
                    }
                }
                clients.push(uri.clone());
            }
            ensure!(!clients.is_empty(), "Configure at least one client");
            if config["test_authority"] == true {
                ensure!(
                    config.get("issuer").is_none() && config.get("public_key_pem").is_none(),
                    "Choose an external issuer or an isolated test authority"
                );
                return super::issuer::serve(addr, config, clients);
            }
            let issuer = arg(&config, "issuer")?;
            ensure!(
                trusted(issuer)?.query().is_none(),
                "Unexpected issuer query"
            );
            let key = PKey::public_key_from_pem(arg(&config, "public_key_pem")?.as_bytes())?;
            ensure!(key.rsa()?.size() >= 256, "Use RSA 2048 bits or stronger");
            return Ok(Self::OAuth {
                issuer: issuer.into(),
                audience: format!("http://{addr}/mcp"),
                key,
                clients,
            });
        }
        let token = std::env::var("TWINFORK_MCP_TOKEN")
            .context("Set TWINFORK_MCP_TOKEN or TWINFORK_MCP_OAUTH_CONFIG")?;
        ensure!(
            token.len() >= 32,
            "Use at least 32 random characters for the local bearer token"
        );
        Ok(Self::Local(digest(format!("Bearer {token}"))))
    }
    pub fn metadata(&self) -> Option<Value> {
        match self {
            Self::OAuth {
                issuer, audience, ..
            } => Some(
                json!({"resource":audience,"authorization_servers":[issuer],"bearer_methods_supported":["header"],"scopes_supported":["twinfork"]}),
            ),
            _ => None,
        }
    }
    pub fn validate(&self, header: &str) -> Result<(String, u64)> {
        match self {
            Self::Local(expected) => {
                ensure!(
                    openssl::memcmp::eq(digest(header).as_bytes(), expected.as_bytes()),
                    "Invalid token"
                );
                Ok((expected.clone(), u64::MAX))
            }
            Self::OAuth {
                issuer,
                audience,
                key,
                clients,
            } => {
                let jwt = header.strip_prefix("Bearer ").context("No bearer")?;
                let (data, signature) = jwt.rsplit_once('.').context("No signature")?;
                let (head, payload) = data.split_once('.').context("Bad JWT")?;
                let head: Value = serde_json::from_slice(&URL64.decode(head)?)?;
                ensure!(
                    head["alg"] == "RS256" && head["typ"] == "at+jwt" && head.get("crit").is_none(),
                    "Unsupported token format"
                );
                let mut verifier = Verifier::new(MessageDigest::sha256(), key)?;
                verifier.update(data.as_bytes())?;
                ensure!(
                    verifier.verify(&URL64.decode(signature)?)?,
                    "Invalid signature"
                );
                let claims: Value = serde_json::from_slice(&URL64.decode(payload)?)?;
                let now = epoch();
                let expiry = claims["exp"].as_u64().context("Missing expiration")?;
                ensure!(
                    expiry > now
                        && claims
                            .get("nbf")
                            .is_none_or(|v| v.as_u64().is_some_and(|n| n <= now))
                        && claims["iat"].as_u64().is_some_and(|n| n <= now),
                    "Outside validity interval"
                );
                let client = arg(&claims, "client_id")?;
                let sub = arg(&claims, "sub")?;
                ensure!(
                    !sub.is_empty() && clients.iter().any(|k| k == client),
                    "Unregistered subject or client"
                );
                ensure!(
                    arg(&claims, "iss")? == issuer
                        && (claims["aud"] == *audience
                            || claims["aud"]
                                .as_array()
                                .is_some_and(|v| v.iter().any(|a| a == audience))),
                    "Wrong issuer or resource"
                );
                ensure!(
                    arg(&claims, "scope")?
                        .split_ascii_whitespace()
                        .any(|v| v == "twinfork"),
                    "Scope missing"
                );
                Ok((digest(json!([issuer, client, sub]).to_string()), expiry))
            }
        }
    }
}
