//! Compaction in a host: heiko-compaction is Luau now (ADR 0050), run by
//! heiko-luau-plugins, so these tests install the app's plugins, the Luau
//! half among them. An idle chat is compacted in its own conversation,
//! from its connection's cache; a message stops it; and a long chat left
//! idle compacts by itself before its cache lapses; and a large output
//! is pruned into heiko's archive for the repository.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{path::Path, time::Duration};

use heiko_agent::{agent::Agent, event::RunEvent};
use heiko_testing::scripted::ScriptedModel;
use heiko_ui_state::{models::ModelChoice, view::Item};

use crate::common::host::{
    REPO,
    WAIT,
    checkout_of,
    host,
    host_in_dir,
    host_of,
    runtime,
    until_end,
    wait_until_done,
};

/// An idle chat is compacted in its own conversation: on the connection
/// that served it, with the instructions and tools of its last request,
/// so the summary reads the chat from that connection's prompt cache.
/// The rewrite says it was an idle one, and the chat goes on from the
/// summary and the turn it kept.
#[test]
fn an_idle_chat_is_compacted_from_its_cache() {
    use heiko_ai::{client::OpenAi, ws::proto::pool::Limits};
    use heiko_testing::fake_openai::{FakeOpenAi, LocalConnector, Reply};

    let fake = FakeOpenAi::new(vec![
        Reply::text("resp_1", "read the first"),
        Reply::text("resp_2", "read the second"),
        Reply::text("resp_3", "## Goal\nRead two long texts."),
        // heiko-memory keeps what the summary drops.
        Reply::text("resp_4", "nothing to keep"),
        Reply::text("resp_5", "back"),
    ])
    .report_cache();
    let address = fake.listen();
    let runtime = runtime();
    let store = runtime.block_on(heiko_store_sqlite::memory()).unwrap();
    let client = {
        let _guard = runtime.enter();
        OpenAi::with_connector(LocalConnector(address), Limits::default())
    };
    let agent = Agent::new(client.clone()).name("coder");
    let root = tempfile::tempdir().unwrap().keep();
    let (host, mut events) = host_of(runtime, store, agent, &root);

    // Two turns, each longer than what compaction keeps: the first is
    // summarized, the second kept.
    let long = |word: &str| format!("{word} ").repeat(20_000);
    let chat = host
        .block_on(host.start(&long("first"), &ModelChoice::default(), REPO))
        .unwrap()
        .id;
    until_end(&mut events);
    wait_until_done(&host, &chat);
    host.block_on(host.resume(&chat, &long("second"), &ModelChoice::default()))
        .unwrap();
    until_end(&mut events);
    wait_until_done(&host, &chat);

    let compacted = host
        .block_on(host.compact_idle(&chat))
        .unwrap()
        .expect("compacted");
    assert_eq!(&*compacted.plugin, heiko_luau_plugins::NAME);
    assert!(compacted.tokens_after < compacted.tokens_before / 2);
    let received = fake.received();
    let (last, summary) = (&received[1], &received[2]);
    assert_eq!(summary.connection, last.connection);
    assert_eq!(summary.body["prompt_cache_key"], chat.0.as_ref());
    for field in ["model", "instructions", "tools", "reasoning"] {
        assert_eq!(summary.body[field], last.body[field], "{field}");
    }
    // The chat up to the summarized turn comes from cache.
    assert!(
        summary.cached_tokens >= received[0].input_tokens,
        "{} cached of {}",
        summary.cached_tokens,
        received[0].input_tokens
    );
    let rewritten =
        std::iter::from_fn(|| events.try_recv().ok()).find_map(|event| {
            match event {
                RunEvent::ContextRewritten { run, trigger, .. }
                    if run == chat =>
                {
                    Some(trigger)
                }
                _ => None,
            }
        });
    assert_eq!(rewritten, Some(heiko_agent::plugin::Trigger::Idle));

    host.block_on(host.resume(&chat, "back", &ModelChoice::default()))
        .unwrap();
    until_end(&mut events);
    wait_until_done(&host, &chat);
    let next = fake.received().last().unwrap().body.to_string();
    assert!(next.contains("Read two long texts."), "{next}");
    assert!(next.contains("second second"));
    assert!(!next.contains("first first"));
    let history = host.block_on(host.history()).unwrap();
    let view = history.iter().find(|view| view.id == chat).unwrap();
    assert!(
        view.items
            .iter()
            .any(|item| matches!(item, Item::Rewrite { idle: true, .. })),
        "{:?}",
        view.items
    );
    let luau = view.plugin_states[heiko_luau_plugins::NAME].json();
    assert_eq!(
        luau["rewrites"]["rewrite-0"]["says"].as_str(),
        Some("Compacted while idle")
    );
    assert!(
        luau["rewrites"]["rewrite-0"]["body"]
            .to_string()
            .contains("Read two long texts."),
        "expected compaction Spine card body in history: {luau}"
    );
}

/// A message for a chat being compacted while idle stops the
/// compaction: the chat goes on from its transcript as it was, and
/// nothing of the summary is stored.
#[test]
fn a_message_stops_an_idle_compaction() {
    let llm = ScriptedModel::new()
        .turn(|t| t.text("read the first"))
        .turn(|t| t.text("read the second"))
        .turn(|t| t.text("## Goal").stall(Duration::from_secs(600)))
        .turn(|t| t.text("went on"));
    let (host, mut events) = host(llm.clone());
    let long = |word: &str| format!("{word} ").repeat(20_000);
    let chat = host
        .block_on(host.start(&long("first"), &ModelChoice::default(), REPO))
        .unwrap()
        .id;
    until_end(&mut events);
    wait_until_done(&host, &chat);
    host.block_on(host.resume(&chat, &long("second"), &ModelChoice::default()))
        .unwrap();
    until_end(&mut events);
    wait_until_done(&host, &chat);

    let compacted = host.block_on(async {
        let compacting = host.compact_idle(&chat);
        let message = async {
            while llm.requests().len() < 3 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            host.resume(&chat, "go on", &ModelChoice::default())
                .await
                .unwrap();
        };
        tokio::join!(compacting, message).0
    });
    assert_eq!(compacted.unwrap(), None);
    until_end(&mut events);
    wait_until_done(&host, &chat);
    let requests = llm.requests();
    assert_eq!(requests.len(), 4);
    let went_on = format!("{:?}", requests[3].transcript);
    assert!(went_on.contains("first first"));
    assert!(!went_on.contains("<summary>"));
    let history = host.block_on(host.history()).unwrap();
    let view = history.iter().find(|view| view.id == chat).unwrap();
    assert!(
        !view
            .items
            .iter()
            .any(|item| matches!(item, Item::Rewrite { .. }))
    );
}

/// A long chat left idle is compacted by itself shortly before its
/// connection's prompt cache lapses, and says so.
#[test]
fn a_long_idle_chat_compacts_before_its_cache_lapses() {
    use heiko_ai::{client::OpenAi, ws::proto::pool::Limits};
    use heiko_testing::fake_openai::{FakeOpenAi, LocalConnector, Reply};

    let fake = FakeOpenAi::new(vec![
        Reply::text("resp_1", "read the first"),
        Reply::text("resp_2", "read the second"),
        Reply::text("resp_3", "## Goal\nRead two long texts."),
        Reply::text("resp_4", "nothing to keep"),
    ])
    .report_cache();
    let address = fake.listen();
    let runtime = runtime();
    let store = runtime.block_on(heiko_store_sqlite::memory()).unwrap();
    let client = {
        let _guard = runtime.enter();
        OpenAi::with_connector(
            LocalConnector(address),
            Limits {
                cache_lifetime: Duration::from_secs(3),
                ..Limits::default()
            },
        )
    };
    let agent = Agent::new(client.clone()).name("coder");
    let root = tempfile::tempdir().unwrap().keep();
    let (host, mut events) = host_of(runtime, store, agent, &root);
    let host =
        std::sync::Arc::new(host.with_provider(std::sync::Arc::new(
            heiko_chatgpt::Over::new(client),
        )));

    // More than half the window, and a last turn longer than what
    // compaction keeps.
    let chat = host
        .block_on(host.start(
            &"first ".repeat(100_000),
            &ModelChoice::default(),
            REPO,
        ))
        .unwrap()
        .id;
    until_end(&mut events);
    wait_until_done(&host, &chat);
    // The lapse counts from the connection's last use, in the turn below.
    // The test sees that turn end late under load, so it counts from
    // before the turn: a lower bound that holds however late it looks.
    let began = std::time::Instant::now();
    host.block_on(host.resume(
        &chat,
        &"second ".repeat(12_000),
        &ModelChoice::default(),
    ))
    .unwrap();
    until_end(&mut events);
    wait_until_done(&host, &chat);
    host.watch_idle(&chat);

    let deadline = std::time::Instant::now() + WAIT;
    let trigger = loop {
        assert!(std::time::Instant::now() < deadline, "no compaction");
        match events.try_recv() {
            Ok(RunEvent::ContextRewritten { run, trigger, .. })
                if run == chat =>
            {
                break trigger;
            }
            Ok(_) => {}
            Err(_) => std::thread::sleep(Duration::from_millis(10)),
        }
    };
    assert_eq!(trigger, heiko_agent::plugin::Trigger::Idle);
    // Nine tenths of the way to the lapse, 2.7 s, in the pool's time,
    // which is as of its last tick, a second apart: well after the turn,
    // not at once, though up to a tick short of 2.7 s.
    assert!(
        began.elapsed() >= Duration::from_secs(1),
        "{:?}",
        began.elapsed()
    );
    let summary = &fake.received()[2];
    assert!(summary.cached_tokens > 0);
}

/// A large `exec_command` output reaches the model pruned, with the
/// whole of it archived in heiko's directory for the repository, readable
/// only by the person; the call's card says what was kept, live and from
/// history.
#[test]
fn a_large_output_is_pruned_into_heiko_s_archive() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    // Over output pruning's 10,000 estimated tokens.
    let command = "for i in $(seq 1 1200); do \
                   echo \"::::::::::::::::::::::::: line $i\"; done";
    let llm = ScriptedModel::new()
        .turn(|t| {
            t.tool_call(
                "codemode",
                serde_json::json!({
                    "code": format!(
                        "-- @options: {{\"max_output_tokens\": 50000}}\n\
                         return tools.exec_command({{ cmd = [=[{command}]=] }}).output"
                    ),
                }),
            )
        })
        .turn(|t| t.text("built"));
    // `heiko-fast-compaction` is opt-in by default; enable all built-in Luau
    // plugins for this pruning test before starting the host.
    crate::common::enable_all_luau_plugins(data.path());
    let (host, mut events) =
        host_in_dir(data.path(), llm, checkout_of(dir.path()));
    // The decider finds every chunk it is asked about disposable: the first and
    // last stay anyway.
    let host = host.with_service(heiko_decide::Upstream(std::sync::Arc::new(
        heiko_decide::fake::FakeDecider::predicates(|_| 0.0),
    )));
    let mut view = host
        .block_on(host.start("build it", &ModelChoice::default(), REPO))
        .unwrap();
    for event in until_end(&mut events) {
        view.apply(&event);
    }
    wait_until_done(&host, &view.id);
    let cut_of = |view: &heiko_ui_state::view::RunView| {
        view.items.iter().find_map(|item| match item {
            Item::Tool(card) if card.tool == "codemode" => card.cut.clone(),
            _ => None,
        })
    };
    let cut = cut_of(&view).expect("the card says what was cut");
    assert_eq!(cut.lines, 1203);
    assert!(cut.kept < cut.lines / 10, "{cut:?}");
    let archive = Path::new(&cut.archive);
    assert!(
        archive.starts_with(data.path().join("repos")),
        "{} is not in heiko's directory",
        archive.display()
    );
    assert!(archive.parent().unwrap().ends_with("archive"));
    let mode = |path: &Path| {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    };
    assert_eq!(mode(archive), 0o600);
    assert_eq!(mode(archive.parent().unwrap()), 0o700);
    let whole = std::fs::read_to_string(archive).unwrap();
    assert!(whole.contains(":: line 600\n"));
    // With a key, pruning runs, and its status says so.
    let luau: heiko_luau_plugins::ui::State = serde_json::from_value(
        view.plugin_states[heiko_luau_plugins::NAME].json().clone(),
    )
    .unwrap();
    let pruning = &luau.plugins[heiko_luau_plugins::names::FAST_COMPACTION];
    assert_eq!(pruning.state["on"], true);
    assert_eq!(pruning.state["outputs"].as_array().unwrap().len(), 1);

    let history = host.block_on(host.history()).unwrap();
    assert_eq!(cut_of(&history[0]), Some(cut));
}
