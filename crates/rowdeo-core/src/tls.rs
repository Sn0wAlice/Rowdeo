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
