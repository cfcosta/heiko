//! Compaction in a host: heiko-compaction is Luau now (ADR 0050), run by
//! heiko-luau-plugins, so these tests install the app's plugins, the Luau
//! half among them. An idle chat is compacted in its own conversation,
//! from its connection's cache; a message stops it; and a long chat left
//! idle compacts by itself before its cache lapses; and a large output
//! is saved in the session's archive.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::time::Duration;

use heiko_agent::{agent::Agent, event::RunEvent};
use heiko_testing::scripted::ScriptedModel;
use heiko_ui_state::{models::ModelChoice, view::Item};

use crate::common::host::{
    WAIT,
    finish_run,
    host,
    host_of,
    resume_and_finish,
    runtime,
    start_and_finish,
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

    // Two turns, each longer than what compaction keeps: the first is
    // summarized, the second kept. Carry the large payload in assistant
    // replies so symbolic I/O does not externalize user prompts before
    // compaction sees them.
    let long = |word: &str| format!("{word} ").repeat(20_000);
    let fake = FakeOpenAi::new(vec![
        Reply::text("resp_1", &long("first")),
        Reply::text("resp_2", &long("second")),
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
    let root = tempfile::tempdir().unwrap();
    let (host, mut events) =
        host_of(runtime, store.clone(), agent, root.path());

    let chat = start_and_finish(&host, &mut events, "read the first");
    resume_and_finish(&host, &mut events, &chat, "read the second");

    let compacted = host
        .block_on(host.compact_idle(&chat))
        .unwrap()
        .unwrap_or_else(|| {
            let drained: Vec<_> = std::iter::from_fn(|| {
                crate::common::host::try_run_event(&mut events).ok()
            })
            .collect();
            panic!(
                "compacted (received={}, events={drained:?})",
                fake.received().len()
            );
        });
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
    let rewritten = std::iter::from_fn(|| {
        crate::common::host::try_run_event(&mut events).ok()
    })
    .find_map(|event| match event {
        RunEvent::ContextRewritten { run, trigger, .. } if run == chat => {
            Some(trigger)
        }
        _ => None,
    });
    assert_eq!(rewritten, Some(heiko_agent::plugin::Trigger::Idle));

    resume_and_finish(&host, &mut events, &chat, "back");
    let next = fake.received().last().unwrap().body.to_string();
    assert!(next.contains("Read two long texts."));
    let records = host
        .block_on(
            store.records(&chat.0, heiko_agent::symbolic_io::RECORD_PLUGIN),
        )
        .unwrap();
    let [receipt] = records.as_slice() else {
        panic!("Expected one archive for the idle rewrite")
    };
    let archive: heiko_agent::symbolic_io::ExternalizedHandle =
        serde_json::from_str(receipt).unwrap();
    assert_eq!(archive.source, "context_archive");
    assert!(
        next.contains(&archive.handle),
        "missing archive in resumed chat"
    );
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

#[test]
fn a_second_compaction_updates_the_summary_and_keeps_the_archive_readable() {
    use heiko_ai::message::{InputSource, Message};
    use heiko_luau_plugins::names::{COMPACTION, MEMORY};
    use serde_json::json;

    // Each reply crosses the threshold on the next resume. Keep only
    // the new prompt, so both rewrites replace a complete exchange.
    let llm = ScriptedModel::new()
        .turn(|t| t.text("first detail").usage(90_000, 5))
        .turn(|t| t.text("First checkpoint"))
        .turn(|t| t.text("nothing to keep")) // memory
        .turn(|t| t.text("second detail").usage(90_000, 5))
        .turn(|t| t.text("Updated checkpoint"))
        .turn(|t| t.text("nothing to keep"))
        .turn_for(|messages, t| {
            let handle = messages.iter().find_map(|message| {
                let Message::User(user) = message else {
                    return None;
                };
                if user.source != InputSource::ContextArchive {
                    return None;
                }
                let text = user.content.text();
                let receipt = text.strip_prefix("[Archived messages: ")?;
                Some(receipt.split_once('.')?.0.to_owned())
            });
            let Some(handle) = handle else {
                return t.text("missing receipt");
            };
            let code = format!(
                "return artifacts.read_range({handle:?}, 0, 65536, 'utf8').data"
            );
            t.tool_call("codemode", json!({ "code": code }))
        })
        .turn(|t| t.text("done"));
    let (host, mut events) = host(llm.clone());
    let host = host.with_plugin_settings(
        heiko_luau_plugins::NAME,
        json!({ "plugins": {
            MEMORY: { "after_each_run": false },
            COMPACTION: { "window": 80_000, "keep_recent_tokens": 1 }
        }}),
    );
    let chat = start_and_finish(&host, &mut events, "first");
    resume_and_finish(&host, &mut events, &chat, "second");
    resume_and_finish(&host, &mut events, &chat, "read the archive");

    let requests = llm.requests();
    let update = "<previous-summary>\nFirst checkpoint\n</previous-summary>";
    assert!(
        requests[4].transcript.iter().any(|message| {
            matches!(message, Message::User(m) if m.content.text().contains(update))
        }),
        "expected an update prompt"
    );
    let last = &requests.last().unwrap().transcript;
    let Some(Message::User(summary)) = last.first() else {
        panic!("missing summary");
    };
    assert_eq!(
        summary.content.text(),
        "The conversation history before this point was compacted into the following summary:\n\n\
         <summary>\nUpdated checkpoint\n</summary>"
    );
    let Some(Message::ToolResult(result)) = last.last() else {
        panic!("missing archive read");
    };
    assert!(!result.is_error, "{:?}", result.content);
    assert!(result.content.iter().any(|block| {
        block.as_text().is_some_and(|s| s.contains("second detail"))
    }));
}

/// A message for a chat being compacted while idle stops the
/// compaction: the chat goes on from its transcript as it was, and
/// nothing of the summary is stored.
#[test]
fn a_message_stops_an_idle_compaction() {
    let long = |word: &str| format!("{word} ").repeat(20_000);
    let llm = ScriptedModel::new()
        .turn(move |t| t.text(long("first")))
        .turn(move |t| t.text(long("second")))
        .turn(|t| t.text("## Goal").stall(Duration::from_secs(600)))
        .turn(|t| t.text("went on"));
    let (host, mut events) = host(llm.clone());
    let chat = start_and_finish(&host, &mut events, "read the first");
    resume_and_finish(&host, &mut events, &chat, "read the second");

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
    finish_run(&host, &mut events, &chat);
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
        Reply::text("resp_1", &"first ".repeat(100_000)),
        Reply::text("resp_2", &"second ".repeat(12_000)),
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
    let chat = start_and_finish(&host, &mut events, "read the first");
    // The lapse counts from the connection's last use, in the turn below.
    // The test sees that turn end late under load, so it counts from
    // before the turn: a lower bound that holds however late it looks.
    let began = std::time::Instant::now();
    resume_and_finish(&host, &mut events, &chat, "read the second");
    host.watch_idle(&chat);

    let deadline = std::time::Instant::now() + WAIT;
    let trigger = loop {
        assert!(std::time::Instant::now() < deadline, "no compaction");
        match crate::common::host::try_run_event(&mut events) {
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
