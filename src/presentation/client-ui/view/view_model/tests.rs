use super::*;

#[test]
fn profile_editor_prefills_the_source_and_retains_edits_after_failure() {
    let profile = manual_profile();
    let mut state = ViewState::default();
    state.open_profile_editor(&profile);
    let draft = state.profile_editor.as_mut().unwrap();
    assert_eq!(draft.text, "socks5://127.0.0.1:1080");
    draft.text = "edited text".into();
    draft.pending = Some(RequestId(1));
    let mut snapshot = failed_profile();
    state.update_profile_request(&snapshot);
    let draft = state.profile_editor.as_mut().unwrap();
    assert_eq!(draft.text, "edited text");
    assert!(draft.feedback.is_some());
    draft.pending = Some(RequestId(2));
    snapshot.completed_request = Some(RequestId(2));
    snapshot.last_error = None;
    state.update_profile_request(&snapshot);
    assert!(state.profile_editor.is_none());
}

fn manual_profile() -> ProfileSummary {
    ProfileSummary {
        profile_uuid: "profile".into(),
        name: "Server".into(),
        protocol: "SOCKS5".into(),
        server: "127.0.0.1:1080".into(),
        source: Some(vpn_presentation::session::Secret::new(
            "socks5://127.0.0.1:1080",
        )),
        subscription_uuid: None,
    }
}
fn failed_profile() -> ClientSnapshot {
    ClientSnapshot {
        completed_request: Some(RequestId(1)),
        last_error: Some(ClientError::InvalidSubscription),
        ..Default::default()
    }
}

#[test]
fn routing_reconnect_prompt_requires_a_successful_edit_to_the_effective_route() {
    let mut prompt = RoutingReconnectPrompt::default();
    let mut snapshot = ClientSnapshot::default();
    let pending = reconnect_target();
    let request = RequestId(1);
    prompt.track_edit(Some(request), None);
    snapshot.routing.pending_reconnect = Some(pending.clone());
    prompt.update(&snapshot);
    assert!(prompt.confirmation.is_none());
    snapshot.completed_request = Some(request);
    prompt.update(&snapshot);
    assert_eq!(prompt.confirmation.take(), Some(pending.clone()));
    prompt.update(&snapshot);
    assert!(prompt.confirmation.is_none());

    assert_unsuccessful_edits(prompt, snapshot, pending);
}

fn reconnect_target() -> RoutingReconnect {
    use vpn_presentation::session::RoutingSelection;
    RoutingReconnect {
        settings_revision: 1,
        connection_id: "current-connection".into(),
        target: Some(RoutingSelection {
            profile_uuid: "assigned-profile".into(),
            revision: 2,
        }),
    }
}

fn assert_unsuccessful_edits(
    mut prompt: RoutingReconnectPrompt,
    mut snapshot: ClientSnapshot,
    pending: RoutingReconnect,
) {
    let unchanged = RequestId(2);
    prompt.track_edit(Some(unchanged), Some(&pending));
    snapshot.completed_request = Some(unchanged);
    prompt.update(&snapshot);
    assert!(prompt.confirmation.is_none());
    assert_failed_edit(prompt, snapshot, pending);
}

fn assert_failed_edit(
    mut prompt: RoutingReconnectPrompt,
    mut snapshot: ClientSnapshot,
    pending: RoutingReconnect,
) {
    let failed = RequestId(3);
    prompt.track_edit(Some(failed), Some(&pending));
    snapshot.completed_request = Some(failed);
    snapshot.last_error = Some(ClientError::InvalidInput);
    snapshot.routing.pending_reconnect = Some(RoutingReconnect {
        target: None,
        ..pending
    });
    prompt.update(&snapshot);
    assert!(prompt.confirmation.is_none());
    assert!(!prompt.awaiting_edit());

    prompt.confirmation = snapshot.routing.pending_reconnect.take();
    prompt.update(&snapshot);
    assert!(prompt.confirmation.is_none());
}

#[test]
fn subscription_error_dialog_ignores_success_and_deduplicates_manual_failure() {
    let mut errors = SubscriptionErrors::default();
    let events = subscription_events();
    errors.update(&events[..2], true, None);
    assert_eq!(errors.current(), None);
    errors.update(&events, true, Some(ClientError::Network));
    assert_eq!(errors.current(), Some(ClientError::Network));
    errors.dismiss();
    errors.update(&events, true, None);
    assert_eq!(errors.current(), None);

    let mut errors = SubscriptionErrors::default();
    errors.update(&events, false, None);
    errors.update(&events, true, None);
    assert_eq!(errors.current(), None);
    errors.update(&events, false, Some(ClientError::Network));
    assert_eq!(errors.current(), Some(ClientError::Network));
}

fn subscription_events() -> [ClientEvent; 3] {
    [
        ClientEvent {
            sequence: 1,
            kind: ClientEventKind::SubscriptionUpdated,
        },
        ClientEvent {
            sequence: 2,
            kind: ClientEventKind::SubscriptionFallbackUsed,
        },
        ClientEvent {
            sequence: 3,
            kind: ClientEventKind::SubscriptionFailed(ClientError::Network),
        },
    ]
}

#[test]
fn subscription_refresh_feedback_follows_the_matching_request() {
    let mut state = ViewState::default();
    let now = Instant::now();
    let request = RequestId(2);
    state.subscription_refresh = Some(("sub".into(), request));
    let mut snapshot = ClientSnapshot {
        completed_request: Some(RequestId(1)),
        ..ClientSnapshot::default()
    };
    assert_eq!(state.update_catalog_request(&snapshot, now), None);
    assert!(state.subscription_refresh.is_some());
    assert_eq!(state.refreshed_subscription, None);

    snapshot.completed_request = Some(request);
    assert_eq!(state.update_catalog_request(&snapshot, now), None);
    assert!(state.subscription_refresh.is_none());
    assert_eq!(
        state.refreshed_subscription,
        Some(("sub".into(), now + REFRESH_SUCCESS_DURATION))
    );

    assert_refresh_failure(state, snapshot, now);
}
fn assert_refresh_failure(mut state: ViewState, mut snapshot: ClientSnapshot, now: Instant) {
    state.subscription_refresh = Some(("sub".into(), RequestId(3)));
    snapshot.completed_request = Some(RequestId(3));
    snapshot.last_error = Some(ClientError::Network);
    assert_eq!(
        state.update_catalog_request(&snapshot, now),
        Some(ClientError::Network)
    );
    assert_eq!(state.refreshed_subscription, None);
}

#[test]
fn probe_completion_leaves_a_queued_subscription_refresh_pending() {
    let mut state = ViewState::default();
    let now = Instant::now();
    state.subscription_refresh = Some(("sub".into(), RequestId(2)));
    let snapshot = ClientSnapshot {
        completed_request: Some(RequestId(1)),
        ..ClientSnapshot::default()
    };
    assert_eq!(state.update_catalog_request(&snapshot, now), None);
    assert_eq!(
        state.subscription_refresh,
        Some(("sub".into(), RequestId(2)))
    );
    assert_eq!(state.refreshed_subscription, None);
}

#[test]
fn breadcrumbs_trim_navigation_history() {
    use SettingsPage::{Advanced, Index, Subscriptions};
    let mut state = ViewState::default();
    for page in [Index, Subscriptions, Advanced] {
        state.open(Screen::Settings(page));
    }
    state.open(Screen::Settings(Subscriptions));
    assert_eq!(state.screen, Screen::Settings(Subscriptions));
    state.open(Screen::Settings(Index));
    assert_eq!(state.previous(), Some(Screen::Home));
}

#[test]
fn configuration_draft_closes_only_after_acknowledged_success() {
    let mut state = ViewState::default();
    state.open_configuration(ConfigurationKind::Subscription);
    let draft = state.configuration.as_mut().unwrap();
    draft.title = "Updated title".to_owned();
    draft.pending = Some(RequestId(2));
    let mut snapshot = ClientSnapshot {
        completed_request: Some(RequestId(1)),
        ..Default::default()
    };
    state.update_configuration_request(&snapshot);
    assert_eq!(
        state.configuration.as_ref().unwrap().pending,
        Some(RequestId(2))
    );

    assert_rejected_edit(&mut state, &mut snapshot);
    snapshot.completed_request = Some(RequestId(3));
    snapshot.last_error = None;
    state.update_configuration_request(&snapshot);
    assert!(state.configuration.is_none());
}

fn assert_rejected_edit(state: &mut ViewState, snapshot: &mut ClientSnapshot) {
    snapshot.completed_request = Some(RequestId(2));
    snapshot.last_error = Some(ClientError::InvalidSubscription);
    state.update_configuration_request(snapshot);
    let draft = state.configuration.as_mut().unwrap();
    assert_eq!(draft.title, "Updated title");
    assert_eq!(draft.pending, None);
    assert_eq!(
        draft.feedback,
        Some((
            snapshot.revision,
            ErrorNotice::Client(ClientError::InvalidSubscription)
        ))
    );

    draft.pending = Some(RequestId(3));
}

#[test]
fn language_changes_preserve_drafts_screen_and_identity() {
    let mut state = routing_draft();
    state.set_language(Language::English);
    assert_eq!(state.locale, Locale::English);
    assert_eq!(
        state.screen,
        Screen::Settings(SettingsPage::SubscriptionRouting)
    );
    let draft = state.configuration.expect("configuration draft");
    assert_eq!(draft.title, "Name");
    assert_eq!(draft.input, "https://provider.example/private");
    assert_eq!(
        state.subscription_routing_uuid.as_deref(),
        Some("stable-uuid")
    );
}

fn routing_draft() -> ViewState {
    ViewState {
        screen: Screen::Settings(SettingsPage::SubscriptionRouting),
        subscription_routing_uuid: Some("stable-uuid".to_owned()),
        configuration: Some(ConfigurationDraft {
            title: "Name".to_owned(),
            input: "https://provider.example/private".to_owned(),
            ..Default::default()
        }),
        ..Default::default()
    }
}
