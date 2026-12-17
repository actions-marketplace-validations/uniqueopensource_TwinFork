use super::*;
use std::io::{BufRead, BufReader};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::process::Stdio;
pub const LIMIT: usize = 32 * 1024 * 1024;
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub version: u32,
    pub scenario: String,
    pub migrations: Vec<String>,
    pub queries: Vec<String>,
    pub n_plus_one: usize,
    pub epoch_ms: i64,
    pub seed: u64,
    pub rate_limit: u32,
    pub detected: Vec<String>,
    pub timeout_secs: u64,
    pub max_file_mb: usize,
    pub openapi: Vec<String>,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            version: 1,
            scenario: "twinfork.scenario.json".into(),
            migrations: vec!["migrations".into()],
            queries: vec!["queries".into()],
            n_plus_one: 3,
            epoch_ms: 1700000000000,
            seed: 42,
            rate_limit: 100,
            detected: vec![],
            timeout_secs: 60,
            max_file_mb: 16,
            openapi: vec![],
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Entry {
    pub hash: String,
    pub size: u64,
    pub executable: bool,
}
pub type Tree = BTreeMap<String, Entry>;
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Snapshot {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub live: BTreeMap<String, Value>,
    #[serde(default)]
    pub brokers: BTreeMap<String, String>,
    pub tree: String,
    pub state: State,
    pub faults: Faults,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Fork {
    #[serde(default)]
    pub live_brokers: live::Brokers,
    #[serde(default)]
    pub volumes: BTreeMap<String, String>,
    pub name: String,
    pub parent: Option<String>,
    pub origin: String,
    pub current: String,
    pub checkpoints: BTreeMap<String, String>,
    pub ephemeral: bool,
    pub tainted: bool,
    pub created: u64,
    pub port: Option<u16>,
    #[serde(default)]
    pub tls: bool,
    #[serde(default)]
    pub lease_epoch: u64,
    #[serde(default)]
    pub recording: Option<String>,
    #[serde(default)]
    pub native: Option<services::Native>,
    pub generation: String,
}
#[derive(Clone)]
pub struct Engine {
    pub root: PathBuf,
    pub data: PathBuf,
    pub config: Config,
}
fn private(p: &Path) -> Result<()> {
    ensure!(!p.is_symlink(), "Refusing symlink {}", p.display());
    if !p.exists() {
        fs::create_dir(p).or_else(|e| if p.is_dir() { Ok(()) } else { Err(e) })?;
    }
    ensure!(p.is_dir() && !p.is_symlink(), "Invalid private directory");
    fs::set_permissions(p, fs::Permissions::from_mode(0o700))?;
    Ok(())
}
pub fn excluded(name: &str) -> bool {
    name.split('/').any(|s| {
        let s = s.to_ascii_lowercase();
        matches!(
            s.as_str(),
            ".git"
                | ".hg"
                | ".svn"
                | ".twinfork"
                | "node_modules"
                | "target"
                | ".venv"
                | "venv"
                | "__pycache__"
                | ".ssh"
                | ".aws"
                | ".git-credentials"
                | ".docker"
                | ".codex"
                | ".yarnrc"
                | ".yarnrc.yml"
                | ".cargo"
                | ".vault-token"
                | ".azure"
                | ".kube"
                | ".gnupg"
                | ".config"
                | ".vscode"
                | ".claude"
                | ".gemini"
                | ".npmrc"
                | ".pypirc"
                | ".netrc"
                | "id_rsa"
                | "id_ed25519"
                | "credentials"
                | "secrets"
                | ".. "
                | ". "
                | ".."
                | "."
                | ""
        ) || s.starts_with(".env")
            || s.contains("credentials.")
            || s.starts_with("secrets.")
            || [
                ".pem", ".p12", ".key", ".pfx", ".jks", ".pth", ".twin", "-shm", "-wal",
            ]
            .iter()
            .any(|v| s.ends_with(v))
    })
}
fn git(root: &Path) -> Command {
    let mut c = Command::new("git");
    c.current_dir(root)
        .env_clear()
        .env("PATH", "/usr/bin:/bin:/usr/local/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_NO_LAZY_FETCH", "1")
        .args(["--no-pager", "-c", "core.fsmonitor=false"]);
    c
}
impl Engine {
    pub fn init(root: &Path) -> Result<Value> {
        let dir = root.join(".twinfork");
        private(&dir)?;
        let path = dir.join("config.toml");
        if path.exists() {
            return Ok(json!({"config":Self::open(root)?.config,"created":false}));
        }
        let mut config = Config::default();
        for item in fs::read_dir(root)? {
            let n = item?.file_name().to_string_lossy().to_string();
            if n.starts_with(".env")
                || matches!(
                    n.as_str(),
                    "docker-compose.yml"
                        | "docker-compose.yaml"
                        | "compose.yaml"
                        | "compose.yml"
                        | "package.json"
                        | "pyproject.toml"
                        | "go.mod"
                        | "Cargo.toml"
                        | "prisma"
                        | "drizzle"
                        | "alembic"
                        | "alembic.ini"
                        | "sqlc.yaml"
                        | "sqlc.yml"
                        | "typeorm"
                        | "flyway"
                        | "sqlalchemy"
                        | "migrations"
                        | "db"
                        | "sql"
                        | "ormconfig.json"
                        | "drizzle.config.ts"
                )
            {
                config.detected.push(n.clone());
            }
            if matches!(
                n.as_str(),
                "openapi.json"
                    | "swagger.json"
                    | "openapi.yaml"
                    | "openapi.yml"
                    | "swagger.yaml"
                    | "swagger.yml"
            ) {
                config.openapi.push(n);
            }
        }
        for dir in [
            "prisma/migrations",
            "db/migrations",
            "drizzle",
            "alembic/versions",
            "flyway/sql",
            "db/migration",
            "src/migrations",
            "sql/migrations",
        ] {
            if root.join(dir).is_dir() {
                config.migrations.push(dir.into());
            }
        }
        config.detected.sort();
        atomic(&path, toml::to_string_pretty(&config)?.as_bytes())?;
        if !dir.join(".gitignore").exists() {
            atomic(&dir.join(".gitignore"), b"state/\nbundles/\nreports/\n")?;
        }
        Self::open(root)?;
        Ok(json!({"created":true,"path":".twinfork/config.toml","config":config}))
    }
    pub fn open(root: &Path) -> Result<Self> {
        let root = root.canonicalize()?;
        let dir = root.join(".twinfork");
        ensure!(
            dir.is_dir() && !dir.is_symlink(),
            "Run twinfork init in your project first"
        );
        let config: Config = toml::from_str(std::str::from_utf8(&bounded(
            &dir.join("config.toml"),
            128 * 1024,
        )?)?)?;
        ensure!(
            config.version == 1
                && (2..=1000).contains(&config.n_plus_one)
                && (1..=256).contains(&config.max_file_mb)
                && (1..=600).contains(&config.timeout_secs)
                && config.rate_limit > 0,
            "Check config version and limits"
        );
        let data = dir.join("state");
        for part in [
            "state",
            "state/objects",
            "state/forks",
            "state/jobs",
            "state/leases",
            "state/brokers",
            "state/run",
            "bundles",
            "reports",
        ] {
            private(&dir.join(part))?;
        }
        Ok(Self { root, data, config })
    }
    pub fn lock(&self) -> Result<File> {
        let f = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(self.data.join("lock"))?;
        f.lock()?;
        Ok(f)
    }
    pub fn bundle(&self, id: &str) -> Result<PathBuf> {
        valid(id)?;
        Ok(self.root.join(format!(".twinfork/bundles/{id}.twin")))
    }
    pub fn report_path(&self, id: &str) -> Result<PathBuf> {
        valid(id)?;
        Ok(self.root.join(format!(".twinfork/reports/{id}.json")))
    }
    fn path(&self, id: &str) -> Result<PathBuf> {
        valid(id)?;
        Ok(self.data.join("forks").join(format!("{id}.json")))
    }
    pub fn get(&self, n: &str) -> Result<Fork> {
        let f: Fork = serde_json::from_slice(
            &bounded(&self.path(n)?, LIMIT)
                .with_context(|| format!("Unknown fork '{n}'. Run twinfork ls or twinfork up"))?,
        )?;
        ensure!(f.name == n, "Fork name mismatch");
        Ok(f)
    }
    pub fn save(&self, f: &Fork) -> Result<()> {
        atomic(&self.path(&f.name)?, &serde_json::to_vec(f)?)
    }
    pub fn object(&self, h: &str) -> Result<PathBuf> {
        ensure!(
            h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()),
            "Invalid object id"
        );
        Ok(self.data.join("objects").join(h))
    }
    pub fn put(&self, bytes: &[u8]) -> Result<String> {
        let h = digest(bytes);
        let p = self.object(&h)?;
        if !p.exists() {
            atomic(&p, bytes)?;
        }
        Ok(h)
    }
    pub fn store<T: Serialize>(&self, value: &T) -> Result<String> {
        let b = serde_json::to_vec(value)?;
        ensure!(b.len() <= LIMIT, "State exceeds 32 MiB. Start a new fork.");
        self.put(&b)
    }
    pub fn bytes(&self, h: &str) -> Result<Vec<u8>> {
        let b = bounded(&self.object(h)?, LIMIT.max(self.config.max_file_mb << 20))?;
        ensure!(digest(&b) == h, "Corrupt object {h}");
        Ok(b)
    }
    pub fn load<T: serde::de::DeserializeOwned>(&self, h: &str) -> Result<T> {
        Ok(serde_json::from_slice(&self.bytes(h)?)?)
    }
    pub fn snapshot(&self, f: &Fork) -> Result<Snapshot> {
        self.load(&f.current)
    }
    pub fn tree(&self, s: &Snapshot) -> Result<Tree> {
        self.load(&s.tree)
    }
    pub fn commit(&self, f: &mut Fork, s: &Snapshot) -> Result<()> {
        f.current = self.store(s)?;
        self.save(f)
    }
    fn entry(&self, t: &mut Tree, name: &str, b: &[u8], executable: bool) -> Result<()> {
        ensure!(
            b.len() <= self.config.max_file_mb << 20,
            "{name} exceeds max_file_mb"
        );
        t.insert(
            name.into(),
            Entry {
                hash: self.put(b)?,
                size: b.len() as u64,
                executable,
            },
        );
        Ok(())
    }
    pub fn scan(&self, root: &Path) -> Result<String> {
        let mut t = Tree::new();
        let mut dirs = vec![root.to_owned()];
        while let Some(dir) = dirs.pop() {
            for entry in fs::read_dir(dir)? {
                let e = entry?;
                let p = e.path();
                let name = p
                    .strip_prefix(root)?
                    .to_str()
                    .context("Use UTF-8 filenames")?;
                if excluded(name) {
                    continue;
                }
                let ty = e.file_type()?;
                if ty.is_dir() {
                    dirs.push(p);
                    continue;
                }
                if !ty.is_file() {
                    continue;
                }
                let before = e.metadata()?;
                let max = self.config.max_file_mb << 20;
                ensure!(before.len() <= max as u64, "{name} exceeds max_file_mb");
                let mut b = bounded(&p, max)?;
                // Use SQLite's online backup API to include committed WAL frames in one image.
                if b.starts_with(b"SQLite format 3\0") {
                    let tmp = tempfile::NamedTempFile::new_in(self.data.join("run"))?;
                    let db = rusqlite::Connection::open_with_flags(
                        &p,
                        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
                            | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
                    )?;
                    db.backup(rusqlite::DatabaseName::Main, tmp.path(), None)?;
                    b = bounded(tmp.path(), max)?;
                } else {
                    ensure!(
                        p.metadata()?.modified()? == before.modified()?,
                        "File changed while snapshotting {name}, retry when idle"
                    );
                }
                self.entry(&mut t, name, &b, before.permissions().mode() & 0o111 != 0)?;
            }
        }
        self.store(&t)
    }
    pub fn revision(&self, r: &str) -> Result<String> {
        ensure!(
            !r.starts_with('-')
                && r.len() <= 255
                && r.bytes()
                    .all(|v| v.is_ascii_alphanumeric() || b"-_/~.^".contains(&v)),
            "Invalid Git revision"
        );
        let out = git(&self.root)
            .args(["ls-tree", "-rz", "--full-tree", r])
            .output()?;
        ensure!(
            out.status.success(),
            "Cannot read Git revision '{r}'. Fetch both commits first"
        );
        let mut child = git(&self.root)
            .args(["cat-file", "--batch"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let mut input = child.stdin.take().unwrap();
        let mut read = BufReader::new(child.stdout.take().unwrap());
        let mut t = Tree::new();
        let result = (|| -> Result<String> {
            for line in out.stdout.split(|&c| c == 0).filter(|r| !r.is_empty()) {
                let (meta, path) = std::str::from_utf8(line)?
                    .split_once('\t')
                    .context("invalid ls-tree output")?;
                if excluded(path) || !meta.starts_with("100") {
                    continue;
                }
                let id = meta
                    .split_whitespace()
                    .last()
                    .context("missing Git object")?;
                writeln!(input, "{id}")?;
                let mut header = String::new();
                read.read_line(&mut header)?;
                let size: usize = header
                    .split_whitespace()
                    .last()
                    .context("missing Git object size")?
                    .parse()?;
                ensure!(
                    size <= self.config.max_file_mb << 20,
                    "{path} exceeds max_file_mb"
                );
                let mut bytes = vec![0; size];
                read.read_exact(&mut bytes)?;
                read.read_exact(&mut [0])?;
                self.entry(&mut t, path, &bytes, meta.starts_with("100755"))?;
            }
            self.store(&t)
        })();
        drop(input);
        drop(read);
        let exit = child.wait()?;
        let h = result?;
        ensure!(exit.success(), "git cat-file failed");
        Ok(h)
    }
    pub fn create(
        &self,
        name: &str,
        parent: Option<&str>,
        ephemeral: bool,
        rev: Option<&str>,
        live: bool,
    ) -> Result<Fork> {
        let _lock = self.lock()?;
        ensure!(!self.path(name)?.exists(), "Fork '{name}' already exists");
        ensure!(parent.is_some() || name == "base", "Start with twinfork up");
        let from = parent.map(|p| self.get(p)).transpose()?;
        let _broker_locks = from
            .as_ref()
            .map(|f| broker::quiesce(self, f))
            .transpose()?;
        let shared = from
            .as_ref()
            .filter(|f| rev.is_none() && !live && f.volumes.is_empty() && f.live_brokers.is_empty())
            .map(|f| f.current.clone());
        let current = if let Some(existing) = shared {
            existing
        } else {
            let mut snap = match &from {
                Some(f) => self.snapshot(f)?,
                None => Snapshot::default(),
            };
            if from.is_none() || rev.is_some() || live {
                snap.tree = if let Some(r) = rev {
                    self.revision(r)?
                } else {
                    self.scan(&self.root)?
                };
            }
            if let Some(f) = &from {
                broker::capture(self, f, &mut snap)?;
                live::capture(f, &mut snap)?;
                live::verify(f, &snap)?;
            }
            self.store(&snap)?
        };
        let saved: Snapshot = self.load(&current)?;
        let f = Fork {
            live_brokers: match &from {
                Some(p) => live::stage(&saved, &p.live_brokers, p.tainted)?,
                None => Default::default(),
            },
            volumes: broker::stage(self, &self.load(&current)?)?,
            name: name.into(),
            parent: parent.map(str::to_string),
            origin: from
                .as_ref()
                .map(|f| f.current.clone())
                .unwrap_or_else(|| current.clone()),
            current: current.clone(),
            checkpoints: BTreeMap::from([("initial".into(), current)]),
            ephemeral,
            tainted: from.is_some_and(|p| p.tainted),
            created: epoch(),
            generation: nonce()?,
            port: None,
            tls: false,
            lease_epoch: 0,
            recording: None,
            native: None,
        };
        self.save(&f)?;
        Ok(f)
    }
    pub fn checkpoint(&self, id: &str, label: &str) -> Result<Value> {
        valid(label)?;
        let _l = self.lock()?;
        let mut f = self.get(id)?;
        ensure!(!f.checkpoints.contains_key(label), "Checkpoint exists");
        let _locks = broker::quiesce(self, &f)?;
        let mut snap = self.snapshot(&f)?;
        if !f.volumes.is_empty() || !f.live_brokers.is_empty() {
            live::capture(&f, &mut snap)?;
            broker::capture(self, &f, &mut snap)?;
            f.current = self.store(&snap)?;
        }
        if let Some(native) = f.native.as_mut() {
            services::online_checkpoint(self, native, label)?;
        }
        live::verify(&f, &snap)?;
        f.checkpoints.insert(label.into(), f.current.clone());
        self.save(&f)?;
        Ok(json!(f))
    }
    pub fn reset(&self, id: &str, label: &str) -> Result<Value> {
        let _l = self.lock()?;
        let mut f = self.get(id)?;
        f.recording = None;
        f.lease_epoch = f
            .lease_epoch
            .checked_add(1)
            .context("Lease epoch exhausted")?;
        f.current = f
            .checkpoints
            .get(label)
            .context("No such checkpoint")?
            .clone();
        let _locks = broker::quiesce(self, &f)?;
        let saved = self.snapshot(&f)?;
        f.volumes = broker::stage(self, &saved)?;
        f.live_brokers = live::stage(&saved, &f.live_brokers, f.tainted)?;
        let old = f.native.clone();
        if let Some(native) = f.native.as_mut() {
            services::restore(self, native, label)?;
        }
        self.save(&f)?;
        if let Some(retired) = old {
            let _ = services::retire(self, &retired);
        }
        Ok(json!(f))
    }
    pub fn merge(&self, id: &str) -> Result<Value> {
        let _l = self.lock()?;
        let f = self.get(id)?;
        let mut p = self.get(f.parent.as_deref().context("Cannot merge base")?)?;
        ensure!(
            p.current == f.origin,
            "Parent advanced. Create a fresh fork to avoid losing changes"
        );
        ensure!(p.native.is_none()&&f.native.is_none(),"Native database merges need an explicit migration. Fast-forward is for embedded forks only");
        ensure!(
            p.volumes.is_empty()
                && f.volumes.is_empty()
                && p.live_brokers.is_empty()
                && f.live_brokers.is_empty(),
            "Merge broker volumes using an explicit checkpoint"
        );
        p.current = f.current;
        p.tainted |= f.tainted;
        self.save(&p)?;
        Ok(json!(p))
    }
    pub fn discard(&self, n: &str) -> Result<Value> {
        let _l = self.lock()?;
        ensure!(n != "base", "Base is protected");
        let fork = self.get(n)?;
        let _locks = broker::quiesce(self, &fork)?;
        if let Some(native) = &fork.native {
            services::retire(self, native)?;
        }
        fs::remove_file(self.path(n)?)?;
        Ok(json!({"discarded":n,"retained_native_data":fork.native.is_some()}))
    }
    pub fn taint(&self, n: &str) -> Result<Value> {
        let _l = self.lock()?;
        let mut f = self.get(n)?;
        f.tainted = true;
        self.save(&f)?;
        Ok(json!({"fork":n,"tainted":true,"network_out":false}))
    }
    pub fn fault(&self, n: &str, fault: Faults) -> Result<Value> {
        let _l = self.lock()?;
        let mut f = self.get(n)?;
        let mut s = self.snapshot(&f)?;
        fault.validate()?;
        s.faults = fault;
        self.commit(&mut f, &s)?;
        Ok(json!(s.faults))
    }
    pub fn names(&self) -> Result<Vec<String>> {
        let mut names = vec![];
        for d in fs::read_dir(self.data.join("forks"))? {
            let p = d?.path();
            if p.extension().is_some_and(|v| v == "json") {
                names.push(p.file_stem().unwrap().to_string_lossy().to_string());
            }
        }
        names.sort();
        Ok(names)
    }
    pub fn describe(&self, id: &str) -> Result<Value> {
        let f = self.get(id)?;
        let s = self.snapshot(&f)?;
        let t = self.tree(&s)?;
        let orig = self.tree(&self.load(&f.origin)?)?;
        let delta: u64 = t
            .iter()
            .filter(|(k, v)| orig.get(*k) != Some(*v))
            .map(|(_, v)| v.size)
            .sum();
        let mut v = json!(f);
        v["files"] = json!(t.len());
        v["delta_bytes"] = json!(delta);
        v["state_bytes"] = json!(serde_json::to_vec(&s)?.len());
        v["queue_offsets"] = json!(s.state.offsets);
        v["queues"] = json!(s
            .state
            .queues
            .iter()
            .map(|(k, v)| (k, v.len()))
            .collect::<BTreeMap<_, _>>());
        v["broker_directories"] = broker::endpoints(self, &f)?;
        v["pending_webhooks"] = json!(s.state.pending.len());
        v["faults"] = json!(s.faults);
        v["services"] = json!({"sqlite":"embedded","queue":"embedded","cache":"embedded","http":f.port.map(|p|format!("{}://127.0.0.1:{p}",if f.tls{"https"}else{"http"}))});
        if f.tls && f.port.is_some() {
            v["services"]["ca"] = json!(tls::anchor(self, &f)?);
        }
        Ok(v)
    }
    pub fn list(&self) -> Result<Value> {
        let _l = self.lock()?;
        Ok(
            json!({"forks":self.names()?.iter().map(|n|self.describe(n)).collect::<Result<Vec<_>>>()?}),
        )
    }
    pub fn gc(&self, ephemeral: bool) -> Result<Value> {
        let _l = self.lock()?;
        let mut keep = BTreeSet::new();
        let mut dropped = vec![];
        for name in self.names()? {
            let f = self.get(&name)?;
            if ephemeral && f.ephemeral && f.native.is_none() && f.volumes.is_empty() {
                fs::remove_file(self.path(&name)?)?;
                dropped.push(name);
                continue;
            }
            for h in f
                .checkpoints
                .values()
                .chain([&f.current, &f.origin])
                .chain(f.recording.iter())
            {
                if keep.insert(h.clone()) {
                    let s: Snapshot = self.load(h)?;
                    broker::retain(self, &s, &mut keep)?;
                    keep.insert(s.tree.clone());
                    for entry in self.tree(&s)?.values() {
                        keep.insert(entry.hash.clone());
                    }
                }
            }
        }
        let mut bytes = 0;
        let mut objects = 0;
        for d in fs::read_dir(self.data.join("objects"))? {
            let e = d?;
            if !keep.contains(&e.file_name().to_string_lossy().to_string()) {
                bytes += e.metadata()?.len();
                fs::remove_file(e.path())?;
                objects += 1;
            }
        }
        Ok(json!({"freed_bytes":bytes,"removed_objects":objects,"discarded":dropped}))
    }
}
