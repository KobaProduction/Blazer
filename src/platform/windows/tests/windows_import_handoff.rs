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
    let mut primary = reserve(&directory);
    let other = reserve(&other_directory);
    let context = eframe::egui::Context::default();
    primary.attach(&context);
    assert!(!primary.has_pending());

    // Both child processes use the production argument path. The current process owns
    // its pipe before they start, so they bypass the proxy recovery and GUI startup.
    for (uri, expected) in IMPORTS {
        forward_import(&directory, uri);
        assert_received(&primary, uri, expected);
        assert!(!other.has_pending());
    }

    primary.stop();
    assert!(!primary.has_pending());
    assert_shutdown_rejects_import(&directory, &primary);
}

const IMPORTS: [(&str, &str); 2] = [
    (
        "blazer://add/https%3A%2F%2Fexample.test%2Fsubscription%3Ftoken%3Ddemo",
        "https://example.test/subscription?token=demo",
    ),
    (
        "blazer://add/vless://example.test#demo",
        "vless://example.test#demo",
    ),
];

fn reserve(directory: &tempfile::TempDir) -> ImportHandoff {
    ImportHandoff::start(directory.path(), WindowRequest::Activate)
        .expect("reserve the test desktop pipe")
        .expect("own the test catalog's pipe")
}

fn forward_import(directory: &tempfile::TempDir, uri: &str) {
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
}

fn assert_received(primary: &ImportHandoff, uri: &str, expected: &str) {
    assert!(primary.has_pending());
    let Some(WindowRequest::Import(received)) = primary.take() else {
        panic!("expected a queued import");
    };
    assert_eq!(received, uri);
    assert_eq!(import_link(&received).as_deref(), Some(expected));
}

fn assert_shutdown_rejects_import(directory: &tempfile::TempDir, primary: &ImportHandoff) {
    let result = Command::new(env!("CARGO_BIN_EXE_blazer"))
        .env("BLAZER_DATA_DIR", directory.path())
        .arg("blazer://add/https://example.test/shutdown")
        .output()
        .expect("invoke while the owner is shutting down");
    assert!(!result.status.success());
    assert!(!primary.has_pending());
}
