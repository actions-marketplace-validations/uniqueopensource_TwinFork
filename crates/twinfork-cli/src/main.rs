use anyhow::{bail, ensure, Context, Result};
use clap::{Args, Parser, Subcommand};
use serde_json::{json, Value};
use std::{path::PathBuf, process::ExitCode};
use twinfork_core::{proxy, services, *};
#[derive(Parser)]
#[command(
    name = "twinfork",
    version,
    about = "Branch, compare and replay local test environments",
    after_help = "Start with twinfork init, twinfork up, then twinfork fork change."
)]
struct Cli {
    #[arg(long, global = true)]
    json: bool,
    #[arg(short, long, global = true)]
    verbose: bool,
    #[arg(short, long, global = true)]
    quiet: bool,
    #[arg(short = 'C', long, default_value = ".", global = true)]
    root: PathBuf,
    #[command(subcommand)]
    command: Action,
}
#[derive(Args)]
struct Start {
    /// Skip the loopback HTTP listener
    #[arg(long)]
    offline: bool,
    /// Serve localhost over TLS using an ephemeral CA
    #[arg(long, conflicts_with = "offline")]
    https: bool,
    /// POST signed synthetic events to 127.0.0.1 at this port, path /webhook
    #[arg(long, conflicts_with = "offline")]
    webhook_port: Option<u16>,
    /// Also provision dedicated PostgreSQL and Redis services
    #[arg(long)]
    native: bool,
    /// Use WAL_LOG instead of FILE_COPY
    #[arg(long, requires = "native")]
    small: bool,
    /// Read a Git tree instead of the current files
    #[arg(long = "ref")]
    revision: Option<String>,
}
#[derive(Args, Default)]
struct FaultArgs {
    #[arg(long)]
    inject_latency: Option<u64>,
    #[arg(long)]
    drop_webhook: bool,
    #[arg(long)]
    fail_http: Option<String>,
    #[arg(long)]
    db_deadlock: bool,
    #[arg(long, allow_hyphen_values = true)]
    clock_skew: Option<String>,
}
impl FaultArgs {
    fn parse(&self) -> Result<Option<Faults>> {
        if self.inject_latency.is_none()
            && !self.drop_webhook
            && self.fail_http.is_none()
            && !self.db_deadlock
            && self.clock_skew.is_none()
        {
            return Ok(None);
        }
        let raw = self.clock_skew.as_deref().unwrap_or("0ms");
        let (v, m) = [
            ("ms", 1),
            ("s", 1000),
            ("m", 60000),
            ("h", 3600000),
            ("d", 86400000),
        ]
        .into_iter()
        .find_map(|(suffix, m)| raw.strip_suffix(suffix).map(|s| (s, m)))
        .context("Clock skew needs ms, s, m, h or d")?;
        let f = Faults {
            latency_ms: self.inject_latency.unwrap_or(0),
            drop_webhook: self.drop_webhook,
            fail_http: self.fail_http.clone(),
            db_deadlock: self.db_deadlock,
            skew_ms: v.parse::<i64>()?.checked_mul(m).context("Skew too large")?,
        };
        f.validate()?;
        Ok(Some(f))
    }
}
#[derive(Subcommand)]
enum Action {
    /// Discover stack files and write configuration without reading .env values
    Init,
    /// Snapshot the workspace into base. Re-running restarts its services
    Up {
        #[arg(default_value = "base")]
        name: String,
        #[command(flatten)]
        start: Start,
    },
    /// Stop one or all fixture listeners and optionally the private DB services
    Down {
        name: Option<String>,
        #[arg(long)]
        native: bool,
    },
    /// Branch from a snapshot. --worktree replaces source with the current workspace
    Fork {
        name: String,
        #[arg(long, default_value = "base")]
        from: String,
        #[arg(long)]
        ephemeral: bool,
        #[arg(long)]
        worktree: bool,
        #[command(flatten)]
        start: Start,
    },
    /// Show all fork pointers
    Ls,
    /// Show service endpoints, checkpoints, queue offsets and taint
    Status { name: Option<String> },
    /// Save the current state under a new label
    Checkpoint { name: String, label: String },
    /// Fast-forward a parent if it has not changed
    Merge { name: String },
    /// Restore an immutable checkpoint
    Reset {
        name: String,
        #[arg(long, default_value = "initial")]
        checkpoint: String,
    },
    /// Remove a non-base fork
    Discard { name: String },
    /// Mark and sweep orphaned objects
    Gc {
        #[arg(long)]
        ephemeral: bool,
    },
    /// Execute a command with no network in a disposable checkout
    Exec {
        name: String,
        #[arg(long)]
        deterministic: bool,
        #[arg(last = true, required = true)]
        argv: Vec<String>,
    },
    /// Execute a scenario, optionally saving its successful state
    Run {
        name: String,
        #[arg(long)]
        commit: bool,
        #[command(flatten)]
        fault: FaultArgs,
    },
    /// Compare two immutable environments
    Diff {
        base: String,
        head: String,
        #[command(flatten)]
        fault: FaultArgs,
    },
    /// Check prior queries against new migrations and evaluate invariants
    Verify {
        name: String,
        #[arg(long)]
        base: Option<String>,
        #[command(flatten)]
        fault: FaultArgs,
    },
    /// Export recorded traces and local reports for a read-only browser workspace
    Review,
    /// Replay a gzip JSON trace and compare its fingerprint
    Replay { bundle: PathBuf },
    /// Minimize the first reproducible scenario failure with ddmin
    Shrink {
        bundle: PathBuf,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Mark a fork tainted. Reset cannot clear taint
    Taint { name: String },
    /// Configure faults for future scenarios. Omit all flags to clear
    Inject {
        name: String,
        #[command(flatten)]
        fault: FaultArgs,
    },
    /// Check the kernel sandbox and local dependencies
    Doctor,
    /// Begin a scrubbed HTTP recording or write the finished .twin
    Record {
        name: String,
        #[arg(long)]
        finish: bool,
    },
    /// Launch a trusted host test client with scoped loopback CA variables (outside the sandbox)
    Client {
        name: String,
        #[arg(last = true, required = true)]
        argv: Vec<String>,
    },
    /// Allocate or locate a managed KRaft or Redpanda data directory
    Broker { name: String, kind: String },
    /// Register private, online single-node topics and consumer groups
    LiveBroker {
        name: String,
        kind: String,
        #[arg(long)]
        port: u16,
        #[arg(long = "topic", required = true, value_delimiter = ',')]
        topics: Vec<String>,
        #[arg(long = "group", value_delimiter = ',')]
        groups: Vec<String>,
    },
    /// Inspect packages against an offline approval snapshot
    Guard {
        registry: PathBuf,
        #[arg(required = true)]
        packages: Vec<String>,
    },
    /// Compile fixture routes, schemas and examples from OpenAPI JSON or YAML
    Openapi { spec: PathBuf },
    /// Serve MCP over stdin/stdout, or loopback HTTP with TWINFORK_MCP_TOKEN
    Mcp {
        #[arg(long)]
        http: Option<u16>,
        #[arg(long)]
        origin: Option<String>,
        #[arg(long)]
        allow_exec: bool,
    },
    #[command(hide = true)]
    Serve {
        name: String,
        generation: String,
        #[arg(long)]
        https: bool,
        #[arg(long)]
        webhook_port: Option<u16>,
    },
}
fn ready(e: &Engine, n: &str, s: &Start) -> Result<Value> {
    let mut v = if s.offline {
        e.describe(n)?
    } else {
        proxy::start(e, n, s.https, s.webhook_port)?
    };
    if s.native {
        v["native"] = services::up(e, n, s.small)?;
    }
    Ok(v)
}
fn run(cli: &Cli) -> Result<Value> {
    let root = &cli.root;
    match &cli.command {
        Action::Init => return Engine::init(root),
        Action::Doctor => return doctor(root),
        Action::Replay { bundle } => return Bundle::read(bundle)?.replay(),
        Action::Shrink { bundle, output } => {
            let path = output
                .clone()
                .unwrap_or_else(|| bundle.with_extension("min.twin"));
            ensure!(path != *bundle, "Specify a different output file");
            return Bundle::read(bundle)?.shrink(&path);
        }
        Action::Guard { registry, packages } => {
            return check_packages(
                &serde_json::from_slice(&bounded(registry, LIMIT)?)?,
                packages,
            )
        }
        Action::Openapi { spec } => {
            return Ok(json!({"routes":routes(&openapi::document(&bounded(spec,LIMIT)?)?)?}))
        }
        _ => {}
    }
    let e = Engine::open(root)?;
    match &cli.command {
        Action::Up { name, start } => {
            if name == "base" && !e.names()?.iter().any(|n| n == "base") {
                e.create("base", None, false, start.revision.as_deref(), false)?;
            } else if start.revision.is_some() {
                bail!("base already exists. Use fork --ref for a new revision");
            }
            ready(&e, name, start)
        }
        Action::Fork {
            name,
            from,
            ephemeral,
            worktree,
            start,
        } => {
            ensure!(
                !*worktree || start.revision.is_none(),
                "Choose --ref or --worktree"
            );
            e.create(
                name,
                Some(from),
                *ephemeral,
                start.revision.as_deref(),
                *worktree,
            )?;
            ready(&e, name, start)
        }
        Action::Down { name, native } => {
            let mut out = proxy::stop(&e, name.as_deref())?;
            if *native {
                out["native"] = services::down(&e)?;
            }
            Ok(out)
        }
        Action::Serve {
            name,
            generation,
            https,
            webhook_port,
        } => {
            proxy::serve(&e, name, generation, *https, *webhook_port)?;
            Ok(Value::Null)
        }
        Action::Ls | Action::Status { name: None } => e.list(),
        Action::Status { name: Some(n) } => {
            let _l = e.lock()?;
            e.describe(n)
        }
        Action::Record { name, finish } => e.record(name, *finish),
        Action::Client { name, argv } => tls::client(&e, name, argv),
        Action::LiveBroker {
            name,
            kind,
            port,
            topics,
            groups,
        } => live::register(&e, name, kind, *port, topics, groups),
        Action::Broker { name, kind } => broker::provision(&e, name, kind),
        Action::Review => {
            let _l = e.lock()?;
            let mut forks = vec![];
            let mut reports = json!({});
            let mut replay = json!({});
            for name in e.names()? {
                let mut status = e.describe(&name)?;
                if let Some(o) = status.as_object_mut() {
                    for k in [
                        "native",
                        "broker_directories",
                        "volumes",
                        "generation",
                        "port",
                        "origin",
                        "current",
                    ] {
                        o.remove(k);
                    }
                }
                forks.push(status);
                for id in [name.clone(), format!("diff-{name}")] {
                    let p = e.report_path(&id)?;
                    if p.is_file() {
                        let mut v: Value = serde_json::from_slice(&bounded(&p, LIMIT)?)?;
                        v.as_object_mut().context("Bad report")?.remove("bundle");
                        reports[id] = v;
                    }
                }
                let path = e.bundle(&name)?;
                if path.is_file() {
                    let v = Bundle::read(&path)?.replay()?;
                    ensure!(v["matched"] == true, "Replay diverged for {name}");
                    replay[format!("{name}.twin")] = v;
                }
            }
            let v = json!({"format":"twinfork/review/1","forks":forks,"reports":reports,"replays":replay});
            ensure!(
                serde_json::to_vec(&v)?.len() <= LIMIT,
                "Review exceeds 32 MiB"
            );
            Ok(v)
        }
        Action::Checkpoint { name, label } => e.checkpoint(name, label),
        Action::Merge { name } => e.merge(name),
        Action::Reset { name, checkpoint } => e.reset(name, checkpoint),
        Action::Discard { name } => e.discard(name),
        Action::Gc { ephemeral } => e.gc(*ephemeral),
        Action::Exec {
            name,
            argv,
            deterministic,
        } => exec(&e, name, argv, *deterministic),
        Action::Run {
            name,
            commit,
            fault,
        } => e.evaluate(name, None, false, *commit, fault.parse()?.as_ref()),
        Action::Diff { base, head, fault } => e.diff(base, head, fault.parse()?.as_ref()),
        Action::Verify { name, base, fault } => {
            e.evaluate(name, base.as_deref(), true, false, fault.parse()?.as_ref())
        }
        Action::Taint { name } => e.taint(name),
        Action::Inject { name, fault } => e.fault(name, fault.parse()?.unwrap_or_default()),
        Action::Mcp {
            http,
            origin,
            allow_exec,
        } => {
            twinfork_mcp::serve(e, *http, origin.as_deref(), *allow_exec)?;
            Ok(Value::Null)
        }
        _ => unreachable!(),
    }
}
fn show(v: &Value, verbose: bool) {
    if verbose {
        println!("{}", serde_json::to_string_pretty(v).unwrap());
        return;
    }
    if let Some(forks) = v["forks"].as_array() {
        println!(
            "{:<20} {:<14} {:>8} {:>11}  ENDPOINT",
            "FORK", "PARENT", "FILES", "DELTA (B)"
        );
        for f in forks {
            println!(
                "{:<20} {:<14} {:>8} {:>11}  {}",
                f["name"].as_str().unwrap_or("-"),
                f["parent"].as_str().unwrap_or("-"),
                f["files"],
                f["delta_bytes"],
                f["services"]["http"].as_str().unwrap_or("offline")
            );
        }
    } else if v.get("stdout").is_some() {
        print!("{}", v["stdout"].as_str().unwrap_or(""));
        eprint!("{}", v["stderr"].as_str().unwrap_or(""));
    } else if let Some(issues) = v["findings"].as_array() {
        println!(
            "TwinFork  {}   {} findings   {} changes   {} events",
            if v["matched"] == true {
                "REPRODUCED"
            } else if v["ok"] == true {
                "PASS"
            } else {
                "FAIL"
            },
            issues.len(),
            v["changes"].as_array().map_or(0, Vec::len),
            v["events"]
                .as_array()
                .or_else(|| v["after"].as_array())
                .map_or(0, Vec::len)
        );
        for i in issues
            .iter()
            .chain(v["baseline_findings"].as_array().into_iter().flatten())
        {
            println!(
                "  {}:{}   {}  {}",
                i["file"].as_str().unwrap_or("-"),
                i["line"],
                i["code"].as_str().unwrap_or("guard"),
                i["message"].as_str().unwrap_or(&i.to_string())
            );
        }
        if let Some(w) = v["warning"].as_str() {
            println!("  {w}");
        }
        if let Some(p) = v["bundle"].as_str() {
            println!("  Replay   {p}");
        }
    } else {
        println!("{}", serde_json::to_string_pretty(v).unwrap());
    }
}
fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(v) => v,
        Err(err) => {
            if err.use_stderr() && std::env::args().any(|s| s == "--json") {
                println!("{}", json!({"ok":false,"error":err.to_string()}));
                return ExitCode::from(2);
            }
            err.exit()
        }
    };
    let rpc = matches!(cli.command, Action::Mcp { .. });
    match run(&cli) {
        Ok(v) => {
            if !v.is_null() && !rpc {
                if cli.json {
                    println!("{v}");
                } else if !cli.quiet {
                    show(&v, cli.verbose);
                }
            }
            if v["ok"] == false {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            }
        }
        Err(e) => {
            if cli.json && !rpc {
                println!("{}", json!({"ok":false,"error":format!("{e:#}")}));
            } else {
                eprintln!("TwinFork  {e:#}");
            }
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn duration_units_preserve_sign_and_check_overflow() {
        for (text, expected) in [("-2s", -2000), ("50ms", 50), ("2d", 172800000)] {
            let args = FaultArgs {
                clock_skew: Some(text.into()),
                ..Default::default()
            };
            assert_eq!(args.parse().unwrap().unwrap().skew_ms, expected);
        }
        for text in ["60", "1y", "9223372036854775807d"] {
            assert!(FaultArgs {
                clock_skew: Some(text.into()),
                ..Default::default()
            }
            .parse()
            .is_err());
        }
    }

    #[test]
    fn global_flags_do_not_consume_the_childs_flags() {
        let cli = Cli::try_parse_from([
            "twinfork",
            "--json",
            "exec",
            "candidate",
            "--",
            "program",
            "--verbose",
            "--quiet",
        ])
        .unwrap();
        assert!(!cli.quiet && !cli.verbose && cli.json);
        let Action::Exec { argv, .. } = cli.command else {
            panic!("wrong command")
        };
        assert_eq!(argv, ["program", "--verbose", "--quiet"]);
    }
}
