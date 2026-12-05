#![cfg(windows)]

use std::process::Command;

#[path = "../native/import_handoff.rs"]
mod import_handoff;

use import_handoff::{ImportHandoff, WindowRequest};
use vpn_presentation::import::import_link;

#[test]
fn ordinary_executable_forwards_import_to_the_session_owner() {
    let directory = tempfile::tempdir().expect("create the test catalog directory");
    let other_directory = tempfile::tempdir().expect("create another catalog directory");
    let mut primary = ImportHandoff::start(directory.path(), WindowRequest::Activate)
        .expect("reserve the test desktop pipe")
        .expect("own the test catalog's pipe");
    let other = ImportHandoff::start(other_directory.path(), WindowRequest::Activate)
        .expect("reserve a different catalog's pipe")
        .expect("own the other catalog's pipe");
    let context = eframe::egui::Context::default();
    primary.attach(&context);
    assert!(!primary.has_pending());

    // Both child processes use the production argument path. The current process owns
    // its pipe before they start, so they bypass the proxy recovery and GUI startup.
    for (uri, expected) in [
        (
            "blazer://add/https%3A%2F%2Fexample.test%2Fsubscription%3Ftoken%3Ddemo",
            "https://example.test/subscription?token=demo",
        ),
        (
            "blazer://add/vless://example.test#demo",
            "vless://example.test#demo",
        ),
    ] {
        let result = Command::new(env!("CARGO_BIN_EXE_blazer"))
            .env("BLAZER_DATA_DIR", directory.path().join("."))
            .arg(uri)
            .output()
            .expect("run the ordinary blazer executable");
        assert!(
            result.status.success(),
            "handoff failed: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(result.stdout.is_empty());
        assert!(result.stderr.is_empty());
        assert!(primary.has_pending());
        let Some(WindowRequest::Import(received)) = primary.take() else {
            panic!("expected a queued import");
        };
        assert_eq!(received, uri);
        assert_eq!(import_link(&received).as_deref(), Some(expected));
        assert!(!other.has_pending());
    }

    primary.stop();
    assert!(!primary.has_pending());
    let result = Command::new(env!("CARGO_BIN_EXE_blazer"))
        .env("BLAZER_DATA_DIR", directory.path())
        .arg("blazer://add/https://example.test/shutdown")
        .output()
        .expect("invoke while the owner is shutting down");
    assert!(!result.status.success());
    assert!(!primary.has_pending());
}
