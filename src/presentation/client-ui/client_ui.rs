//! Shared egui view for native Blazer hosts.

mod anti_dpi;
mod view;

#[cfg(all(debug_assertions, feature = "demo"))]
pub use anti_dpi::basic_anti_dpi_profile;

pub const BLAZER_ICON_PNG: &[u8] = include_bytes!("assets/blazer.png");

#[cfg(target_os = "android")]
pub use view::take_web_search;
pub use view::{
    AppBuildChannel, AppUpdateStatus, AppUpdates, BlazerView, CoreSelectionStatus,
    ProxyCoreSelection, UiHost, UpdateRelease, decode_qr_file,
};
#[cfg(all(debug_assertions, feature = "demo"))]
pub use view::{
    ConfigurationKind, ConfigurationPreview, Screen, SettingsPage, selector_capture_id,
};
