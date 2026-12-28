//! Android adapters for the application ports.

mod observatory;
mod runtime;
mod runtime_protocol;
mod tunnel;

use std::sync::Arc;

use crate::client_store::CatalogProtection;
use jni::objects::{Global, JByteArray, JClass, JString, JValue};
use jni::{Env, JavaVM, jni_sig, jni_str};
use vpn_application::client::ClientError;

pub use tunnel::AndroidEngine;

pub struct AndroidPlatform {
    vm: JavaVM,
    hooks: Global<JClass<'static>>,
}

impl AndroidPlatform {
    pub fn new(env: &mut Env<'_>, hooks: &JClass<'_>) -> jni::errors::Result<Self> {
        Ok(Self {
            vm: env.get_java_vm()?,
            hooks: env.new_global_ref(hooks)?,
        })
    }

    fn seal(&self, input: &[u8], encrypt: bool) -> jni::errors::Result<Vec<u8>> {
        self.vm.attach_current_thread(|env| {
            let input = env.byte_array_from_slice(input)?;
            let output = env
                .call_static_method(
                    &*self.hooks,
                    jni_str!("sealCatalog"),
                    jni_sig!("([BZ)[B"),
                    &[JValue::Object(&input), JValue::Bool(encrypt)],
                )?
                .l()?;
            let output = JByteArray::cast_local(env, output)?;
            env.convert_byte_array(&output)
        })
    }

    fn boolean_hook(&self, method: &jni::strings::JNIStr) -> jni::errors::Result<bool> {
        self.vm.attach_current_thread(|env| {
            env.call_static_method(&*self.hooks, method, jni_sig!("()Z"), &[])?
                .z()
        })
    }

    fn open_tunnel(&self) -> jni::errors::Result<i32> {
        self.vm.attach_current_thread(|env| {
            env.call_static_method(&*self.hooks, jni_str!("openTunnel"), jni_sig!("()I"), &[])?
                .i()
        })
    }

    fn start_tunnel(&self, config: &str) -> jni::errors::Result<bool> {
        self.config_hook(jni_str!("startTunnel"), config)
    }

    fn config_hook(
        &self,
        method: &jni::strings::JNIStr,
        config: &str,
    ) -> jni::errors::Result<bool> {
        self.vm.attach_current_thread(|env| {
            let config = env.new_string(config)?;
            env.call_static_method(
                &*self.hooks,
                method,
                jni_sig!("(Ljava/lang/String;)Z"),
                &[JValue::Object(&config)],
            )?
            .z()
        })
    }

    fn system_dns(&self) -> Option<serde_json::Value> {
        let reply = self
            .vm
            .attach_current_thread(|env| {
                let result = env
                    .call_static_method(
                        &*self.hooks,
                        jni_str!("underlyingDns"),
                        jni_sig!("()Ljava/lang/String;"),
                        &[],
                    )?
                    .l()?;
                if result.is_null() {
                    return Ok(None);
                }
                let reply = JString::cast_local(env, result)?;
                Self::decode_reply(env, reply)
            })
            .ok()??;
        serde_json::from_str(&reply).ok()
    }

    fn offline_probe(&self, profile: &str) -> jni::errors::Result<Option<String>> {
        self.vm.attach_current_thread(|env| {
            let input = env.new_string(profile)?;
            let result = env
                .call_static_method(
                    &*self.hooks,
                    jni_str!("offlineProbe"),
                    jni_sig!("(Ljava/lang/String;)Ljava/lang/String;"),
                    &[JValue::Object(&input)],
                )?
                .l()?;
            if result.is_null() {
                return Ok(None);
            }
            let reply = JString::cast_local(env, result)?;
            Ok(Some(reply.mutf8_chars(env)?.to_string()))
        })
    }

    fn runtime_config(&self, handle: i64, request: &str) -> jni::errors::Result<Option<String>> {
        self.vm.attach_current_thread(|env| {
            let input = env.new_string(request)?;
            let result = env
                .call_static_method(
                    &*self.hooks,
                    jni_str!("runtimeConfig"),
                    jni_sig!("(JLjava/lang/String;)Ljava/lang/String;"),
                    &[JValue::Long(handle), JValue::Object(&input)],
                )?
                .l()?;
            if result.is_null() {
                return Ok(None);
            }
            let reply = JString::cast_local(env, result)?;
            Self::decode_reply(env, reply)
        })
    }
    fn decode_reply(env: &mut Env<'_>, reply: JString<'_>) -> jni::errors::Result<Option<String>> {
        let units = env
            .call_method(&reply, jni_str!("length"), jni_sig!("()I"), &[])?
            .i()?;
        if units < 0 || units as usize > runtime_protocol::MAX_MESSAGE_BYTES {
            return Ok(None);
        }
        let decoded = reply.try_to_string(env)?;
        Ok((decoded.len() <= runtime_protocol::MAX_MESSAGE_BYTES).then_some(decoded))
    }

    fn tunnel_handle(&self) -> jni::errors::Result<i64> {
        self.vm.attach_current_thread(|env| {
            env.call_static_method(&*self.hooks, jni_str!("tunnelHandle"), jni_sig!("()J"), &[])?
                .j()
        })
    }

    fn tunnel_route_loss_millis(&self) -> jni::errors::Result<i64> {
        self.vm.attach_current_thread(|env| {
            env.call_static_method(
                &*self.hooks,
                jni_str!("tunnelRouteLossMillis"),
                jni_sig!("()J"),
                &[],
            )?
            .j()
        })
    }

    fn selector_ready(&self, handle: i64) -> jni::errors::Result<bool> {
        self.vm.attach_current_thread(|env| {
            env.call_static_method(
                &*self.hooks,
                jni_str!("selectorControlReady"),
                jni_sig!("(J)Z"),
                &[JValue::Long(handle)],
            )?
            .z()
        })
    }

    fn select_outbound(&self, handle: i64, group: &str, member: &str) -> jni::errors::Result<bool> {
        self.vm.attach_current_thread(|env| {
            let group = env.new_string(group)?;
            let member = env.new_string(member)?;
            env.call_static_method(
                &*self.hooks,
                jni_str!("selectOutbound"),
                jni_sig!("(JLjava/lang/String;Ljava/lang/String;)Z"),
                &[
                    JValue::Long(handle),
                    JValue::Object(&group),
                    JValue::Object(&member),
                ],
            )?
            .z()
        })
    }
}

pub struct AndroidProtection(pub Arc<AndroidPlatform>);

impl CatalogProtection for AndroidProtection {
    fn protect(&self, plaintext: &[u8]) -> Result<Vec<u8>, ClientError> {
        self.0
            .seal(plaintext, true)
            .map_err(|_| ClientError::StorageUnavailable)
    }

    fn unprotect(&self, ciphertext: &[u8]) -> Result<Vec<u8>, ClientError> {
        self.0
            .seal(ciphertext, false)
            .map_err(|_| ClientError::StorageCorrupt)
    }
}
