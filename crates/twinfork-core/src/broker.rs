//! Quiescent, single-node Kafka KRaft / Redpanda volumes. All partitions,
//! internal topics, segments, controller metadata and offsets travel together.
use super::*;
use std::{
    fs::OpenOptions,
    os::unix::{fs::OpenOptionsExt, io::AsRawFd},
};
type Manifest = BTreeMap<String, Vec<String>>;
type Volumes = BTreeMap<String, String>;
const BLOCK: usize = 4 << 20;

fn dir(e: &Engine, id: &str) -> Result<PathBuf> {
    valid(id)?;
    let p = e.data.join("brokers").join(id);
    ensure!(
        p.is_dir() && !p.is_symlink(),
        "Broker directory unavailable"
    );
    Ok(p)
}
fn allocate(e: &Engine) -> Result<(String, PathBuf)> {
    let id = nonce()?;
    let p = e.data.join("brokers").join(&id);
    fs::create_dir(&p)?;
    Ok((id, p))
}
pub fn endpoints(e: &Engine, f: &Fork) -> Result<Value> {
    let mut out = json!({});
    for (kind, id) in &f.volumes {
        out[kind] = json!(dir(e, id)?);
    }
    Ok(out)
}
pub fn provision(e: &Engine, name: &str, kind: &str) -> Result<Value> {
    ensure!(
        matches!(kind, "kafka" | "redpanda"),
        "Choose kafka or redpanda"
    );
    let _lock = e.lock()?;
    let mut f = e.get(name)?;
    ensure!(
        !f.live_brokers.contains_key(kind),
        "A live broker of this type is already bound"
    );
    if !f.volumes.contains_key(kind) {
        let (id, _) = allocate(e)?;
        f.volumes.insert(kind.into(), id);
        let mut snap = e.snapshot(&f)?;
        snap.brokers.insert(kind.into(), e.store(&Manifest::new())?);
        e.commit(&mut f, &snap)?;
    }
    endpoints(e, &f)
}
pub(crate) fn quiesce(e: &Engine, f: &Fork) -> Result<Vec<File>> {
    let mut locks = vec![];
    for id in f.volumes.values() {
        let root = dir(e, id)?;
        // Java uses POSIX locks. Seastar uses a pidfile and flock. Keep
        // both locks until all stores are staged and the fork is published.
        for name in [".lock", "pid.lock", "redpanda.pid"] {
            let path = root.join(name);
            if !path.try_exists()? {
                continue;
            }
            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .custom_flags(libc::O_NOFOLLOW)
                .open(path)?;
            ensure!(file.metadata()?.is_file(), "Invalid broker lock file");
            file.try_lock()
                .context("Stop the broker before publishing a snapshot")?;
            let mut lock: libc::flock = unsafe { std::mem::zeroed() };
            lock.l_type = libc::F_WRLCK as _;
            lock.l_whence = libc::SEEK_SET as _;
            ensure!(
                unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETLK, &lock) } == 0,
                "Stop the broker before taking a snapshot"
            );
            locks.push(file);
        }
    }
    Ok(locks)
}
fn walk(
    root: &Path,
    p: &Path,
    list: &mut BTreeMap<String, (u64, std::time::SystemTime)>,
) -> Result<()> {
    for entry in fs::read_dir(p)? {
        let d = entry?;
        let path = d.path();
        let rel = path
            .strip_prefix(root)?
            .to_str()
            .context("Non UTF-8 broker path")?
            .to_string();
        ensure!(!excluded(&rel), "Refusing restricted path in broker volume");
        if d.file_type()?.is_dir() {
            walk(root, &path, list)?;
            continue;
        }
        ensure!(
            d.file_type()?.is_file(),
            "Only regular broker files can be saved"
        );
        if matches!(rel.as_str(), ".lock" | "pid.lock" | "redpanda.pid") {
            continue;
        }
        let metadata = d.metadata()?;
        list.insert(rel, (metadata.len(), metadata.modified()?));
    }
    Ok(())
}
pub(crate) fn capture(e: &Engine, f: &Fork, s: &mut Snapshot) -> Result<()> {
    let mut saved = Volumes::new();
    let mut buf = vec![0; BLOCK];
    for (kind, id) in &f.volumes {
        let path = dir(e, id)?;
        let mut before = BTreeMap::new();
        walk(&path, &path, &mut before)?;
        let mut tree = Manifest::new();
        for (rel, (len, _)) in &before {
            let mut file = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW)
                .open(path.join(rel))?;
            let mut chunks = vec![];
            let mut remaining = *len;
            while remaining > 0 {
                let sz = remaining.min(BLOCK as u64) as usize;
                file.read_exact(&mut buf[..sz])?;
                chunks.push(e.put(&buf[..sz])?);
                remaining -= sz as u64;
            }
            tree.insert(rel.clone(), chunks);
        }
        let mut after = BTreeMap::new();
        walk(&path, &path, &mut after)?;
        ensure!(
            before == after,
            "Broker changed during checkpoint. Stop all producers and broker processes."
        );
        saved.insert(kind.clone(), e.store(&tree)?);
    }
    s.brokers = saved;
    Ok(())
}
pub(crate) fn stage(e: &Engine, s: &Snapshot) -> Result<Volumes> {
    let mut out = Volumes::new();
    for (kind, hash) in &s.brokers {
        let tree: Manifest = e.load(hash)?;
        let (id, root) = allocate(e)?;
        for (name, blocks) in tree {
            ensure!(
                !excluded(&name) && Path::new(&name).is_relative(),
                "Invalid broker path"
            );
            let dest = root.join(name);
            fs::create_dir_all(dest.parent().unwrap())?;
            let mut file = File::create_new(dest)?;
            for hash in blocks {
                file.write_all(&e.bytes(&hash)?)?;
            }
            file.sync_all()?;
        }
        File::open(root)?.sync_all()?;
        out.insert(kind.clone(), id);
    }
    Ok(out)
}
pub(crate) fn retain(e: &Engine, s: &Snapshot, keep: &mut BTreeSet<String>) -> Result<()> {
    for hash in s.brokers.values() {
        keep.insert(hash.clone());
        for blocks in e.load::<Manifest>(hash)?.into_values() {
            keep.extend(blocks);
        }
    }
    Ok(())
}
