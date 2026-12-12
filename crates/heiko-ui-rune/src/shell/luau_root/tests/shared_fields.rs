use super::*;

fn shared_scope() -> heiko_ui_state::client_fields::Scope {
    use heiko_crdt::dot::ReplicaId;

    heiko_ui_state::client_fields::Scope {
        host: ReplicaId::from_bytes([11; 16]).to_string(),
        workflow: "issues/edit".to_owned(),
        project: "work".to_owned(),
        entity: heiko_ui_client::RecordId::new("is-42"),
        schema: "issue/v1".to_owned(),
        edit_session: None,
    }
}

fn edit_delta(
    runner: &mut RuneScreenRunner,
    expected_key: Option<&str>,
) -> Box<heiko_ui_state::class_a::ClassAState> {
    let events = runner.state_mut().take_workspace_events();
    assert_eq!(
        events.len(),
        1,
        "one edit must publish exactly one delta: {events:?}"
    );
    let WorkspaceEvent::Ui {
        event,
        class_a: Some(stamp),
    } = events.into_iter().next().unwrap()
    else {
        panic!("expected a native Class A edit event");
    };
    assert_eq!(
        event.plugin,
        heiko_ui_state::client_edit_sessions::NAMESPACE
    );
    assert_eq!(event.value, None);
    let delta = stamp.delta.unwrap();
    if let Some(expected_key) = expected_key {
        assert_eq!(event.key, expected_key);
        assert_eq!(delta.drafts.len(), 1);
        assert!(delta.drafts.contains_key(&(event.plugin, event.key)));
    }
    assert!(runner.state().pending_client_submissions().is_empty());
    delta
}

fn open_shared(
    runner: &mut RuneScreenRunner,
    base: &str,
    initial: &str,
) -> (
    heiko_ui_state::client_edit_sessions::Session,
    Box<heiko_ui_state::class_a::ClassAState>,
) {
    use heiko_ui_state::client_edit_sessions::Open;

    let opened = runner.state_mut().update_workspace(|workspace| {
        let (opened, event) = workspace
            .open_client_edit_session(
                shared_scope(),
                heiko_ui_client::Revision::new(base),
                &[("title".to_owned(), initial.to_owned())].into(),
                heiko_ui_state::class_a::now_nanos(),
            )
            .unwrap();
        (opened, event.into_iter().collect())
    });
    let Open::Created { session, delta } = opened else {
        panic!("a separate replica opens its own session")
    };
    let issued = edit_delta(runner, None);
    assert_eq!(*issued, *delta);
    (session, issued)
}

fn mount_shared(
    runner: &mut RuneScreenRunner,
    session: &heiko_ui_state::client_edit_sessions::Session,
    epoch: u64,
) {
    use heiko_ui_state::client_fields::{Grant, Placement};

    let state = runner.state_mut();
    let owner = state.client_text_field_owner().unwrap();
    let grant = Grant::new(
        owner,
        session.field_scope(),
        std::num::NonZeroU64::new(epoch).unwrap(),
        [("title".to_owned(), Placement::Shared)].into(),
    )
    .unwrap();
    state
        .bind_shared_client_text_fields(grant, session.clone())
        .unwrap();
    runner.invalidate();
    runner.settle();
}

fn receive_edit(
    runner: &mut RuneScreenRunner,
    delta: Box<heiko_ui_state::class_a::ClassAState>,
) {
    runner.state_mut().apply_host_update(
        &HostUpdate::ClassADelta(delta),
        heiko_ui_state::class_a::now_nanos(),
    );
    runner.invalidate();
    runner.settle();
    assert!(
        runner.state_mut().take_workspace_events().is_empty(),
        "remote-only redraw echoed an edit"
    );
}

fn key(runner: &mut RuneScreenRunner, key: Key) {
    runner.send_key(KeyEvent {
        key,
        mods: Mods::default(),
    });
}

fn durable_text(
    runner: &RuneScreenRunner,
    session: &heiko_ui_state::client_edit_sessions::Session,
) -> Option<String> {
    runner.state().with_workspace(|workspace| {
        workspace
            .synced
            .crdt
            .shared_edit_text(session, "title")
            .map(str::to_owned)
    })
}

#[test]
fn client_shared_field_merges_actual_rune_edits_without_echo_and_keeps_local_ime()
 {
    use heiko_crdt::dot::ReplicaId;
    use heiko_ui_state::class_b::PersistedReplica;

    let (mut desktop, desktop_live) = editor_runner();
    let (mut phone, phone_live) = editor_runner();
    phone.state_mut().use_remote_legacy_pages();
    phone.state_mut().client_scope = Some(heiko_remote::outbox::ClientScope {
        host: ReplicaId::from_bytes([11; 16]),
        pairing: "paired-phone".to_owned(),
    });
    phone.resize(520., 844.);
    let (session, created) = open_shared(&mut desktop, "base-r1", "base");
    receive_edit(&mut phone, created.clone());
    mount_shared(&mut desktop, &session, 1);
    mount_shared(&mut phone, &session, 2);
    let field_key = session.field_key("title").unwrap();
    let left = field(&desktop_live);
    let right = field(&phone_live);

    desktop.click(&left.key()).unwrap();
    key(&mut desktop, Key::Home);
    key(&mut desktop, Key::Text("前".into()));
    let insertion = edit_delta(&mut desktop, Some(&field_key));
    desktop.paste_content(rune::ClipboardContent::new("α"));
    let paste = edit_delta(&mut desktop, Some(&field_key));
    assert_eq!(durable_text(&desktop, &session).as_deref(), Some("前αbase"));
    key(&mut desktop, Key::Backspace);
    let deletion = edit_delta(&mut desktop, Some(&field_key));
    assert_eq!(durable_text(&desktop, &session).as_deref(), Some("前base"));

    phone.click(&right.key()).unwrap();
    key(&mut phone, Key::End);
    key(&mut phone, Key::Text("後".into()));
    let phone_text = edit_delta(&mut phone, Some(&field_key));
    phone.ime(Ime::Preedit("にほ".into(), Some((6, 6)), Vec::new()));
    assert!(phone.state_mut().take_workspace_events().is_empty());
    for delta in [
        paste,
        insertion.clone(),
        deletion,
        insertion,
        created.clone(),
    ] {
        receive_edit(&mut phone, delta);
    }
    receive_edit(&mut desktop, phone_text);
    assert_eq!(
        durable_text(&desktop, &session).as_deref(),
        Some("前base後")
    );
    assert_eq!(durable_text(&phone, &session).as_deref(), Some("前base後"));

    phone.resize(1120., 844.);
    assert_eq!(field(&phone_live).handle, right.handle);
    assert!(textbox(&phone, &right).focused);
    let edit = phone.state().client_editors.native(&right).unwrap();
    assert_eq!(edit.text, "前base後");
    assert_eq!(edit.preedit(), Some(("にほ", Some((6, 6)))));
    assert_eq!(
        (edit.anchor, edit.focus),
        (edit.text.len(), edit.text.len())
    );
    assert!(textbox(&phone, &right).text.unwrap().contains("にほ"));
    phone.ime(Ime::Commit("日本".into()));
    let committed = edit_delta(&mut phone, Some(&field_key));
    receive_edit(&mut desktop, committed);
    assert_eq!(
        durable_text(&desktop, &session).as_deref(),
        Some("前base後日本")
    );
    assert_eq!(
        durable_text(&phone, &session).as_deref(),
        Some("前base後日本")
    );

    for runner in [&mut desktop, &mut phone] {
        runner.state_mut().clear_client_text_fields();
        runner.invalidate();
        runner.settle();
        assert!(runner.state_mut().take_workspace_events().is_empty());
        assert_eq!(
            durable_text(runner, &session).as_deref(),
            Some("前base後日本")
        );

        let dir = tempfile::tempdir().unwrap();
        runner
            .state()
            .with_workspace(|workspace| {
                workspace.persisted_replica().store(dir.path())
            })
            .unwrap();
        let persisted = PersistedReplica::load(dir.path()).unwrap();
        runner.state_mut().update_workspace(|workspace| {
            let events = workspace.restore_replica(
                persisted,
                heiko_ui_state::class_a::now_nanos(),
            );
            ((), events)
        });
        runner.state_mut().select_workspace_project(&"work".into());
        runner.state_mut().navigate_workspace(Route::inbox());
        runner.state_mut().take_workspace_events();
        assert_eq!(
            durable_text(runner, &session).as_deref(),
            Some("前base後日本")
        );
        mount_shared(runner, &session, 3);
    }
    let reopened = field(&desktop_live);
    assert_eq!(
        textbox(&desktop, &reopened).text.as_deref(),
        Some("前base後日本")
    );
    assert!(desktop.state_mut().cancel_shared_client_text_fields());
    let cancelled = edit_delta(&mut desktop, None);
    receive_edit(&mut phone, cancelled);
    receive_edit(&mut phone, created);
    assert!(durable_text(&desktop, &session).is_none());
    assert!(durable_text(&phone, &session).is_none());
}

#[test]
fn client_shared_field_switch_rejects_stale_ime_and_keeps_both_session_values()
{
    let (mut first, live) = editor_runner();
    let (mut other, _) = editor_runner();
    let (old, _) = open_shared(&mut first, "old-base", "Old draft");
    let (replacement, received) =
        open_shared(&mut other, "new-base", "New draft");
    mount_shared(&mut first, &old, 1);
    let stale = field(&live);
    first.click(&stale.key()).unwrap();
    first.ime(Ime::Preedit("古い".into(), Some((6, 6)), Vec::new()));
    assert!(
        first
            .state()
            .client_editors
            .native(&stale)
            .unwrap()
            .is_composing()
    );
    receive_edit(&mut first, received);
    assert!(
        first
            .state()
            .client_editors
            .native(&stale)
            .unwrap()
            .is_composing()
    );
    mount_shared(&mut first, &replacement, 2);
    let current = field(&live);
    assert_ne!(stale.handle, current.handle);
    first.ime(Ime::Commit("expired".into()));
    let weak = Arc::downgrade(&live);
    edit_field(first.state_mut(), &weak, &stale).replace_text("stale callback");
    commit_field(first.state_mut(), &weak, &stale);
    assert!(first.state_mut().take_workspace_events().is_empty());
    assert_eq!(durable_text(&first, &old).as_deref(), Some("Old draft"));
    assert_eq!(
        durable_text(&first, &replacement).as_deref(),
        Some("New draft")
    );

    first.click(&current.key()).unwrap();
    key(&mut first, Key::End);
    key(&mut first, Key::Text("✓".into()));
    let delta =
        edit_delta(&mut first, replacement.field_key("title").as_deref());
    receive_edit(&mut other, delta);
    assert_eq!(
        durable_text(&other, &replacement).as_deref(),
        Some("New draft✓")
    );
}
