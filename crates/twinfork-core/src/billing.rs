//! A local payments ledger. Amounts are integer minor units.
use super::*;
fn reply(status: u16, body: Value) -> Value {
    json!({"status":status,"body":body})
}
fn invalid(code: &str) -> Value {
    reply(
        400,
        json!({"error":{"type":"invalid_request_error","code":code}}),
    )
}
pub(crate) fn request(st: &mut State, method: &str, path: &str, b: &Value) -> Value {
    let key = format!("api.stripe.com{path}");
    let parts: Vec<_> = path.trim_start_matches('/').split('/').collect();
    let missing = || reply(404, json!({"error":{"code":"resource_missing"}}));
    match (method, parts.as_slice()) {
        ("GET", ["v1", "customers" | "charges" | "payment_intents" | "refunds"]) => {
            let prefix = format!("{key}/");
            let records = st
                .records
                .iter()
                .filter(|(k, _)| k.starts_with(&prefix))
                .map(|(_, v)| v)
                .collect::<Vec<_>>();
            reply(
                200,
                json!({"object":"list","data":records,"has_more":false,"url":path}),
            )
        }
        ("GET", ["v1", _, _]) => st
            .records
            .get(&key)
            .map(|v| reply(200, v.clone()))
            .unwrap_or_else(missing),
        ("POST", ["v1", resource @ ("customers" | "charges" | "payment_intents")]) => {
            if *resource != "customers" && !b["amount"].as_i64().is_some_and(|n| n > 0) {
                return invalid("amount_missing_or_invalid");
            }
            if let Some(customer) = b.get("customer") {
                if !customer.as_str().is_some_and(|id| {
                    st.records
                        .contains_key(&format!("api.stripe.com/v1/customers/{id}"))
                }) {
                    return invalid("resource_missing");
                }
            }
            let (prefix, kind) = match *resource {
                "customers" => ("cus", "customer"),
                "charges" => ("ch", "charge"),
                _ => ("pi", "payment_intent"),
            };
            let mut data = if b.is_object() { b.clone() } else { json!({}) };
            let id = loop {
                st.serial += 1;
                let id = format!("{prefix}_{:08}", st.serial);
                if !st.records.contains_key(&format!("{key}/{id}")) {
                    break id;
                }
            };
            data["id"] = json!(id);
            data["object"] = json!(kind);
            if kind == "charge" {
                data["paid"] = json!(true);
                data["status"] = json!("succeeded");
                data["refunded"] = json!(false);
                data["amount_refunded"] = json!(0);
            } else if kind == "payment_intent" {
                let status = if b["confirm"] != true {
                    "requires_confirmation"
                } else if b["capture_method"] == "manual" {
                    "requires_capture"
                } else {
                    "succeeded"
                };
                data["status"] = json!(status);
                data["amount_received"] = if status == "succeeded" {
                    b["amount"].clone()
                } else {
                    json!(0)
                };
                data["amount_refunded"] = json!(0);
            }
            st.records.insert(format!("{key}/{id}"), data.clone());
            reply(200, data)
        }
        ("POST", ["v1", "payment_intents", id, operation]) => {
            let Some(intent) = st
                .records
                .get_mut(&format!("api.stripe.com/v1/payment_intents/{id}"))
            else {
                return missing();
            };
            let manual = intent["capture_method"] == "manual";
            let next = match (*operation, intent["status"].as_str()) {
                ("confirm", Some("requires_confirmation")) if manual => "requires_capture",
                ("confirm", Some("requires_confirmation"))
                | ("capture", Some("requires_capture")) => "succeeded",
                ("cancel", Some("requires_confirmation" | "requires_capture")) => "canceled",
                _ => return invalid("payment_intent_unexpected_state"),
            };
            intent["status"] = json!(next);
            if next == "succeeded" {
                intent["amount_received"] = intent["amount"].clone();
            }
            reply(200, intent.clone())
        }
        ("POST", ["v1", "refunds"]) => {
            let (resource, field, id) = match (b["charge"].as_str(), b["payment_intent"].as_str()) {
                (Some(id), None) => ("charges", "charge", id),
                (None, Some(id)) => ("payment_intents", "payment_intent", id),
                _ => return invalid("invalid_reference"),
            };
            let Some(payment) = st
                .records
                .get_mut(&format!("api.stripe.com/v1/{resource}/{id}"))
            else {
                return invalid("resource_missing");
            };
            if payment["status"] != "succeeded" {
                return invalid("payment_not_captured");
            }
            let paid = payment["amount"].as_i64().unwrap_or(0);
            let prior = payment["amount_refunded"].as_i64().unwrap_or(0);
            let available = paid.saturating_sub(prior);
            let amount = b
                .get("amount")
                .map_or(available, |n| n.as_i64().unwrap_or(0));
            if amount <= 0 || amount > available {
                return invalid("invalid_refund_amount");
            }
            payment["amount_refunded"] = json!(prior + amount);
            payment["refunded"] = json!(amount == available);
            st.serial += 1;
            let rid = format!("re_{:08}", st.serial);
            let mut refund =
                json!({"id":rid,"object":"refund","status":"succeeded","amount":amount});
            refund[field] = json!(id);
            st.records.insert(format!("{key}/{rid}"), refund.clone());
            reply(200, refund)
        }
        ("POST" | "PATCH", ["v1", "customers", _]) => {
            let Some(row) = st.records.get_mut(&key) else {
                return missing();
            };
            for k in [
                "description",
                "metadata",
                "email",
                "name",
                "phone",
                "address",
            ] {
                if let Some(v) = b.get(k) {
                    row[k] = v.clone();
                }
            }
            reply(200, row.clone())
        }
        ("DELETE", ["v1", "customers", id]) if st.records.remove(&key).is_some() => {
            reply(200, json!({"id":id,"object":"customer","deleted":true}))
        }
        _ => missing(),
    }
}
