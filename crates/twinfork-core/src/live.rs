//! Stage online restores under new physical names and publish the mapping with the fork.
use super::*;
use std::process::Stdio;
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Binding {
    pub port: u16,
    pub topics: BTreeMap<String, String>,
    pub groups: BTreeMap<String, String>,
}
pub type Brokers = BTreeMap<String, Binding>;
fn adapter(action: &str, binding: &Binding, saved: &Value) -> Result<Value> {
    ensure!(binding.port > 0, "Use a nonzero loopback port");
    let mut child = Command::new("python3")
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .current_dir("/")
        .args(["-E", "-P", "-B", "-c", include_str!("live.py")])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("Live broker operations require Python 3.11+ with confluent-kafka")?;
    let data = serde_json::to_vec(&json!({"action":action,"binding":binding,"saved":saved}))?;
    let written = child
        .stdin
        .take()
        .context("No adapter input")?
        .write_all(&data);
    let out = child.wait_with_output()?;
    ensure!(
        out.status.success(),
        "Broker operation failed. Check Python 3.11+ and confluent-kafka. {}",
        String::from_utf8_lossy(&out.stderr)
            .chars()
            .take(350)
            .collect::<String>()
    );
    written?;
    ensure!(out.stdout.len() <= LIMIT, "Oversized snapshot");
    Ok(serde_json::from_slice(&out.stdout)?)
}
pub fn register(
    e: &Engine,
    name: &str,
    kind: &str,
    port: u16,
    topics: &[String],
    groups: &[String],
) -> Result<Value> {
    ensure!(
        matches!(kind, "kafka" | "redpanda"),
        "Expected kafka or redpanda"
    );
    ensure!(
        !topics.is_empty() && topics.len() <= 32 && groups.len() <= 32,
        "Choose 1–32 topics and up to 32 groups"
    );
    let map = |items: &[String]| -> Result<BTreeMap<String, String>> {
        let mut entries = BTreeMap::new();
        for id in items {
            ensure!(
                !id.starts_with("__")
                    && !matches!(id.as_str(), "." | "..")
                    && (1..=200).contains(&id.len())
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)),
                "Invalid topic or group"
            );
            ensure!(
                entries.insert(id.clone(), id.clone()).is_none(),
                "Duplicate name"
            );
        }
        Ok(entries)
    };
    let _lock = e.lock()?;
    let mut f = e.get(name)?;
    ensure!(
        !f.tainted && !f.volumes.contains_key(kind) && !f.live_brokers.contains_key(kind),
        "Use a trusted fork without an existing binding of this type"
    );
    let binding = Binding {
        port,
        topics: map(topics)?,
        groups: map(groups)?,
    };
    adapter("fence", &binding, &Value::Null)?;
    f.live_brokers.insert(kind.to_owned(), binding);
    e.save(&f)?;
    Ok(json!(f.live_brokers))
}
pub(crate) fn capture(f: &Fork, s: &mut Snapshot) -> Result<()> {
    ensure!(
        f.live_brokers.is_empty() || !f.tainted,
        "Cannot contact brokers after taint"
    );
    s.live.clear();
    for (kind, binding) in &f.live_brokers {
        s.live
            .insert(kind.clone(), adapter("capture", binding, &Value::Null)?);
    }
    Ok(())
}
pub(crate) fn verify(f: &Fork, s: &Snapshot) -> Result<()> {
    for (kind, binding) in &f.live_brokers {
        ensure!(
            adapter("fence", binding, &Value::Null)? == s.live[kind]["fence"],
            "Broker writes crossed the checkpoint. Retry after the batch finishes"
        );
    }
    Ok(())
}
pub(crate) fn stage(s: &Snapshot, allowed: &Brokers, tainted: bool) -> Result<Brokers> {
    ensure!(
        s.live.is_empty() || !tainted,
        "Cannot stage broker copies after taint"
    );
    let mut result = BTreeMap::new();
    for (kind, data) in &s.live {
        let binding = allowed.get(kind).context("Live broker binding required")?;
        ensure!(data["port"] == binding.port, "Unexpected broker port");
        result.insert(
            kind.clone(),
            serde_json::from_value(adapter("restore", binding, data)?)?,
        );
    }
    Ok(result)
}
