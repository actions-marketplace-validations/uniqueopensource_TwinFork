//! Opt-in local PostgreSQL and Redis. Only generated fixtures in a private cluster.
use super::*;
use std::{net::TcpListener, os::unix::fs::PermissionsExt, process::Stdio, thread, time::Duration};

fn tool(name: &str) -> Command {
    let mut c = Command::new(name);
    c.env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("LC_ALL", "C")
        .stdin(Stdio::null());
    c
}
fn run(cmd: &mut Command) -> Result<String> {
    let out = cmd.output().with_context(|| {
        format!(
            "Install {:?} and put its directory on PATH",
            cmd.get_program()
        )
    })?;
    ensure!(
        out.status.success(),
        "{:?} failed: {}",
        cmd.get_program(),
        String::from_utf8_lossy(&out.stderr).trim()
    );
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}
fn port() -> Result<u16> {
    Ok(TcpListener::bind(("127.0.0.1", 0))?.local_addr()?.port())
}
fn root(e: &Engine) -> Result<PathBuf> {
    let p = e.data.join("svc");
    ensure!(!p.is_symlink(), "Unexpected services link");
    fs::create_dir_all(&p)?;
    fs::set_permissions(&p, fs::Permissions::from_mode(0o700))?;
    Ok(p)
}
#[derive(Serialize, Deserialize)]
struct Local {
    port: u16,
    password: String,
}
impl Local {
    fn open(dir: &Path, create: bool) -> Result<Self> {
        let path = dir.join("connection.json");
        if create && !path.exists() {
            atomic(
                &path,
                &serde_json::to_vec(&Local {
                    port: port()?,
                    password: nonce()?,
                })?,
            )?;
        }
        let c: Self = serde_json::from_slice(&bounded(&path, 1024)?)?;
        ensure!(
            c.password.len() == 64 && c.password.bytes().all(|v| v.is_ascii_hexdigit()),
            "Invalid local configuration"
        );
        Ok(c)
    }
    fn pgcmd(&self, name: &str) -> Command {
        let mut cmd = tool(name);
        cmd.env("PGPASSWORD", &self.password)
            .env("PGCONNECT_TIMEOUT", "2")
            .args([
                "-U",
                "twinfork",
                "-h",
                "127.0.0.1",
                "-p",
                &self.port.to_string(),
            ]);
        cmd
    }
    fn pg(&self, sql: &str) -> Result<String> {
        run(self.pgcmd("psql").args([
            "-X",
            "-qAt",
            "-v",
            "ON_ERROR_STOP=1",
            "-d",
            "postgres",
            "-c",
            sql,
        ]))
    }
    fn redis(&self, args: &[&str]) -> Result<String> {
        let out = run(tool("redis-cli")
            .env("REDISCLI_AUTH", &self.password)
            .args(["-h", "127.0.0.1", "-p", &self.port.to_string(), "--raw"])
            .args(args))?;
        ensure!(
            !["ERR ", "NOAUTH ", "WRONGPASS "]
                .iter()
                .any(|p| out.starts_with(p)),
            "Local Redis error: {out}"
        );
        Ok(out)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Native {
    pub id: String,
    pub checkpoints: BTreeMap<String, String>,
    pub endpoints: Value,
}
fn db_name(id: &str) -> String {
    format!("tf_{}", &digest(id)[..16])
}
fn rdb(source_dir: &Path, to: &Path) -> Result<()> {
    let source = Local::open(source_dir, false)?;
    let msg = source.redis(&["BGSAVE"])?;
    ensure!(msg.contains("started"), "Cannot snapshot parent Redis");
    for _ in 0..200 {
        let info = source.redis(&["INFO", "persistence"])?;
        if info.contains("rdb_bgsave_in_progress:0") && info.contains("rdb_last_bgsave_status:ok") {
            ensure!(!to.exists() && !to.is_symlink(), "RDB destination exists");
            fs::copy(source_dir.join("dump.rdb"), to)?;
            return Ok(());
        }
        thread::sleep(Duration::from_millis(25));
    }
    bail!("Timed out waiting for Redis BGSAVE")
}
// Checkpoints use non-connectable template databases and sealed RDB copies.
// Callers hold the project lock. External writers must be quiescent.
pub(crate) fn checkpoint(e: &Engine, native: &mut Native, label: &str) -> Result<()> {
    let p = root(e)?;
    let pg = Local::open(&p, false)?;
    let key = nonce()?;
    let from = db_name(&native.id);
    let dest = db_name(&key);
    pg.pg(&format!(
        "CREATE DATABASE {dest} TEMPLATE {from} STRATEGY = WAL_LOG ALLOW_CONNECTIONS = false"
    ))?;
    rdb(&p.join(from), &p.join(format!("{dest}.rdb")))?;
    native.checkpoints.insert(label.to_owned(), key);
    Ok(())
}
// Redis queues writes during the bounded SQL snapshot window. pg_dump
// takes an MVCC snapshot even when the source has connected readers.
pub(crate) fn online_checkpoint(e: &Engine, native: &mut Native, label: &str) -> Result<()> {
    let dir = root(e)?;
    let pg = Local::open(&dir, false)?;
    let from = db_name(&native.id);
    let redis = Local::open(&dir.join(&from), false)?;
    let key = nonce()?;
    let dest = db_name(&key);
    let archive = tempfile::NamedTempFile::new_in(&dir)?;
    let image = dir.join(format!("{dest}.rdb"));
    let start = std::time::Instant::now();
    ensure!(
        redis.redis(&["CLIENT", "PAUSE", "30000", "WRITE"])? == "OK",
        "Unable to pause local Redis writes"
    );
    let saved = (|| -> Result<()> {
        run(pg
            .pgcmd("pg_dump")
            .args([
                "-Fc",
                "--no-owner",
                "--no-acl",
                "--lock-wait-timeout=5000",
                "-d",
                &from,
                "-f",
            ])
            .arg(archive.path()))?;
        rdb(&dir.join(&from), &image)?;
        ensure!(
            start.elapsed() < Duration::from_secs(29),
            "Redis snapshot window expired"
        );
        Ok(())
    })();
    let resumed = redis.redis(&["CLIENT", "UNPAUSE"]);
    saved?;
    ensure!(
        resumed? == "OK",
        "Could not resume the private Redis service"
    );
    pg.pg(&format!("CREATE DATABASE {dest} TEMPLATE template0"))?;
    let result = (|| -> Result<()> {
        run(pg
            .pgcmd("pg_restore")
            .args([
                "--single-transaction",
                "--exit-on-error",
                "--no-owner",
                "--no-privileges",
                "-d",
                &dest,
            ])
            .arg(archive.path()))?;
        pg.pg(&format!("ALTER DATABASE {dest} ALLOW_CONNECTIONS false"))?;
        Ok(())
    })();
    if result.is_err() {
        let _ = pg.pg(&format!("DROP DATABASE {dest}"));
        let _ = fs::remove_file(&image);
    }
    result?;
    native.checkpoints.insert(label.to_owned(), key);
    Ok(())
}
pub(crate) fn restore(e: &Engine, native: &mut Native, label: &str) -> Result<()> {
    let template = native
        .checkpoints
        .get(label)
        .context("Missing native checkpoint")?;
    let key = nonce()?;
    let info = provision(e, &key, Some((db_name(template), true)), true)?;
    native.id = key;
    native.endpoints = info;
    Ok(())
}
pub(crate) fn retire(e: &Engine, old: &Native) -> Result<()> {
    let dir = root(e)?.join(db_name(&old.id));
    let cache = Local::open(&dir, false)?;
    if cache.redis(&["PING"]).is_ok() {
        cache.redis(&["SHUTDOWN", "SAVE"])?;
    }
    Ok(())
}
pub fn up(e: &Engine, n: &str, small: bool) -> Result<Value> {
    let _l = e.lock()?;
    let mut f = e.get(n)?;
    let mut native = f.native.take().unwrap_or(Native {
        id: nonce()?,
        ..Default::default()
    });
    let from = if let Some(parent) = &f.parent {
        if native.checkpoints.is_empty() {
            let source = e
                .get(parent)?
                .native
                .context("Start the parent with --native first")?;
            Some((db_name(&source.id), false))
        } else {
            None
        }
    } else {
        None
    };
    let info = provision(e, &native.id, from, small)?;
    native.endpoints = info.clone();
    if native.checkpoints.is_empty() {
        checkpoint(e, &mut native, "initial")?;
    }
    f.native = Some(native);
    e.save(&f)?;
    Ok(info)
}
fn provision(e: &Engine, key: &str, parent: Option<(String, bool)>, small: bool) -> Result<Value> {
    let p = root(e)?;
    let data = p.join("postgres");
    let target = db_name(key);
    ensure!(!data.is_symlink(), "Invalid Postgres data directory");
    let pg = Local::open(&p, true)?;
    if !data.join("PG_VERSION").exists() {
        let mut pw = tempfile::NamedTempFile::new_in(&p)?;
        writeln!(pw, "{}", pg.password)?;
        run(tool("initdb")
            .args([
                "-U",
                "twinfork",
                "--encoding=UTF8",
                "--no-locale",
                "--auth-local=reject",
                "--auth-host=scram-sha-256",
                "--pwfile",
            ])
            .arg(pw.path())
            .arg("-D")
            .arg(&data))?;
        let mut cfg = File::options()
            .append(true)
            .open(data.join("postgresql.conf"))?;
        writeln!(
            cfg,
            "\nlisten_addresses = '127.0.0.1'\nunix_socket_directories = ''\nport = {}\n",
            pg.port
        )?;
    }
    if pg.pg("SELECT 1").is_err() {
        run(tool("pg_ctl")
            .arg("-D")
            .arg(&data)
            .arg("-l")
            .arg(p.join("pg.log"))
            .args(["-w", "start"]))?;
    }
    let version = pg.pg("SHOW server_version_num")?.parse::<u32>()?;
    ensure!(version >= 150000, "Requires PostgreSQL 15 or later");
    let strategy = if small { "WAL_LOG" } else { "FILE_COPY" };
    if pg.pg(&format!(
        "SELECT 1 FROM pg_database WHERE datname='{target}'"
    ))? != "1"
    {
        let template = if let Some(ref from) = parent {
            let source = from.0.clone();
            let mut ready = false;
            for _ in 0..30 {
                if pg.pg(&format!(
                    "SELECT count(*) FROM pg_stat_activity WHERE datname='{source}'"
                ))? == "0"
                {
                    ready = true;
                    break;
                }
                thread::sleep(Duration::from_millis(100));
            }
            ensure!(ready, "Close connections to the template database first");
            source
        } else {
            "template0".to_owned()
        };
        pg.pg(&format!(
            "CREATE DATABASE {target} TEMPLATE {template} STRATEGY = {strategy}"
        ))?;
    }
    let dir = p.join(&target);
    ensure!(!dir.is_symlink(), "Invalid Redis path");
    fs::create_dir_all(&dir)?;
    let redis = Local::open(&dir, true)?;
    if redis.redis(&["PING"]).is_err() {
        if !dir.join("dump.rdb").exists() {
            if let Some((from, sealed)) = parent {
                if sealed {
                    fs::copy(p.join(format!("{from}.rdb")), dir.join("dump.rdb"))?;
                } else {
                    rdb(&p.join(from), &dir.join("dump.rdb"))?;
                }
            }
        }
        atomic(&dir.join("redis.conf"),format!("bind 127.0.0.1\nport {}\nrequirepass {}\ndaemonize yes\npidfile redis.pid\nlogfile redis.log\n",redis.port,redis.password).as_bytes())?;
        run(tool("redis-server").current_dir(&dir).arg("redis.conf"))?;
        for _ in 0..100 {
            if redis.redis(&["PING"]).is_ok() {
                break;
            }
            thread::sleep(Duration::from_millis(25));
        }
    }
    let schema = run(pg.pgcmd("pg_dump").args([
        "--schema-only",
        "--no-owner",
        "--no-privileges",
        "-d",
        &target,
    ]))?;
    let stable = schema
        .lines()
        .filter(|l| !l.starts_with('\\') && !l.starts_with("--"))
        .collect::<Vec<_>>()
        .join("\n");
    Ok(
        json!({"host":"127.0.0.1","postgres":{"connection_file":p.join("connection.json"),"port":pg.port,"database":target,"user":"twinfork","version":version,"strategy":strategy,"schema_hash":digest(stable)},"redis":{"connection_file":dir.join("connection.json"),"port":redis.port,"health":redis.redis(&["PING"])?}}),
    )
}
pub fn down(e: &Engine) -> Result<Value> {
    let _l = e.lock()?;
    let p = root(e)?;
    let data = p.join("postgres");
    let mut count = 0;
    for d in fs::read_dir(&p)? {
        let path = d?.path();
        if path.is_dir()
            && !path.is_symlink()
            && path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("tf_")
        {
            let r = Local::open(&path, false)?;
            if r.redis(&["PING"]).is_ok() {
                r.redis(&["SHUTDOWN", "SAVE"])?;
                count += 1;
            }
        }
    }
    if data.join("postmaster.pid").is_file() {
        run(tool("pg_ctl")
            .arg("-D")
            .arg(&data)
            .args(["-w", "stop", "-m", "fast"]))?;
    }
    Ok(json!({"stopped_redis":count,"postgres":"stopped"}))
}
