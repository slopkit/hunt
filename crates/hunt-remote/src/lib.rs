//! Talking to a Hunt hosted service: the wire format of a run upload, an HTTP
//! client for media and runs, and the glue `hunt run` and `hunt upload` use
//! (fetch missing Baseline images, push new ones, build an upload from a
//! run's artifacts). See `docs/hosted.md`.

pub mod client;
pub mod sync;
pub mod wire;

pub use client::{Client, download};
pub use hunt_core::tls::ensure_crypto_provider;
