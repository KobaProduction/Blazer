use egui::text::CCursorRange;
use egui::text_edit::TextEditOutput;
use egui::text_selection::text_cursor_state::{ccursor_next_word, ccursor_previous_word};
use egui::{Popup, PopupCloseBehavior, Response, SetOpenCommand, TextEdit, Ui, ViewportCommand};
use vpn_presentation::localization::{Key, Locale, text};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TextActions {
    Searchable,
    Private,
    Masked,
    ReadOnly,
}

impl TextActions {
    pub(super) fn show(self, ui: &mut Ui, locale: Locale, edit: TextEdit<'_>) -> TextEditOutput {
        let mut field = edit.password(self == Self::Masked).show(ui);
        if field.response.enabled() && ui.input(|input| input.has_touch_screen()) {
            self.touch_menu(locale, &mut field);
        }
        field
    }

    fn touch_menu(self, locale: Locale, field: &mut TextEditOutput) {
        let response = (*field.response).clone();
        let Some(reopen) = self.prepare_menu(&response, field) else {
            return;
        };
        let selection_id = Popup::default_response_id(&response).with("selection");
        // Opening a menu item can take focus from the editor on touch down.
        // Keep the selection the menu was opened for until an action is chosen.
        if reopen {
            save_menu_selection(&response, selection_id, field.cursor_range);
        } else {
            field.cursor_range = response.ctx.data(|data| data.get_temp(selection_id));
        }
        if let Some(action) = self.show_menu(locale, field, reopen) {
            apply_action(&response, field, action);
            save_menu_selection(&response, selection_id, field.cursor_range);
        }
    }

    fn prepare_menu(self, response: &Response, field: &mut TextEditOutput) -> Option<bool> {
        field.cursor_range = field.state.cursor.range(&field.galley);
        if response.long_touched() {
            select_at_touch(response, field, self);
        }
        let reopen = response.long_touched()
            || self.has_selection(field) && (response.double_clicked() || response.drag_stopped());
        let popup_id = Popup::default_response_id(response);
        let selection_id = popup_id.with("selection");
        let closed = !Popup::is_id_open(&response.ctx, popup_id) || response.clicked();
        if !reopen && (closed || response.changed()) {
            Popup::close_id(&response.ctx, popup_id);
            response
                .ctx
                .data_mut(|data| data.remove::<CCursorRange>(selection_id));
            return None;
        }
        Some(reopen)
    }

    fn show_menu(self, locale: Locale, field: &TextEditOutput, reopen: bool) -> Option<Action> {
        let response = &*field.response;
        let selected = self.has_selection(field);
        Popup::menu(response)
            .open_memory(reopen.then_some(SetOpenCommand::Bool(true)))
            .anchor(egui::pos2(
                field.text_clip_rect.left(),
                menu_y(response, field),
            ))
            .align(egui::RectAlign::TOP_START)
            .gap(4.0)
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| self.menu_actions(ui, locale, field, selected))
            .and_then(|result| result.inner)
    }

    fn has_selection(self, field: &TextEditOutput) -> bool {
        self != Self::Masked
            && field
                .cursor_range
                .is_some_and(|range| !range.slice_str(field.galley.text()).is_empty())
    }

    fn menu_actions(
        self,
        ui: &mut Ui,
        locale: Locale,
        field: &TextEditOutput,
        selected: bool,
    ) -> Option<Action> {
        let actions = self.available_actions(field, selected);
        ui.spacing_mut().interact_size.y = 36.0;
        for (visible, label, action) in actions {
            if visible && ui.button(text(locale, label)).clicked() {
                if action != Action::SelectAll {
                    ui.close();
                }
                return Some(action);
            }
        }
        None
    }

    fn available_actions(self, field: &TextEditOutput, selected: bool) -> [(bool, Key, Action); 5] {
        let editable = self != Self::ReadOnly;
        let all = CCursorRange::select_all(&field.galley);
        [
            (selected, Key::CopyText, Action::Copy),
            (selected && editable, Key::CutText, Action::Cut),
            (editable, Key::Paste, Action::Paste),
            (
                !all.is_empty() && !field.cursor_range.is_some_and(|range| range.contains(all)),
                Key::SelectAllText,
                Action::SelectAll,
            ),
            (
                cfg!(target_os = "android") && selected && self == Self::Searchable,
                Key::SearchSelectedText,
                Action::Search,
            ),
        ]
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Copy,
    Cut,
    Paste,
    SelectAll,
    Search,
}

fn select_at_touch(response: &Response, field: &mut TextEditOutput, actions: TextActions) {
    response.request_focus();
    let Some(pos) = response.interact_pointer_pos() else {
        return;
    };
    let at = field.galley.cursor_from_pos(pos - field.galley_pos);
    if field
        .cursor_range
        .is_some_and(|range| !range.is_empty() && range.contains(CCursorRange::one(at)))
    {
        return;
    }
    let text = field.galley.text();
    let range = if actions == TextActions::Masked {
        CCursorRange::one(at)
    } else {
        CCursorRange::two(ccursor_previous_word(text, at), ccursor_next_word(text, at))
    };
    set_selection(field, range);
}

fn menu_y(response: &Response, field: &TextEditOutput) -> f32 {
    let Some(range) = field.cursor_range else {
        return response.rect.bottom();
    };
    let cursor = field.galley.pos_from_cursor(range.primary);
    (field.galley_pos.y + cursor.top())
        .clamp(field.text_clip_rect.top(), field.text_clip_rect.bottom())
}

fn apply_action(response: &Response, field: &mut TextEditOutput, action: Action) {
    response.request_focus();
    if let Some(range) = field.cursor_range {
        set_selection(field, range);
    }
    let ctx = &response.ctx;
    let selected = || {
        field
            .cursor_range
            .map_or("", |range| range.slice_str(field.galley.text()))
    };
    match action {
        Action::Copy => ctx.copy_text(selected().to_owned()),
        Action::Cut => ctx.send_viewport_cmd(ViewportCommand::RequestCut),
        Action::Paste => ctx.send_viewport_cmd(ViewportCommand::RequestPaste),
        Action::SelectAll => set_selection(field, CCursorRange::select_all(&field.galley)),
        Action::Search => ctx.data_mut(|data| {
            data.insert_temp(web_search_id(), selected().to_owned());
        }),
    }
}

fn save_menu_selection(response: &Response, id: egui::Id, selection: Option<CCursorRange>) {
    response.ctx.data_mut(|data| {
        if let Some(range) = selection {
            data.insert_temp(id, range);
        } else {
            data.remove::<CCursorRange>(id);
        }
    });
}

fn set_selection(field: &mut TextEditOutput, range: CCursorRange) {
    field.cursor_range = Some(range);
    field.state.cursor.set_char_range(Some(range));
    field
        .state
        .clone()
        .store(&field.response.ctx, field.response.id);
    field.response.ctx.request_repaint();
}

fn web_search_id() -> egui::Id {
    egui::Id::unique("text_edit.web_search")
}

/// Takes the query explicitly selected for the Android search activity.
#[cfg(target_os = "android")]
pub fn take_web_search(ctx: &egui::Context) -> Option<String> {
    ctx.data_mut(|data| data.remove_temp(web_search_id()))
}
