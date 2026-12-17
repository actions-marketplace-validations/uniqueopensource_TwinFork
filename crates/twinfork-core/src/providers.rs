//! Offline state machines. All identities and documents refer to synthetic data.
use super::*;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine as _};
use openssl::{
    pkey::{Id, PKey},
    sign::Signer,
};

fn response(status: u16, body: Value) -> Value {
    json!({"status":status,"body":body})
}
fn missing() -> Value {
    response(404, json!({"error":"not found"}))
}
fn values(st: &State, prefix: &str) -> Vec<Value> {
    st.records
        .iter()
        .filter(|(k, _)| k.starts_with(prefix))
        .map(|(_, v)| v.clone())
        .collect()
}
fn arg<'a>(body: &'a Value, key: &str) -> Result<&'a str> {
    body[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .with_context(|| format!("Missing {key}"))
}

pub fn handle(
    st: &mut State,
    s: &Step,
    cfg: &Config,
    method: &str,
    path: &str,
    key: &str,
) -> Result<Option<Value>> {
    let host = s.host.to_ascii_lowercase();
    let b = &s.body;
    let ok = |body| response(200, body);
    let result = match host.as_str() {
        "s3.amazonaws.com" => {
            let parts = path.trim_start_matches('/').split_once('/');
            match (method, parts) {
                ("PUT", None) => {
                    st.records
                        .entry(key.to_owned())
                        .or_insert(json!({"bucket":path.trim_start_matches('/')}));
                    ok(json!({"Location":path}))
                }
                ("HEAD", None) if st.records.contains_key(key) => ok(json!({})),
                ("DELETE", None)
                    if st.records.keys().any(|k| k.starts_with(&format!("{key}/"))) =>
                {
                    response(409, json!({"Code":"BucketNotEmpty"}))
                }
                ("PUT", Some((bucket, _))) => {
                    st.records
                        .entry(format!("s3.amazonaws.com/{bucket}"))
                        .or_insert(json!({"bucket":bucket}));
                    let version = digest(b.to_string());
                    st.serial += 1;
                    let obj = json!({"ETag":version,"Body":b,"VersionId":st.serial.to_string(),"ContentLength":b.to_string().len()});
                    st.records.insert(key.into(), obj.clone());
                    ok(json!({"ETag":version,"VersionId":st.serial.to_string()}))
                }
                ("GET" | "HEAD", Some(_)) => match st.records.get(key) {
                    Some(v) if method == "HEAD" => {
                        ok(json!({"ETag":v["ETag"],"ContentLength":v["ContentLength"]}))
                    }
                    Some(v) => ok(v.clone()),
                    None => missing(),
                },
                ("GET", None) if !st.records.contains_key(key) => missing(),
                ("GET", None) => {
                    let prefix = format!("{key}/");
                    let keys: Vec<_> = st
                        .records
                        .iter()
                        .filter_map(|(k, v)| {
                            Some(json!({"Key":k.strip_prefix(&prefix)?,"ETag":v["ETag"]}))
                        })
                        .collect();
                    ok(json!({"Contents":keys,"KeyCount":keys.len(),"IsTruncated":false}))
                }
                ("DELETE", _) => {
                    st.records.remove(key);
                    response(204, Value::Null)
                }
                _ => return Ok(None),
            }
        }
        "slack.com" if path == "/api/conversations.list" && matches!(method, "GET" | "POST") => {
            ok(json!({"ok":true,"channels":values(st,"slack.com/channels/")}))
        }
        "slack.com" if path == "/api/conversations.create" && method == "POST" => {
            let name = arg(b, "name")?;
            let prefix = "slack.com/channels/";
            if values(st, prefix).iter().any(|c| c["name"] == name) {
                ok(json!({"ok":false,"error":"name_taken"}))
            } else {
                st.serial += 1;
                let id = format!("C{:08}", st.serial);
                let channel = json!({"id":id,"name":name,"is_private":b["is_private"]==true});
                st.records.insert(format!("{prefix}{id}"), channel.clone());
                ok(json!({"ok":true,"channel":channel}))
            }
        }
        "slack.com" => {
            let channel = arg(b, "channel")?;
            valid(channel)?;
            let prefix = format!("slack.com/messages/{channel}/");
            match (method, path) {
                ("POST", "/api/chat.postMessage") => {
                    st.serial += 1;
                    let ts = format!(
                        "{}.{:06}",
                        cfg.epoch_ms / 1000 + st.tick as i64 / 1000,
                        st.serial
                    );
                    let mut msg =
                        json!({"ts":ts,"type":"message","text":arg(b,"text")?,"channel":channel});
                    if let Some(parent) = b["thread_ts"].as_str() {
                        if !st.records.contains_key(&format!("{prefix}{parent}")) {
                            return Ok(Some(ok(json!({"ok":false,"error":"thread_not_found"}))));
                        }
                        msg["thread_ts"] = json!(parent);
                    }
                    st.records.insert(format!("{prefix}{ts}"), msg.clone());
                    ok(json!({"ok":true,"ts":ts,"channel":channel,"message":msg}))
                }
                ("GET" | "POST", "/api/conversations.replies") => {
                    let root = arg(b, "ts")?;
                    let entries = values(st, &prefix)
                        .into_iter()
                        .filter(|v| v["ts"] == root || v["thread_ts"] == root)
                        .collect::<Vec<_>>();
                    ok(json!({"ok":true,"messages":entries,"has_more":false}))
                }
                ("GET" | "POST", "/api/conversations.history") => {
                    let mut messages = values(st, &prefix);
                    messages.reverse();
                    ok(json!({"ok":true,"messages":messages,"has_more":false}))
                }
                ("POST", "/api/chat.update" | "/api/chat.delete") => {
                    let k = format!("{prefix}{}", arg(b, "ts")?);
                    if let Some(msg) = st.records.get_mut(&k) {
                        if path.ends_with("update") {
                            msg["text"] = json!(arg(b, "text")?);
                        } else {
                            st.records.remove(&k);
                        }
                        ok(json!({"ok":true,"channel":channel,"ts":b["ts"]}))
                    } else {
                        ok(json!({"ok":false,"error":"message_not_found"}))
                    }
                }
                _ => missing(),
            }
        }
        "api.github.com" => github::request(st, method, path, key, b),
        "api.stripe.com" => billing::request(st, method, path, b),
        "auth0.local" => {
            let issuer = "https://auth0.local/";
            let seed = Sha256::digest(format!("TwinFork test issuer:{}", cfg.seed));
            let private = PKey::private_key_from_raw_bytes(&seed, Id::ED25519)?;
            let kid = "local-development";
            match (method, path) {
                ("GET", "/.well-known/openid-configuration") => ok(
                    json!({"issuer":issuer,"jwks_uri":format!("{issuer}.well-known/jwks.json"),"token_endpoint":format!("{issuer}oauth/token"),"userinfo_endpoint":format!("{issuer}userinfo"),"id_token_signing_alg_values_supported":["EdDSA"]}),
                ),
                ("GET", "/.well-known/jwks.json") => ok(
                    json!({"keys":[{"kty":"OKP","crv":"Ed25519","use":"sig","alg":"EdDSA","kid":kid,"x":B64.encode(private.raw_public_key()?)}]}),
                ),
                ("POST", "/api/v2/users") => {
                    st.serial += 1;
                    let id = format!("auth0|{:08}", st.serial);
                    let mut user = b.clone();
                    ensure!(user.is_object(), "Expected a user");
                    user["user_id"] = json!(id);
                    st.records
                        .insert(format!("auth0.local/api/v2/users/{id}"), user.clone());
                    response(201, user)
                }
                ("GET", "/api/v2/users") => ok(json!(values(st, "auth0.local/api/v2/users/"))),
                ("DELETE", uri) if uri.starts_with("/api/v2/users/") => {
                    if st.records.remove(key).is_none() {
                        missing()
                    } else {
                        let id = uri.trim_start_matches("/api/v2/users/");
                        st.records.retain(|k, v| {
                            !k.starts_with("auth0.local/session/") || v["sub"] != id
                        });
                        response(204, Value::Null)
                    }
                }
                ("POST", "/oauth/token") => {
                    let sub = arg(b, "sub")?;
                    if !st
                        .records
                        .contains_key(&format!("auth0.local/api/v2/users/{sub}"))
                    {
                        return Ok(Some(response(400, json!({"error":"unknown_subject"}))));
                    }
                    let now = cfg.epoch_ms.saturating_add_unsigned(st.tick) / 1000;
                    st.serial += 1;
                    let claims = json!({"iss":issuer,"sub":sub,"aud":arg(b,"client_id")?,"iat":now,"exp":now+300,"jti":st.serial});
                    let header = json!({"alg":"EdDSA","kid":kid,"typ":"JWT"});
                    let input = format!(
                        "{}.{}",
                        B64.encode(header.to_string()),
                        B64.encode(claims.to_string())
                    );
                    let signature = Signer::new_without_digest(&private)?
                        .sign_oneshot_to_vec(input.as_bytes())?;
                    let jwt = format!("{input}.{}", B64.encode(signature));
                    st.records
                        .insert(format!("auth0.local/session/{}", st.serial), claims);
                    ok(
                        json!({"access_token":jwt,"id_token":jwt,"token_type":"Bearer","expires_in":300,"session":st.serial}),
                    )
                }
                ("POST", "/userinfo") => {
                    let session = format!("auth0.local/session/{}", b["session"]);
                    if let Some(claims) = st.records.get(&session).filter(|v| {
                        v["exp"].as_i64().unwrap_or(0)
                            > cfg.epoch_ms.saturating_add_unsigned(st.tick) / 1000
                    }) {
                        let sub = arg(claims, "sub")?;
                        ok(
                            json!({"sub":sub,"profile":st.records.get(&format!("auth0.local/api/v2/users/{sub}"))}),
                        )
                    } else {
                        response(401, json!({"error":"invalid_session"}))
                    }
                }
                ("POST", "/oauth/revoke") => {
                    st.records
                        .remove(&format!("auth0.local/session/{}", b["session"]));
                    ok(json!({}))
                }
                ("GET" | "PUT" | "PATCH", uri) if uri.starts_with("/api/v2/users/") => {
                    return Ok(None)
                }
                _ => missing(),
            }
        }
        "api.openai.com" | "api.anthropic.com" if method == "POST" => {
            let anthropic = host == "api.anthropic.com";
            if !matches!(
                (anthropic, path),
                (false, "/v1/chat/completions" | "/v1/responses") | (true, "/v1/messages")
            ) {
                return Ok(Some(missing()));
            }
            let prompt = if path == "/v1/responses" {
                arg(b, "input")?
            } else {
                let content = &b["messages"]
                    .as_array()
                    .and_then(|arr| arr.last())
                    .context("Missing messages")?["content"];
                content
                    .as_str()
                    .or_else(|| {
                        content
                            .as_array()?
                            .iter()
                            .find_map(|part| part["text"].as_str())
                    })
                    .context("Missing text content")?
            };
            let model = arg(b, "model")?;
            let lookup = format!("{host}/responses/{}", digest(format!("{model}:{prompt}")));
            let Some(completion) = st
                .records
                .get(&lookup)
                .and_then(|v| v["text"].as_str())
                .map(str::to_owned)
            else {
                return Ok(Some(response(
                    422,
                    json!({"error":"No seeded response for this model and prompt","seed_path":lookup.trim_start_matches(&host)}),
                )));
            };
            st.serial += 1;
            let id = format!(
                "{}_{:08}",
                if anthropic {
                    "msg"
                } else if path == "/v1/responses" {
                    "resp"
                } else {
                    "chatcmpl"
                },
                st.serial
            );
            let reply = if path == "/v1/responses" {
                json!({"id":id,"object":"response","status":"completed","model":model,"output":[{"id":format!("msg_{}",st.serial),"type":"message","role":"assistant","content":[{"type":"output_text","text":completion,"annotations":[]}],"status":"completed"}]})
            } else if anthropic {
                json!({"id":id,"type":"message","role":"assistant","model":model,"stop_reason":"end_turn","content":[{"type":"text","text":completion}]})
            } else {
                json!({"id":id,"object":"chat.completion","model":model,"choices":[{"index":0,"message":{"role":"assistant","content":completion},"finish_reason":"stop"}]})
            };
            st.records.insert(format!("{key}/{id}"), reply.clone());
            ok(reply)
        }
        _ => return Ok(None),
    };
    Ok(Some(result))
}
