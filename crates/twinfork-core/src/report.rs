use super::*;
use crate::runtime::{self, normalized, scrubbed, Run, Scenario};
use flate2::{read::GzDecoder, write::GzEncoder, Compression};
use regex::Regex;
use std::sync::LazyLock;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bundle {
    pub format: String,
    pub config: Config,
    pub initial: State,
    pub faults: Faults,
    pub scenario: Scenario,
    pub events: Vec<Event>,
    pub findings: Vec<Finding>,
    pub fingerprint: String,
}
fn fingerprint(r: &Run) -> Result<String> {
    Ok(digest(serde_json::to_vec(r)?))
}
impl Bundle {
    pub fn read(path: &Path) -> Result<Self> {
        let bytes = bounded(path, LIMIT)?;
        let mut json = vec![];
        GzDecoder::new(bytes.as_slice())
            .take(LIMIT as u64 + 1)
            .read_to_end(&mut json)?;
        ensure!(json.len() <= LIMIT, "Bundle exceeds 32 MiB");
        let b: Self = serde_json::from_slice(&json)?;
        ensure!(b.format == "twinfork/1", "Unsupported .twin version");
        Ok(b)
    }
    pub fn write(&self, path: &Path) -> Result<()> {
        let bytes = serde_json::to_vec(self)?;
        ensure!(bytes.len() <= LIMIT, "Bundle too large");
        let mut z = GzEncoder::new(Vec::new(), Compression::default());
        z.write_all(&bytes)?;
        atomic(path, &z.finish()?)
    }
    fn execute(&self) -> Result<Run> {
        runtime::run(&self.config, &self.scenario, &self.initial, &self.faults)
    }
    pub fn replay(&self) -> Result<Value> {
        let r = self.execute()?;
        let actual = fingerprint(&r)?;
        let logs_match = serde_json::to_vec(&(&self.events, &self.findings))?
            == serde_json::to_vec(&(&r.events, &r.findings))?;
        let matched = self.fingerprint == actual && logs_match;
        Ok(
            json!({"ok":matched,"matched":matched,"fingerprint":actual,"expected":self.fingerprint,"events":r.events,"findings":r.findings,"schema_hash":r.schema_hash}),
        )
    }
    pub fn shrink(mut self, out: &Path) -> Result<Value> {
        let original = self.execute()?;
        ensure!(
            fingerprint(&original)? == self.fingerprint,
            "Replay diverged. Check bundle integrity"
        );
        let sig = original
            .findings
            .first()
            .context("No failing scenario assertion or request to minimize")?
            .signature();
        let before = self.scenario.steps.len();
        ensure!(before <= 500, "Minimization supports at most 500 inputs");
        let mut parts = 2;
        let mut trials = 0;
        while !self.scenario.steps.is_empty() {
            let n = self.scenario.steps.len();
            let chunk = n.div_ceil(parts);
            let mut reduced = false;
            for begin in (0..n).step_by(chunk) {
                let mut candidate = self.scenario.clone();
                candidate.steps.drain(begin..(begin + chunk).min(n));
                trials += 1;
                ensure!(trials <= 4000, "Minimization budget exhausted");
                if runtime::run(&self.config, &candidate, &self.initial, &self.faults)
                    .is_ok_and(|r| r.findings.first().is_some_and(|e| e.signature() == sig))
                {
                    self.scenario = candidate;
                    parts = parts.saturating_sub(1).max(2);
                    reduced = true;
                    break;
                }
            }
            if !reduced {
                if parts >= n {
                    break;
                }
                parts = (parts * 2).min(n);
            }
        }
        let r = self.execute()?;
        self.fingerprint = fingerprint(&r)?;
        self.events = r.events;
        self.findings = r.findings;
        self.write(out)?;
        Ok(
            json!({"before":before,"after":self.scenario.steps.len(),"trials":trials,"output":out,"failure":sig}),
        )
    }
}
fn under(file: &str, dirs: &[String]) -> bool {
    dirs.iter()
        .any(|prefix| file.starts_with(&format!("{}/", prefix.trim_end_matches('/'))))
}
fn named(kind: &str, file: &str, sql: &str, line: u32) -> Step {
    Step {
        kind: kind.into(),
        file: file.into(),
        line,
        sql: sql.into(),
        ..Default::default()
    }
}
pub use openapi::generate as routes;
impl Engine {
    pub fn record(&self, name: &str, finish: bool) -> Result<Value> {
        let _lock = self.lock()?;
        let mut f = self.get(name)?;
        if !finish {
            ensure!(f.recording.is_none(), "Already recording");
            f.recording = Some(f.current.clone());
            self.save(&f)?;
            return Ok(json!({"recording":true,"fork":name}));
        }
        let start: Snapshot =
            self.load(f.recording.as_deref().context("Begin a recording first")?)?;
        let current = self.snapshot(&f)?;
        let recorded = current
            .state
            .observed
            .get(start.state.observed.len()..)
            .context("Recording was reset")?;
        ensure!(!recorded.is_empty(), "No recorded traffic");
        let mut initial: State = scrubbed(&start.state)?;
        initial.observed.clear();
        let scenario = Scenario {
            routes: self.fixture_routes(&f)?,
            steps: recorded.iter().map(|event| event.input.clone()).collect(),
            ..Default::default()
        };
        let r = runtime::run(&self.config, &scenario, &initial, &start.faults)?;
        ensure!(
            r.events
                .iter()
                .zip(recorded)
                .all(|(a, b)| a.output == b.output && a.at_ms == b.at_ms),
            "Traffic diverged. Start a fresh recording with fixed faults and isolated writers."
        );
        let path = self.bundle(&format!("record-{name}"))?;
        Bundle {
            format: "twinfork/1".into(),
            config: self.config.clone(),
            initial,
            faults: start.faults,
            scenario,
            fingerprint: fingerprint(&r)?,
            events: r.events,
            findings: r.findings,
        }
        .write(&path)?;
        f.recording = None;
        self.save(&f)?;
        Ok(json!({"bundle":path,"count":recorded.len()}))
    }
    fn scenario(&self, t: &Tree) -> Result<Scenario> {
        let mut sc: Scenario = if let Some(e) = t.get(&self.config.scenario) {
            serde_json::from_slice(&self.bytes(&e.hash)?).context("Invalid scenario JSON")?
        } else {
            Scenario::default()
        };
        for s in sc
            .setup
            .iter_mut()
            .chain(&mut sc.steps)
            .chain(&mut sc.checks)
        {
            if s.file.is_empty() {
                s.file = self.config.scenario.clone();
            }
            if s.line == 0 {
                s.line = 1;
            }
        }
        for path in &self.config.openapi {
            if let Some(e) = t.get(path) {
                sc.routes
                    .extend(routes(&openapi::document(&self.bytes(&e.hash)?)?)?);
            }
        }
        let mut setup = vec![];
        for (p, e) in t {
            if under(p, &self.config.migrations) && p.ends_with(".sql") && !p.ends_with(".down.sql")
            {
                setup.push(named(
                    "migration",
                    p,
                    std::str::from_utf8(&self.bytes(&e.hash)?)?,
                    1,
                ));
            }
        }
        setup.append(&mut sc.setup);
        sc.setup = setup;
        Ok(sc)
    }
    pub fn fixture_routes(&self, f: &Fork) -> Result<BTreeMap<String, Value>> {
        Ok(self.scenario(&self.tree(&self.snapshot(f)?)?)?.routes)
    }
    fn compatibility(&self, previous: &Tree, _head: &Tree, sc: &mut Scenario) -> Result<()> {
        static QUERIES: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r#"(?i)["'\x60]((?:select|update|insert into|delete from)\s+[^"'\x60\n]{3,2048})["'\x60]"#).unwrap()
        });
        let old = self.scenario(previous)?;
        for s in old
            .steps
            .iter()
            .chain(old.checks.iter())
            .filter(|s| matches!(s.kind.as_str(), "sql" | "assert"))
        {
            let mut check = named("compat", &s.file, &s.sql, s.line);
            check.params = s.params.clone();
            sc.checks.push(check);
        }
        for (p, e) in previous {
            if e.size > 2_000_000 || under(p, &self.config.migrations) {
                continue;
            }
            let ext = p.rsplit('.').next().unwrap_or("");
            if ext == "sql" && under(p, &self.config.queries) {
                let content = String::from_utf8(self.bytes(&e.hash)?)?;
                sc.checks.extend(compat::sqlc(p, &content)?);
                continue;
            }
            if !matches!(
                ext,
                "py" | "js" | "tsx" | "ts" | "go" | "rs" | "java" | "prisma"
            ) {
                continue;
            }
            let text = String::from_utf8_lossy(&self.bytes(&e.hash)?).to_string();
            for (idx, line) in text.lines().enumerate() {
                for m in QUERIES.captures_iter(line) {
                    if !m[1].contains('{') && !m[1].contains("%s") {
                        sc.checks.push(named("compat", p, &m[1], idx as u32 + 1));
                    }
                }
            }
            if matches!(ext, "ts" | "tsx" | "js" | "py" | "prisma") {
                sc.checks.extend(compat::parse(p, &text, ext)?);
            }
        }
        Ok(())
    }
    fn execute_snapshot(
        &self,
        s: &Snapshot,
        prior: Option<&Tree>,
        faults: Option<&Faults>,
    ) -> Result<(Bundle, Run)> {
        let t = self.tree(s)?;
        let mut sc = self.scenario(&t)?;
        if let Some(old) = prior {
            self.compatibility(old, &t, &mut sc)?;
        }
        let mut sc: Scenario = scrubbed(&sc)?;
        // The input state reconstructs already-applied migrations. A changed migration
        // requires a fresh checkpoint to prevent a partial upgrade from being mistaken for a clean one.
        for previous in s.state.history.iter().filter(|q| q.kind == "migration") {
            if let Some(pos) = sc
                .setup
                .iter()
                .position(|q| q.kind == "migration" && q.file == previous.file)
            {
                ensure!(
                    sc.setup[pos].sql == previous.sql,
                    "Migration {} was edited after application. Reset to a clean checkpoint",
                    previous.file
                );
                sc.setup.remove(pos);
            }
        }
        let initial: State = scrubbed(&s.state)?;
        let fault = faults.unwrap_or(&s.faults);
        let r = runtime::run(&self.config, &sc, &initial, fault)?;
        let b = Bundle {
            format: "twinfork/1".into(),
            config: self.config.clone(),
            initial,
            faults: fault.clone(),
            scenario: sc,
            events: r.events.clone(),
            findings: r.findings.clone(),
            fingerprint: fingerprint(&r)?,
        };
        Ok((b, r))
    }
    pub fn evaluate(
        &self,
        name: &str,
        prior: Option<&str>,
        verify: bool,
        commit: bool,
        faults: Option<&Faults>,
    ) -> Result<Value> {
        let _l = self.lock()?;
        let mut fork = self.get(name)?;
        let mut s = self.snapshot(&fork)?;
        let old = if verify {
            if let Some(id) = prior {
                Some(self.tree(&self.snapshot(&self.get(id)?)?)?)
            } else if fork.parent.is_some() {
                Some(self.tree(&self.load(&fork.origin)?)?)
            } else if self.root.join(".git").exists() {
                self.revision("HEAD~1")
                    .ok()
                    .map(|h| self.load(&h))
                    .transpose()?
            } else {
                None
            }
        } else {
            None
        };
        let (b, r) = self.execute_snapshot(&s, old.as_ref(), faults)?;
        b.write(&self.bundle(name)?)?;
        if commit && r.findings.is_empty() {
            s.state = r.state.clone();
            self.commit(&mut fork, &s)?;
        }
        let mut issues = r.findings;
        for issue in &mut issues {
            if issue.code == "schema_break" {
                issue.message=format!("{} {}. Expand first, deploy compatible code, backfill, then remove the old field.",issue.counterexample["label"].as_str().unwrap_or(""),issue.message);
            }
        }
        let count = b
            .scenario
            .checks
            .iter()
            .filter(|s| s.kind == "compat")
            .count();
        let mut report = json!({"ok":issues.is_empty(),"fork":name,"events":b.events,"schema_hash":r.schema_hash,"compatibility_checks":count,"findings":issues,"committed":commit&&issues.is_empty(),"bundle":self.bundle(name)?,"coverage":{"has_baseline":old.is_some(),"requests":b.scenario.steps.len(),"migrations":b.scenario.setup.len()}});
        if b.events.is_empty() {
            report["ok"] = json!(false);
            report["warning"] =
                json!("No scenario, migrations or checks found. No runtime coverage.");
        }
        atomic(
            &self.report_path(name)?,
            &serde_json::to_vec_pretty(&report)?,
        )?;
        Ok(report)
    }
    pub fn diff(&self, base: &str, head: &str, faults: Option<&Faults>) -> Result<Value> {
        let _l = self.lock()?;
        let a = self.snapshot(&self.get(base)?)?;
        let b = self.snapshot(&self.get(head)?)?;
        let (_, left) = self.execute_snapshot(&a, None, None)?;
        let (bundle, right) = self.execute_snapshot(&b, None, faults)?;
        let mut issues = right.findings.clone();
        let mut changes = vec![];
        let before = groups(&left);
        let after = groups(&right);
        let keys: BTreeSet<_> = before.keys().chain(after.keys()).collect();
        for key in keys {
            let old = before.get(key).map_or(&[][..], Vec::as_slice);
            let new = after.get(key).map_or(&[][..], Vec::as_slice);
            let s = &new.first().or_else(|| old.first()).unwrap().input;
            let n = old.len();
            let m = new.len();
            if n != m {
                changes.push(json!({"kind":s.kind,"operation":key,"before":n,"after":m,"file":s.file,"line":s.line}));
            }
            if s.kind == "sql" && m >= self.config.n_plus_one && m > n {
                issues.push(Finding::new(
                    "n_plus_one",
                    format!("{key} executed {m} times (was {n})"),
                    s,
                ));
            }
            if matches!(s.kind.as_str(), "http" | "grpc")
                && n == 0
                && m > 0
                && !left
                    .events
                    .iter()
                    .chain(&left.state.observed)
                    .any(|e| e.input.host == s.host)
            {
                issues.push(Finding::new(
                    "new_egress",
                    format!("New destination {}", s.host),
                    s,
                ));
            }
            let mut shapes = BTreeSet::new();
            for (x, y) in old.iter().zip(new) {
                if y.plan.iter().any(|p| p.starts_with("SCAN "))
                    && x.plan.iter().any(|p| p.starts_with("SEARCH "))
                {
                    issues.push(Finding::new(
                        "plan_regression",
                        format!("Index lookup became a scan for {key}"),
                        s,
                    ));
                }
                let old_shape = json!([shape(&x.input.body), shape(&x.output)]);
                let new_shape = json!([shape(&y.input.body), shape(&y.output)]);
                if old_shape != new_shape
                    && shapes.insert((old_shape.to_string(), new_shape.to_string()))
                {
                    changes.push(json!({"kind":"shape","operation":key,"before":old_shape,"after":new_shape,"file":s.file,"line":s.line}));
                }
                if x.output["status"] != y.output["status"] {
                    changes.push(json!({"kind":"status","operation":key,"before":x.output["status"],"after":y.output["status"]}));
                }
            }
        }
        let ta = self.tree(&a)?;
        let tb = self.tree(&b)?;
        let paths: BTreeSet<_> = ta.keys().chain(tb.keys()).collect();
        let files:Vec<_>=paths.into_iter().filter(|k|ta.get(*k)!=tb.get(*k)).map(|p|json!({"path":p,"change":if !ta.contains_key(p){"added"}else if !tb.contains_key(p){"removed"}else{"modified"}})).collect();
        for (kind, x, y) in [
            ("queue", json!(left.state.queues), json!(right.state.queues)),
            (
                "offset",
                json!(left.state.offsets),
                json!(right.state.offsets),
            ),
            ("write", json!(left.state.writes), json!(right.state.writes)),
            (
                "webhook",
                json!(left.state.pending),
                json!(right.state.pending),
            ),
        ] {
            if x != y {
                changes.push(json!({"kind":kind,"before":x,"after":y}));
            }
        }
        bundle.write(&self.bundle(head)?)?;
        let report = json!({"ok":issues.is_empty()&&left.findings.is_empty(),"base":base,"head":head,"files":files,"changes":changes,"findings":issues,"baseline_findings":left.findings,"bundle":self.bundle(head)?,"before":left.events,"after":right.events,"schema":{"base":left.schema_hash,"head":right.schema_hash},"coverage":{"base_events":left.events.len(),"head_events":right.events.len()}});
        atomic(
            &self.report_path(&format!("diff-{head}"))?,
            &serde_json::to_vec_pretty(&report)?,
        )?;
        Ok(report)
    }
}
fn groups(run: &Run) -> BTreeMap<String, Vec<&Event>> {
    let mut g: BTreeMap<String, Vec<&Event>> = BTreeMap::new();
    for e in run.events.iter().chain(&run.state.observed) {
        let s = &e.input;
        let key = match s.kind.as_str() {
            "sql" => format!("SQL {}", normalized(&s.sql)),
            "http" | "grpc" => format!(
                "{} {} {}{}",
                s.kind,
                s.method.to_uppercase(),
                s.host,
                s.path
            ),
            _ => continue,
        };
        g.entry(key).or_default().push(e);
    }
    g
}
fn shape(v: &Value) -> Value {
    match v {
        Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), shape(v))).collect()),
        Value::Array(a) => {
            if a.is_empty() {
                json!([])
            } else {
                json!([shape(&a[0])])
            }
        }
        Value::Null => json!("null"),
        Value::Bool(_) => json!("boolean"),
        Value::Number(_) => json!("number"),
        Value::String(_) => json!("string"),
    }
}
