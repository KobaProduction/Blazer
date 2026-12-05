use std::sync::{Arc, mpsc};

use vpn_presentation::{ReleaseChannel, localization::Key};

pub type ImportResult = Result<Option<String>, Key>;
pub type PickImportFile = Arc<dyn Fn(&str) -> ImportResult + Send + Sync>;
pub type CaptureQrImage = Arc<dyn Fn() -> ImportResult + Send + Sync>;
pub type NativeQrPicker = Arc<dyn Fn(&str, mpsc::Sender<ImportResult>) -> bool + Send + Sync>;
pub type ScanQrCamera =
    Arc<dyn Fn(&str, &str, &str, mpsc::Sender<ImportResult>) -> bool + Send + Sync>;
pub type OpenUpdates = Arc<dyn Fn(&str) + Send + Sync>;
pub type SelectCore = Arc<dyn Fn(ReleaseChannel) + Send + Sync>;

#[derive(Clone)]
pub struct CoreSelectionStatus {
    pub selected: ReleaseChannel,
    pub pending_channel: Option<ReleaseChannel>,
    pub stable_ready: bool,
    pub nightly_ready: bool,
    pub error: Option<String>,
}

pub struct ProxyCoreSelection {
    pub stable: Option<String>,
    pub nightly: Option<String>,
    pub select: SelectCore,
    pub status: Arc<dyn Fn() -> CoreSelectionStatus + Send + Sync>,
}

#[derive(Clone, Copy)]
pub enum AppBuildChannel {
    Local,
    Nightly { revision: u32 },
    Stable,
}

#[derive(Clone)]
pub struct UpdateRelease {
    pub version: String,
    pub release_url: String,
    pub notes: Arc<str>,
}

#[derive(Clone, Default)]
pub enum AppUpdateStatus {
    #[default]
    Idle,
    Checking,
    Current,
    Unpublished,
    Failed {
        details: String,
    },
    Cancelled {
        code: i32,
    },
    Downloading {
        release: UpdateRelease,
        fraction: f32,
    },
    Installing,
    Ready {
        release: UpdateRelease,
    },
    Available {
        release: UpdateRelease,
    },
}

pub struct AppUpdates {
    pub build_channel: AppBuildChannel,
    pub check: Arc<dyn Fn() + Send + Sync>,
    pub download: Option<Arc<dyn Fn() + Send + Sync>>,
    pub install: Arc<dyn Fn() + Send + Sync>,
    pub status: Arc<dyn Fn() -> AppUpdateStatus + Send + Sync>,
}

#[derive(Default)]
pub struct UiHost {
    pub device_info: Option<String>,
    pub pick_configuration: Option<PickImportFile>,
    pub pick_qr_image: Option<PickImportFile>,
    pub native_qr_picker: Option<NativeQrPicker>,
    pub capture_qr_image: Option<CaptureQrImage>,
    pub scan_qr_camera: Option<ScanQrCamera>,
    pub request_tunnel_start: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
    pub app_updates: Option<AppUpdates>,
    pub proxy_core: Option<ProxyCoreSelection>,
    pub open_updates: Option<OpenUpdates>,
}
