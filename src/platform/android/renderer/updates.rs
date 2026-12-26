use std::sync::Arc;

use client_ui::{AppBuildChannel, AppUpdateStatus, AppUpdates, UpdateRelease};
use jni::objects::{JString, JValue};
use jni::{jni_sig, jni_str};
use serde_json::Value;

use super::{JavaUi, Surface};

pub(super) fn controls(surface: &Surface) -> Option<AppUpdates> {
    let revision = u32::try_from(surface.update_revision).ok()?;
    let build_channel = if revision == 0 {
        AppBuildChannel::Stable
    } else {
        AppBuildChannel::Nightly { revision }
    };
    let check = Arc::clone(&surface.java);
    let download = Arc::clone(&surface.java);
    let install = Arc::clone(&surface.java);
    let status = Arc::clone(&surface.java);
    Some(AppUpdates {
        build_channel,
        check: Arc::new(move || check.update_action(0)),
        download: surface
            .github_updates
            .then(|| Arc::new(move || download.update_action(1)) as _),
        install: Arc::new(move || install.update_action(2)),
        status: Arc::new(move || status.update_status()),
    })
}

impl JavaUi {
    fn update_action(&self, action: i32) {
        let _ = self.vm.attach_current_thread(|env| {
            env.call_static_method(
                &*self.class,
                jni_str!("updateAction"),
                jni_sig!("(JI)V"),
                &[JValue::Long(self.handle), JValue::Int(action)],
            )?;
            Ok::<_, jni::errors::Error>(())
        });
    }

    fn update_status(&self) -> AppUpdateStatus {
        self.vm
            .attach_current_thread(|env| {
                let result = env
                    .call_static_method(
                        &*self.class,
                        jni_str!("updateStatus"),
                        jni_sig!("(J)Ljava/lang/String;"),
                        &[JValue::Long(self.handle)],
                    )?
                    .l()?;
                let status = env.cast_local::<JString>(result)?;
                let text = status.mutf8_chars(env)?.to_string();
                Ok::<_, jni::errors::Error>(parse_status(&text))
            })
            .unwrap_or_default()
    }
}

fn parse_status(text: &str) -> AppUpdateStatus {
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return AppUpdateStatus::Idle;
    };
    match value["status"].as_str() {
        Some("checking") => AppUpdateStatus::Checking,
        Some("current") => AppUpdateStatus::Current,
        Some("unpublished") => AppUpdateStatus::Unpublished,
        Some("installing") => AppUpdateStatus::Installing,
        Some("failed") => AppUpdateStatus::Failed {
            details: value["details"].as_str().unwrap_or_default().to_owned(),
        },
        Some("cancelled") => AppUpdateStatus::Cancelled {
            code: value["details"]
                .as_i64()
                .and_then(|code| i32::try_from(code).ok())
                .unwrap_or_default(),
        },
        _ => release_status(&value),
    }
}

fn release_status(value: &Value) -> AppUpdateStatus {
    match value["status"].as_str() {
        Some("ready") => AppUpdateStatus::Ready {
            release: release(value),
        },
        Some("available") => AppUpdateStatus::Available {
            release: release(value),
        },
        Some("downloading") => AppUpdateStatus::Downloading {
            release: release(value),
            fraction: value["details"].as_f64().unwrap_or_default() as f32,
        },
        _ => AppUpdateStatus::Idle,
    }
}

fn release(value: &Value) -> UpdateRelease {
    UpdateRelease {
        version: value["version"].as_str().unwrap_or_default().to_owned(),
        release_url: value["url"].as_str().unwrap_or_default().to_owned(),
        notes: Arc::from(""),
    }
}
