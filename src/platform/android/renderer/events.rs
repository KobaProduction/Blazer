use super::*;

pub(super) fn push(handle: jlong, event: InputEvent) {
    if let Some(surface) = current_surface(handle)
        && let Ok(mut input) = surface.input.lock()
    {
        input.push(event);
    }
}

pub(super) fn touch(
    env: &mut Env<'_>,
    _: JClass<'_>,
    handle: jlong,
    action: jint,
    pointer: Pointer<'_>,
) -> jni::errors::Result<()> {
    if let Some(event) = input::touch(action, pointer.id(env)?, pointer.x(env)?, pointer.y(env)?) {
        push(handle, event);
    }
    Ok(())
}

pub(super) fn key(
    env: &mut Env<'_>,
    _: JClass<'_>,
    handle: jlong,
    key: KeyStroke<'_>,
) -> jni::errors::Result<()> {
    push(
        handle,
        InputEvent::Key {
            code: key.code(env)?,
            down: key.down(env)?,
            meta: key.modifiers(env)?,
        },
    );
    Ok(())
}

pub(super) fn text(
    env: &mut Env<'_>,
    _: JClass<'_>,
    handle: jlong,
    value: JString<'_>,
) -> jni::errors::Result<()> {
    push_text(env, handle, &value, egui::Event::Text)
}

pub(super) fn paste(
    env: &mut Env<'_>,
    _: JClass<'_>,
    handle: jlong,
    value: JString<'_>,
) -> jni::errors::Result<()> {
    push_text(env, handle, &value, egui::Event::Paste)
}

pub(super) fn ime(
    env: &mut Env<'_>,
    _: JClass<'_>,
    handle: jlong,
    phase: jint,
    value: JString<'_>,
) -> jni::errors::Result<()> {
    match phase {
        1 => push_text(env, handle, &value, preedit),
        2 => push_text(env, handle, &value, |text| {
            egui::Event::Ime(egui::ImeEvent::Commit(text))
        }),
        3 => {
            push(handle, InputEvent::Egui(preedit(String::new())));
            Ok(())
        }
        _ => Ok(()),
    }
}

pub(super) fn preedit(text: String) -> egui::Event {
    egui::Event::Ime(egui::ImeEvent::Preedit {
        text,
        active_range_chars: None,
    })
}

pub(super) fn delete_surrounding(
    _: &mut Env<'_>,
    _: JClass<'_>,
    handle: jlong,
    before: jint,
    after: jint,
) -> jni::errors::Result<()> {
    let (Ok(before_chars), Ok(after_chars)) = (usize::try_from(before), usize::try_from(after))
    else {
        return Ok(());
    };
    let event = egui::ImeEvent::DeleteSurrounding {
        before_chars,
        after_chars,
    };
    push(handle, InputEvent::Egui(egui::Event::Ime(event)));
    Ok(())
}

pub(super) fn push_text(
    env: &mut Env<'_>,
    handle: jlong,
    value: &JString<'_>,
    map: impl FnOnce(String) -> egui::Event,
) -> jni::errors::Result<()> {
    let text = value.mutf8_chars(env)?.to_string();
    if text.len() <= input::MAX_INPUT_BYTES {
        push(handle, InputEvent::Egui(map(text)));
    }
    Ok(())
}

pub(super) fn imported_qr(
    env: &mut Env<'_>,
    _: JClass<'_>,
    request: QrRequest<'_>,
    status: jint,
    value: JString<'_>,
) -> jni::errors::Result<()> {
    let handle = request.handle(env)?;
    let operation = request.operation(env)?;
    let Some(pending) = current_surface(handle).and_then(|surface| surface.java.take_qr(operation))
    else {
        return Ok(());
    };
    let result = match status {
        0 => Ok(None),
        1 if !value.is_null() => value
            .mutf8_chars(env)
            .ok()
            .map(|text| text.to_string())
            .filter(|text| !text.is_empty() && text.len() <= input::MAX_INPUT_BYTES)
            .map(Some)
            .ok_or(pending.error),
        _ => Err(pending.error),
    };
    let _ = pending.send.send(result);
    Ok(())
}
