use std::sync::Arc;

use rustls::{ClientConfig, crypto::aws_lc_rs};
use rustls_platform_verifier::BuilderVerifierExt;

use crate::{Error, Result};

/// Checks the certificate and the host name against the certificates the system trusts.
pub fn tls_config() -> Result<ClientConfig> {
    ClientConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .and_then(BuilderVerifierExt::with_platform_verifier)
        .map(|builder| builder.with_no_client_auth())
        .map_err(|error| Error::Connection(format!("TLS setup failed: {error}")))
}

/// The certificates that the system trusts, as the text of a file, for the tools that cannot ask
/// the system. An empty one would make some of them check less, so that is an error. Unlike
/// `tls_config`, they will not know which certificates were revoked since.
pub fn trusted_roots() -> Result<String> {
    use base64::{Engine, prelude::BASE64_STANDARD};
    let found = rustls_native_certs::load_native_certs();
    if found.certs.is_empty() {
        let why: Vec<_> = found.errors.iter().map(ToString::to_string).collect();
        return Err(Error::Connection(format!(
            "The certificates that this system trusts could not be read, so the tool could not check the server. {}",
            why.join("; ")
        )));
    }
    let mut text = String::new();
    for certificate in found.certs {
        text.push_str("-----BEGIN CERTIFICATE-----\n");
        for line in BASE64_STANDARD.encode(&certificate).as_bytes().chunks(64) {
            text.push_str(&String::from_utf8_lossy(line));
            text.push('\n');
        }
        text.push_str("-----END CERTIFICATE-----\n");
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exports_what_the_system_trusts() {
        let roots = trusted_roots().unwrap();
        assert!(roots.matches("-----BEGIN CERTIFICATE-----\nMII").count() > 20);
        assert!(roots.lines().all(|line| line.len() <= 64));
    }
}
