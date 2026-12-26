use super::*;

#[test]
fn profile_source_edit_updates_the_selected_profile_and_persists_after_reload() {
    let directory = TestDirectory::new();
    let options = directory.options();
    let mut backend = TestBackend::start(options.clone());
    let (profile_uuid, original) = import_original(&backend);
    let update = |text| ClientCommand::UpdateProfile {
        profile_uuid: profile_uuid.clone(),
        text: Secret::new(text),
        title: None,
    };
    assert_invalid_edit(&backend, update("not a valid config"), original);
    let outbound = r#"{"type":"socks","tag":"Edited","server":"127.0.0.1","server_port":18002}"#;
    let saved = backend.run(update(outbound));
    let source = assert_edited(&saved, &profile_uuid);
    backend.handle.shutdown().expect("shutdown before reload");
    let mut reopened = TestBackend::start(options);
    let restored = reopened.handle.snapshot();
    assert_eq!(restored.profiles[0].source.as_ref(), Some(source));
    assert_eq!(restored.profiles[0].server, "127.0.0.1:18002");
    reopened.handle.shutdown().expect("shutdown after reload");
}

#[test]
fn profile_manual_amnezia_title_and_config_survive_restart_without_new_identity() {
    let directory = TestDirectory::new();
    let start = || routing_backend(&directory, RoutingEngineFixture::default());
    let mut backend = start();
    let uuid = import_amnezia(&backend);
    backend.handle.shutdown().unwrap();

    let mut backend = start();
    let updated_source = updated_amnezia_source(&backend);
    let updated = edit_connected_amnezia(&backend, &uuid, updated_source);
    rename_amnezia(&backend, &updated, &uuid);
    backend.handle.shutdown().unwrap();

    let reopened = start();
    let restored = reopened.handle.snapshot();
    assert_renamed_amnezia_profile(&restored, &uuid);
}

fn edit_connected_amnezia(
    backend: &TestBackend,
    uuid: &str,
    updated_source: String,
) -> ClientSnapshot {
    let connected = backend.run(ClientCommand::Connect {
        mode: ConnectionMode::LocalProxy,
    });
    assert!(connected.routing.pending_reconnect.is_none());
    let first = backend.run(ClientCommand::UpdateProfile {
        profile_uuid: uuid.to_owned(),
        text: Secret::new(updated_source.replace("51821", "51822")),
        title: None,
    });
    let stale = first.routing.pending_reconnect.unwrap();
    let updated = backend.run(ClientCommand::UpdateProfile {
        profile_uuid: uuid.to_owned(),
        text: Secret::new(updated_source),
        title: Some("Edited Amnezia".into()),
    });
    verify_reconnect(backend, &updated, uuid, stale);
    updated
}

fn assert_renamed_amnezia_profile(restored: &ClientSnapshot, uuid: &str) {
    assert_eq!(restored.profiles[0].profile_uuid, uuid);
    assert_eq!(restored.profiles[0].name, "Renamed Amnezia");
    assert_eq!(restored.profiles[0].server, "127.0.0.1:51821");
    assert_eq!(restored.selected_profile_uuid.as_deref(), Some(uuid));
    let source = restored.profiles[0].source.as_ref().unwrap().expose();
    assert!(source.contains(r#""Renamed Amnezia": {"#));
    assert!(source.contains(r#""server": "127.0.0.1:51821""#));
    assert!(source.contains(r#""tcp://10.77.0.1""#));
}

#[test]
fn profile_subscription_origin_rejects_name_and_config_edits_without_writes() {
    let directory = TestDirectory::new();
    let backend = TestBackend::start(directory.options());
    let server = loopback_listener();
    for headers in [vec![], vec![("hide-settings", "1")]] {
        let added = provider_add(
            &backend,
            &server,
            &headers,
            "socks5://127.0.0.1:19001#Primary",
        );
        let row = added.profiles.last().unwrap();
        let uuid = row.profile_uuid.clone();
        let previous = fs::read(directory.path.join("catalog.sealed")).unwrap();
        for command in forbidden_edits(&uuid) {
            reject_edit(&backend, command, &added);
            assert!(fs::read(directory.path.join("catalog.sealed")).unwrap() == previous);
        }
    }
}

#[test]
fn profile_active_manual_rename_keeps_runtime_and_stages_config_replacement() {
    let directory = TestDirectory::new();
    let calls = Arc::new(Mutex::new(Vec::new()));
    let backend = routing_backend(
        &directory,
        RoutingEngineFixture {
            calls: calls.clone(),
            ..RoutingEngineFixture::default()
        },
    );
    let (uuid, connected) = rename_while_active(&backend);
    stage_and_revert(&backend, &connected, &uuid);
    assert_eq!(calls.lock().unwrap().len(), 1);
}

fn import_original(backend: &TestBackend) -> (String, &'static str) {
    let original = "socks5://user:fixture-password@127.0.0.1:18001#Original";
    let added = backend.run(ClientCommand::ImportText {
        title: "Original".into(),
        text: original.into(),
    });
    let profile_uuid = added.profiles[0].profile_uuid.clone();
    assert_eq!(
        added.profiles[0].source.as_ref().unwrap().expose(),
        original
    );
    assert!(!format!("{added:?}").contains(original));
    (profile_uuid, original)
}

fn assert_invalid_edit(backend: &TestBackend, command: ClientCommand, original: &str) {
    let request = backend.send(command);
    let invalid = backend.wait(Some(request), "reject invalid profile source");
    assert!(invalid.last_error.is_some());
    assert_eq!(
        invalid.profiles[0].source.as_ref().unwrap().expose(),
        original
    );
}

fn assert_edited<'a>(saved: &'a ClientSnapshot, profile_uuid: &str) -> &'a Secret {
    assert_eq!(saved.last_error, None);
    assert_eq!(saved.profiles.len(), 1);
    assert_eq!(saved.profiles[0].profile_uuid, profile_uuid);
    assert_eq!(saved.selected_profile_uuid.as_deref(), Some(profile_uuid));
    assert_eq!(saved.profiles[0].name, "Edited");
    assert_eq!(saved.profiles[0].server, "127.0.0.1:18002");
    let source = saved.profiles[0].source.as_ref().unwrap();
    assert!(source.expose().contains(r#""server_port": 18002"#));
    source
}

fn import_amnezia(backend: &TestBackend) -> String {
    let input = "[Interface]\nPrivateKey = KioqKioqKioqKioqKioqKioqKioqKioqKioqKioqKio=\n\
        Address = 10.77.0.2/32\nDNS = 10.77.0.1\nI1 = <r 5>\n[Peer]\n\
        PublicKey = F9firNML9eGdhhroCYjRf66PZi9dgLAFP2zHPNqx0mQ=\n\
        AllowedIPs = 0.0.0.0/0\nEndpoint = 127.0.0.1:51820";
    let added = backend.run(ClientCommand::ImportText {
        title: "Manual".into(),
        text: input.into(),
    });
    let uuid = added.profiles[0].profile_uuid.clone();
    assert_eq!(added.profiles[0].protocol, "AmneziaWG");
    uuid
}

fn updated_amnezia_source(backend: &TestBackend) -> String {
    let restored = backend.handle.snapshot();
    let source = restored.profiles[0]
        .source
        .as_ref()
        .expect("saved Amnezia editor source");
    let editor_json = source.expose();
    assert!(editor_json.contains(r#""version": 1"#));
    assert!(editor_json.contains(r#""type": "wireguard""#));
    assert!(editor_json.contains(r#""i1": "<r 5>""#));
    assert!(editor_json.contains(r#""tcp://10.77.0.1""#));
    assert!(!format!("{restored:?}").contains("KioqKioq"));
    source
        .expose()
        .replace("127.0.0.1:51820", "127.0.0.1:51821")
}

fn rename_amnezia(backend: &TestBackend, updated: &ClientSnapshot, uuid: &str) {
    assert_eq!(updated.profiles.len(), 1);
    assert_eq!(updated.profiles[0].profile_uuid, uuid);
    assert_eq!(updated.profiles[0].name, "Edited Amnezia");
    assert_eq!(updated.profiles[0].server, "127.0.0.1:51821");
    assert_eq!(updated.selected_profile_uuid.as_deref(), Some(uuid));
    backend.run(ClientCommand::RenameProfile {
        profile_uuid: uuid.to_owned(),
        title: "Renamed Amnezia".into(),
    });
    assert!(!backend.run(ClientCommand::SaveRuntime).routing.dirty);
}

fn verify_reconnect(
    backend: &TestBackend,
    updated: &ClientSnapshot,
    uuid: &str,
    stale: client_core::RoutingReconnect,
) {
    assert_eq!(updated.active_profile_uuid.as_deref(), Some(uuid));
    let pending = updated
        .routing
        .pending_reconnect
        .clone()
        .expect("edit awaits consent");
    assert_eq!(stale.target, pending.target);
    let request = backend.send(ClientCommand::ReconnectRouting { pending: stale });
    let rejected = backend.wait(Some(request), "ignore outdated peer confirmation");
    assert_eq!(rejected.last_error, Some(ClientError::InvalidInput));
    assert_eq!(rejected.connection, ConnectionStatus::Connected);
    let applied = backend.run(ClientCommand::ReconnectRouting { pending });
    assert!(applied.routing.pending_reconnect.is_none());
    assert_eq!(applied.active_profile_uuid.as_deref(), Some(uuid));
}

fn forbidden_edits(uuid: &str) -> [ClientCommand; 2] {
    [
        ClientCommand::RenameProfile {
            profile_uuid: uuid.to_owned(),
            title: "Unapproved".into(),
        },
        ClientCommand::UpdateProfile {
            profile_uuid: uuid.to_owned(),
            text: Secret::new("socks5://127.0.0.1:19005#Unapproved"),
            title: Some("Unapproved".into()),
        },
    ]
}

fn reject_edit(backend: &TestBackend, command: ClientCommand, added: &ClientSnapshot) {
    let row = added.profiles.last().unwrap();
    let request = backend.send(command);
    let rejected = backend.wait(Some(request), "reject subscription profile mutation");
    assert_eq!(rejected.last_error, Some(ClientError::UnsupportedFeature));
    let saved = rejected
        .profiles
        .iter()
        .find(|item| item.profile_uuid == row.profile_uuid)
        .unwrap();
    assert_eq!(saved.name, "Primary");
    assert_eq!(saved.source, row.source);
    assert_eq!(rejected.selected_profile_uuid, added.selected_profile_uuid);
}

fn rename_while_active(backend: &TestBackend) -> (String, ClientSnapshot) {
    let imported = backend.run(ClientCommand::ImportText {
        title: "Manual".into(),
        text: "socks5://127.0.0.1:1080#Original".into(),
    });
    let uuid = imported.profiles[0].profile_uuid.clone();
    let connected = backend.run(ClientCommand::Connect {
        mode: ConnectionMode::LocalProxy,
    });
    let renamed = backend.run(ClientCommand::RenameProfile {
        profile_uuid: uuid.clone(),
        title: "Renamed while active".into(),
    });
    assert_eq!(renamed.profiles[0].name, "Renamed while active");
    assert_eq!(renamed.connection, ConnectionStatus::Connected);
    assert_eq!(renamed.active_profile_uuid.as_ref(), Some(&uuid));
    assert_eq!(renamed.local_proxy, connected.local_proxy);
    (uuid, connected)
}

fn stage_and_revert(backend: &TestBackend, connected: &ClientSnapshot, uuid: &str) {
    let request = backend.send(ClientCommand::UpdateProfile {
        profile_uuid: uuid.to_owned(),
        text: Secret::new("socks5://127.0.0.1:1081#Replacement"),
        title: Some("Replacement".into()),
    });
    let draft = backend.wait(Some(request), "stage active config edit");
    assert_eq!(draft.last_error, None);
    assert!(draft.routing.dirty);
    assert_eq!(draft.profiles[0].name, "Replacement");
    assert_eq!(draft.active_profile_uuid.as_deref(), Some(uuid));
    assert_eq!(draft.local_proxy, connected.local_proxy);
    let restored = backend.run(ClientCommand::RevertRuntime);
    assert_eq!(restored.profiles[0].name, "Renamed while active");
    assert!(!restored.routing.dirty);
}
