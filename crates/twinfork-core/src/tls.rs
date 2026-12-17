//! Temporary loopback trust and explicit synthetic .test servers. System roots never change.
mod gateway;
use super::*;
use openssl::{
    asn1::Asn1Time,
    bn::{BigNum, MsbOption},
    hash::MessageDigest,
    pkey::{PKey, Private},
    rsa::Rsa,
    x509::{
        extension::{
            AuthorityKeyIdentifier, BasicConstraints, ExtendedKeyUsage, KeyUsage,
            SubjectAlternativeName, SubjectKeyIdentifier,
        },
        X509NameBuilder, X509,
    },
};
fn certificate(
    key: &PKey<Private>,
    issuer: Option<(&X509, &PKey<Private>)>,
    alias: Option<usize>,
) -> Result<X509> {
    let mut name = X509NameBuilder::new()?;
    if issuer.is_some() {
        name.append_entry_by_text("CN", alias.map_or("localhost", |i| gateway::SERVICES[i].0))?;
    } else {
        name.append_entry_by_text(
            "CN",
            &format!("TwinFork temporary test CA {}", &nonce()?[..16]),
        )?;
    }
    let name = name.build();
    let mut cert = X509::builder()?;
    let mut n = BigNum::new()?;
    n.rand(128, MsbOption::ONE, false)?;
    cert.set_version(2)?;
    cert.set_serial_number(n.to_asn1_integer()?.as_ref())?;
    cert.set_subject_name(&name)?;
    cert.set_issuer_name(issuer.map_or(name.as_ref(), |(ca, _)| ca.subject_name()))?;
    cert.set_pubkey(key)?;
    cert.set_not_before(Asn1Time::days_from_now(0)?.as_ref())?;
    cert.set_not_after(Asn1Time::days_from_now(1)?.as_ref())?;
    if let Some((ca, _)) = issuer {
        cert.append_extension(BasicConstraints::new().critical().build()?)?;
        cert.append_extension(
            KeyUsage::new()
                .critical()
                .digital_signature()
                .key_encipherment()
                .build()?,
        )?;
        cert.append_extension(ExtendedKeyUsage::new().server_auth().build()?)?;
        let mut names = SubjectAlternativeName::new();
        if let Some(i) = alias {
            names.dns(gateway::SERVICES[i].0);
        } else {
            names.dns("localhost").ip("127.0.0.1");
        }
        let san = names.build(&cert.x509v3_context(Some(ca), None))?;
        cert.append_extension(san)?;
    } else {
        cert.append_extension(BasicConstraints::new().critical().ca().pathlen(0).build()?)?;
        cert.append_extension(
            KeyUsage::new()
                .critical()
                .key_cert_sign()
                .crl_sign()
                .build()?,
        )?;
    }
    let ski = SubjectKeyIdentifier::new()
        .build(&cert.x509v3_context(issuer.map(|(ca, _)| ca.as_ref()), None))?;
    cert.append_extension(ski)?;
    if let Some((ca, _)) = issuer {
        let aki = AuthorityKeyIdentifier::new()
            .keyid(true)
            .build(&cert.x509v3_context(Some(ca), None))?;
        cert.append_extension(aki)?;
    }
    cert.sign(issuer.map_or(key, |(_, k)| k), MessageDigest::sha256())?;
    Ok(cert.build())
}
pub fn anchor(e: &Engine, f: &Fork) -> Result<PathBuf> {
    valid(&f.generation)?;
    Ok(e.data.join("run").join(format!("{}.crt", f.generation)))
}
pub fn start(e: &Engine, f: &Fork) -> Result<tiny_http::SslConfig> {
    loopback(&anchor(e, f)?)
}
pub fn loopback(path: &Path) -> Result<tiny_http::SslConfig> {
    ensure!(
        !path.exists() || (!path.is_symlink() && path.is_file()),
        "Invalid certificate location"
    );
    let key = PKey::from_rsa(Rsa::generate(2048)?)?;
    let ca = certificate(&key, None, None)?;
    let server = PKey::from_rsa(Rsa::generate(2048)?)?;
    let leaf = certificate(&server, Some((&ca, &key)), None)?;
    atomic(path, &ca.to_pem()?)?;
    Ok(tiny_http::SslConfig {
        certificate: leaf.to_pem()?,
        private_key: server.private_key_to_pem_pkcs8()?,
    })
}
pub fn client(e: &Engine, n: &str, argv: &[String]) -> Result<Value> {
    let f = e.get(n)?;
    ensure!(
        !f.tainted && f.tls,
        "Only untainted HTTPS test endpoints support this command"
    );
    let url = format!("https://127.0.0.1:{}", f.port.context("Endpoint offline")?);
    let ca = anchor(e, &f)?;
    let tmp = tempfile::tempdir_in(e.data.join("run"))?;
    let lease = lease::Lease::issue(e, &f)?;
    let (gateway, ca) = gateway::start(e, &f, &ca, tmp.path())?;
    let result = Command::new(
        argv.first()
            .context("Supply a trusted local client program")?,
    )
    .args(&argv[1..])
    .env_clear()
    .current_dir(tmp.path())
    .env("HOME", tmp.path())
    .env("TWINFORK_TOKEN", &lease.token)
    .env("TWINFORK_EXPIRES_AT", lease.expires.to_string())
    .env("PATH", std::env::var_os("PATH").unwrap_or_default())
    .env("SSL_CERT_FILE", &ca)
    .env("NODE_EXTRA_CA_CERTS", &ca)
    .env("HTTPS_PROXY", &gateway.url)
    .env("https_proxy", &gateway.url)
    .env("NO_PROXY", "127.0.0.1,localhost")
    .env("no_proxy", "127.0.0.1,localhost")
    .env("TWINFORK_URL", url)
    .stdin(std::process::Stdio::null())
    .output()?;
    let clean =
        |b: &[u8]| runtime::redact(&String::from_utf8_lossy(b).replace(&lease.token, "[expired]"));
    Ok(
        json!({"ok":result.status.success(),"stdout":clean(&result.stdout),"stderr":clean(&result.stderr)}),
    )
}
