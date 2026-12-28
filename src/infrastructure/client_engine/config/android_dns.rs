use super::{ClientError, MAIN_INGRESS, Value, json};

pub(super) fn configure(
    document: &mut Value,
    system: impl FnOnce() -> Option<Value>,
) -> Result<(), ClientError> {
    let dns = &mut document["inbounds"][MAIN_INGRESS]["dns"];
    if dns["servers"] == json!(["system"]) {
        let servers = system()
            .filter(|value| value.as_array().is_some_and(|servers| !servers.is_empty()))
            .ok_or(ClientError::EngineReadiness)?;
        dns["servers"] = json!([super::dns::BOOTSTRAP]);
        document["dns"] = super::dns::bootstrap_group(servers);
    }
    Ok(())
}

#[cfg(target_os = "android")]
pub(in crate::client_engine) fn configured(
    mut document: Value,
    system: impl FnOnce() -> Option<Value>,
) -> Result<Value, ClientError> {
    configure(&mut document, system)?;
    Ok(document)
}

pub(crate) fn android_system_dns_edit(servers: &Value) -> Value {
    let path = format!("/dns/groups/{}/servers", super::dns::BOOTSTRAP);
    json!({"op":"set", "path":path, "value":servers})
}
