//! TLS setup shared by every client Hunt builds: rustls on the ring provider,
//! certificates checked against the operating system's trust store (the
//! platform verifier).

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
