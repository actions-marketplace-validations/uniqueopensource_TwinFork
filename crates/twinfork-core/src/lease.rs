//! A child receives a capability for one local fork, never a host credential.
//! Only its digest is stored. Fork rollback, taint and expiration invalidate it.
use super::*;
pub(crate) struct Lease {
    path: PathBuf,
    pub token: String,
    pub expires: u64,
}
impl Lease {
    pub fn issue(e: &Engine, f: &Fork) -> Result<Self> {
        let token = nonce()?;
        let path = e.data.join("leases").join(digest(&token));
        let expires = epoch() + e.config.timeout_secs;
        let record = json!({"fork":f.name,"epoch":f.lease_epoch,"id":f.generation,"expires":expires,"port":f.port});
        atomic(&path, &serde_json::to_vec(&record)?)?;
        Ok(Self {
            path,
            token,
            expires,
        })
    }
    pub fn authorized(e: &Engine, f: &Fork, token: &str) -> bool {
        if f.tainted || !f.tls || f.port.is_none() || token.len() != 64 {
            return false;
        }
        let path = e.data.join("leases").join(digest(token));
        bounded(&path, 1024)
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .is_some_and(|v| {
                v["fork"] == f.name
                    && v["id"] == f.generation
                    && v["epoch"] == f.lease_epoch
                    && v["port"] == json!(f.port)
                    && v["expires"].as_u64().is_some_and(|end| end > epoch())
            })
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn leases_are_revocable_scoped_and_expire() {
        let d = tempfile::tempdir().unwrap();
        Engine::init(d.path()).unwrap();
        let e = Engine::open(d.path()).unwrap();
        let mut f = e.create("base", None, false, None, false).unwrap();
        f.port = Some(2345);
        f.tls = true;
        e.save(&f).unwrap();
        let lease = Lease::issue(&e, &f).unwrap();
        let authorized = |f: &Fork| Lease::authorized(&e, f, &lease.token);
        assert!(authorized(&f));
        let mut next = e.create("next", Some("base"), false, None, false).unwrap();
        next.port = f.port;
        next.tls = true;
        assert!(!authorized(&next));
        let mut changed = f.clone();
        changed.tainted = true;
        assert!(!authorized(&changed));
        e.reset("base", "initial").unwrap();
        assert!(!authorized(&e.get("base").unwrap()));
        let mut record: Value =
            serde_json::from_slice(&bounded(&lease.path, 1024).unwrap()).unwrap();
        record["expires"] = json!(epoch());
        atomic(&lease.path, &serde_json::to_vec(&record).unwrap()).unwrap();
        assert!(!authorized(&f));
        let path = lease.path.clone();
        drop(lease);
        assert!(!path.exists());
    }
}
