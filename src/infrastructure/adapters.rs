//! Implementations of the application's I/O ports.

#[cfg(target_os = "android")]
pub mod android;
#[cfg(any(windows, target_os = "linux"))]
pub mod app_updates;
pub mod client_engine;
pub mod client_http;
pub mod client_normalize;
pub mod client_probe;
pub mod client_store;
#[cfg(windows)]
pub mod core_channels;
mod native_profile;
mod provider;
mod provider_store;
#[cfg(any(windows, target_os = "linux", target_os = "android"))]
pub mod release_feed;
mod tls_fingerprint;
mod xhttp_wire;

pub use provider::{subscription_display, subscription_expiry_notice_at, subscription_usage};

pub fn new_profile_uuid() -> String {
    uuid::Uuid::new_v4().to_string()
}
