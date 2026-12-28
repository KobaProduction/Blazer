//! Local debug instrumentation only. This module is absent from release APKs.

use super::*;

const _: NativeMethod = native_method! {
    java_type = "com.kobaproduction.blazer.AcceptanceBridge",
    static extern fn execute(operation: JString, payload: JString) -> JString,
};

const _: NativeMethod = native_method! {
    java_type = "com.kobaproduction.blazer.AcceptanceBridge",
    name = "renderStoredProfile",
    static extern fn render_stored_profile(directory: JString) -> JString,
};

fn render_stored_profile<'local>(
    env: &mut Env<'local>,
    _: JClass<'local>,
    directory: JString<'local>,
) -> jni::errors::Result<JString<'local>> {
    let directory = PathBuf::from(directory.mutf8_chars(env)?.to_string());
    let hooks = env.find_class(jni_str!("com/kobaproduction/blazer/NativeSession"))?;
    let protection = AndroidProtection(Arc::new(AndroidPlatform::new(env, &hooks)?));
    let config = vpn_infrastructure::client_engine::render_stored_tunnel(directory, protection);
    env.new_string(config.unwrap_or_default())
}

fn execute<'local>(
    env: &mut Env<'local>,
    _: JClass<'local>,
    operation: JString<'local>,
    payload: JString<'local>,
) -> jni::errors::Result<JString<'local>> {
    let operation = operation.mutf8_chars(env)?.to_string();
    let payload = payload.mutf8_chars(env)?.to_string();
    let result = acceptance_action(&operation, payload);
    env.new_string(result.to_string())
}

fn acceptance_action(operation: &str, payload: String) -> serde_json::Value {
    match operation {
        "import" => submit(ClientCommand::ImportText {
            title: "Android acceptance".into(),
            text: payload,
        }),
        "profile" => replace_active(payload),
        "select_last" => select_profile(false),
        "select_first" => select_profile(true),
        "probe_settings" => probe_settings(),
        "probe_all" => submit(ClientCommand::ProbeProfiles {
            subscription_uuid: None,
        }),
        _ => runtime_action(operation),
    }
}

fn runtime_action(operation: &str) -> serde_json::Value {
    match operation {
        "rollback" => submit(ClientCommand::RollbackRuntime),
        "revert" => submit(ClientCommand::RevertRuntime),
        "save" => submit(ClientCommand::SaveRuntime),
        "status" => status(),
        "disconnect" => {
            with_session(|session| session.client.send(ClientCommand::Disconnect));
            status()
        }
        "shutdown" => shutdown(),
        _ => json!({"error": "unsupported acceptance operation"}),
    }
}

fn select_profile(first: bool) -> serde_json::Value {
    let selected = with_session(|session| {
        let mut profiles = session.client.snapshot().profiles.into_iter();
        if first {
            profiles.next()
        } else {
            profiles.next_back()
        }
    });
    let Some(profile) = selected.flatten() else {
        return json!({"error":"missing profile"});
    };
    submit(ClientCommand::SelectProfile {
        profile_uuid: profile.profile_uuid,
    })
}

fn probe_settings() -> serde_json::Value {
    use vpn_presentation::session::{ProbeMethod, ProbeSettings};
    submit(ClientCommand::SetProbeSettings {
        settings: ProbeSettings {
            url: "http://health.fixture.invalid/check".into(),
            method: ProbeMethod::Proxy,
            tun_method: ProbeMethod::Proxy,
            warmup: false,
            attempts: 1,
            ..Default::default()
        },
    })
}

fn replace_active(payload: String) -> serde_json::Value {
    let active = with_session(|session| session.client.snapshot().active_profile_uuid);
    let Some(profile_uuid) = active.flatten() else {
        return json!({"error": "no active profile"});
    };
    submit(ClientCommand::UpdateProfile {
        profile_uuid,
        text: vpn_presentation::session::Secret::new(payload),
        title: None,
    })
}

fn submit(command: ClientCommand) -> serde_json::Value {
    match with_session(|session| session.client.send(command)) {
        Some(Ok(request)) => json!({"request": request.0}),
        _ => json!({"error": "acceptance command submission failed"}),
    }
}

fn status() -> serde_json::Value {
    with_session(|session| {
        let snapshot = session.client.snapshot();
        json!({"completed": snapshot.completed_request.map(|request| request.0),
            "error": snapshot.last_error.map(|error| format!("{error:?}")),
            "connection": format!("{:?}", snapshot.connection),
            "active": snapshot.active_mode.map(|mode| format!("{mode:?}")),
            "dirty": snapshot.routing.dirty,
            "can_rollback": snapshot.routing.can_rollback,
            "pending_reconnect": snapshot.routing.pending_reconnect.is_some(),
            "update_error": snapshot.routing.update_error.map(|error| format!("{error:?}")),
            "reachable": snapshot.profile_latencies.values().filter(|v| matches!(v, vpn_presentation::session::ProfileLatency::Reachable {..})).count(),
            "profiles": snapshot.profiles.len(), "cleanup": snapshot.cleanup_required})
    })
    .unwrap_or_else(|| json!({"error": "acceptance session missing"}))
}

fn shutdown() -> serde_json::Value {
    let session = SESSION.lock().ok().and_then(|mut session| session.take());
    let Some(AndroidSession {
        client,
        controller,
        refresh,
        periodic,
    }) = session
    else {
        return json!({"stopped": true});
    };
    drop((controller, refresh, periodic));
    match Arc::try_unwrap(client) {
        Ok(mut client) => match client.shutdown() {
            Ok(()) => json!({"stopped": true}),
            Err(error) => json!({"error": format!("{error:?}")}),
        },
        Err(_) => json!({"error": "acceptance client still attached"}),
    }
}
