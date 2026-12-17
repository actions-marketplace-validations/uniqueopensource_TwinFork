use super::*;
#[cfg(target_os = "linux")]
use std::os::fd::AsRawFd;
use std::{
    os::unix::fs::PermissionsExt,
    process::Stdio,
    thread,
    time::{Duration, Instant},
};

fn clone_file(source: &Path, to: &Path) -> Result<&'static str> {
    ensure!(
        source.symlink_metadata()?.is_file(),
        "Only regular files can be cloned"
    );
    ensure!(
        !to.try_exists()? && !to.is_symlink(),
        "Refusing to overwrite an existing destination"
    );
    #[cfg(target_os = "linux")]
    {
        let f = File::open(source)?;
        let d = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(to)?;
        // FICLONE creates an independent writable inode. Hard links would corrupt the store.
        if unsafe { libc::ioctl(d.as_raw_fd(), 0x40049409_u64 as _, f.as_raw_fd()) } == 0 {
            return Ok("FICLONE");
        }
        let e = std::io::Error::last_os_error();
        if e.raw_os_error() == Some(libc::ENOSPC) {
            bail!("No space for file clone. Run twinfork gc");
        }
    }
    #[cfg(target_os = "macos")]
    {
        use std::{ffi::CString, os::unix::ffi::OsStrExt};
        let src = CString::new(source.as_os_str().as_bytes())?;
        let dst = CString::new(to.as_os_str().as_bytes())?;
        if unsafe { libc::clonefile(src.as_ptr(), dst.as_ptr(), 0) } == 0 {
            return Ok("clonefile");
        }
        let err = std::io::Error::last_os_error();
        match err.raw_os_error() {
            Some(libc::ENOSPC) => bail!("No space for APFS clone. Run twinfork gc"),
            Some(libc::EXDEV | libc::ENOTSUP) => {}
            _ => return Err(err.into()),
        }
    }
    if let Err(err) = fs::copy(source, to) {
        let _ = fs::remove_file(to);
        if err.raw_os_error() == Some(libc::ENOSPC) {
            bail!("No space while copying a fork file. Run twinfork gc");
        }
        return Err(err.into());
    }
    Ok("copy")
}
fn materialize(e: &Engine, s: &Snapshot, dir: &Path) -> Result<()> {
    for (path, entry) in e.tree(s)? {
        ensure!(
            !excluded(&path)
                && Path::new(&path)
                    .components()
                    .all(|c| matches!(c, std::path::Component::Normal(_))),
            "Invalid stored path"
        );
        let to = dir.join(&path);
        fs::create_dir_all(to.parent().unwrap())?;
        let src = e.object(&entry.hash)?;
        ensure!(!src.is_symlink() && src.is_file(), "Missing object");
        clone_file(&src, &to)?;
        fs::set_permissions(
            to,
            fs::Permissions::from_mode(if entry.executable { 0o700 } else { 0o600 }),
        )?;
    }
    Ok(())
}
fn check_write(dir: &Path) -> Result<()> {
    for d in fs::read_dir(dir)? {
        let d = d?;
        let file = d.file_name().to_string_lossy().to_string();
        let t = d.file_type()?;
        ensure!(!t.is_symlink(), "Symlinks cannot be committed");
        ensure!(
            !excluded(&file)
                || matches!(file.as_str(), "__pycache__" | "node_modules" | "target")
                || file.ends_with("-wal")
                || file.ends_with("-shm"),
            "Blocked restricted write {file}"
        );
        if t.is_dir() {
            check_write(&d.path())?;
        } else {
            ensure!(t.is_file(), "Unsupported special file");
        }
    }
    Ok(())
}
pub fn check_packages(registry: &Value, packages: &[String]) -> Result<Value> {
    let mut issues = vec![];
    let map = registry
        .as_object()
        .context("Expected package → metadata map")?;
    for name in packages {
        if let Some(entry) = map.get(name) {
            if entry["age_days"].as_u64().unwrap_or(0) < 7 {
                issues.push(json!({"package":name,"reason":"new or unknown age"}));
            }
            if entry["approved"] != true {
                issues.push(json!({"package":name,"reason":"unapproved"}));
            }
        } else {
            let similar: Vec<_> = map
                .keys()
                .filter(|s| distance_one(s, name))
                .take(5)
                .collect();
            issues.push(
                json!({"package":name,"reason":"missing from registry snapshot","similar":similar}),
            );
        }
    }
    Ok(json!({"ok":issues.is_empty(),"findings":issues}))
}
fn distance_one(a: &str, b: &str) -> bool {
    let (a, b) = if a.len() <= b.len() {
        (a.as_bytes(), b.as_bytes())
    } else {
        (b.as_bytes(), a.as_bytes())
    };
    if b.len() - a.len() > 1 {
        return false;
    }
    let i = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    i == a.len()
        || if a.len() == b.len() {
            a[i + 1..] == b[i + 1..]
                || (i + 1 < a.len()
                    && a[i] == b[i + 1]
                    && a[i + 1] == b[i]
                    && a[i + 2..] == b[i + 2..])
        } else {
            a[i..] == b[i + 1..]
        }
}
#[cfg(target_os = "linux")]
fn filter() -> Result<File> {
    use std::io::{Seek, SeekFrom};
    let arch = match std::env::consts::ARCH {
        "x86_64" => 0xc000003e,
        "aarch64" => 0xc00000b7,
        _ => bail!("Unsupported seccomp architecture"),
    };
    let mut bytes = vec![];
    let mut emit = |code: u16, jt: u8, jf: u8, k: u32| {
        bytes.extend(code.to_ne_bytes());
        bytes.extend([jt, jf]);
        bytes.extend(k.to_ne_bytes());
    };
    // Verify ABI, then deny networking, mount, tracing, keyrings and asynchronous kernel I/O.
    emit(0x20, 0, 0, 4);
    emit(0x15, 1, 0, arch);
    emit(0x06, 0, 0, 0x80000000);
    emit(0x20, 0, 0, 0);
    emit(0x35, 0, 1, 0x40000000);
    emit(0x06, 0, 0, 0x80000000);
    for nr in [
        libc::SYS_socket,
        libc::SYS_connect,
        libc::SYS_bind,
        libc::SYS_listen,
        libc::SYS_accept,
        libc::SYS_accept4,
        libc::SYS_ptrace,
        libc::SYS_mount,
        libc::SYS_umount2,
        libc::SYS_setns,
        libc::SYS_unshare,
        libc::SYS_bpf,
        libc::SYS_perf_event_open,
        libc::SYS_keyctl,
        libc::SYS_add_key,
        libc::SYS_request_key,
        libc::SYS_io_uring_setup,
        libc::SYS_process_vm_writev,
        libc::SYS_process_vm_readv,
        libc::SYS_userfaultfd,
        libc::SYS_open_by_handle_at,
    ] {
        emit(0x15, 0, 1, nr as u32);
        emit(0x06, 0, 0, 0x00050000 | libc::EPERM as u32);
    }
    emit(0x06, 0, 0, 0x7fff0000);
    let mut file = tempfile::tempfile()?;
    file.write_all(&bytes)?;
    file.seek(SeekFrom::Start(0))?;
    Ok(file)
}
// Read just the ELF header and program table. A static executable has no
// interpreter segment. Go also calls the vDSO independently of libc.
#[cfg(target_os = "linux")]
fn needs_translation(path: &Path) -> Result<bool> {
    use std::os::unix::fs::FileExt;
    let file = File::open(path)?;
    let mut h = [0u8; 64];
    if file.read_at(&mut h, 0)? < h.len() || !h.starts_with(b"\x7fELF") {
        return Ok(false);
    }
    ensure!(
        h[4] == 2 && h[5] == 1,
        "Deterministic exec expects a native little-endian 64-bit ELF binary"
    );
    let start = u64::from_le_bytes(h[32..40].try_into()?);
    let size = u16::from_le_bytes(h[54..56].try_into()?) as u64;
    let count = u16::from_le_bytes(h[56..58].try_into()?);
    ensure!(size >= 56 && count <= 512, "Invalid program headers");
    let mut dynamic = false;
    for i in 0..count {
        let mut entry = [0u8; 56];
        file.read_exact_at(
            &mut entry,
            start
                .checked_add(u64::from(i) * size)
                .context("ELF overflow")?,
        )?;
        match u32::from_le_bytes(entry[..4].try_into()?) {
            3 => dynamic = true,
            4 => {
                let off = u64::from_le_bytes(entry[8..16].try_into()?);
                let len = u64::from_le_bytes(entry[32..40].try_into()?).min(4096) as usize;
                let mut note = vec![0; len];
                file.read_exact_at(&mut note, off)?;
                if note.windows(4).any(|n| n == b"Go\0\0") {
                    return Ok(true);
                }
            }
            _ => (),
        }
    }
    Ok(!dynamic)
}
#[cfg(target_os = "linux")]
fn runner(cmd: &mut Command, work: &Path, program: &str) -> Result<bool> {
    let bin = Path::new(program);
    let path = if bin.is_absolute() {
        if let Ok(part) = bin.strip_prefix("/work") {
            work.join(part)
        } else if bin.starts_with("/usr") || bin.starts_with("/bin") {
            bin.to_owned()
        } else {
            bail!("Deterministic executables must be in the workspace or /usr")
        }
    } else if program.contains('/') {
        work.join(bin)
    } else {
        Path::new("/usr/bin").join(bin)
    };
    ensure!(
        !path
            .components()
            .any(|c| c == std::path::Component::ParentDir),
        "Invalid executable location"
    );
    if !needs_translation(&path)? {
        return Ok(false);
    }
    let arch = std::env::consts::ARCH;
    let root = std::env::var_os("TWINFORK_QEMU_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/usr"));
    let emulator = root.join(format!("bin/qemu-{arch}"));
    ensure!(emulator.is_file()&&!needs_translation(&emulator)?,"Static or Go workload needs a dynamically linked qemu-{arch} from qemu-user, plus Linux seccomp user notification");
    cmd.arg("--ro-bind").arg(emulator).arg("/twinfork-qemu");
    if root != Path::new("/usr") {
        // Only mount the two emulator dependencies when using a private installation.
        let lib = root.join(format!("lib/{arch}-linux-gnu"));
        for name in ["libcapstone.so.4", "liburing.so.2"] {
            let so = lib.join(name);
            if so.is_file() {
                cmd.arg("--ro-bind")
                    .arg(so)
                    .arg(format!("/twinfork-libs/{name}"));
            }
        }
        cmd.args(["--setenv", "LD_LIBRARY_PATH", "/twinfork-libs"]);
    }
    cmd.args(["--setenv", "TWINFORK_STATIC", "1"]);
    Ok(true)
}
#[cfg(target_os = "linux")]
fn isolate(
    work: &Path,
    shim: &Path,
    argv: &[String],
    vars: &[(String, String)],
    deterministic: bool,
) -> Result<Command> {
    use std::os::unix::process::CommandExt;
    let sec = filter()?;
    let fd = sec.as_raw_fd();
    let mut cmd = Command::new("/usr/bin/bwrap");
    cmd.env_clear()
        .args([
            "--die-with-parent",
            "--new-session",
            "--unshare-user",
            "--unshare-pid",
            "--unshare-uts",
            "--unshare-ipc",
            "--disable-userns",
            "--cap-drop",
            "ALL",
            "--seccomp",
            &fd.to_string(),
            "--ro-bind",
            "/usr",
            "/usr",
            "--symlink",
            "usr/bin",
            "/bin",
            "--symlink",
            "usr/lib",
            "/lib",
            "--symlink",
            "usr/lib64",
            "/lib64",
            "--proc",
            "/proc",
            "--dev",
            "/dev",
            "--tmpfs",
            "/tmp",
            "--tmpfs",
            "/tmp/home",
            "--remount-ro",
            "/tmp/home",
            "--bind",
        ])
        .arg(work)
        .args(["/work", "--chdir", "/work"]);
    if deterministic {
        let rng = shim.with_extension("rng");
        let mut bytes = vec![0u8; 2 * 1024 * 1024];
        let seed = &vars
            .iter()
            .find(|(k, _)| k == "TWINFORK_SEED")
            .context("Missing seed")?
            .1;
        let mut stream = openssl::symm::Crypter::new(
            openssl::symm::Cipher::aes_256_ctr(),
            openssl::symm::Mode::Encrypt,
            &Sha256::digest(seed.as_bytes()),
            Some(&[0; 16]),
        )?;
        let input = vec![0u8; bytes.len()];
        let n = stream.update(&input, &mut bytes)?;
        fs::write(&rng, &bytes[..n])?;
        cmd.arg("--ro-bind").arg(rng).arg("/dev/urandom");
        cmd.arg("--ro-bind")
            .arg(shim)
            .args(["/clock.so", "--setenv", "LD_PRELOAD", "/clock.so"]);
    }
    for (k, v) in vars {
        cmd.args(["--setenv", k, v]);
    }
    let translate = deterministic && runner(&mut cmd, work, &argv[0])?;
    cmd.arg("--");
    if translate {
        cmd.args([
            "/twinfork-qemu",
            "-U",
            "LD_PRELOAD",
            "-U",
            "LD_LIBRARY_PATH",
            "-U",
            "TWINFORK_STATIC",
        ]);
        if !argv[0].contains('/') {
            cmd.arg(format!("/usr/bin/{}", argv[0])).args(&argv[1..]);
        } else {
            cmd.args(argv);
        }
    } else {
        cmd.args(argv);
    }
    // Only the child inherits the anonymous filter FD.
    unsafe {
        cmd.pre_exec(move || {
            if libc::fcntl(sec.as_raw_fd(), libc::F_SETFD, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            let lim = libc::rlimit {
                rlim_cur: 64 * 1024 * 1024,
                rlim_max: 64 * 1024 * 1024,
            };
            if libc::setrlimit(libc::RLIMIT_FSIZE, &lim) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    Ok(cmd)
}
#[cfg(target_os = "macos")]
fn isolate(
    work: &Path,
    shim: &Path,
    argv: &[String],
    vars: &[(String, String)],
    deterministic: bool,
) -> Result<Command> {
    let mut cmd = Command::new("/usr/bin/sandbox-exec");
    let home = shim.with_extension("home");
    fs::create_dir(&home)?;
    let profile = r#"
        (version 1)
        (deny default)
        (allow process-exec process-fork sysctl-read)
        (allow process-info* signal (target same-sandbox))
        (allow file-read-metadata)
        (allow file-read-data (literal "/"))
        (allow file-read* file-write-data (literal "/dev/null"))
        (allow file-read* (literal "/dev/zero") (literal "/dev/random") (literal "/dev/urandom"))
        (allow mach-lookup (global-name "com.apple.system.opendirectoryd.libinfo"))
        (allow sysctl-write (sysctl-name "kern.grade_cputype"))
        (allow file-read* file-map-executable
            (subpath "/private/preboot/Cryptexes") (subpath "/private/var/db/dyld")
            (subpath "/System/Volumes/Preboot") (subpath "/private/var/db/timezone"))
        (allow file-read* file-map-executable
            (subpath "/System") (subpath "/usr") (subpath "/bin")
            (subpath "/Library/Apple") (literal (param "SHIM")))
        (allow file-read* (subpath (param "TFHOME")))
        (allow file-read* file-write* file-map-executable (subpath (param "WORK")))
        (deny network*)
    "#;
    cmd.env_clear().current_dir(work);
    for (name, path) in [("WORK", work), ("TFHOME", home.as_path()), ("SHIM", shim)] {
        cmd.arg("-D")
            .arg(format!("{name}={}", path.canonicalize()?.display()));
    }
    cmd.args(["-p", profile]);
    if deterministic {
        // sandbox-exec is a protected platform executable. Pass DYLD settings to
        // the child through env's argv after Seatbelt has installed the profile.
        cmd.arg("/usr/bin/env")
            .arg(format!("DYLD_INSERT_LIBRARIES={}", shim.display()));
    }
    cmd.args(argv);
    for (k, v) in vars {
        cmd.env(k, v);
    }
    cmd.env("HOME", home).env("TMPDIR", work);
    Ok(cmd)
}
fn output(mut input: impl Read) -> String {
    let mut b = vec![];
    let _ = input.by_ref().take(1_048_576).read_to_end(&mut b);
    let _ = std::io::copy(&mut input, &mut std::io::sink());
    String::from_utf8_lossy(&b).into()
}
pub fn exec(e: &Engine, n: &str, argv: &[String], deterministic: bool) -> Result<Value> {
    ensure!(!argv.is_empty(), "Pass a command after --");
    let cmd = Path::new(&argv[0])
        .file_name()
        .context("Invalid executable")?
        .to_string_lossy();
    if matches!(
        cmd.as_ref(),
        "pip" | "pip3" | "npm" | "npx" | "pnpm" | "yarn" | "cargo" | "python" | "python3"
    ) && argv
        .iter()
        .any(|s| matches!(s.as_str(), "i" | "install" | "add" | "ci" | "exec"))
    {
        bail!("Online installs denied. Check an offline registry snapshot with twinfork guard and vendor dependencies.");
    }
    let temp = tempfile::tempdir_in(e.data.join("run"))?;
    let work = temp.path().join("work");
    fs::create_dir(&work)?;
    let (mut f, mut s) = {
        let _l = e.lock()?;
        let f = e.get(n)?;
        let s = e.snapshot(&f)?;
        materialize(e, &s, &work)?;
        (f, s)
    };
    let shim = temp.path().join("clock");
    fs::write(&shim, twinfork_shim::LIBRARY)?;
    let lease = lease::Lease::issue(e, &f)?;
    let vars = vec![
        ("HOME".into(), "/tmp/home".into()),
        ("PATH".into(), "/usr/bin:/bin".into()),
        ("LANG".into(), "C".into()),
        ("TZ".into(), "UTC".into()),
        ("TWINFORK_NAME".into(), n.into()),
        ("PYTHONHASHSEED".into(), (e.config.seed as u32).to_string()),
        ("TWINFORK_SCHEDULE_SEED".into(), e.config.seed.to_string()),
        ("TWINFORK_SEED".into(), e.config.seed.to_string()),
        (
            "TWINFORK_EPOCH_MS".into(),
            e.config
                .epoch_ms
                .saturating_add(s.faults.skew_ms)
                .to_string(),
        ),
        ("TWINFORK_TOKEN".into(), lease.token.clone()),
        ("TWINFORK_EXPIRES_AT".into(), lease.expires.to_string()),
        ("TWINFORK_NETWORK_OUT".into(), "0".into()),
    ];
    let mut child = isolate(&work, &shim, argv, &vars, deterministic)?
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::null())
        .spawn()
        .context("No kernel sandbox available. Install bubblewrap or enable Seatbelt")?;
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let a = thread::spawn(move || output(stdout));
    let b = thread::spawn(move || output(stderr));
    let now = Instant::now();
    let status = loop {
        if let Some(code) = child.try_wait()? {
            break code;
        }
        if now.elapsed() > Duration::from_secs(e.config.timeout_secs) {
            let _ = child.kill();
            child.wait()?;
            bail!("Sandbox timeout. Changes discarded");
        }
        thread::sleep(Duration::from_millis(10));
    };
    let clean = |s: String| runtime::redact(&s.replace(&lease.token, "[expired]"));
    let out = clean(a.join().unwrap_or_default());
    let err = clean(b.join().unwrap_or_default());
    if status.success() {
        check_write(&work)?;
        let _l = e.lock()?;
        let live = e.get(n)?;
        ensure!(
            live.current == f.current && live.generation == f.generation,
            "Fork changed during exec. Retry the command"
        );
        f = live;
        s.tree = e.scan(&work)?;
        e.commit(&mut f, &s)?;
    }
    Ok(
        json!({"ok":status.success(),"exit_code":status.code(),"process_status":status.to_string(),"stdout":out,"stderr":err,"committed":status.success(),"network_out":false}),
    )
}
pub fn doctor(root: &Path) -> Result<Value> {
    let tmp = tempfile::tempdir_in(root)?;
    let a = tmp.path().join("a");
    fs::write(&a, "probe")?;
    let b = tmp.path().join("b");
    let mode = clone_file(&a, &b)?;
    let read = |path: &str| fs::read_to_string(path).ok().map(|s| s.trim().to_string());
    let version = |cmd: &str| {
        Command::new(cmd)
            .arg("--version")
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
    };
    let probe = isolate(tmp.path(), &a, &["/usr/bin/true".to_string()], &[], false)
        .and_then(|mut c| Ok(c.output()?));
    let sandbox = match probe {
        Ok(o) if o.status.success() => json!({"available":true}),
        Ok(o) => {
            json!({"available":false,"status":o.status.to_string(),"error":String::from_utf8_lossy(&o.stderr)})
        }
        Err(e) => json!({"available":false,"error":e.to_string()}),
    };
    Ok(
        json!({"os":std::env::consts::OS,"materialization":mode,"branching":"content-addressed","overlayfs":read("/proc/filesystems").is_some_and(|v|v.contains("overlay")),"sandbox":sandbox,"postgres":version("psql"),"redis":version("redis-server"),"thp":read("/sys/kernel/mm/transparent_hugepage/enabled"),"overcommit":read("/proc/sys/vm/overcommit_memory"),"ca":"Loopback fixture trust is per process only"}),
    )
}
