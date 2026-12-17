//! TwinFork local engine. Every mutating operation publishes a single manifest.
mod billing;
pub mod broker;
mod compat;
mod github;
mod lease;
pub mod live;
pub mod openapi;
mod providers;
pub mod proxy;
mod report;
pub mod runtime;
mod sandbox;
pub mod services;
mod sqs;
mod storage;
pub mod tls;
use anyhow::{bail, ensure, Context, Result};
pub use report::*;
pub use runtime::{Event, Faults, Finding, State, Step};
pub use sandbox::{check_packages, doctor, exec};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Command,
};
pub use storage::*;

pub fn digest(b: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(b))
}
pub fn nonce() -> Result<String> {
    let mut b = [0; 32];
    File::open("/dev/urandom")?.read_exact(&mut b)?;
    Ok(digest(b))
}
pub fn valid(id: &str) -> Result<()> {
    ensure!(
        !id.is_empty()
            && id.len() <= 64
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
        "Use 1–64 letters, digits, underscores or hyphens for an identifier"
    );
    Ok(())
}
pub fn atomic(path: &Path, data: &[u8]) -> Result<()> {
    let parent = path.parent().context("missing parent directory")?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    tmp.write_all(data)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path)?;
    File::open(parent)?.sync_all()?;
    Ok(())
}
pub fn bounded(path: &Path, max: usize) -> Result<Vec<u8>> {
    ensure!(
        !path.is_symlink() && path.is_file(),
        "Expected regular file {}",
        path.display()
    );
    let mut b = Vec::new();
    File::open(path)?.take(max as u64 + 1).read_to_end(&mut b)?;
    ensure!(
        b.len() <= max,
        "File {} exceeds {} byte limit",
        path.display(),
        max
    );
    Ok(b)
}
pub fn epoch() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
