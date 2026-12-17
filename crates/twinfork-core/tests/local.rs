use serde_json::{json, Value};
use std::{fs, thread};
use twinfork_core::runtime::*;
use twinfork_core::*;

fn project() -> (tempfile::TempDir, Engine) {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(".env.local"), "TEST_SECRET=never").unwrap();
    fs::write(dir.path().join("package.json"), "{}").unwrap();
    Engine::init(dir.path()).unwrap();
    let e = Engine::open(dir.path()).unwrap();
    (dir, e)
}
fn base(e: &Engine) -> Fork {
    e.create("base", None, false, None, false).unwrap()
}
fn branch(e: &Engine, n: &str) -> Fork {
    e.create(n, Some("base"), true, None, false).unwrap()
}
fn put(e: &Engine, data: Value) {
    fs::write(e.root.join("twinfork.scenario.json"), data.to_string()).unwrap();
}
fn test_sequence(data: Value) -> Run {
    run(
        &Config::default(),
        &serde_json::from_value(data).unwrap(),
        &State::default(),
        &Faults::default(),
    )
    .unwrap()
}
#[test]
fn init_is_repeatable_and_excludes_secrets() {
    let (dir, e) = project();
    assert_eq!(Engine::init(dir.path()).unwrap()["created"], false);
    std::os::unix::fs::symlink(".env.local", dir.path().join("link")).unwrap();
    fs::write(dir.path().join(".git-credentials"), "test only").unwrap();
    fs::create_dir(dir.path().join(".docker")).unwrap();
    fs::write(dir.path().join(".docker/config.json"), "{}").unwrap();
    let f = base(&e);
    let t = e.tree(&e.snapshot(&f).unwrap()).unwrap();
    assert_eq!(t.len(), 1);
    assert!(t.contains_key("package.json"));
    assert!(e.config.detected.contains(&".env.local".into()));
    for n in ["../x", "", "a/b", "..", "a b", "🔍"] {
        assert!(valid(n).is_err());
    }
}
#[test]
fn concurrent_forks_share_roots_and_isolate_writes() {
    let (_d, e) = project();
    let b = base(&e);
    let jobs: Vec<_> = (0..24)
        .map(|i| {
            let e = e.clone();
            thread::spawn(move || branch(&e, &format!("f{i}")))
        })
        .collect();
    for task in jobs {
        assert_eq!(task.join().unwrap().current, b.current);
    }
    assert_eq!(e.names().unwrap().len(), 25);
    e.fault(
        "f0",
        Faults {
            db_deadlock: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(
        !e.snapshot(&e.get("f1").unwrap())
            .unwrap()
            .faults
            .db_deadlock
    );
    assert!(e.merge("f0").is_ok());
    assert!(e.merge("f1").is_err());
    e.gc(true).unwrap();
    assert_eq!(e.names().unwrap(), vec!["base"]);
    e.describe("base").unwrap();
}
#[test]
fn taint_survives_reset_and_rollback_is_coupled() {
    let (_d, e) = project();
    put(
        &e,
        json!({"steps":[{"kind":"set","key":"k","body":"abc"},{"kind":"enqueue","key":"q","body":1},{"kind":"http","host":"api.stripe.com","path":"/v1/customers","method":"POST"}]}),
    );
    let f = base(&e);
    branch(&e, "agent");
    e.taint("agent").unwrap();
    e.evaluate("agent", None, false, true, None).unwrap();
    e.checkpoint("agent", "written").unwrap();
    let s = e.snapshot(&e.get("agent").unwrap()).unwrap().state;
    assert_eq!(s.pending.len(), 1);
    assert_eq!(s.cache["k"], "abc");
    assert_eq!(s.queues["q"].len(), 1);
    e.reset("agent", "initial").unwrap();
    let a = e.get("agent").unwrap();
    assert!(a.tainted);
    assert_eq!(a.current, f.current);
    e.gc(false).unwrap();
    e.reset("agent", "written").unwrap();
    assert_eq!(e.describe("agent").unwrap()["pending_webhooks"], 1);
}
#[test]
fn online_sqlite_backup_includes_wal() {
    let (d, e) = project();
    let c = rusqlite::Connection::open(d.path().join("test.db")).unwrap();
    c.execute_batch("PRAGMA journal_mode=wal; CREATE TABLE x(a); INSERT INTO x VALUES(3);")
        .unwrap();
    let tree = e.tree(&e.snapshot(&base(&e)).unwrap()).unwrap();
    assert!(!tree.contains_key("test.db-wal"));
    let tmp = d.path().join("check.db");
    fs::copy(e.object(&tree["test.db"].hash).unwrap(), &tmp).unwrap();
    let copy = rusqlite::Connection::open(tmp).unwrap();
    assert_eq!(
        copy.query_row("SELECT a FROM x", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        3
    );
}
#[test]
fn deny_file_access_and_detect_constraint() {
    let r = test_sequence(
        json!({"steps":[{"kind":"sql","sql":"ATTACH ':memory:' AS extra"},{"kind":"sql","sql":"CREATE TABLE accounts(balance INTEGER CHECK(balance>=0))"},{"kind":"sql","sql":"INSERT INTO accounts VALUES(?)","params":[-5]}]}),
    );
    assert_eq!(r.findings.len(), 2);
    assert_eq!(r.findings[1].code, "invariant");
    assert_eq!(r.findings[1].counterexample["params"][0], -5);
}
#[test]
fn idempotent_requests_and_webhook_delivery() {
    let p = json!({"kind":"http","host":"api.stripe.com","method":"POST","path":"/v1/customers","body":{"name":"A"},"key":"a"});
    let mut other = p.clone();
    other["body"]["name"] = json!("B");
    other["status"] = json!(409);
    let r = test_sequence(json!({"steps":[p,p,other,{"kind":"webhook"}]}));
    assert!(r.findings.is_empty());
    assert_eq!(r.events[0].output, r.events[1].output);
    assert_eq!(r.state.serial, 1);
    assert!(r.state.pending.is_empty());
    assert_eq!(r.events[3].output["signature"].as_str().unwrap().len(), 64);
}
#[test]
fn clock_and_replay_shrink() {
    let (d, e) = project();
    put(
        &e,
        json!({"steps":[{"kind":"random"},{"kind":"clock"},{"kind":"http","host":"api.stripe.com","path":"/v1/customers","body":{"email":"user@local.test","password":"secret123"}}]}),
    );
    base(&e);
    e.fault(
        "base",
        Faults {
            latency_ms: 20,
            skew_ms: 120,
            fail_http: Some("api.stripe.com:503".into()),
            ..Default::default()
        },
    )
    .unwrap();
    let v = e.evaluate("base", None, false, false, None).unwrap();
    assert_eq!(v["ok"], false);
    assert_eq!(v["events"][2]["at_ms"], 1700000000143i64);
    let b = Bundle::read(&e.bundle("base").unwrap()).unwrap();
    assert!(!serde_json::to_string(&b).unwrap().contains("secret123"));
    assert_eq!(b.replay().unwrap()["matched"], true);
    let out = d.path().join("small.twin");
    assert_eq!(b.shrink(&out).unwrap()["after"], 1);
    let mut m = Bundle::read(&out).unwrap();
    assert_eq!(m.replay().unwrap()["matched"], true);
    m.faults.skew_ms += 1;
    assert_eq!(m.replay().unwrap()["matched"], false);
}
#[test]
fn detects_new_egress_n_plus_one_and_breaking_migration() {
    let (_d, e) = project();
    let dir = e.root.join("migrations");
    fs::create_dir(&dir).unwrap();
    fs::write(
        dir.join("001.sql"),
        "CREATE TABLE users(id INTEGER,fullname TEXT); CREATE INDEX user_idx ON users(id);",
    )
    .unwrap();
    let q = json!({"kind":"sql","sql":"SELECT id FROM users WHERE id=?","params":[1]});
    put(
        &e,
        json!({"steps":[q,{"kind":"sql","sql":"SELECT fullname FROM users"}]}),
    );
    base(&e);
    fs::write(
        dir.join("002.sql"),
        "ALTER TABLE users DROP COLUMN fullname; DROP INDEX user_idx;",
    )
    .unwrap();
    put(
        &e,
        json!({"steps":[q,q,q,{"kind":"http","host":"api.github.com","method":"GET","path":"/repos"}]}),
    );
    e.create("pr", Some("base"), false, None, true).unwrap();
    let v = e.diff("base", "pr", None).unwrap();
    let issues = v["findings"].to_string();
    for code in ["new_egress", "n_plus_one", "plan_regression"] {
        assert!(issues.contains(code), "{v}");
    }
    let report = e.evaluate("pr", None, true, false, None).unwrap();
    assert_eq!(report["findings"][0]["code"], "schema_break");
    assert!(report["findings"][0]["message"]
        .as_str()
        .unwrap()
        .contains("backfill"));
}
#[test]
fn guard_flags_typos_and_new_packages() {
    let result=check_packages(&json!({"example":{"approved":true,"age_days":50},"brandnew":{"approved":true,"age_days":1}}),&["exmaple".into(),"brandnew".into()]).unwrap();
    assert_eq!(result["findings"][0]["similar"][0], "example");
    assert_eq!(result["findings"].as_array().unwrap().len(), 2);
}
#[test]
fn openapi_generated_routes_validate_required_properties() {
    let routes = routes(
        &json!({"paths":{"/items":{"post":{"requestBody":{"content":{"application/json":{"schema":{"required":["name"]}}}},"responses":{"201":{}}}}}}),
    ).unwrap();
    let r = test_sequence(
        json!({"routes":routes,"steps":[{"kind":"http","host":"custom.local","method":"POST","path":"/items","body":{},"status":422},{"kind":"http","host":"custom.local","method":"POST","path":"/items","body":{"name":"a"},"status":201}]}),
    );
    assert!(r.findings.is_empty());
}

#[test]
fn joined_foreign_keys_seed_provider_and_preserve_relationships() {
    let r = test_sequence(json!({"steps":[
    {"kind":"migration","sql":"CREATE TABLE customers(id INTEGER PRIMARY KEY, stripe TEXT); CREATE TABLE orders(customer_id INTEGER REFERENCES customers(id)); INSERT INTO customers VALUES(5,'cus_test'); INSERT INTO orders VALUES(5);"},
    {"kind":"seed","sql":"SELECT c.stripe, c.id AS owner FROM customers c JOIN orders o ON c.id=o.customer_id","key":"stripe","host":"api.stripe.com","path":"/v1/customers/{id}"},
    {"kind":"http","host":"api.stripe.com","path":"/v1/customers/cus_test"},
    {"kind":"http","host":"api.stripe.com","path":"/v1/charges","method":"POST","body":{"amount":100,"customer":"cus_test"}},
    {"kind":"http","host":"api.stripe.com","path":"/v1/charges","method":"POST","body":{"amount":100,"customer":"missing"},"status":400}
    ]}));
    assert!(r.findings.is_empty(), "{:?}", r.findings);
    assert_eq!(r.events[2].output["body"]["owner"], 5);
    assert_eq!(r.events[3].output["body"]["paid"], true);
}
#[test]
fn fixture_schedule_respects_seed_rate_budget_and_logical_time() {
    let request = json!({"kind":"http","host":"api.stripe.com","path":"/v1/customers"});
    let group = vec![request.clone(); 8];
    let mut rejected = request.clone();
    rejected["status"] = json!(429);
    let scenario:Scenario=serde_json::from_value(json!({"steps":[{"kind":"schedule","body":group},rejected,{"kind":"advance","body":60000},request]})).unwrap();
    let execute = |seed| {
        run(
            &Config {
                seed,
                rate_limit: 8,
                ..Config::default()
            },
            &scenario,
            &State::default(),
            &Faults::default(),
        )
        .unwrap()
    };
    let a = execute(7);
    assert!(a.findings.is_empty());
    assert_eq!(a.events[0].output, execute(7).events[0].output);
    assert_ne!(a.events[0].output, execute(8).events[0].output);
    assert_eq!(a.events[3].output["status"], 200);
}
#[test]
fn checkpoint_rejects_changed_or_missing_broker_files_without_publication() {
    let (_d, e) = project();
    base(&e);
    let meta = broker::provision(&e, "base", "kafka").unwrap();
    let dir = std::path::Path::new(meta["kafka"].as_str().unwrap());
    fs::write(dir.join("000.log"), b"events").unwrap();
    e.checkpoint("base", "safe").unwrap();
    let before = e.get("base").unwrap();
    std::os::unix::fs::symlink("000.log", dir.join("link")).unwrap();
    assert!(e.checkpoint("base", "bad").is_err());
    assert_eq!(e.get("base").unwrap().current, before.current);
    assert!(!e.get("base").unwrap().checkpoints.contains_key("bad"));
    fs::remove_file(dir.join("link")).unwrap();
    fs::remove_file(e.object(&digest(b"events")).unwrap()).unwrap();
    assert!(e.reset("base", "safe").is_err());
    assert_eq!(e.get("base").unwrap().volumes, before.volumes);
}
