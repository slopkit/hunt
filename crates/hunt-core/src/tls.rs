//! TLS setup shared by every client Hunt builds: rustls on the ring provider,
//! certificates checked against the operating system's trust store (the
//! platform verifier).

use std::sync::Arc;

use anyhow::{Context, Result};

/// Installs rustls' ring provider as the process default unless one is set.
/// reqwest's `rustls-no-provider` panics without it, so binaries call this at
/// start and libraries that build clients call it again defensively.
pub fn ensure_crypto_provider() {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        // Losing a race to another thread's install is fine: one is in place.
        // rustls 0.23.48 deprecates ring's provider (no post-quantum key exchange); SlopKit stays on ring by choice.
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
}

/// A rustls client that trusts the operating system's store and `extra`.
pub fn client_config(
    extra: Vec<rustls::pki_types::CertificateDer<'static>>,
) -> Result<rustls::ClientConfig> {
    ensure_crypto_provider();
    let provider = rustls::crypto::CryptoProvider::get_default()
        .cloned()
        .context("no TLS crypto provider")?;
    let verifier =
        rustls_platform_verifier::Verifier::new_with_extra_roots(extra, provider.clone())
            .context("cannot load the system's TLS trust store")?;
    Ok(rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth())
}
