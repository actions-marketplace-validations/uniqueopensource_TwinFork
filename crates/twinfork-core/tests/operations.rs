use serde_json::{json, Value};
use twinfork_core::{digest, openapi, runtime::*, Config};
fn exercise(data: Value) -> Run {
    let scenario = serde_json::from_value(data).unwrap();
    run(
        &Config::default(),
        &scenario,
        &State::default(),
        &Faults::default(),
    )
    .unwrap()
}
#[test]
fn payment_intent_requires_capture_and_caps_partial_refunds() {
    let r = exercise(json!({"steps":[
        {"kind":"http","host":"api.stripe.com","method":"POST","path":"/v1/payment_intents","body":{"amount":420,"capture_method":"manual"}},
        {"kind":"http","host":"api.stripe.com","method":"POST","path":"/v1/payment_intents/pi_00000001/confirm"},
        {"kind":"http","host":"api.stripe.com","method":"POST","path":"/v1/payment_intents/pi_00000001/capture"},
        {"kind":"http","host":"api.stripe.com","method":"POST","path":"/v1/payment_intents/pi_00000001/cancel","status":400},
        {"kind":"http","host":"api.stripe.com","method":"POST","path":"/v1/refunds","body":{"amount":100,"payment_intent":"pi_00000001"}},
        {"kind":"http","host":"api.stripe.com","method":"POST","path":"/v1/refunds","body":{"amount":321,"payment_intent":"pi_00000001"},"status":400},
        {"kind":"http","host":"api.stripe.com","method":"POST","path":"/v1/refunds","body":{"payment_intent":"pi_00000001"}},
        {"kind":"http","host":"api.stripe.com","path":"/v1/payment_intents/pi_00000001"}
    ]}));
    assert!(r.findings.is_empty(), "{:?}", r.findings);
    assert_eq!(r.events[1].output["body"]["status"], "requires_capture");
    assert_eq!(r.events[2].output["body"]["status"], "succeeded");
    assert_eq!(r.events[6].output["body"]["amount"], 320);
    assert_eq!(r.events[7].output["body"]["refunded"], true);
    assert_eq!(r.state.pending.len(), 5);
}
#[test]
fn issue_comments_are_distinct_from_issues_and_merge_is_terminal() {
    let r = exercise(json!({"steps":[
        {"kind":"http","host":"api.github.com","method":"POST","path":"/repos/u/r/issues","body":{"title":"Issue"}},
        {"kind":"http","host":"api.github.com","method":"POST","path":"/repos/u/r/issues/1/comments","body":{"body":"Detail"}},
        {"kind":"http","host":"api.github.com","path":"/repos/u/r/issues"},
        {"kind":"http","host":"api.github.com","method":"POST","path":"/repos/u/r/pulls","body":{"title":"Fix","head":"update","base":"main"}},
        {"kind":"http","host":"api.github.com","method":"PUT","path":"/repos/u/r/pulls/2/merge"},
        {"kind":"http","host":"api.github.com","method":"PUT","path":"/repos/u/r/pulls/2/merge","status":405}
    ]}));
    assert!(r.findings.is_empty(), "{:?}", r.findings);
    assert_eq!(r.events[2].output["body"].as_array().unwrap().len(), 1);
    assert_eq!(r.events[2].output["body"][0]["comments"], 1);
    assert_eq!(r.events[4].output["body"]["merged"], true);
}
#[test]
fn every_provider_retries_once_and_enforces_its_own_budget() {
    use hmac::{Hmac, Mac};
    use sha2::Sha256;
    let mut state = State::default();
    let hash = digest("small:hi");
    let cfg = Config {
        rate_limit: 1,
        ..Default::default()
    };
    for (host, verb, path, body) in [
        (
            "api.stripe.com",
            "POST",
            "/v1/charges",
            json!({"amount":33}),
        ),
        (
            "api.github.com",
            "POST",
            "/repos/u/r/issues",
            json!({"title":"Test"}),
        ),
        (
            "slack.com",
            "POST",
            "/api/chat.postMessage",
            json!({"channel":"dev","text":"QA"}),
        ),
        (
            "auth0.local",
            "POST",
            "/api/v2/users",
            json!({"email":"masked@example.test"}),
        ),
        (
            "s3.amazonaws.com",
            "PUT",
            "/bucket/file",
            json!({"size":17}),
        ),
        (
            "api.openai.com",
            "POST",
            "/v1/responses",
            json!({"model":"small","input":"hi"}),
        ),
        (
            "api.anthropic.com",
            "POST",
            "/v1/messages",
            json!({"model":"small","messages":[{"content":[{"type":"text","text":"hi"}]}]}),
        ),
    ] {
        if host.contains("openai") || host.contains("anthropic") {
            state.records.insert(
                format!("{host}/responses/{hash}"),
                json!({"text":"fixture reply"}),
            );
        }
        let mut s = Step {
            kind: "http".into(),
            method: verb.into(),
            host: host.into(),
            path: path.into(),
            body,
            key: "retry".into(),
            ..Default::default()
        };
        let send = |st: &mut State, step: &Step| {
            request(st, step, &cfg, &Faults::default(), &Default::default()).unwrap()
        };
        let pending = state.pending.len();
        let first = send(&mut state, &s);
        assert!(
            first["status"].as_u64().is_some_and(|v| v < 300),
            "{host}: {first}"
        );
        assert_eq!(send(&mut state, &s), first);
        assert_eq!(state.pending.len(), pending + 1);
        let event = state.pending.last().unwrap();
        assert_eq!(event["payload"]["source"], host);
        assert!(!event.to_string().contains("masked@example"));
        let mut mac = Hmac::<Sha256>::new_from_slice(b"fixture-42").unwrap();
        mac.update(event["payload"].to_string().as_bytes());
        assert_eq!(
            event["signature"],
            format!("{:x}", mac.finalize().into_bytes())
        );
        s.body = json!({"changed":true});
        assert_eq!(send(&mut state, &s)["status"], 409);
        s.key = "next".into();
        assert_eq!(send(&mut state, &s)["status"], 429);
    }
}
#[test]
fn nested_yaml_constraints_and_reusable_examples_are_applied() {
    let yaml = br##"
openapi: 3.0.3
paths:
  /orders/{id}:
    parameters:
      - {name: id, in: path, required: true, schema: {type: integer, minimum: 1}}
    put:
      requestBody:
        required: true
        content:
          application/json:
            schema:
              type: object
              required: [lines]
              properties:
                lines:
                  type: array
                  minItems: 1
                  items: {$ref: '#/components/schemas/Line'}
      responses:
        "201": {description: inserted}
    get:
      responses:
        "200":
          content:
            application/json:
              example: {state: queued}
components:
  schemas:
    Line:
      type: object
      required: [units]
      properties:
        units: {type: integer, minimum: 1}
"##;
    let doc = openapi::document(yaml).unwrap();
    let routes = openapi::generate(&doc).unwrap();
    let r = exercise(json!({"routes":routes,"steps":[
        {"kind":"http","host":"sample.test","path":"/orders/0","status":422},
        {"kind":"http","host":"sample.test","path":"/orders/1"},
        {"kind":"http","host":"sample.test","method":"PUT","path":"/orders/1","body":{"lines":[{"units":0}]},"status":422},
        {"kind":"http","host":"sample.test","method":"PUT","path":"/orders/1","body":{"lines":[{"units":2}]},"status":201},
        {"kind":"http","host":"sample.test","path":"/orders/1"}
    ]}));
    assert!(r.findings.is_empty(), "{:?}", r.findings);
    assert_eq!(r.events[1].output["body"]["state"], "queued");
    assert_eq!(r.events[4].output["body"]["lines"][0]["units"], 2);
    let mut bad = doc;
    bad["components"]["schemas"]["Line"] = json!({"$ref":"https://external.invalid/schema"});
    assert!(openapi::generate(&bad).is_err());
}
#[test]
fn seed_rejects_a_dangling_cross_provider_reference_atomically() {
    let mut data = json!({"steps":[
        {"kind":"migration","sql":"CREATE TABLE owners(id INTEGER PRIMARY KEY, ext TEXT); CREATE TABLE orders(id INTEGER, owner INTEGER REFERENCES owners(id)); INSERT INTO owners VALUES(1,'cus_abc'),(2,'cus_xyz'); INSERT INTO orders VALUES(1,1),(2,2);"},
        {"kind":"seed","host":"api.stripe.com","path":"/v1/customers/{id}","sql":"SELECT ext FROM owners WHERE id=1","key":"ext"},
        {"kind":"seed","host":"s3.amazonaws.com","path":"/receipts/{id}","key":"id","body":{"references":{"customer":"api.stripe.com/v1/customers/{id}"}},"sql":"SELECT o.id, u.ext AS customer FROM orders o JOIN owners u ON u.id=o.owner ORDER BY o.id"}
    ]});
    let r = exercise(data.clone());
    assert_eq!(r.findings.len(), 1);
    assert!(!r.state.records.contains_key("s3.amazonaws.com/receipts/1"));
    data["steps"][1]["sql"] = json!("SELECT ext FROM owners");
    let r = exercise(data);
    assert!(r.findings.is_empty(), "{:?}", r.findings);
    assert_eq!(
        r.state.records["s3.amazonaws.com/receipts/2"]["customer"],
        "cus_xyz"
    );
}
