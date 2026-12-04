//! A scripted session for running the interface without an agent: the
//! `retry-after` run from the design mockups, as the run events a real
//! run would stream, plus the plugin updates no event carries yet.

use std::{sync::Arc, time::Duration};

use gpui::{App, Entity};
use heiko_agent::{
    event::{RunEvent, StopReason},
    tool::{RunId, ToolOutput},
};
use heiko_ai::message::{Usage, UsageCost};
use heiko_ui_plugin::Push;
use heiko_ui_remote::{
    Workspace,
    WorkspaceEvent,
    catalog::{Catalog, Repo, StoreInfo},
    pairing::{
        Computer,
        PairRequest,
        PairStep,
        Pairing,
        PairingUpdate,
        Progress,
    },
    pull_request::{
        Checks,
        PrCommit,
        PrState,
        PullRequest,
        RepoPullRequest,
        Review,
    },
    setup::{CloneState, RepoChoice, RepoClone, Setup, SetupStep, SetupUpdate},
    update::HostUpdate,
    view::{
        BranchCode,
        ContextWindow,
        FileChange,
        FileKind,
        FileStat,
        Limits,
        Origin,
        PlanField,
        PluginStatus,
        RunStatus,
        RunUpdate,
        RunView,
        Tone,
    },
};
use serde_json::{Value, json};

pub use self::{
    host::DemoHost,
    screens::{SCREENS, Screen, open},
};

mod chart;
pub mod github;
mod host;
#[cfg(feature = "test-harness")]
pub mod screen_harness;
mod screens;
mod skills;

/// One scripted update, and how long to wait before it.
pub type Step = (Duration, RunUpdate);

/// The raw PNG bytes of the image the demo's uploads screen sent: the demo's
/// chart, small.
pub fn upload_bytes() -> Vec<u8> {
    chart::chart(900, 480)
}

/// The base64 of the image the demo's uploads screen sent: the demo's
/// chart, small.
pub fn upload_data() -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(upload_bytes())
}

/// The picture the demo's uploads screen sent.
pub fn upload() -> heiko_ui_remote::view::Picture {
    heiko_ui_remote::view::Picture::of(&heiko_ai::message::ImageContent {
        data: upload_data(),
        mime_type: "image/png".into(),
    })
}

pub fn run_id() -> RunId {
    RunId(Arc::from("retry-after"))
}

/// The default model for the demo's scripted runs, matching the live app's
/// default ChatGPT plan model.
pub const MODEL: &str = "gpt-6.2-sol";

/// The run as it looks before its first event: heiko-agent's main chat,
/// a conversation, on no issue (ADR 0075).
pub fn retry_after() -> RunView {
    let mut view = RunView::new(run_id(), "retry-after", "coder", MODEL)
        .in_repo("heiko-agent")
        .started("today 04:31");
    view.limits = Limits {
        max_turns: Some(20),
        max_tokens: Some(1_000_000),
        timeout: Some(Duration::from_secs(600)),
        elapsed: Duration::ZERO,
    };
    view.context = ContextWindow {
        used: 0,
        window: Some(272_000),
        before: None,
    };
    // fast-compaction runs with it, a Luau plugin (ADR 0050).
    for record in
        luau_step(heiko_luau_plugins::names::FAST_COMPACTION, "run", 0)
    {
        view.fold(heiko_luau_plugins::NAME, &record);
    }
    view.plugins = plugins(["waiting", "waiting", "watching edits", "idle"]);
    view
}

/// The condition the demo's goals share.
pub const GOAL: &str = "All tests in heiko-ai pass and cargo clippy is clean";

/// Finished runs for the run list: a run with a fork to compare, and
/// older runs with only their outcome.
pub fn history() -> Vec<RunView> {
    // Newest first, as the store keeps them: the fork started at 02:36,
    // the rotation's at 02:10.
    let mut runs = vec![backoff_fork(), rotation_jitter()];
    let stop = || StopReason::Stop;
    // (repo, title, started, stop, turns, tokens, cost); no stop is live.
    // Each repository's main chat, then its chats.
    let stubs = [
        (
            "docbert",
            "docbert-main",
            "Sep 20 10:00",
            Some(stop()),
            3,
            41_000,
            0.031,
        ),
        (
            "homelab.nix",
            "homelab-main",
            "Sep 20 10:05",
            Some(stop()),
            2,
            22_000,
            0.018,
        ),
        (
            "heiko-agent",
            "plugin-docs",
            "yesterday 22:10",
            Some(stop()),
            14,
            388_000,
            0.42,
        ),
        (
            "heiko-agent",
            "mutants-triage",
            "Sep 26 19:02",
            Some(stop()),
            20,
            497_000,
            1.07,
        ),
        (
            "heiko-agent",
            "lane-audit",
            "Sep 26 11:47",
            // Its goal stopped it, with its continuations used.
            Some(stop()),
            17,
            462_000,
            2.0,
        ),
        (
            "heiko-agent",
            "grep-all-cores",
            "Sep 25 16:20",
            Some(stop()),
            5,
            96_000,
            0.112,
        ),
        (
            "docbert",
            "pdf-ingest",
            "today 04:02",
            None,
            5,
            131_000,
            0.094,
        ),
        (
            "docbert",
            "rerank-latency",
            "yesterday 18:40",
            Some(stop()),
            9,
            204_000,
            0.118,
        ),
        (
            "docbert",
            "bm25-tokenizer",
            "Sep 26 09:15",
            Some(stop()),
            6,
            88_000,
            0.064,
        ),
        (
            "homelab.nix",
            "backup-timer",
            "Sep 24 21:30",
            Some(stop()),
            4,
            61_000,
            0.052,
        ),
    ];
    runs.extend(stubs.into_iter().map(
        |(repo, title, started, stop, turns, tokens, cost)| {
            let main = match repo {
                "docbert" => "docbert-main",
                "homelab.nix" => "homelab-main",
                _ => "retry-after",
            };
            let (title, origin) = if title == main {
                ("main", Origin::Root)
            } else if title == "mutants-triage" {
                (title, Origin::Root)
            } else {
                (
                    title,
                    Origin::Fork {
                        from: RunId(Arc::from(main)),
                        turn: 1,
                    },
                )
            };
            let id = if title == "main" { main } else { title };
            let mut view =
                RunView::new(RunId(Arc::from(id)), title, "coder", MODEL)
                    .in_project(repo.trim_end_matches(".nix"), repo)
                    .started(started)
                    .with_origin(origin);
            // The issue each works on, as heiko-issues' demo book has
            // them; the book lists none for the others.
            view.issue = match id {
                "plugin-docs" => Some("is-8c41"),
                "mutants-triage" => Some("is-b3e9"),
                "lane-audit" => Some("is-5d07"),
                _ => None,
            }
            .map(str::to_owned);
            view.turn = turns;
            view.usage.tokens = tokens;
            view.usage.cost = cost;
            let prompt = match id {
                "docbert-main" => {
                    "Set up the hybrid BM25 + ColBERT search pipeline and index fixtures."
                }
                "homelab-main" => {
                    "Audit NixOS host modules for deprecated options before the 25.05 bump."
                }
                "plugin-docs" => {
                    "Document the Luau plugin hooks and manifest schema in docs/reference/."
                }
                "mutants-triage" => {
                    "Run cargo-mutants on heiko-ai and add tests for every surviving mutant."
                }
                "lane-audit" => {
                    "Audit every WebSocket lane state transition for leaked continuations."
                }
                "grep-all-cores" => {
                    "Parallelize grep across worker threads without breaking line order."
                }
                "pdf-ingest" => {
                    "Stream PDF page extraction so large papers do not spike memory."
                }
                "rerank-latency" => {
                    "Profile the ColBERT reranker and cut p99 latency under 40 ms."
                }
                "bm25-tokenizer" => {
                    "Handle CJK and hyphenated identifiers cleanly in the BM25 tokenizer."
                }
                "backup-timer" => {
                    "Add randomized delay and failure alerts to the restic systemd timer."
                }
                _ => "Continue work on this repository.",
            };
            view.push_user(prompt);
            // Goals, as history has them: their notes in the chat.
            let goal = match title {
                "mutants-triage" => Some("triage"),
                "lane-audit" => Some("lanes"),
                _ => None,
            };
            for body in goal
                .map(|goal| luau(heiko_luau_plugins::names::GOAL, goal))
                .into_iter()
                .flatten()
            {
                view.apply(&RunEvent::PluginReport {
                    run: view.id.clone(),
                    plugin: heiko_luau_plugins::NAME.into(),
                    body,
                });
            }
            // It asks the person a question, and waits for the answer
            // (ADR 0075): after it read what the project has of the
            // hooks.
            if id == "plugin-docs" {
                let mut s = Script::for_run(view.id.clone());
                s.turn();
                s.tool(
                    0,
                    "d1",
                    "ls",
                    json!({ "path": "docs/reference" }),
                    lines(9),
                );
                s.tool(
                    0,
                    "d2",
                    "read",
                    json!({ "path": "docs/reference/plugins.md" }),
                    lines(212),
                );
                s.tool(
                    0,
                    "d3",
                    "read",
                    json!({ "path": "crates/heiko-plugins/src/hooks.rs" }),
                    lines(140),
                );
                s.tool(
                    0,
                    "d4",
                    "read",
                    json!({ "path": "crates/heiko-plugins/src/manifest.rs" }),
                    lines(88),
                );
                // The call that asks, as heiko-ask's fixture has it.
                let docs = luau_fixture(heiko_luau_plugins::names::ASK, "docs");
                let call = &docs["state"]["calls"][0];
                s.start_tool(
                    call["call"].as_str().unwrap_or_default(),
                    "ask",
                    call["ask"].clone(),
                );
                view = play(view, s);
                for body in luau(heiko_luau_plugins::names::ASK, "docs") {
                    view.apply(&RunEvent::PluginReport {
                        run: view.id.clone(),
                        plugin: heiko_luau_plugins::NAME.into(),
                        body,
                    });
                }
                view.status = RunStatus::Running;
                return view;
            }
            let Some(stop) = stop else {
                view.status = RunStatus::Running;
                return view;
            };
            view.status = RunStatus::Finished(stop.clone());
            // It met its goal, and its PR is open and green on GitHub.
            if id == "mutants-triage" {
                view.forecast = Some(heiko_ui_remote::attention::Forecast {
                    changes: 4,
                    conflicts: Vec::new(),
                });
            }
            view.items.push(heiko_ui_remote::view::Item::Stop {
                stop,
                turns,
                tokens,
                cost,
                plugin_cost: 0.0,
            });
            view
        },
    ));
    runs
}

fn play(mut view: RunView, script: Script) -> RunView {
    for (_, update) in script.steps {
        view.update(update);
    }
    view
}

fn rotation_jitter() -> RunView {
    let id = RunId(Arc::from("rotation-jitter"));
    let mut s = Script::for_run(id.clone());
    s.at(
        0,
        RunUpdate::User(
            "The pool rotates every connection at the same deadline, so they \
         all reconnect together. Add jitter so rotations spread out, and \
         keep each lane's continuation chain intact."
                .into(),
        ),
    );
    s.event(
        0,
        RunEvent::RunStart {
            run: id.clone(),
            parent: None,
            agent: Arc::from("coder"),
            call: None,
        },
    );
    for turn in 1..=5 {
        s.turn();
        if turn == 1 {
            s.tool(0, "j1", "grep", json!({ "pattern": "rotate|max_age", "path": "crates/heiko-ai/src/ws" }), lines(6));
            s.tool(
                0,
                "j2",
                "read",
                json!({ "path": "crates/heiko-ai/src/ws/proto/pool.rs" }),
                lines(57),
            );
        }
        s.end_turn(18_000 * turn as u64, 900, 0.018);
    }
    s.say(
        "Each deadline is `opened_at + MAX_AGE`, so connections opened in \
         one burst expire in one burst. I'll draw a jitter once, when the \
         connection opens.",
    );
    s.turn();
    let (args, output) = edit(
        "crates/heiko-ai/src/ws/proto/pool.rs",
        "conn.opened_at + MAX_AGE - conn.jitter",
        "+    jitter: Duration,\n\
         \x20   ...\n\
         +    let jitter = MAX_AGE.mul_f64(rng.random_range(0.0..0.1));\n\
         \x20   ...\n\
         -        conn.opened_at + MAX_AGE\n\
         +        conn.opened_at + MAX_AGE - conn.jitter\n",
    );
    s.tool(0, "j3", "edit", args, output);
    s.end_turn(96_000, 1_400, 0.04);
    s.turn();
    s.tool(
        0,
        "j4",
        "exec_command",
        json!({ "cmd": "cargo nextest run -p heiko-ai ws::" }),
        term_output(
            &format!(
                "{}{MAGENTA}     Summary{RESET} [   4.200s] 52 tests run: 52 {GREEN}passed{RESET}, 0 skipped\n",
                pass(0.012, "heiko-ai ws::proto::pool::tests::deadline_is_jittered")
            ),
            0,
            1,
            None,
        ),
    );
    s.test_stats("j4", 52, 52);
    s.end_turn(102_000, 800, 0.05);
    s.turn();
    s.say(
        "Draws a jitter of up to 10% of `MAX_AGE` when the connection \
         opens. One field, one line in `deadline()`. The reviewer approved \
         it with no problems.",
    );
    s.end_turn(104_000, 500, 0.033);
    s.event(
        0,
        RunEvent::RunEnd {
            run: id.clone(),
            parent: None,
            stop: StopReason::Stop,
            cost: 0.231,
        },
    );
    let mut view = play(
        RunView::new(id, "rotation-jitter", "coder", MODEL)
            .in_repo("heiko-agent")
            .on_issue("is-7a20")
            .started("today 02:10")
            .with_origin(Origin::Fork {
                from: run_id(),
                turn: 1,
            }),
        s,
    );
    view.limits = retry_after().limits;
    view.context = retry_after().context;
    // It was allowed into the project's second repository too (ADR
    // 0075), and is ready to land in both.
    view.enter(heiko_ui_plugin::RepoId("heiko-plugins".into()));
    let ready = |added, removed| heiko_ui_remote::view::RepoLanding {
        added,
        removed,
        forecast: Some(heiko_ui_remote::attention::Forecast {
            changes: 1,
            conflicts: Vec::new(),
        }),
        ..Default::default()
    };
    for (landing, counts) in view
        .landings
        .iter_mut()
        .zip([ready(3, 1), ready(12, 0)])
    {
        *landing = heiko_ui_remote::view::RepoLanding {
            repo: landing.repo.clone(),
            ..counts
        };
    }
    view
}

/// What the demo's run asks before it works in the project's second
/// repository, in its own words.
pub const REPOSITORY_ASK: &str = "The hooks live in heiko-plugins. Work \
    there as well as in heiko-agent?";

/// What landing the `backoff` fork would do:
/// two changes, and with `conflict`, one of them in conflict.
pub fn landing_preview(conflict: bool) -> heiko_ui_plugin::vcs::Landing {
    let change =
        |change_id: &str, commit_id: &str, description: &str, conflict| {
            heiko_ui_plugin::vcs::ChangeInfo {
                change_id: change_id.into(),
                commit_id: commit_id.into(),
                description: description.into(),
                empty: false,
                conflict,
                immutable: false,
                working_copy: false,
                divergent: false,
                bookmarks: Vec::new(),
            }
        };
    heiko_ui_plugin::vcs::Landing {
        changes: vec![
            change(
                "tnrlwzvoqkmxpulsyvrnzotqwmkpxsly",
                "5c1e9a0b77d24f3e8a61f0c2b9d4e7a3f10c8b26",
                "feat(heiko-ai): cap backoff at 30 s, honor retry-after when present\n",
                conflict,
            ),
            change(
                "vmpxuqskrlonwyzptvqmsxkkoprunwlz",
                "9f02b6d4c1e87a53b0d9f6e2a4c7b1d8e3f50a19",
                "feat(heiko-ai): jittered exponential backoff\n",
                false,
            ),
        ],
        conflicts: if conflict {
            vec!["crates/heiko-ai/src/retry.rs".into()]
        } else {
            Vec::new()
        },
        head: "5c1e9a0b77d24f3e8a61f0c2b9d4e7a3f10c8b26".into(),
    }
}

pub fn fork_id() -> RunId {
    RunId(Arc::from("backoff"))
}

fn backoff_fork() -> RunView {
    let id = fork_id();
    let mut s = Script::for_run(id.clone());
    s.turn = 6;
    s.at(
        0,
        RunUpdate::User("Try exponential backoff instead.".into()),
    );
    s.event(
        0,
        RunEvent::RunStart {
            run: id.clone(),
            parent: None,
            agent: Arc::from("coder"),
            call: None,
        },
    );
    s.turn();
    let (args, output) = edit(
        "crates/heiko-ai/src/ws/io/driver.rs",
        "backoff",
        "+    let mut backoff = Backoff::exponential(BASE, MAX);\n\
         +    while let Err(error) = self.reconnect().await {\n\
         +        sleep(backoff.next()).await;\n\
         +    }\n\
         -    self.rotate_at(deadline);\n",
    );
    s.tool(0, "f1", "edit", args, output);
    s.end_turn(64_000, 1_100, 0.03);
    s.turn();
    s.start_tool(
        "f2",
        "exec_command",
        json!({ "cmd": "cargo nextest run -p heiko-ai ws::" }),
    );
    s.fail_tool(
        0,
        "f2",
        term_output(
            &format!(
                "{RED}        FAIL{RESET} [   0.031s] heiko-ai ws::proto::continuation::tests::survives_rotation\n\
                 {RED}        FAIL{RESET} [   0.027s] heiko-ai ws::proto::lane::tests::drain_before_rotate\n\
                 \x20 lane 3 resumed on connection #7 after it was retired\n\
                 {MAGENTA}     Summary{RESET} [   4.400s] 52 tests run: 50 {GREEN}passed{RESET}, 2 {RED}failed{RESET}\n"
            ),
            100,
            1,
            None,
        ),
    );
    s.test_stats("f2", 50, 52);
    s.end_turn(70_000, 700, 0.03);
    s.turn();
    s.say(
        "Backs off exponentially after each failed reconnect. It also moves \
         the rotation into the driver, and two continuation tests fail: a \
         lane can resume on a socket that already rotated.",
    );
    s.end_turn(71_000, 400, 0.028);
    s.event(
        0,
        RunEvent::RunEnd {
            run: id.clone(),
            parent: None,
            stop: StopReason::Stop,
            cost: 0.088,
        },
    );
    let mut view = play(
        RunView::new(id, "backoff, fork", "coder", MODEL)
            .in_repo("heiko-agent")
            .on_issue("is-3f2a")
            .started("today 02:36")
            .with_origin(Origin::Fork {
                from: run_id(),
                turn: 2,
            }),
        s,
    );
    // The same model's window as the run it came from.
    view.context.window = retry_after().context.window;
    view
}

/// A fork the demo starts when asked: the run `from`, continued after
/// `turn` on `prompt`, as a view to push and the script it plays.
pub fn fork_run(
    from: &RunView,
    turn: u32,
    prompt: &str,
    model: &heiko_ui_remote::models::ModelChoice,
    id: RunId,
) -> (RunView, Vec<Step>) {
    let mut s = Script::for_run(id.clone());
    s.turn = turn;
    s.event(
        300,
        RunEvent::RunStart {
            run: id.clone(),
            parent: None,
            agent: Arc::from("coder"),
            call: None,
        },
    );
    s.turn();
    s.say(&format!(
        "Starting from turn {turn} of {}, with its code as it was then.",
        from.title
    ));
    let (args, output) = edit(
        "crates/heiko-ai/src/retry.rs",
        "attempt",
        "-    self.base * attempt\n+    self.base * 2u32.pow(attempt.min(6))\n",
    );
    s.tool(400, "k1", "edit", args, output);
    s.end_turn(41_000, 600, 0.021);
    s.turn();
    s.say(
        "Done: the delay doubles with each attempt, up to 64 times the base.",
    );
    s.end_turn(42_000, 300, 0.019);
    s.event(
        200,
        RunEvent::RunEnd {
            run: id.clone(),
            parent: None,
            stop: StopReason::Stop,
            cost: 0.04,
        },
    );
    let mut view = RunView::new(
        id,
        heiko_ui_remote::titles::placeholder(prompt),
        "coder",
        &model.model,
    )
    .in_run_of(from)
    .started("just now")
    .with_origin(Origin::Fork {
        from: from.id.clone(),
        turn,
    });
    // A fork works on the issue of the run it came from (ADR 0075).
    view.issue.clone_from(&from.issue);
    view.plan = vec![PlanField {
        name: "reasoning".into(),
        value: model.effort.label().into(),
        set_by: None,
    }];
    view.push_user(prompt);
    (view, s.steps)
}

/// A reply the demo plays when a finished run goes on: one more turn,
/// numbered after the run's last.
pub fn resume_script(run: &RunView, prompt: &str) -> Vec<Step> {
    let mut s = Script::for_run(run.id.clone());
    s.turn = run.turn;
    s.event(
        300,
        RunEvent::RunStart {
            run: run.id.clone(),
            parent: None,
            agent: Arc::from(run.agent.as_str()),
            call: None,
        },
    );
    s.turn();
    s.say(&format!(
        "Going on from turn {}. You asked: {prompt}",
        run.turn
    ));
    s.end_turn(12_000, 200, 0.012);
    s.event(
        200,
        RunEvent::RunEnd {
            run: run.id.clone(),
            parent: None,
            stop: StopReason::Stop,
            cost: 0.012,
        },
    );
    s.steps
}

fn repos() -> Vec<RepoChoice> {
    [
        ("cfcosta/heiko-agent", "Rust library for LLM agents", true),
        (
            "cfcosta/docbert",
            "Local hybrid search over documents",
            true,
        ),
        (
            "cfcosta/homelab.nix",
            "NixOS configuration for the homelab",
            false,
        ),
        ("cfcosta/home.nix", "Home Manager configuration", false),
        ("cfcosta/duskpi", "", false),
        ("cfcosta/cfcosta.github.io", "", false),
        (
            "cfcosta/dotfiles",
            "Shell, editor and terminal settings",
            false,
        ),
        ("cfcosta/ascend", "Operator billing and accounts", false),
        ("cfcosta/jj-notes", "Notes on Jujutsu workflows", false),
        ("cfcosta/ledger", "Plain-text accounting", false),
        ("cfcosta/advent-of-code", "Puzzles, in Rust", false),
        ("cfcosta/nix-templates", "Flake templates", false),
        ("cfcosta/keyboard", "QMK layout", false),
        ("cfcosta/talks", "Slides and notes", false),
        ("cfcosta/gpui-sketches", "", false),
        ("cfcosta/luau-playground", "", false),
        ("cfcosta/recipes", "", false),
        ("cfcosta/resume", "", false),
        ("cfcosta/old-blog", "", false),
        ("cfcosta/rss", "Feed reader", false),
        ("cfcosta/sandbox", "", false),
        ("cfcosta/scratch", "", false),
    ]
    .into_iter()
    .enumerate()
    .map(|(n, (name, description, selected))| RepoChoice {
        name: name.into(),
        description: description.into(),
        branch: "main".into(),
        selected,
        // Listed as the forge orders them: the most recently pushed
        // first.
        pushed_at: format!("2026-10-{:02}T12:00:00Z", 22 - n.min(21)),
        remote: Some(format!("https://github.com/{name}.git")),
    })
    .collect()
}

/// The computer a demo phone pairs with.
pub fn computer() -> Computer {
    let mut fingerprint = [0; 32];
    for (n, byte) in fingerprint.iter_mut().enumerate() {
        *byte = (n as u8).wrapping_mul(67).wrapping_add(0x4f);
    }
    Computer {
        name: "cfcosta-desk".into(),
        address: heiko_remote::Address {
            host: "100.84.12.7".into(),
            port: heiko_remote::Address::DEFAULT_PORT,
        },
        fingerprint: heiko_remote::Fingerprint(fingerprint),
        via: Some("over Tailscale".into()),
    }
}

/// heiko-phones' page with phones allowed, a code showing and a phone
/// paired.
pub fn phones() -> heiko_phones::PhonesData {
    let computer = computer();
    let code = heiko_remote::PairingCode {
        address: computer.address.clone(),
        host: computer.name,
        fingerprint: computer.fingerprint,
        secret: heiko_remote::PairingSecret::typed("K7QM-2XPA")
            .expect("a valid secret"),
    };
    // Four and a half minutes left.
    let expires = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |now| i64::try_from(now.as_millis()).unwrap_or(0))
        + 272_000;
    heiko_phones::PhonesData {
        allowed: true,
        addresses: vec![
            heiko_phones::LocalAddress {
                ip: "100.84.12.7".into(),
                label: "Tailscale".into(),
            },
            heiko_phones::LocalAddress {
                ip: "192.168.1.20".into(),
                label: "wlan0".into(),
            },
        ],
        listening: Some(computer.address.to_string()),
        code: Some(heiko_phones::ShownCode {
            text: code.to_string(),
            address: code.address.to_string(),
            secret: code.secret.to_string(),
            certificate: code.fingerprint.short(),
            lines: code.fingerprint.lines(),
            expires,
        }),
        paired: vec![heiko_phones::Paired {
            id: "d1".into(),
            name: "Pixel 9".into(),
            paired_at: "2026-09-28T19:12:40Z".into(),
            last_seen: Some("2026-09-30T08:41:02Z".into()),
        }],
        error: None,
    }
}

/// Pairing got as far as `progress`.
fn at(progress: Progress) -> Pairing {
    let mut pairing = Pairing::default();
    pairing.update(PairingUpdate::Progress(progress));
    pairing
}

/// Pairing as it stands when `step` opens: halfway for the camera, a
/// certificate to compare for a typed address.
pub fn pairing(step: PairStep) -> Pairing {
    let computer = computer();
    let (address, fingerprint) =
        (computer.address.clone(), computer.fingerprint);
    match step {
        PairStep::Welcome => Pairing::default(),
        PairStep::Scan => at(Progress::Pairing {
            address,
            fingerprint,
        }),
        PairStep::Address => at(Progress::Compare {
            address,
            fingerprint,
        }),
        PairStep::Paired => {
            let mut pairing = Pairing::default();
            pairing.computer = Some(computer);
            pairing
        }
        PairStep::Unreachable => {
            let mut pairing = Pairing::default();
            pairing.update(PairingUpdate::Unreachable { computer, tries: 3 });
            pairing
        }
    }
}

/// Onboarding as it stands when `step` opens.
pub fn setup(step: SetupStep) -> Setup {
    let mut setup = Setup {
        repos: repos(),
        ..Setup::default()
    };
    // The model comes first, then heiko-github's step before the
    // repositories, other plugins' steps after the clones start.
    let clones = match step {
        SetupStep::Plugin { plugin, .. }
            if plugin == heiko_luau_plugins::NAME
                || plugin == heiko_chatgpt::NAME =>
        {
            false
        }
        SetupStep::Welcome | SetupStep::Repos => false,
        SetupStep::Plugin { .. } | SetupStep::Ready => true,
    };
    if clones {
        setup.clones = vec![
            RepoClone {
                name: "cfcosta/heiko-agent".into(),
                state: CloneState::Ready,
                id: Some(heiko_ui_plugin::RepoId("heiko-agent".into())),
            },
            RepoClone {
                name: "cfcosta/docbert".into(),
                state: CloneState::Cloning {
                    share: 0.64,
                    detail: "41 MB of 64 MB".into(),
                },
                id: None,
            },
        ];
    }
    setup
}

/// The pull request the finished demo run would open.
/// heiko-github's step of first-run setup.
pub const GITHUB_STEP: SetupStep = SetupStep::Plugin {
    plugin: heiko_luau_plugins::NAME,
    step: github::STEP,
};

/// heiko-chatgpt's sign-in step.
pub const CHATGPT_STEP: SetupStep = SetupStep::Plugin {
    plugin: heiko_chatgpt::NAME,
    step: heiko_chatgpt::ui::STEP,
};

/// Shows heiko-chatgpt as `data` says from now on, in place of what its
/// host half says: the demo reaches no ChatGPT.
pub fn chatgpt_data(
    ws: &mut Workspace,
    host: &DemoHost,
    data: heiko_chatgpt::ui::Data,
    cx: &mut gpui::Context<Workspace>,
) {
    let connected =
        matches!(data.sign_in, heiko_chatgpt::ui::SignIn::Connected { .. });
    let mut catalog = ws.catalog().clone();
    let value = heiko_ui_plugin::PluginValue::typed(data);
    catalog
        .plugin_data
        .insert(heiko_chatgpt::NAME.into(), value.clone());
    if let Some(info) = catalog
        .plugins
        .iter_mut()
        .find(|plugin| plugin.name == heiko_chatgpt::NAME)
    {
        info.description = if connected {
            "Runs agents on your ChatGPT plan"
        } else {
            "Runs agents on your ChatGPT plan: sign in on the Models screen"
        }
        .into();
        host.pin(info.clone(), value);
    }
    ws.set_catalog(catalog, cx);
}

/// heiko-chatgpt's data as `sign_in`, with the demo's accounts.
pub fn chatgpt(sign_in: heiko_chatgpt::ui::SignIn) -> heiko_chatgpt::ui::Data {
    heiko_chatgpt::ui::Data {
        sign_in,
        accounts: chatgpt_accounts(),
    }
}

/// The demo's ChatGPT plan, connected.
pub fn connected() -> heiko_chatgpt::ui::SignIn {
    heiko_chatgpt::ui::SignIn::Connected {
        account: chatgpt_accounts()[0].label.clone(),
    }
}

/// Shows heiko-github's sign-in as `state` from now on, in place of what
/// the plugin would keep: the demo reaches no GitHub. Its entry among the
/// Luau plugins is drawn again, by the real plugin, of that sign-in.
pub fn github_sign_in(
    ws: &mut Workspace,
    host: &DemoHost,
    state: github::State,
    cx: &mut gpui::Context<Workspace>,
) {
    let entry = host
        .set_github(state)
        .expect("heiko-github draws the demo's sign-in");
    let mut catalog = ws.catalog().clone();
    let Some(mut overview) = catalog
        .plugin_data
        .get(heiko_luau_plugins::NAME)
        .and_then(|value| {
            serde_json::from_value::<heiko_luau_plugins::Overview>(
                value.json().clone(),
            )
            .ok()
        })
    else {
        return;
    };
    github::put_entry(&mut overview, entry);
    let data = heiko_ui_plugin::PluginValue::typed(overview);
    catalog
        .plugin_data
        .insert(heiko_luau_plugins::NAME.into(), data.clone());
    if let Some(info) = catalog
        .plugins
        .iter()
        .find(|plugin| plugin.name == heiko_luau_plugins::NAME)
        .cloned()
    {
        host.pin(info, data);
    }
    ws.set_catalog(catalog, cx);
}

/// The demo's GitHub account, signed in.
pub fn signed_in() -> github::State {
    github::State::of(github::SignIn::SignedIn)
}

/// What the demo's main chat pushed to GitHub: three changes.
pub fn pushed() -> heiko_ui_remote::push::Pushed {
    use heiko_ui_remote::push::{Pushed, PushedChange};
    let change = |id: &str, title: &str| PushedChange {
        change_id: id.into(),
        title: title.into(),
    };
    Pushed {
        branch: "main".into(),
        from: Some("0fe6b403f1c2a9e8d7b6a5c4e3f2a1b0c9d8e7f6".into()),
        to: "8cc5b9ce2d4f6a8b0c1e3f5a7b9d1e3f5a7c9e1b".into(),
        changes: vec![
            change(
                "kmqzrtyvwlpnosux",
                "feat(host): load AGENTS.md into the system prompt",
            ),
            change(
                "vtponmlkzyxwsrqp",
                "fix(host): refuse to reopen a landed chat",
            ),
            change(
                "ywrnqpzokmlstuvx",
                "feat(vcs): sweep orphan workspaces at start",
            ),
        ],
    }
}

pub fn pull_request() -> PullRequest {
    PullRequest {
        repo: "cfcosta/heiko-agent".into(),
        repo_name: "heiko-agent".into(),
        head: "heiko/retry-after-3f2a91".into(),
        base: "main".into(),
        mergeable: true,
        summary: "4 files across 2 repositories".into(),
        tests: Some("14 tests passed, 4 new".into()),
        title: "Honor retry-after on 429 and 503".into(),
        body: "The retry loop ignored `retry-after`. It now overrides the \
               backoff on\n429 and 503, as seconds or an HTTP date, capped at \
               `max_delay`. A\nheader that does not parse falls back to the \
               normal backoff.\n\nCloses cfcosta/heiko-agent#18\n\nTests: \
               cargo nextest run -p heiko-ai retry:: (14 passed, 4 new).\n\n\
               ---\nMade with heiko from run `retry-after`."
            .into(),
        commits: vec![
            PrCommit {
                title: "feat(heiko-ai): honor retry-after on 429 and 503"
                    .into(),
                added: 11,
                removed: 2,
            },
            PrCommit {
                title: "test(heiko-ai): cover the retry-after header".into(),
                added: 64,
                removed: 0,
            },
        ],
        siblings: vec![RepoPullRequest {
            repo: "cfcosta/heiko-plugins".into(),
            repo_name: "heiko-plugins".into(),
            head: "heiko/retry-after-3f2a91".into(),
            base: "main".into(),
            mergeable: true,
            summary: "1 file across 2 turns".into(),
            tests: None,
            title: "Document retry-after hook semantics".into(),
            body: "Updates the built-in HTTP and retry plugin guide for \
                   Retry-After overrides."
                .into(),
            commits: vec![PrCommit {
                title: "docs(plugins): document retry-after backoff override"
                    .into(),
                added: 18,
                removed: 3,
            }],
            state: PrState::Draft,
        }],
        draft: true,
        keep_pushing: true,
        state: PrState::Draft,
        ..PullRequest::default()
    }
}

/// The opened pull request's state.
pub fn opened() -> PrState {
    PrState::Opened {
        number: 142,
        url: "https://github.com/cfcosta/heiko-agent/pull/142".into(),
        checks: Checks::Passed,
        review: Review::Approved,
        mergeable: true,
    }
}

/// The demo's multi-repository pull request set once opened on GitHub.
pub fn opened_pull_request() -> PullRequest {
    let mut pr = pull_request();
    pr.draft = false;
    pr.state = opened();
    if let Some(sibling) = pr.siblings.first_mut() {
        sibling.state = PrState::Opened {
            number: 38,
            url: "https://github.com/cfcosta/heiko-plugins/pull/38".into(),
            checks: Checks::Passed,
            review: Review::Approved,
            mergeable: true,
        };
    }
    pr
}

/// The open pull request of `mutants-triage` (`is-b3e9`), ready to merge.
pub fn mutants_pull_request() -> PullRequest {
    PullRequest {
        repo: "cfcosta/heiko-agent".into(),
        repo_name: "heiko-agent".into(),
        head: "heiko/is-b3e9".into(),
        base: "main".into(),
        mergeable: true,
        summary: "4 files over 20 turns".into(),
        tests: Some("64 tests passed, 9 new".into()),
        title: "Add tests for every surviving mutant in heiko-ai".into(),
        body: "Covers surviving boundary mutants in retry and backoff.".into(),
        commits: vec![PrCommit {
            title: "test(heiko-ai): kill surviving retry mutants".into(),
            added: 142,
            removed: 6,
        }],
        keep_pushing: true,
        state: PrState::Opened {
            number: 143,
            url: "https://github.com/cfcosta/heiko-agent/pull/143".into(),
            checks: Checks::Passed,
            review: Review::Approved,
            mergeable: true,
        },
        ..PullRequest::default()
    }
}

/// Starts the demo's host on `workspace`: the plugins' host halves fill
/// its catalog, and it answers what the workspace asks.
pub fn start(workspace: &Entity<Workspace>, cx: &mut App) -> Arc<DemoHost> {
    let host = Arc::new(
        DemoHost::new(workspace.read(cx).catalog())
            .expect("the demo's plugins have a place to keep their files"),
    );
    workspace.update(cx, |ws, cx| {
        let catalog = host.catalog(ws.catalog().clone());
        ws.apply(HostUpdate::catalog(catalog), cx);
        ws.apply(
            HostUpdate::PullRequest {
                run: RunId(Arc::from("mutants-triage")),
                pr: Box::new(mutants_pull_request()),
            },
            cx,
        );
        // Signed in to GitHub and ChatGPT, as the demo's catalog says.
        github_sign_in(ws, &host, signed_in(), cx);
        chatgpt_data(ws, &host, chatgpt(connected()), cx);
    });
    respond(workspace, host.clone(), cx);
    host
}

/// Answers what the workspace asks for the way a host would, after a
/// pause: sign-ins succeed, clones progress, pull requests open, and
/// plugins act through their host halves in `host`. Every answer is a
/// [`HostUpdate`], so a paired phone sees it too.
fn respond(workspace: &Entity<Workspace>, host: Arc<DemoHost>, cx: &mut App) {
    if let Some(mut pushed) = host.pushed() {
        let (workspace, host) = (workspace.downgrade(), host.clone());
        cx.spawn(async move |cx| {
            while let Some(push) = pushed.recv().await {
                let update = match push {
                    Push::Record { run, plugin, body } => {
                        HostUpdate::PluginRecord { run, plugin, body }
                    }
                    Push::Catalog => match workspace.read_with(cx, |ws, _| {
                        host.catalog(ws.catalog().clone())
                    }) {
                        Ok(catalog) => HostUpdate::catalog(catalog),
                        Err(_) => return,
                    },
                    Push::Alert { title, message } => {
                        HostUpdate::alert(title, message)
                    }
                    // The demo opens no browser.
                    Push::OpenUrl(_) => continue,
                };
                if workspace.update(cx, |ws, cx| ws.apply(update, cx)).is_err()
                {
                    return;
                }
            }
        })
        .detach();
    }
    cx.subscribe(workspace, move |workspace, event: &WorkspaceEvent, cx| {
        // Each answer comes after its pause, in milliseconds.
        let later = |steps: Vec<(u64, Answer)>, cx: &mut App| {
            let (workspace, host) = (workspace.downgrade(), host.clone());
            cx.spawn(async move |cx| {
                for (wait, answer) in steps {
                    cx.background_executor()
                        .timer(Duration::from_millis(wait))
                        .await;
                    let done = workspace.update(cx, |ws, cx| match answer {
                        Answer::Host(update) => ws.apply(update, cx),
                        Answer::Pair(update) => ws.update_pairing(update, cx),
                        Answer::GitHub(sign_in) => {
                            github_sign_in(ws, &host, sign_in, cx)
                        }
                        Answer::ChatGpt(data) => {
                            chatgpt_data(ws, &host, data, cx)
                        }
                    });
                    if done.is_err() {
                        return;
                    }
                }
            })
            .detach();
        };
        // The catalog as `change` leaves it.
        let recatalog = |change: &dyn Fn(&mut Catalog), cx: &mut App| {
            workspace.update(cx, |ws, cx| {
                let mut catalog = ws.catalog().clone();
                change(&mut catalog);
                ws.apply(HostUpdate::catalog(catalog), cx);
            });
        };
        let setup = |update| Answer::Host(HostUpdate::Setup(update));
        let computer = computer();
        // Pairing is the phone's own: the computer it reaches answers.
        let progress =
            |progress| Answer::Pair(PairingUpdate::Progress(progress));
        let connecting = || {
            progress(Progress::Connecting {
                address: computer.address.clone(),
            })
        };
        let certificate = Progress::Pairing {
            address: computer.address.clone(),
            fingerprint: computer.fingerprint,
        };
        match event {
            // The camera reads the code at once; the computer answers,
            // its certificate matches, and it pairs.
            WorkspaceEvent::Pair(PairRequest::Scan) => later(
                vec![
                    (900, connecting()),
                    (700, progress(certificate)),
                    (900, Answer::Pair(PairingUpdate::Paired(computer))),
                ],
                cx,
            ),
            WorkspaceEvent::Pair(PairRequest::Typed { .. }) => {
                let compare = Progress::Compare {
                    address: computer.address.clone(),
                    fingerprint: computer.fingerprint,
                };
                later(vec![(700, progress(compare))], cx)
            }
            WorkspaceEvent::Pair(PairRequest::Trust(_)) => later(
                vec![(800, Answer::Pair(PairingUpdate::Paired(computer)))],
                cx,
            ),
            // The computer answers the second time.
            WorkspaceEvent::Pair(PairRequest::Retry) => later(
                vec![(1200, Answer::Pair(PairingUpdate::Connected(computer)))],
                cx,
            ),
            // The demo reaches no GitHub: heiko-github's sign-in shows a
            // code, then signs in, and a check or a token at once.
            WorkspaceEvent::PluginAct { plugin, action, .. }
                if github::act(plugin, action).is_some() =>
            {
                use github::{Act, SignIn, State};
                let now = host.github();
                let steps = match github::act(plugin, action) {
                    Some(Act::SignIn) => vec![
                        (400, Answer::GitHub(State::of(SignIn::Waiting))),
                        (0, setup(SetupUpdate::Repos(repos()))),
                        (5000, Answer::GitHub(signed_in())),
                    ],
                    Some(Act::Check) => vec![
                        (600, Answer::GitHub(signed_in())),
                        (0, setup(SetupUpdate::Repos(repos()))),
                    ],
                    Some(Act::SignOut) => {
                        vec![(0, Answer::GitHub(State::of(SignIn::SignedOut)))]
                    }
                    Some(Act::TokenForm(open)) => vec![(
                        0,
                        Answer::GitHub(State {
                            token_form: open,
                            ..now
                        }),
                    )],
                    None => Vec::new(),
                };
                later(steps, cx)
            }
            // The demo reaches no ChatGPT: the browser never opens, the
            // page waits, and a pasted redirect finishes it.
            WorkspaceEvent::PluginAct { plugin, action, .. }
                if plugin == heiko_chatgpt::NAME =>
            {
                use heiko_chatgpt::ui::{AccountState, Act, SignIn};
                let mut data = workspace
                    .read(cx)
                    .catalog()
                    .plugin_data
                    .get(heiko_chatgpt::NAME)
                    .and_then(|value| {
                        serde_json::from_value::<heiko_chatgpt::ui::Data>(
                            value.json().clone(),
                        )
                        .ok()
                    })
                    .unwrap_or_else(|| chatgpt(SignIn::None));
                let delay = match serde_json::from_value(action.clone()) {
                    Ok(Act::SignIn { .. }) => {
                        data.sign_in = SignIn::Waiting {
                            url: DEMO_AUTHORIZE_URL.into(),
                        };
                        300
                    }
                    Ok(Act::Callback { .. }) => {
                        data.sign_in = connected();
                        600
                    }
                    Ok(Act::Cancel) => {
                        data.sign_in = SignIn::None;
                        0
                    }
                    Ok(Act::Switch { account }) => {
                        for known in &mut data.accounts {
                            known.active = known.id == account;
                        }
                        let active = data.accounts.iter().find(|a| a.active);
                        data.sign_in = match active {
                            Some(active)
                                if active.state == AccountState::Plan =>
                            {
                                SignIn::Connected {
                                    account: active.label.clone(),
                                }
                            }
                            _ => SignIn::None,
                        };
                        0
                    }
                    // Signing out leaves the active account signed out.
                    Ok(Act::SignOut) => {
                        for account in &mut data.accounts {
                            if account.active {
                                account.state = AccountState::SignedOut;
                            }
                        }
                        data.sign_in = SignIn::None;
                        0
                    }
                    Err(_) => return,
                };
                let signed_in =
                    matches!(data.sign_in, SignIn::Connected { .. });
                recatalog(
                    &|catalog| {
                        let access = &mut catalog.models.access;
                        access.signed_in = signed_in;
                        access.label = if signed_in {
                            "ChatGPT plan".into()
                        } else {
                            "signed out".into()
                        };
                    },
                    cx,
                );
                later(vec![(delay, Answer::ChatGpt(data))], cx)
            }
            WorkspaceEvent::CloneRepos { repos, into: _ } => {
                let steps = (1..=10)
                    .flat_map(|tenth| {
                        repos.iter().map(move |name| {
                            let state = if tenth == 10 {
                                CloneState::Ready
                            } else {
                                CloneState::Cloning {
                                    share: tenth as f32 / 10.,
                                    detail: format!("{tenth}0%"),
                                }
                            };
                            let clone = RepoClone {
                                name: name.clone(),
                                state,
                                id: None,
                            };
                            (250, setup(SetupUpdate::Clone(clone)))
                        })
                    })
                    .collect();
                later(steps, cx)
            }
            WorkspaceEvent::PreparePullRequest { run } => {
                let update = HostUpdate::PullRequest {
                    run: run.clone(),
                    pr: Box::new(pull_request()),
                };
                workspace.update(cx, |ws, cx| ws.apply(update, cx));
            }
            WorkspaceEvent::Push { repo, .. } => {
                let pushed = HostUpdate::Pushed {
                    repo: repo.clone(),
                    result: Ok(pushed()),
                };
                later(vec![(1200, Answer::Host(pushed))], cx)
            }
            WorkspaceEvent::CreatePullRequest { run, .. } => {
                let opened = HostUpdate::PullRequest {
                    run: run.clone(),
                    pr: Box::new(opened_pull_request()),
                };
                later(vec![(1200, Answer::Host(opened))], cx)
            }
            WorkspaceEvent::MergePullRequest { run } => {
                let merged = HostUpdate::PullRequestMerged {
                    run: run.clone(),
                    prs: 2,
                };
                later(vec![(900, Answer::Host(merged))], cx)
            }
            WorkspaceEvent::Fork {
                run,
                turn,
                prompt,
                model,
                ..
            } => {
                use std::sync::atomic::{AtomicU32, Ordering};
                static FORKS: AtomicU32 = AtomicU32::new(0);
                let n = FORKS.fetch_add(1, Ordering::Relaxed) + 1;
                let id = RunId(Arc::from(format!("{}/fork-{n}", run.0)));
                workspace.update(cx, |ws, cx| {
                    let Some(from) = ws.run(run).cloned() else {
                        return;
                    };
                    let turn = turn.unwrap_or(from.turn);
                    let (view, steps) =
                        fork_run(&from, turn, prompt, model, id.clone());
                    ws.apply(HostUpdate::Run(Box::new(view)), cx);
                    ws.replay(id, steps, cx);
                });
            }
            // The demo's one picture: the chart its uploads screen sent.
            WorkspaceEvent::Picture { picture, .. } => {
                let data = (picture.key == upload().key).then(upload_bytes);
                let update = HostUpdate::Picture {
                    picture: picture.clone(),
                    error: data
                        .is_none()
                        .then(|| "the demo has no such image".to_owned()),
                    data,
                };
                workspace.update(cx, |ws, cx| ws.apply(update, cx));
            }
            // A tree's picture, fetched as an action is.
            WorkspaceEvent::PluginFetch {
                plugin,
                key,
                action,
            } => {
                let (job, plugin, key, action) =
                    (host.clone(), plugin.clone(), key.clone(), action.clone());
                let workspace = workspace.downgrade();
                let acting = cx.background_executor().spawn({
                    let plugin = plugin.clone();
                    async move { job.act(&plugin, action) }
                });
                cx.spawn(async move |cx| {
                    let reply = acting.await.ok().flatten().unwrap_or_default();
                    let _ = workspace.update(cx, |ws, cx| {
                        ws.apply(
                            HostUpdate::PluginFetched { plugin, key, reply },
                            cx,
                        )
                    });
                })
                .detach();
            }
            // Off the UI thread, as on a host: an action may ask the decider.
            WorkspaceEvent::PluginAct {
                plugin,
                action,
                asker,
            } => {
                let (job, plugin, action, asker) =
                    (host.clone(), plugin.clone(), action.clone(), *asker);
                let workspace = workspace.downgrade();
                let acting = cx.background_executor().spawn({
                    let plugin = plugin.clone();
                    async move { job.act(&plugin, action) }
                });
                let host = host.clone();
                cx.spawn(async move |cx| {
                    let done = acting.await;
                    let _ = workspace.update(cx, |ws, cx| {
                        match done {
                            Ok(Some(reply)) => ws.apply(
                                HostUpdate::PluginReply {
                                    plugin,
                                    reply,
                                    asker,
                                },
                                cx,
                            ),
                            Ok(None) => {}
                            Err(error) => ws.apply(
                                HostUpdate::alert(
                                    format!("{plugin} could not do that"),
                                    format!("{error:#}"),
                                ),
                                cx,
                            ),
                        }
                        let catalog = host.catalog(ws.catalog().clone());
                        ws.apply(HostUpdate::catalog(catalog), cx);
                    });
                })
                .detach();
            }
            WorkspaceEvent::PluginSettings {
                plugin,
                project,
                settings,
            } => {
                host.save_settings(plugin, project.as_deref(), settings.clone());
                workspace.update(cx, |ws, cx| {
                    let catalog = host.catalog(ws.catalog().clone());
                    ws.apply(HostUpdate::catalog(catalog), cx);
                });
            }
            // The demo's store answers every query with its runs' tokens.
            WorkspaceEvent::Query { .. } => {
                let table = heiko_store::Table {
                    columns: vec![
                        "agent".into(),
                        "sum(input_tokens + output_tokens)".into(),
                    ],
                    rows: vec![
                        vec!["coder".into(), "4312000".into()],
                        vec!["reviewer".into(), "206000".into()],
                    ],
                    truncated: false,
                };
                workspace.update(cx, |ws, cx| {
                    ws.apply(HostUpdate::QueryResult(Ok(table)), cx)
                });
            }
            // Updating finds nothing new.
            WorkspaceEvent::UpdateRepo { repo } => {
                let text = format!("{repo} is up to date");
                recatalog(&|catalog| catalog.update = Some(text.clone()), cx);
            }
            // A finished run goes on with one more turn.
            // The demo keeps what plugins store, and every branch.
            WorkspaceEvent::PluginRecord {
                run, plugin, body, ..
            } => {
                let record = HostUpdate::PluginRecord {
                    run: run.clone(),
                    plugin: plugin.clone(),
                    body: body.clone(),
                };
                workspace.update(cx, |ws, cx| ws.apply(record, cx))
            }
            // Landing in one of a run's repositories: it lands.
            WorkspaceEvent::LandIn { run, repo, .. } => {
                let home = workspace
                    .read(cx)
                    .run(run)
                    .and_then(|view| view.repos.first().cloned());
                let landing = Ok(landing_preview(false));
                let landed = if home.as_ref() == Some(repo) {
                    HostUpdate::Landed {
                        run: run.clone(),
                        landing,
                    }
                } else {
                    HostUpdate::LandedIn {
                        run: run.clone(),
                        repo: repo.clone(),
                        landing,
                    }
                };
                host.landed();
                workspace.update(cx, |ws, cx| {
                    ws.apply(landed, cx);
                    // Landed, it proposes moving its issue.
                    let catalog = host.catalog(ws.catalog().clone());
                    ws.apply(HostUpdate::catalog(catalog), cx)
                })
            }
            WorkspaceEvent::KeepBranch { run } => {
                let kept = HostUpdate::BranchKept(run.clone());
                workspace.update(cx, |ws, cx| ws.apply(kept, cx))
            }
            WorkspaceEvent::CloseRun { .. } => {}
            // A message steers a run that is going; a finished one goes
            // on with one more turn.
            WorkspaceEvent::Say {
                run,
                text,
                model,
                images,
                ..
            } => {
                workspace.update(cx, |ws, cx| {
                    let Some(view) = ws.run(run).cloned() else {
                        return;
                    };
                    if view.status.is_live() {
                        let (run, text) = (run.clone(), text.clone());
                        ws.apply(HostUpdate::Steered { run, text }, cx);
                        return;
                    }
                    let resumed = HostUpdate::Resumed {
                        run: run.clone(),
                        prompt: text.clone(),
                        model: model.clone(),
                        pictures: images
                            .iter()
                            .map(heiko_ui_remote::view::Picture::of)
                            .collect(),
                    };
                    ws.apply(resumed, cx);
                    let steps = resume_script(&view, text);
                    ws.replay(run.clone(), steps, cx);
                });
            }
            WorkspaceEvent::CompareCode { main, fork } => {
                let code = HostUpdate::BranchCode {
                    main: main.clone(),
                    fork: fork.clone(),
                    code: heiko_ui_remote::view::CodeState::Ready(branch_code()),
                };
                later(vec![(400, Answer::Host(code))], cx)
            }
            other => {
                let _ = other;
            }
        }
    })
    .detach();
}

enum Answer {
    Host(HostUpdate),
    Pair(PairingUpdate),
    /// heiko-github's sign-in, as its host half would say it.
    GitHub(github::State),
    /// heiko-chatgpt's, as its host half would say it.
    ChatGpt(heiko_chatgpt::ui::Data),
}

/// The code of `retry-after`, heiko-agent's main chat, and its `backoff`
/// chat.
pub fn branch_code() -> BranchCode {
    let stat = |path: &str, kind, added, removed| FileStat {
        path: path.into(),
        kind,
        added,
        removed,
    };
    // A file's diff, from its hunk on: its lines, and each one's number.
    let change = |stat: FileStat, text: &str| FileChange {
        stat,
        lines: heiko_ui_kit::diff::parse(text),
        numbers: heiko_ui_kit::diff::line_numbers(text),
    };
    BranchCode {
        main: vec![
            stat("crates/heiko-ai/src/retry.rs", FileKind::Modified, 18, 3),
            stat(
                "crates/heiko-ai/tests/retry_after.rs",
                FileKind::Added,
                42,
                0,
            ),
        ],
        fork: vec![
            stat(
                "crates/heiko-ai/src/ws/io/driver.rs",
                FileKind::Modified,
                9,
                3,
            ),
            stat("crates/heiko-ai/src/retry.rs", FileKind::Modified, 6, 1),
        ],
        between: vec![
            change(
                stat("crates/heiko-ai/src/retry.rs", FileKind::Modified, 6, 12),
                "@@ -27,4 +27,5 @@\n\
                 \x20pub fn delay(&self, attempt: u32, hint: Option<Duration>) -> Duration {\n\
                 -    hint.map(|wait| wait.min(self.max_delay))\n\
                 -        .unwrap_or_else(|| self.base * attempt)\n\
                 +    // Exponential backoff instead of honoring the server hint.\n\
                 +    let _ = hint;\n\
                 +    (self.base * 2u32.pow(attempt.min(6))).min(self.max_delay)\n\
                 \x20}\n",
            ),
            change(
                stat(
                    "crates/heiko-ai/src/ws/io/driver.rs",
                    FileKind::Modified,
                    9,
                    3,
                ),
                "@@ -129,3 +129,6 @@\n\
                 \x20    async fn reconnect_loop(&mut self) {\n\
                 -        self.rotate_at(deadline);\n\
                 +        let mut backoff = Backoff::exponential(BASE, MAX);\n\
                 +        while let Err(_) = self.reconnect().await {\n\
                 +            sleep(backoff.next()).await;\n\
                 +        }\n\
                 \x20    }\n",
            ),
            change(
                stat(
                    "crates/heiko-ai/tests/retry_after.rs",
                    FileKind::Removed,
                    0,
                    42,
                ),
                "@@ -1,4 +0,0 @@\n\
                 -#[test]\n-fn honors_seconds() {\n-    // ...\n-}\n",
            ),
        ],
    }
}

/// The demo's projects, by id, which is also each one's name: the one
/// open, with two repositories, and two of one repository each.
pub const PROJECTS: [&str; 3] = ["heiko-agent", "docbert", "homelab"];

/// The projects, repositories and store the demo workspace shows. Its
/// plugins' part comes from their host halves: [`DemoHost::catalog`]. A
/// repository's id is its name, and so is a project's.
pub fn catalog() -> Catalog {
    use heiko_ui_remote::catalog::Project;
    let id = |name: &str| heiko_ui_plugin::RepoId(name.into());
    Catalog {
        projects: vec![
            Project::new(
                "heiko-agent",
                "heiko-agent",
                [id("heiko-agent"), id("heiko-plugins")],
            ),
            Project::new("docbert", "docbert", [id("docbert")]),
            Project::new("homelab", "homelab", [id("homelab.nix")]),
        ],
        plugin_data: Default::default(),
        plugin_settings: Default::default(),
        project_plugin_settings: Default::default(),
        jobs: Vec::new(),
        plugins: Vec::new(),
        agent: "coder".into(),
        agent_source: Some("ChatGPT plan".into()),
        // The demo's person, whose mark the boards show: C.
        person: "cfcosta".into(),
        repos: vec![
            // Its open pull requests wait for review and merge on GitHub.
            Repo {
                main: Some(run_id()),
                open_prs: 2,
                trunk: Some("main".into()),
                forge: Some("cfcosta/heiko-agent".into()),
                ..Repo::new("heiko-agent", "~/Code/cfcosta/heiko-agent")
            },
            // The project's second repository: a companion PR is open here.
            Repo {
                open_prs: 1,
                trunk: Some("main".into()),
                forge: Some("cfcosta/heiko-plugins".into()),
                ..Repo::new("heiko-plugins", "~/Code/cfcosta/heiko-plugins")
                    .in_project("heiko-agent")
            },
            Repo {
                main: Some(RunId(Arc::from("docbert-main"))),
                open_prs: 1,
                trunk: Some("main".into()),
                forge: Some("cfcosta/docbert".into()),
                ..Repo::new("docbert", "~/Code/cfcosta/docbert")
            },
            Repo {
                main: Some(RunId(Arc::from("homelab-main"))),
                forge: Some("cfcosta/homelab.nix".into()),
                ..Repo::new("homelab.nix", "~/Code/cfcosta/homelab.nix")
                    .in_project("homelab")
            },
        ],
        open_projects: vec!["heiko-agent".into()],
        closed_runs: Vec::new(),
        store: StoreInfo {
            path: "runs.db".into(),
            size: "18.4 MB".into(),
            sample_query: "select agent, sum(input_tokens + output_tokens) \
                           from runs group by agent"
                .into(),
        },
        pull_requests: true,
        forge: Some("GitHub".into()),
        slots: Vec::new(),
        checkout: Default::default(),
        update: None,
        models: models(),
    }
}

/// Where the demo's ChatGPT sign-in would open: OpenAI's authorization
/// page, without the parameters of a real attempt.
pub const DEMO_AUTHORIZE_URL: &str =
    "https://auth.openai.com/api/accounts/authorize";

/// What the plan route answers when the plan's usage limit is reached,
/// as the transport keeps it.
pub fn usage_limit() -> heiko_ai::refusal::Refusal {
    heiko_ai::refusal::Refusal {
        recovery: heiko_ai::retry::Recovery::UsageLimit,
        status: Some(429),
        code: Some("subscription_sharing_usage_limit_exceeded".into()),
        request_id: Some("req_demo".into()),
        body: String::new(),
        message: "OpenAI refused the request: HTTP 429 \
                  subscription_sharing_usage_limit_exceeded (request req_demo)"
            .into(),
    }
}

/// The demo's ChatGPT sign-ins: a personal account whose plan runs use,
/// and a work one.
pub fn chatgpt_accounts() -> Vec<heiko_chatgpt::ui::Account> {
    use heiko_chatgpt::ui::{Account, AccountState};
    vec![
        Account {
            id: "oaiapp_demo1-1a2b3c".into(),
            label: "you@example.com".into(),
            state: AccountState::Plan,
            active: true,
        },
        Account {
            id: "oaiapp_demo2-4d5e6f".into(),
            label: "you@work.example".into(),
            state: AccountState::PlanDisabled,
            active: false,
        },
    ]
}

/// The models the demo offers: the plan's, from the model table, matching
/// [`heiko_ui::host::Host::models`].
pub fn models() -> heiko_ui_remote::models::Models {
    use heiko_ui_remote::models::{AccessInfo, ModelSettings, Models};
    Models {
        options: heiko_chatgpt::plan_models(),
        settings: ModelSettings::default(),
        access: AccessInfo {
            label: "ChatGPT plan".into(),
            signed_in: true,
            providers: vec![heiko_ui_remote::models::ProviderAccess {
                id: heiko_chatgpt::NAME.into(),
                label: "ChatGPT plan".into(),
                signed_in: true,
            }],
        },
        agents: vec![(
            "coder".into(),
            "Runs you start from the composer.".into(),
        )],
    }
}

/// What heiko-reasoning, a Luau plugin (ADR 0050), publishes of one of
/// its fixtures ([`luau`]).
pub fn reasoning(fixture: &str) -> [Value; 2] {
    luau(heiko_luau_plugins::names::REASONING, fixture)
}

/// What heiko-memory, a Luau plugin (ADR 0050), publishes at the demo
/// run's `n`th step: what it recalled as the run started (0), then what
/// it saved as it ended (1), from its fixture `demo`.
pub fn memory(n: usize) -> [Value; 2] {
    let demo = luau_fixture(heiko_luau_plugins::names::MEMORY, "demo");
    luau_records(heiko_luau_plugins::names::MEMORY, &demo["run"][n])
}

/// What the Luau plugin `plugin` (ADR 0050) publishes of one of its
/// fixtures: its state, then the view it draws from it, as
/// heiko-luau-plugins' records. The demo cannot run Luau; each plugin's
/// tests check its fixtures against the plugin.
pub fn luau(plugin: &str, fixture: &str) -> [Value; 2] {
    luau_records(plugin, &luau_fixture(plugin, fixture))
}

/// The fixture `name` of the Luau plugin `plugin`, read from its package
/// (ADR 0051).
pub fn luau_fixture(plugin: &str, name: &str) -> Value {
    let text = heiko_luau_plugins::packages::fixture(plugin, name)
        .unwrap_or_else(|error| panic!("the demo needs a fixture: {error}"));
    serde_json::from_str(&text).expect("a Luau plugin's fixtures are JSON")
}

/// [`luau`] of the `n`th of a fixture's steps (`[{ state, view }]`).
pub fn luau_step(plugin: &str, fixture: &str, n: usize) -> [Value; 2] {
    luau_records(plugin, &luau_fixture(plugin, fixture)[n])
}

/// [`luau`] of a fixture already read, as `{ state, view }`.
pub fn luau_records_of(plugin: &str, fixture: &Value) -> [Value; 2] {
    luau_records(plugin, fixture)
}

fn luau_records(plugin: &str, fixture: &Value) -> [Value; 2] {
    let plugin = plugin.to_owned();
    [
        heiko_luau_plugins::Record::State {
            plugin: plugin.clone(),
            state: fixture["state"].clone(),
        },
        heiko_luau_plugins::Record::View {
            plugin,
            view: fixture["view"].clone(),
        },
    ]
    .map(|record| serde_json::to_value(record).expect("plain JSON"))
}

/// The run's plugin list: heiko-luau-plugins' line holds its plugins',
/// heiko-reasoning's (the first state), heiko-memory's (the second),
/// heiko-constitution's (the third) and heiko-fast-compaction's (the fourth),
/// as the app's does (ADR 0050).
fn plugins(states: [&str; 4]) -> Vec<PluginStatus> {
    let [reasoning, memory, constitution, compaction] = states;
    let reasoning = reasoning.trim_start_matches("heiko-reasoning: ");
    let luau = format!(
        "heiko-reasoning: {reasoning}; heiko-memory: {memory}; \
         heiko-constitution: {constitution}; heiko-fast-compaction: {compaction}"
    );
    [(heiko_luau_plugins::NAME, luau.as_str())]
        .into_iter()
        .map(|(name, state)| PluginStatus {
            name: name.into(),
            state: state.into(),
            tone: Tone::Quiet,
        })
        .collect()
}

/// Builds the script step by step.
struct Script {
    steps: Vec<Step>,
    run: RunId,
    turn: u32,
    elapsed: Duration,
}

impl Script {
    fn new() -> Self {
        Self::for_run(run_id())
    }

    fn for_run(run: RunId) -> Self {
        Self {
            steps: Vec::new(),
            run,
            turn: 0,
            elapsed: Duration::ZERO,
        }
    }

    fn at(&mut self, millis: u64, update: impl Into<RunUpdate>) {
        let wait = Duration::from_millis(millis);
        self.elapsed += wait;
        self.steps.push((wait, update.into()));
    }

    fn event(&mut self, millis: u64, event: RunEvent) {
        self.at(millis, event);
    }

    fn turn(&mut self) {
        self.turn += 1;
        let turn = self.turn;
        self.event(
            250,
            RunEvent::TurnStart {
                run: self.run.clone(),
                turn,
            },
        );
    }

    fn end_turn(&mut self, input: u64, output: u64, cost: f64) {
        let turn = self.turn;
        self.event(
            150,
            RunEvent::TurnEnd {
                run: self.run.clone(),
                turn,
                usage: Usage {
                    input,
                    output,
                    total_tokens: input + output,
                    cost: UsageCost {
                        total: cost,
                        ..UsageCost::default()
                    },
                    ..Usage::default()
                },
            },
        );
        // Scripted time runs faster than the clock the limits show.
        let elapsed = self.elapsed * 6;
        self.at(
            0,
            RunUpdate::Limits(Limits {
                elapsed,
                ..retry_after().limits
            }),
        );
    }

    /// Streams text a few words at a time, as the model would.
    fn say(&mut self, text: &str) {
        let words: Vec<&str> = text.split_inclusive(' ').collect();
        for (index, chunk) in words.chunks(3).enumerate() {
            self.event(
                if index == 0 { 300 } else { 45 },
                RunEvent::TextDelta {
                    run: self.run.clone(),
                    parent: None,
                    delta: chunk.concat(),
                },
            );
        }
    }

    fn think(&mut self, text: &str) {
        self.event(
            1_200,
            RunEvent::ThinkingDelta {
                run: self.run.clone(),
                delta: text.into(),
            },
        );
    }

    /// What `heiko-test-stats` records after an `exec_command` test run, so
    /// the compare screen shows test counts and failure state.
    fn test_stats(&mut self, call_id: &str, passed: u64, total: u64) {
        let tone = if passed == total { "neutral" } else { "bad" };
        let fixture = json!({
            "state": {
                "order": [call_id],
                "stats": {
                    call_id: { "passed": passed, "total": total }
                }
            },
            "view": {
                "calls": {
                    call_id: {
                        "stat": {
                            "name": "tests passed",
                            "state": format!("{passed} of {total}"),
                            "tone": tone,
                        }
                    }
                }
            }
        });
        for body in
            luau_records(heiko_luau_plugins::names::TEST_STATS, &fixture)
        {
            self.report(heiko_luau_plugins::NAME, body);
        }
    }

    /// What heiko-constitution, a Luau plugin (ADR 0050), left at its
    /// `n`th check of the demo run: its state and view, from its fixture.
    fn constitution(&mut self, n: usize) {
        let records =
            luau_step(heiko_luau_plugins::names::CONSTITUTION, "run", n);
        for body in records {
            self.report(heiko_luau_plugins::NAME, body);
        }
    }

    /// What heiko-fast-compaction, a Luau plugin (ADR 0050), left at its
    /// `n`th step of the demo run: its state and view, from its fixture.
    fn fast_compaction(&mut self, n: usize) {
        let records =
            luau_step(heiko_luau_plugins::names::FAST_COMPACTION, "run", n);
        for body in records {
            self.report(heiko_luau_plugins::NAME, body);
        }
    }

    /// fast-compaction's rewrite at the turn's end, as the run reports
    /// it: its name and what it did, then the rewrite.
    fn rewrote(&mut self, before: u64, after: u64) {
        let record = heiko_luau_plugins::Record::Rewrote {
            plugin: heiko_luau_plugins::names::FAST_COMPACTION.into(),
            says: Some("Rewrote the context at the end of the turn".into()),
        };
        self.report(
            heiko_luau_plugins::NAME,
            serde_json::to_value(record).expect("plain JSON"),
        );
        self.event(
            0,
            RunEvent::ContextRewritten {
                run: self.run.clone(),
                plugin: Arc::from(heiko_luau_plugins::NAME),
                tokens_before: before,
                tokens_after: after,
                trigger: heiko_agent::plugin::Trigger::TurnEnd,
            },
        );
    }

    /// What a plugin charged to the run, as the run emits it.
    fn charged(&mut self, plugin: &str, cost: f64) {
        let mut usage = heiko_ai::message::Usage::default();
        usage.cost.total = cost;
        self.event(
            0,
            RunEvent::PluginCharged {
                run: self.run.clone(),
                plugin: plugin.into(),
                usage,
            },
        );
    }

    /// A plugin's report, as the run emits it.
    fn report(&mut self, plugin: &str, body: Value) {
        self.event(
            60,
            RunEvent::PluginReport {
                run: self.run.clone(),
                plugin: Arc::from(plugin),
                body,
            },
        );
    }

    fn start_tool(&mut self, id: &str, tool: &str, args: Value) {
        self.event(
            350,
            RunEvent::ToolStart {
                run: self.run.clone(),
                call_id: id.into(),
                tool: Arc::from(tool),
                args,
                parent: None,
            },
        );
    }

    fn end_tool(&mut self, millis: u64, id: &str, output: ToolOutput) {
        self.event(
            millis,
            RunEvent::ToolEnd {
                run: self.run.clone(),
                call_id: id.into(),
                output: Arc::new(output),
                is_error: false,
                parent: None,
            },
        );
    }

    /// Ends a call that failed, keeping its output (a command
    /// that exited non-zero).
    fn fail_tool(&mut self, millis: u64, id: &str, output: ToolOutput) {
        self.event(
            millis,
            RunEvent::ToolEnd {
                run: self.run.clone(),
                call_id: id.into(),
                output: Arc::new(output),
                is_error: true,
                parent: None,
            },
        );
    }

    /// A progress update of a command under a terminal: `ansi` as chunk
    /// `seq`, with the text so far.
    fn term_chunk(
        &mut self,
        millis: u64,
        id: &str,
        seq: u64,
        ansi: &str,
        so_far: &str,
    ) {
        self.event(
            millis,
            RunEvent::ToolUpdate {
                run: self.run.clone(),
                call_id: id.into(),
                partial: Arc::new(ToolOutput {
                    details: Some(json!({ "term": {
                        "seq": seq,
                        "bytes": base64_of(&crlf(ansi)),
                    }})),
                    ..ToolOutput::text(plain(so_far))
                }),
                parent: None,
            },
        );
    }

    fn tool(
        &mut self,
        millis: u64,
        id: &str,
        tool: &str,
        args: Value,
        output: ToolOutput,
    ) {
        self.start_tool(id, tool, args);
        self.end_tool(millis, id, output);
    }
}

/// A terminal's line ends: the terminal turns each `\n` into `\r\n`.
fn crlf(text: &str) -> Vec<u8> {
    text.replace('\n', "\r\n").into_bytes()
}

fn base64_of(bytes: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// `ansi` less its SGR sequences: the text a model gets of it.
fn plain(ansi: &str) -> String {
    let mut out = String::new();
    let mut chars = ansi.chars();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            for ch in chars.by_ref() {
                if ch.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// What `exec_command` returns for a command run under a 120×40 terminal that
/// wrote `ansi` and exited with `code`: the plain text for the model
/// (or `seen`, when output pruning replaced it), and the raw output in
/// its details.
fn term_output(
    ansi: &str,
    code: i32,
    chunks: u64,
    seen: Option<String>,
) -> ToolOutput {
    let bytes = crlf(ansi);
    let text = plain(ansi);
    let text = if code == 0 {
        text
    } else {
        format!("{}\n\nCommand exited with code {code}", text.trim_end())
    };
    ToolOutput {
        details: Some(json!({ "term": {
            "cols": 120, "rows": 40, "status": "exited", "exitCode": code,
            "chunks": chunks, "outputBytes": bytes.len(), "replay": "stream",
            "bytes": base64_of(&bytes),
        }})),
        ..ToolOutput::text(seen.unwrap_or(text))
    }
}

/// Colors cargo and nextest write in.
const GREEN: &str = "\x1b[1;32m";
const RED: &str = "\x1b[1;31m";
const YELLOW: &str = "\x1b[1;33m";
const BLUE: &str = "\x1b[1;34m";
const MAGENTA: &str = "\x1b[1;35m";
const CYAN: &str = "\x1b[1;36m";
const GRAY: &str = "\x1b[90m";
const RESET: &str = "\x1b[0m";

fn pass(seconds: f32, test: &str) -> String {
    format!("{GREEN}        PASS{RESET} [{seconds:>8.3}s] {test}\n")
}

fn compiling(krate: &str, path: &str) -> String {
    format!(
        "{GREEN}   Compiling{RESET} {krate} v0.1.0 (/home/you/Code/heiko-agent/{path})\n"
    )
}

/// A failing `cargo nextest run -p heiko-ai`: a warning while it builds,
/// then a failed test with its panic.
fn failing_tests() -> String {
    let mut out = String::new();
    out.push_str(&compiling("heiko-ai", "crates/heiko-ai"));
    out.push_str(&format!(
        "{YELLOW}warning{RESET}\x1b[1m: unused variable: `hint`{RESET}\n\
         {BLUE}   -->{RESET} crates/heiko-ai/src/retry.rs:88:13\n\
         {BLUE}    |{RESET}\n\
         {BLUE} 88 |{RESET}         let hint = server_hint(&headers);\n\
         {BLUE}    |{RESET}             {YELLOW}^^^^ help: if this is intentional, prefix it with an underscore: `_hint`{RESET}\n\
         {GREEN}    Finished{RESET} `test` profile [unoptimized + debuginfo] target(s) in 38.90s\n\
         {GREEN}    Starting{RESET} 212 tests across 9 binaries\n"
    ));
    for (seconds, test) in [
        (0.004, "heiko-ai retry::tests::honors_seconds"),
        (0.011, "heiko-ai retry::tests::delay_is_capped"),
        (0.009, "heiko-ai retry::tests::server_hint_parses_seconds"),
    ] {
        out.push_str(&pass(seconds, test));
    }
    out.push_str(&format!(
        "{RED}        FAIL{RESET} [   0.019s] heiko-ai retry::tests::honors_http_date\n\
         {RED}--- STDERR:{RESET} heiko-ai retry::tests::honors_http_date {RED}---{RESET}\n\
         thread 'honors_http_date' panicked at crates/heiko-ai/src/retry.rs:141:9:\n\
         assertion `left == right` failed\n\
         \x20 left: {RED}None\x1b[0m\n\
         \x20right: {GREEN}Some(120s){RESET}\n\
         {GRAY}────────────{RESET}\n\
         {MAGENTA}     Summary{RESET} [  41.207s] 212 tests run: 211 {GREEN}passed{RESET}, 1 {RED}failed{RESET}, 0 skipped\n\
         {RED}        FAIL{RESET} [   0.019s] heiko-ai retry::tests::honors_http_date\n\
         {RED}error{RESET}: test run failed\n"
    ));
    out
}

/// The whole-workspace test run output pruning cut down: 4,810 lines.
fn workspace_tests() -> String {
    let mut out = format!(
        "{GREEN}    Starting{RESET} 4,403 tests across 61 binaries (12 tests skipped)\n"
    );
    let crates = [
        "heiko-agent",
        "heiko-ai",
        "heiko-store",
        "heiko-ui",
        "heiko-memory",
        "heiko-vcs",
    ];
    for i in 0..4_807 {
        let krate = crates[i % crates.len()];
        out.push_str(&pass(
            0.001 * (i % 97) as f32,
            &format!("{krate} tests::case_{i:04}"),
        ));
    }
    out.push_str(&format!(
        "{GRAY}────────────{RESET}\n\
         {MAGENTA}     Summary{RESET} [  88.514s] 4,391 tests run: 4,391 {GREEN}passed{RESET}, 12 {YELLOW}skipped{RESET}\n"
    ));
    out
}

/// An output that says how to sum itself up, as tools may.
/// The session's `ls` of `crates/heiko-ai/src`, before it greps: the
/// folders and files there, `retry.rs` already modified in `@`.
pub const LS_CALL: &str = "c1a";

fn listing() -> ToolOutput {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs() as i64);
    let dir = |name: &str, items: u64, hours: i64| {
        json!({
            "name": name, "kind": "dir", "items": items,
            "modified": now - hours * 3_600,
        })
    };
    let file = |name: &str, size: u64, hours: i64| {
        json!({
            "name": name, "kind": "file", "size": size,
            "modified": now - hours * 3_600,
        })
    };
    let mut retry = file("retry.rs", 15_620, 0);
    retry["change"] = json!("modified");
    retry["modified"] = json!(now - 240);
    let entries = vec![
        dir("chatgpt", 6, 30),
        file("client.rs", 6_690, 52),
        file("cost.rs", 5_216, 200),
        file("event.rs", 11_458, 52),
        file("http.rs", 19_503, 9),
        file("lib.rs", 292, 400),
        file("llm.rs", 5_047, 200),
        file("message.rs", 7_300, 52),
        file("model.rs", 13_683, 30),
        file("partial_json.rs", 32_868, 900),
        file("refusal.rs", 5_590, 200),
        dir("responses", 3, 52),
        file("responses.rs", 118, 900),
        retry,
        dir("ws", 4, 9),
        file("ws.rs", 102, 900),
    ];
    let text = entries
        .iter()
        .map(|entry| {
            let name = entry["name"].as_str().unwrap_or_default();
            if entry["kind"] == "dir" {
                format!("{name}/")
            } else {
                name.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    ToolOutput {
        details: Some(json!({
            "dir": "/home/me/heiko-agent/crates/heiko-ai/src",
            "entries": entries,
            "truncated": false,
        })),
        ..ToolOutput::text(text)
    }
}

/// The file the retry demo reads, for its card to show and color.
const RETRY_RS: &str = r#"//! How long to wait before trying a request again.

use std::time::Duration;

/// Backoff between attempts, doubling up to `max_delay`.
#[derive(Debug, Clone)]
pub struct RetryPolicy {
    pub base: Duration,
    pub max_delay: Duration,
    pub attempts: u32,
}

impl RetryPolicy {
    /// The wait before attempt `n`, counting from 1.
    pub fn delay(&self, n: u32) -> Duration {
        let factor = 2u32.saturating_pow(n.saturating_sub(1));
        self.base.saturating_mul(factor).min(self.max_delay)
    }
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            base: Duration::from_millis(250),
            max_delay: Duration::from_secs(30),
            attempts: 5,
        }
    }
}"#;

fn lines(count: usize) -> ToolOutput {
    ToolOutput::text(
        (1..=count)
            .map(|n| format!("line {n}"))
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

/// The session's `vcs_log` call.
pub const LOG_CALL: &str = "c12";
/// The change `--open log` picks in it: the commit with a body.
pub const LOG_PICKED: &str = "onvkmqwosvvznnzyzztmonuszpkqvokt";

/// The newest trunk commit in the session's log, where `main` points.
const TRUNK_HEAD: &str = "smrmsnykuxsolrnpslpqttqtypsvkslk";

/// What `vcs_log` returns at the end of the session: the run's turns
/// and commits over trunk.
pub(crate) fn change_log() -> ToolOutput {
    let changes = [
        (
            "uowlmnvlqlmxxmrmxlnrlwlrlotxontp",
            "36b3216fdaeeb975729fae923d5a4fd12aabfe22",
            "",
            "@",
        ),
        (
            "szmltytwvkyvpnzlqtorwwzmpywsoxsx",
            "bc74254770f58904dba41ecccc3fc1626e53a130",
            "test(heiko-ai): retry-after as seconds, as a date, capped, malformed\n",
            "",
        ),
        (
            "onvkmqwosvvznnzyzztmonuszpkqvokt",
            "28b5b7a767c76fb008f86bebb2737f6a6f0fb23c",
            "feat(heiko-ai): honor retry-after on 429 and 503\n\nThe server's \
          hint wins over our backoff, capped at the policy's max_delay. A \
          header that does not parse falls back to the backoff.\n",
            "",
        ),
        (
            "qzpxumwywmppokoyozvookknoxqqksqt",
            "7a8d41bed440e50454f31af3176813e02ea68ef7",
            "refactor(heiko-ai): the policy takes the parsed hint\n",
            "",
        ),
        (
            "sqyoxnwyumrxmqtnovosoyrnwzprpxwu",
            "d6ba2b0aee0ca923732881584d8c4fa2815d2802",
            "feat(heiko-ai): parse retry-after as seconds or a date\n",
            "",
        ),
        (
            "smrmsnykuxsolrnpslpqttqtypsvkslk",
            "06f7e3dfc967a64cb14028d512c9791e558e08ba",
            "fix(heiko-ui): a message's bubble holds all its lines\n",
            "immutable",
        ),
        (
            "urltqvpkuwmzsqrkmsmowlwkttrmowuz",
            "4941d4072014b3ce107f80e222f828767efc2f91",
            "feat(heiko-agent): plugins see the transcript a rewrite replaced\n",
            "immutable",
        ),
        (
            "qmoustokzlzsnqzttyyynqtmzktymysw",
            "662248b483b7ffc050fec94dbca3a0aac36098b2",
            "docs: decide heiko-memory's design\n",
            "immutable",
        ),
    ];
    let text = changes
        .iter()
        .map(|(change, commit, description, flag)| {
            let flags = match *flag {
                "@" => " @ (empty)",
                "immutable" if *change == TRUNK_HEAD => " (immutable) [main]",
                "immutable" => " (immutable)",
                _ => "",
            };
            let line =
                description.lines().next().unwrap_or("(no description set)");
            format!("{} {}{flags} {line}", &change[..12], &commit[..12])
        })
        .chain([
            "\n[Showing the newest 8 changes. Use limit=16 for more]".into()
        ])
        .collect::<Vec<_>>()
        .join("\n");
    let changes: Vec<Value> = changes
        .iter()
        .map(|(change, commit, description, flag)| {
            json!({
                "change_id": change,
                "commit_id": commit,
                "description": description,
                "empty": *flag == "@",
                "conflict": false,
                "immutable": *flag == "immutable",
                "working_copy": *flag == "@",
                "divergent": false,
                "bookmarks": if *change == TRUNK_HEAD { vec!["main"] } else { vec![] },
            })
        })
        .collect();
    ToolOutput {
        details: Some(json!({ "changes": changes, "more": true })),
        ..ToolOutput::text(text)
    }
}

/// The session's `vcs_show` call, on the commit that honors the header.
pub const SHOW_CALL: &str = "c13";
/// The session's `vcs_diff` call, on the commit that adds the tests.
pub const DIFF_CALL: &str = "c14";
/// The session's `vcs_commit` call: the change that honors the header,
/// with the tests left in `@`.
pub const COMMIT_CALL: &str = "c16";
/// The files `--open status`, `--open show` and `--open diff` open in
/// their cards.
pub const SHOW_FILE: &str = "crates/heiko-ai/src/retry.rs";
pub const DIFF_FILE: &str = "crates/heiko-ai/tests/retry_after.rs";

fn vcs_change(change: &str, commit: &str, description: &str) -> Value {
    json!({
        "change_id": change, "commit_id": commit, "description": description,
        "empty": false, "conflict": false, "immutable": false,
        "working_copy": false, "divergent": false, "bookmarks": [],
    })
}

/// A tool result whose text is `diff` after `head`, and whose details
/// hold the diff and its files.
fn vcs_output(head: &str, diff: &str, mut details: Value) -> ToolOutput {
    let files: Vec<Value> = diff_files(diff);
    details["files"] = json!(files);
    details["diff"] = json!(diff);
    details["truncated"] = json!(false);
    ToolOutput {
        details: Some(details),
        ..ToolOutput::text(format!("{head}{diff}").trim_end().to_owned())
    }
}

/// The files a diff touches, as the tools list them.
fn diff_files(diff: &str) -> Vec<Value> {
    heiko_vcs::ui::change_diff::parse_files(diff)
        .into_iter()
        .map(|file| json!({ "path": file.path, "kind": file.kind }))
        .collect()
}

/// The change that honors `retry-after`: what `vcs_status` finds in
/// `@` right after the edit, and what `vcs_show` shows once it is
/// described.
const HONOR_RETRY_AFTER: &str = "\
diff --git a/crates/heiko-ai/src/backoff.rs b/crates/heiko-ai/src/backoff.rs
deleted file mode 100644
--- a/crates/heiko-ai/src/backoff.rs
+++ /dev/null
@@ -1,7 +0,0 @@
-//! Exponential backoff, before RetryPolicy took it over.
-
-use std::time::Duration;
-
-pub fn backoff(base: Duration, attempt: u32) -> Duration {
-    base * 2u32.saturating_pow(attempt)
-}
diff --git a/crates/heiko-ai/src/client.rs b/crates/heiko-ai/src/client.rs
--- a/crates/heiko-ai/src/client.rs
+++ b/crates/heiko-ai/src/client.rs
@@ -112,6 +112,7 @@
             let response = self.http.execute(request.try_clone()?).await?;
             if matches!(response.status().as_u16(), 429 | 503) && attempt < max {
-                tokio::time::sleep(self.retry.delay(attempt)).await;
+                let hint = RetryPolicy::hint(response.headers(), SystemTime::now());
+                tokio::time::sleep(self.retry.delay(attempt, hint)).await;
                 attempt += 1;
                 continue;
             }
diff --git a/crates/heiko-ai/src/lib.rs b/crates/heiko-ai/src/lib.rs
--- a/crates/heiko-ai/src/lib.rs
+++ b/crates/heiko-ai/src/lib.rs
@@ -3,6 +3,5 @@
 //! Model clients for heiko.
 
-mod backoff;
 pub mod client;
 pub mod message;
 pub mod retry;
diff --git a/crates/heiko-ai/src/retry.rs b/crates/heiko-ai/src/retry.rs
--- a/crates/heiko-ai/src/retry.rs
+++ b/crates/heiko-ai/src/retry.rs
@@ -38,9 +38,24 @@ impl RetryPolicy {
     /// How long to wait before attempt `attempt`.
-    pub fn delay(&self, attempt: u32) -> Duration {
-        let backoff = self.base * 2u32.saturating_pow(attempt);
-        backoff.min(self.max_delay)
+    /// A server's `retry-after` wins over the backoff, capped at
+    /// `max_delay`.
+    pub fn delay(&self, attempt: u32, hint: Option<Duration>) -> Duration {
+        let wait = match hint {
+            Some(hint) => hint,
+            None => self.base * 2u32.saturating_pow(attempt),
+        };
+        wait.min(self.max_delay)
     }
 
+    /// Reads `retry-after` as seconds or an HTTP date.
+    pub fn hint(headers: &HeaderMap, now: SystemTime) -> Option<Duration> {
+        let value = headers.get(RETRY_AFTER)?.to_str().ok()?;
+        if let Ok(secs) = value.trim().parse::<u64>() {
+            return Some(Duration::from_secs(secs));
+        }
+        let date = httpdate::parse_http_date(value).ok()?;
+        Some(date.duration_since(now).unwrap_or_default())
+    }
+
     pub fn attempts(&self) -> u32 {
         self.attempts
     }
";

/// The session's `vcs_status` call, right after the edit: `@` holds the
/// change that later becomes the one that honors `retry-after`, not yet
/// described. jj keeps its change id through the describe.
pub const STATUS_CALL: &str = "c15";

fn change_status() -> ToolOutput {
    let parent = vcs_change(
        "qzpxumwywmppokoyozvookknoxqqksqt",
        "7a8d41bed440e50454f31af3176813e02ea68ef7",
        "refactor(heiko-ai): the policy takes the parsed hint\n",
    );
    let mut working_copy =
        vcs_change(LOG_PICKED, "5e0c93f1b27a4d86c2f0e9b1a37d58c46f21e0b9", "");
    working_copy["working_copy"] = json!(true);
    let files = diff_files(HONOR_RETRY_AFTER);
    let text = format!(
        "Working copy (@): onvkmqwosvvz 5e0c93f1b27a @ (no description set)\n\
         Parent (@-):      qzpxumwywmpp 7a8d41bed440 refactor(heiko-ai): the policy takes the parsed hint\n\
         Working copy changes:\n{}",
        files
            .iter()
            .map(|file| {
                let letter = match file["kind"].as_str() {
                    Some("added") => "A",
                    Some("removed") => "D",
                    _ => "M",
                };
                format!(
                    "{letter} {}",
                    file["path"].as_str().unwrap_or_default()
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    );
    ToolOutput {
        details: Some(json!({
            "working_copy": working_copy,
            "parents": [parent],
            "changes": files,
            "conflicts": [],
            "too_large": [],
            "diff": HONOR_RETRY_AFTER,
            "truncated": false,
        })),
        ..ToolOutput::text(text)
    }
}

pub(crate) fn change_show() -> ToolOutput {
    let description = "feat(heiko-ai): honor retry-after on 429 and 503\n\n\
                       The server's hint wins over our backoff, capped at the \
                       policy's max_delay. A header that does not parse falls \
                       back to the backoff.\n";
    let head = format!(
        "Change ID: {LOG_PICKED}\nCommit ID: 28b5b7a767c76fb008f86bebb2737f6a6f0fb23c\n\
         Author: heiko <heiko@localhost>\n\
         Parent: qzpxumwywmpp 7a8d41bed440 refactor(heiko-ai): the policy takes the parsed hint\n\n{}\n",
        description
            .lines()
            .map(|line| format!("    {line}"))
            .collect::<Vec<_>>()
            .join("\n")
    );
    vcs_output(
        &head,
        HONOR_RETRY_AFTER,
        json!({
            "change": vcs_change(
                LOG_PICKED,
                "28b5b7a767c76fb008f86bebb2737f6a6f0fb23c",
                description,
            ),
            "parents": [vcs_change(
                "qzpxumwywmppokoyozvookknoxqqksqt",
                "7a8d41bed440e50454f31af3176813e02ea68ef7",
                "refactor(heiko-ai): the policy takes the parsed hint\n",
            )],
            "author": { "name": "heiko", "email": "heiko@localhost" },
        }),
    )
}

/// What the tests add, left in `@` by the selective commit.
const RETRY_TESTS: &str = "\
diff --git a/crates/heiko-ai/tests/retry_after.rs b/crates/heiko-ai/tests/retry_after.rs
new file mode 100644
--- /dev/null
+++ b/crates/heiko-ai/tests/retry_after.rs
@@ -0,0 +1,4 @@
+//! A 429 or 503 with `retry-after` waits as long as the server says,
+//! up to the policy's `max_delay`.
+
+use std::time::Duration;
";

/// The selective commit of the change that honors the header: its
/// source goes into the change, its tests stay in `@`.
pub(crate) fn change_commit() -> ToolOutput {
    let description = "feat(heiko-ai): honor retry-after on 429 and 503\n\n\
                       The server's hint wins over our backoff, capped at the \
                       policy's max_delay.\n";
    let mut output = vcs_output(
        &format!(
            "Committed change {} 28b5b7a767c7 feat(heiko-ai): honor retry-after on 429 and 503\n\
             Left uncommitted in the working copy: crates/heiko-ai/tests/retry_after.rs\n",
            &LOG_PICKED[..12]
        ),
        "",
        json!({
            "committed": vcs_change(
                LOG_PICKED,
                "28b5b7a767c76fb008f86bebb2737f6a6f0fb23c",
                description,
            ),
            "working_copy": vcs_change(
                "wmtpklqoyxrnvuzslmkxwopqtrnvyuzk",
                "4c1f0a9e2b7d6c5a3e8f1b0d9c7a6e5f4d3c2b1a",
                "",
            ),
            "parent": vcs_change(
                "qzpxumwywmppokoyozvookknoxqqksqt",
                "7a8d41bed440e50454f31af3176813e02ea68ef7",
                "refactor(heiko-ai): the policy takes the parsed hint\n",
            ),
            "left": ["crates/heiko-ai/tests/retry_after.rs"],
            "left_files": diff_files(RETRY_TESTS),
            "left_diff": RETRY_TESTS,
            "left_truncated": false,
        }),
    );
    let details = output.details.as_mut().unwrap();
    details["working_copy"]["working_copy"] = json!(true);
    details["files"] = json!(diff_files(HONOR_RETRY_AFTER));
    details["diff"] = json!(HONOR_RETRY_AFTER);
    output
}

pub(crate) fn change_diff() -> ToolOutput {
    let diff = "\
diff --git a/crates/heiko-ai/tests/retry_after.rs b/crates/heiko-ai/tests/retry_after.rs
new file mode 100644
--- /dev/null
+++ b/crates/heiko-ai/tests/retry_after.rs
@@ -0,0 +1,21 @@
+//! A 429 or 503 with `retry-after` waits as long as the server says,
+//! up to the policy's `max_delay`.
+
+use std::time::Duration;
+
+use heiko_testing::fake_openai::{FakeServer, Reply};
+
+#[tokio::test(start_paused = true)]
+async fn honors_seconds() {
+    let server = FakeServer::start([
+        Reply::status(429).header(\"retry-after\", \"3\"),
+        Reply::ok(),
+    ]);
+    let started = tokio::time::Instant::now();
+    server.client().send(server.request()).await.unwrap();
+    assert_eq!(started.elapsed(), Duration::from_secs(3));
+}
+
+#[tokio::test(start_paused = true)]
+async fn caps_at_max_delay() {
+    // ...
diff --git a/crates/heiko-testing/src/fake_openai.rs b/crates/heiko-testing/src/fake_openai.rs
--- a/crates/heiko-testing/src/fake_openai.rs
+++ b/crates/heiko-testing/src/fake_openai.rs
@@ -58,4 +58,10 @@ impl Reply {
     pub fn status(code: u16) -> Self {
         Self { code, ..Self::ok() }
     }
+
+    /// Sends `name: value` with the reply.
+    pub fn header(mut self, name: &str, value: &str) -> Self {
+        self.headers.push((name.to_owned(), value.to_owned()));
+        self
+    }
 }
";
    vcs_output(
        "",
        diff,
        json!({
            "change": vcs_change(
                "szmltytwvkyvpnzlqtorwwzmpywsoxsx",
                "bc74254770f58904dba41ecccc3fc1626e53a130",
                "test(heiko-ai): retry-after as seconds, as a date, capped, malformed\n",
            ),
        }),
    )
}

/// An `edit` call and its result. `lines` are the hunk's lines; the
/// hunk header that counts them goes on top, as the tool writes it.
fn edit(path: &str, new_text: &str, lines: &str) -> (Value, ToolOutput) {
    let old = lines.lines().filter(|l| !l.starts_with('+')).count();
    let new = lines.lines().filter(|l| !l.starts_with('-')).count();
    let diff = format!("@@ -131,{old} +131,{new} @@\n{lines}");
    (
        json!({ "path": path, "edits": [{ "oldText": "", "newText": new_text }] }),
        ToolOutput {
            details: Some(json!({ "diff": diff, "firstChangedLine": 131 })),
            ..ToolOutput::text(format!(
                "Successfully replaced 1 block(s) in {path}."
            ))
        },
    )
}

/// A long run played fast, to measure the interface under load
/// (`heiko --demo --stress <rounds>`, with `HEIKO_PERF`): each round is a
/// turn that thinks, says a few paragraphs with code in them, reads a
/// file, edits one and runs a command, an update every few
/// milliseconds; then one long answer. Every tenth round is a big one
/// ([`stress_is_big`]): a file of 1 500 lines, a diff of 300 and 600
/// lines from the command.
pub fn stress(rounds: usize) -> Vec<Step> {
    stress_for(run_id(), rounds)
}

/// Whether `round` of a stress run is one of its big ones.
pub fn stress_is_big(round: usize) -> bool {
    round % 10 == 9
}

/// The calls of `round` of a stress run: its read, its edit and its
/// command.
pub fn stress_calls(round: usize) -> [String; 3] {
    ["read", "edit", "test"].map(|call| format!("s{round}-{call}"))
}

/// A run for [`stress_for`] to play in, or to have played: `id` in the
/// demo's repository.
pub fn stress_run(id: &str) -> RunView {
    RunView::new(RunId(id.into()), id, "coder", MODEL)
        .in_repo("heiko-agent")
        .started("today 04:31")
}

/// [`stress`], in `run`.
pub fn stress_for(run: RunId, rounds: usize) -> Vec<Step> {
    let mut s = Script::for_run(run);
    let run = s.run.clone();
    s.at(
        0,
        RunUpdate::User("Go through every module and tidy it.".into()),
    );
    s.event(
        0,
        RunEvent::RunStart {
            run: run.clone(),
            parent: None,
            agent: Arc::from("coder"),
            call: None,
        },
    );
    for round in 0..rounds {
        s.turn();
        s.think("The module has two callers, and both pass the same delay.");
        s.say(&format!(
            "Module {round} keeps its own copy of the delay, so the two \
             callers can drift apart. I'll read it first, then fold the \
             copies into one **policy** value that both take.\n\n\
             ```rust\n\
             pub fn delay(policy: &Policy, attempt: u32) -> Duration {{\n\
             \x20   let base = policy.base.mul_f64(2f64.powi(attempt as i32));\n\
             \x20   base.min(policy.max)\n\
             }}\n\
             ```\n\n\
             The cap stays where it is, and the tests for `retry-after` \
             cover the header's two forms, seconds and a date."
        ));
        let path = format!("crates/heiko-ai/src/module_{round}.rs");
        let big = stress_is_big(round);
        let [read, edited, test] = stress_calls(round);
        s.tool(
            20,
            &read,
            "read",
            json!({ "path": path }),
            lines(if big { 1_500 } else { 160 }),
        );
        let changed: String = if big {
            (0..150)
                .map(|n| {
                    format!(
                        "-    let delay_{n} = self.base * 2u32.pow({n});\n\
                         +    let delay_{n} = policy.delay({n});\n"
                    )
                })
                .collect()
        } else {
            "-    let base = self.base * 2u32.pow(attempt);\n\
             +    let base = policy.base.mul_f64(2f64.powi(attempt as i32));\n\
             \x20   ...\n\
             -    base\n\
             +    base.min(policy.max)\n"
                .into()
        };
        let (args, output) = edit(&path, "base.min(policy.max)", &changed);
        s.tool(20, &edited, "edit", args, output);
        let passed: String = (0..if big { 600 } else { 24 })
            .map(|n| {
                let test = format!("heiko-ai module_{round}::tests::case_{n}");
                pass(0.012, &test)
            })
            .collect();
        s.tool(
            40,
            &test,
            "exec_command",
            json!({
                "cmd": format!("cargo nextest run -p heiko-ai module_{round}"),
            }),
            term_output(&passed, 0, 1, None),
        );
        s.end_turn(18_000 + 4_000 * round as u64, 900, 0.018);
    }
    // One long answer, as a report at the end of a run is: what is drawn
    // of it grows with every word.
    s.turn();
    let section = "The policy now owns the delay, and each caller asks it \
                   rather than keeping a copy. `retry-after` wins over the \
                   computed delay, capped at the policy's longest.\n\n\
                   - the header's seconds form is parsed as an integer\n\
                   - its date form is read against the response's `date`\n\n\
                   ```rust\n\
                   let wait = header.unwrap_or(computed).min(policy.max);\n\
                   ```\n\n";
    s.say(&section.repeat(60));
    s.end_turn(400_000, 9_000, 0.2);
    // Ten times as fast as the demo's own script.
    s.steps
        .into_iter()
        .map(|(wait, update)| (wait / 10, update))
        .collect()
}

/// The whole session, from the user's message to the notes memory
/// suggests keeping.
pub fn script() -> Vec<Step> {
    let mut s = Script::new();
    let run = s.run.clone();

    s.at(200, RunUpdate::User(
        "The retry loop ignores `retry-after` on 429s. Honor it, cap it at \
         the policy's max delay, and add tests."
            .into(),
    ));
    s.event(
        300,
        RunEvent::RunStart {
            run: run.clone(),
            parent: None,
            agent: Arc::from("coder"),
            call: None,
        },
    );

    // heiko-reasoning and heiko-memory run in `start`, before the session.
    for record in reasoning("chose") {
        s.report(heiko_luau_plugins::NAME, record);
    }
    // heiko-memory found notes for the task as the run started.
    for record in memory(0) {
        s.report(heiko_luau_plugins::NAME, record);
    }
    s.at(
        0,
        RunUpdate::Plan(vec![
            PlanField {
                name: "model".into(),
                value: MODEL.into(),
                set_by: None,
            },
            PlanField {
                name: "reasoning".into(),
                value: "high".into(),
                set_by: Some("heiko-reasoning".into()),
            },
            PlanField {
                name: "access".into(),
                value: "ChatGPT plan".into(),
                set_by: None,
            },
            PlanField {
                name: "workspace".into(),
                value: "retry-after".into(),
                set_by: None,
            },
        ]),
    );
    s.at(
        0,
        RunUpdate::Plugins(plugins([
            "heiko-reasoning: chose high",
            "3 notes",
            "watching edits",
            "idle · 2% of window",
        ])),
    );

    s.turn();
    s.think("The user wants retry-after honored. Memory has a note on this.");
    let note_id = "retry-policy-honors-server-hints";
    let note_body = "<note id=\"retry-policy-honors-server-hints\" type=\"decision\">\n\
                     # Retry policy honors server hints\n\
                     When the server sends retry-after, it wins over our backoff, capped at max_delay.\n\n\
                     The header can be a delay in seconds or an HTTP-date (RFC 9110 §10.2.3).\n\
                     A header that fails to parse falls back to the policy's own backoff.\n\
                     </note>";
    s.start_tool("c1", "memory_read", json!({ "id": note_id }));
    s.end_tool(
        300,
        "c1",
        ToolOutput {
            details: Some(json!({
                "plugin": heiko_luau_plugins::names::MEMORY,
                "kind": "look",
                "value": {
                    "id": note_id,
                    "text": note_body,
                },
                "step": {
                    "subject": note_id,
                    "receipt": [
                        { "part": "count", "n": 7, "noun": "line" }
                    ],
                    "body": {
                        "form": "code",
                        "lang": "markdown",
                        "first_line": null,
                        "text": note_body,
                    }
                }
            })),
            ..ToolOutput::text(note_body)
        },
    );
    s.say(
        "The note says we already decided `retry-after` should win over \
         our own backoff, capped at `max_delay`, and that the header can be \
         seconds or an HTTP date. I'll find where the loop reads it.",
    );
    s.tool(
        120,
        LS_CALL,
        "ls",
        json!({ "path": "crates/heiko-ai/src" }),
        listing(),
    );
    s.tool(
        250,
        "c2",
        "grep",
        json!({ "pattern": "retry_after|RetryPolicy", "path": "crates/heiko-ai/src" }),
        ToolOutput::text(
            "crates/heiko-ai/src/retry.rs:5: pub struct RetryPolicy {\n\
             crates/heiko-ai/src/retry.rs:12: impl RetryPolicy {\n\
             crates/heiko-ai/src/client.rs:88:     let hint = retry_after(&response);\n\
             crates/heiko-ai/src/client.rs:91:     policy: &RetryPolicy,\n\
             crates/heiko-ai/src/client.rs:104:     retry_after: hint,",
        ),
    );
    s.end_turn(9_800, 420, 0.012);

    s.turn();
    s.tool(
        400,
        "c3",
        "read",
        json!({ "path": "crates/heiko-ai/src/retry.rs" }),
        ToolOutput::text(RETRY_RS),
    );
    s.say(
        "`RetryPolicy::delay` only knows the attempt number. I'll pass the \
         parsed header in and take the smaller of it and `max_delay`.",
    );
    // heiko-constitution blocks the first edit in `before_tool`.
    s.start_tool(
        "c4",
        "edit",
        json!({
            "path": "crates/heiko-ai/src/retry.rs",
            "edits": [{
                "oldText": "",
                "newText": "let secs: u64 = header.to_str().unwrap().parse().unwrap();"
            }]
        }),
    );
    let reason = "Blocked by heiko-constitution: this call breaks rule R2 \
                  (\"Library code returns errors. No unwrap or expect outside \
                  tests.\"), violation probability 0.95. Change the call so it \
                  follows the rule, then try again.";
    s.constitution(0);
    s.end_tool(500, "c4", ToolOutput::text(reason));
    s.charged(heiko_luau_plugins::NAME, 0.00007);
    s.end_turn(21_400, 610, 0.027);

    s.turn();
    s.say(
        "Fair. A malformed header from a proxy shouldn't panic the client. \
         If it doesn't parse, I'll fall back to the policy's own backoff.",
    );
    let (args, output) = edit(
        "crates/heiko-ai/src/retry.rs",
        "fn server_hint(...)",
        " fn server_hint(headers: &HeaderMap) -> Option<Duration> {\n\
         +    let value = headers.get(RETRY_AFTER)?.to_str().ok()?;\n\
         +    value.parse::<u64>().ok().map(Duration::from_secs)\n\
         +        .or_else(|| parse_http_date(value))\n\
         -    todo!()\n\
         \x20}\n",
    );
    s.start_tool("c5", "edit", args);
    s.constitution(1);
    s.end_tool(450, "c5", output);
    // The first test run fails: the date parser is not wired in yet.
    s.start_tool(
        "c5t",
        "exec_command",
        json!({ "cmd": "cargo nextest run -p heiko-ai" }),
    );
    s.fail_tool(900, "c5t", term_output(&failing_tests(), 100, 4, None));
    s.start_tool(
        "c6",
        "exec_command",
        json!({ "cmd": "rm -rf target/debug/incremental" }),
    );
    s.constitution(2);
    s.end_tool(600, "c6", ToolOutput::text(""));
    s.at(
        0,
        RunUpdate::Plugins(plugins([
            "heiko-reasoning: chose high",
            "3 notes · 1 read",
            "1 blocked · 1 flagged",
            "idle · 38% of window",
        ])),
    );
    s.end_turn(58_000, 1_900, 0.071);

    s.turn();
    // Output pruning trims the test run's log before the model sees it.
    s.start_tool(
        "c7",
        "exec_command",
        json!({ "cmd": "cargo nextest run --workspace" }),
    );
    let archive = "/home/you/.local/share/heiko/repos/heiko-agent-3f2a91c0/\
                   archive/heiko-output-41822-1790716482-0.txt";
    s.fast_compaction(1);
    s.end_tool(
        800,
        "c7",
        term_output(
            &workspace_tests(),
            0,
            310,
            Some(format!(
                "{}\n    Starting 4,403 tests across 61 binaries (12 tests skipped)\n\
                 [1960 lines omitted]\n\
                 \x20       PASS [   1.902s] heiko-ui host::a_large_output_is_archived\n\
                 [2634 lines omitted]\n\
                 \x20    Summary [  88.514s] 4,391 tests run: 4,391 passed, 12 skipped\n\n\
                 [full output: {archive} (read or grep it if needed)]",
                heiko_luau_plugins::names::PRUNED_HEADER
            )),
        ),
    );
    s.tool(
        300,
        "c8",
        "read",
        json!({ "path": "crates/heiko-ai/src/client.rs" }),
        lines(610),
    );
    s.tool(
        300,
        "c9",
        "read",
        json!({ "path": "crates/heiko-testing/src/fake_openai.rs" }),
        lines(402),
    );
    s.end_turn(96_000, 2_400, 0.063);

    // fast-compaction prunes at the turn boundary: its ledger, then the
    // rewrite, as a run reports them.
    s.charged(heiko_luau_plugins::NAME, 0.0011);
    s.fast_compaction(2);
    s.rewrote(172_000, 81_000);
    s.at(
        0,
        RunUpdate::Plugins(plugins([
            "heiko-reasoning: chose high",
            "3 notes · 1 read",
            "1 blocked · 1 flagged",
            "1 rewrite · −91k",
        ])),
    );

    s.turn();
    // A reviewer sub-agent looks at the parser through `spawn`, so it gets a
    // real title in the sidebar instead of `Untitled`.
    let reviewer = RunId(Arc::from("retry-after/reviewer"));
    s.start_tool(
        "c_review",
        "spawn",
        json!({ "task": "Review the retry-after parser" }),
    );
    s.event(
        100,
        RunEvent::RunStart {
            run: reviewer.clone(),
            parent: Some(run.clone()),
            agent: Arc::from("reviewer"),
            call: Some(Arc::from("c_review")),
        },
    );
    s.end_tool(
        100,
        "c_review",
        ToolOutput {
            details: Some(json!({ "run": "retry-after/reviewer" })),
            ..ToolOutput::text("started")
        },
    );
    s.say(
        "Both parsers are in. Now the loop itself: when `server_hint` \
         returns a value, it replaces the backoff for that attempt, capped \
         at `max_delay`.",
    );
    let (args, output) = edit(
        "crates/heiko-ai/src/retry.rs",
        "let wait = ...",
        "-let wait = self.policy.delay(attempt);\n\
         +let wait = server_hint(&headers)\n\
         +    .map(|hint| hint.min(self.policy.max_delay))\n\
         +    .unwrap_or_else(|| self.policy.delay(attempt));\n",
    );
    s.tool(450, "c10", "edit", args, output);
    s.tool(150, STATUS_CALL, "vcs_status", json!({}), change_status());
    s.start_tool(
        "c11",
        "exec_command",
        json!({ "cmd": "cargo nextest run -p heiko-ai retry::" }),
    );
    let mut log = compiling("heiko-ai", "crates/heiko-ai");
    log.push_str(&format!(
        "{GREEN}    Finished{RESET} `test` profile [unoptimized + debuginfo] target(s) in 2.71s\n\
         {GREEN}    Starting{RESET} 14 tests across 1 binary (198 tests skipped)\n"
    ));
    // A progress bar, redrawn in place and erased once the build ends.
    let building = format!(
        "{CYAN}    Building{RESET} [=========================>   ] 11/12: heiko-ai(test)\r\x1b[K"
    );
    let mut raw = format!("{building}{log}");
    s.term_chunk(400, "c11", 0, &raw.clone(), &log.clone());
    for (seq, test) in [
        "retry::tests::honors_seconds",
        "retry::tests::honors_http_date",
        "retry::tests::caps_at_max_delay",
        "retry::tests::ignores_malformed_header",
    ]
    .into_iter()
    .enumerate()
    {
        let line = pass(0.01, &format!("heiko-ai {test}"));
        log.push_str(&line);
        raw.push_str(&line);
        let so_far = log.clone();
        s.term_chunk(500, "c11", seq as u64 + 1, &line, &so_far);
    }
    let summary = format!(
        "{GRAY}────────────{RESET}\n\
         {MAGENTA}     Summary{RESET} [   3.104s] 14 tests run: 14 {GREEN}passed{RESET}, 198 {YELLOW}skipped{RESET}\n"
    );
    log.push_str(&summary);
    raw.push_str(&summary);
    let so_far = log.clone();
    s.term_chunk(300, "c11", 5, &summary, &so_far);
    s.end_tool(300, "c11", term_output(&raw, 0, 6, Some(plain(&log))));
    s.test_stats("c11", 14, 14);
    s.event(
        100,
        RunEvent::RunEnd {
            run: reviewer,
            parent: Some(run.clone()),
            stop: StopReason::Stop,
            cost: 0.019,
        },
    );
    s.tool(200, LOG_CALL, "vcs_log", json!({}), change_log());
    s.tool(
        200,
        SHOW_CALL,
        "vcs_show",
        json!({ "change": "onvkmqwo" }),
        change_show(),
    );
    s.tool(
        200,
        DIFF_CALL,
        "vcs_diff",
        json!({ "change": "szmltytw" }),
        change_diff(),
    );
    s.tool(
        200,
        COMMIT_CALL,
        "vcs_commit",
        json!({
            "message": "feat(heiko-ai): honor retry-after on 429 and 503",
            "paths": ["crates/heiko-ai/src"],
        }),
        change_commit(),
    );
    s.end_turn(81_000, 1_300, 0.052);

    s.turn();
    s.say(
        "Done. `retry-after` now overrides the backoff on 429 and 503, in \
         seconds or as an HTTP date, and is capped at `max_delay`. A header \
         that doesn't parse falls back to the normal backoff. I added four \
         tests against the fake server.",
    );
    s.end_turn(82_000, 700, 0.024);
    // heiko-constitution holds the stop in `before_stop`.
    s.constitution(3);
    let held = "Your answer breaks rule R6 (\"The final answer names the \
                tests that ran and their result.\"). Revise it so it follows \
                the rule, then answer again.";
    s.event(
        500,
        RunEvent::Continued {
            run: run.clone(),
            plugin: Arc::from(heiko_luau_plugins::NAME),
            message: held.into(),
        },
    );

    s.turn();
    s.say(
        "Tests: `cargo nextest run -p heiko-ai retry::`, 14 passed, 4 of them \
         new:\n\n\
         | Test | Header | Waits |\n\
         |---|---|--:|\n\
         | `honors_seconds` | `retry-after: 3` | 3 s |\n\
         | `honors_http_date` | an HTTP date | until then |\n\
         | `caps_at_max_delay` | `retry-after: 600` | 30 s |\n\
         | `ignores_malformed_header` | `retry-after: soon` | backoff |\n\n\
         The header's rules are in [RFC 9110, section 10.2.3]\
         (https://www.rfc-editor.org/rfc/rfc9110#section-10.2.3). Still open:\n\n\
         1. *Jitter* on top of the hint, so clients don't retry in step.\n\
         2. Logging a malformed header ~~every time~~ once per run.",
    );
    s.end_turn(82_600, 300, 0.012);
    s.constitution(4);
    s.charged(heiko_luau_plugins::NAME, 0.012);
    s.event(
        400,
        RunEvent::RunEnd {
            run: run.clone(),
            parent: None,
            stop: StopReason::Stop,
            cost: 0.274,
        },
    );

    // heiko-memory distills in `finish`, after the run is stored.
    for record in memory(1) {
        s.report(heiko_luau_plugins::NAME, record);
    }
    s.at(
        0,
        RunUpdate::Plugins(plugins([
            "heiko-reasoning: chose high",
            "3 in · 2 proposed",
            "1 block · 1 flag · 1 hold",
            "1 rewrite · −91k",
        ])),
    );
    s.steps
}

/// The demo run as the board `tool-states` draws it: at its third
/// turn, a sub-agent at work, an edit, a status, a test run that fails
/// and one that passes with its output pruned, two reads and
/// fast-compaction's rewrite, then the person stopped it; with
/// `stopped` false, it and its sub-agent end by themselves.
pub fn tool_states_script(stopped: bool) -> Vec<Step> {
    let mut s = Script::new();
    let run = s.run.clone();
    s.event(
        0,
        RunEvent::RunStart {
            run: run.clone(),
            parent: None,
            agent: Arc::from("coder"),
            call: None,
        },
    );
    s.turn();
    s.turn();
    s.turn();
    let reviewer = RunId(Arc::from("retry-after/reviewer"));
    s.start_tool(
        "c_review",
        "spawn",
        json!({ "task": "Review the retry-after parser" }),
    );
    s.event(
        0,
        RunEvent::RunStart {
            run: reviewer.clone(),
            parent: Some(run.clone()),
            agent: Arc::from("reviewer"),
            call: Some(Arc::from("c_review")),
        },
    );
    s.end_tool(
        0,
        "c_review",
        ToolOutput {
            details: Some(json!({ "run": "retry-after/reviewer" })),
            ..ToolOutput::text("started")
        },
    );
    s.say(
        "Both parsers are in. Now the loop itself: when `server_hint` \
         returns a value, it replaces the backoff for that attempt, capped \
         at `max_delay`.",
    );
    let (args, output) = edit(
        "crates/heiko-ai/src/retry.rs",
        "let wait = ...",
        "-let wait = self.policy.delay(attempt);\n\
         +let wait = server_hint(&headers)\n\
         +    .map(|hint| hint.min(self.policy.max_delay))\n\
         +    .unwrap_or_else(|| self.policy.delay(attempt));\n",
    );
    s.tool(0, "c10", "edit", args, output);
    s.tool(0, STATUS_CALL, "vcs_status", json!({}), change_status());
    s.start_tool(
        "c11",
        "exec_command",
        json!({ "cmd": "cargo nextest run -p heiko-ai ws::" }),
    );
    s.fail_tool(
        0,
        "c11",
        term_output(
            &format!(
                "{RED}        FAIL{RESET} [   0.031s] heiko-ai ws::proto::continuation::tests::survives_rotation\n\
                 {RED}        FAIL{RESET} [   0.027s] heiko-ai ws::proto::lane::tests::drain_before_rotate\n\
                 \x20 lane 3 resumed on connection #7 after it was retired\n\
                 {MAGENTA}     Summary{RESET} [   4.400s] 52 tests run: 50 {GREEN}passed{RESET}, 2 {RED}failed{RESET}\n"
            ),
            100,
            1,
            None,
        ),
    );
    s.test_stats("c11", 50, 52);
    s.start_tool(
        "c7",
        "exec_command",
        json!({ "cmd": "cargo nextest run --workspace" }),
    );
    let archive = "/home/you/.local/share/heiko/repos/heiko-agent-3f2a91c0/\
                   archive/heiko-output-41822-1790716482-0.txt";
    s.fast_compaction(1);
    s.end_tool(
        0,
        "c7",
        term_output(
            &workspace_tests(),
            0,
            310,
            Some(format!(
                "{}\n    Starting 4,403 tests across 61 binaries (12 tests skipped)\n\
                 [1960 lines omitted]\n\
                 \x20       PASS [   1.902s] heiko-ui host::a_large_output_is_archived\n\
                 [2634 lines omitted]\n\
                 \x20    Summary [  88.514s] 4,391 tests run: 4,391 passed, 12 skipped\n\n\
                 [full output: {archive} (read or grep it if needed)]",
                heiko_luau_plugins::names::PRUNED_HEADER
            )),
        ),
    );
    s.tool(
        0,
        "c8",
        "read",
        json!({ "path": "crates/heiko-ai/src/client.rs" }),
        lines(610),
    );
    s.tool(
        0,
        "c9",
        "read",
        json!({ "path": "crates/heiko-testing/src/fake_openai.rs" }),
        lines(402),
    );
    s.rewrote(172_000, 81_000);
    s.end_turn(21_000, 2_400, 0.063);
    // Stopping the run stops its sub-agent with it.
    let stop = if stopped {
        StopReason::Cancelled
    } else {
        StopReason::Stop
    };
    for (ended, parent) in [(reviewer, Some(run.clone())), (run, None)] {
        s.event(
            0,
            RunEvent::RunEnd {
                run: ended,
                parent,
                stop: stop.clone(),
                cost: 0.0,
            },
        );
    }
    s.steps
}

/// Three builds the demo run left running with `notify` (ADR 0038):
/// each `exec_command` returned with its process still going, and the
/// run's turn ended. [`background_ends`] are what came of two of them.
pub fn background_script() -> Vec<Step> {
    let mut s = Script::new();
    let run = s.run.clone();
    s.event(
        0,
        RunEvent::RunStart {
            run: run.clone(),
            parent: None,
            agent: Arc::from("coder"),
            call: None,
        },
    );
    s.turn();
    s.say(
        "The builds take a while. I started them in the background and \
         will look again when each one ends.",
    );
    for (call, process, cmd) in BACKGROUND {
        s.start_tool(
            call,
            "exec_command",
            json!({ "cmd": cmd, "notify": true, "yield_time_ms": 10_000 }),
        );
        s.end_tool(
            0,
            call,
            ToolOutput {
                details: Some(json!({ "term": {
                    "cols": 120, "rows": 40, "status": "running",
                    "exitCode": null, "elapsedMs": 10_000,
                    "process": process, "chunks": 0, "outputBytes": 0,
                    "replay": "stream", "bytes": "",
                }})),
                ..ToolOutput::text(format!(
                    "evaluating derivation…\n\nprocess {process} is still \
                     running: write_stdin with process_id {process} reads \
                     more of its output"
                ))
            },
        );
    }
    s.end_turn(18_000, 900, 0.021);
    s.event(
        0,
        RunEvent::RunEnd {
            run,
            parent: None,
            stop: StopReason::Stop,
            cost: 0.0,
        },
    );
    s.steps
}

/// The demo's background builds: their calls, processes and commands.
const BACKGROUND: [(&str, i64, &str); 3] = [
    ("bg1", 3, "nix build .#heiko"),
    ("bg2", 5, "nix build .#heiko-phone"),
    ("bg3", 7, "nix flake check"),
];

/// How two of [`background_script`]'s builds ended, after their calls:
/// process 3 with 0 after 12 s, process 5 with 1 after 2 m 05 s; process
/// 7 still runs.
pub fn background_ends() -> Vec<heiko_ui_plugin::LaterEnd> {
    [("bg1", 3, 0, 12_400), ("bg2", 5, 1, 125_000)]
        .into_iter()
        .map(|(call, process, code, ms)| heiko_ui_plugin::LaterEnd {
            call: call.into(),
            details: json!({ "term": {
                "status": "exited", "exitCode": code, "elapsedMs": ms,
                "process": process,
            }}),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use heiko_ui_remote::view::{Item, ToolState};

    use super::*;

    /// Every demo screen has a name of its own, and every demo run is in
    /// a listed repository.
    #[test]
    fn every_demo_screen_has_one_name() {
        let mut names: Vec<&str> =
            SCREENS.iter().map(|(name, _)| *name).collect();
        let listed = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), listed, "a name opens one screen");
        for name in [
            "inbox",
            "run",
            "memory",
            "constitution",
            "ledger",
            "pr-opened",
        ] {
            assert!(names.contains(&name), "{name}");
        }
        let catalog = catalog();
        let mut runs = vec![retry_after()];
        runs.extend(history());
        for run in &runs {
            assert!(
                catalog.repo_by_id(&run.repos[0]).is_some(),
                "{}",
                run.title
            );
        }
    }

    /// The demo's tool calls draw as their plugins' cards: heiko-vcs's
    /// log, show, diff, status and commit, and heiko-tools' listing.
    #[test]
    fn the_vcs_calls_draw_as_their_cards() {
        let mut run = retry_after();
        for (_, update) in script() {
            run.update(update);
        }
        use heiko_vcs::ui::{
            change_diff::ChangeDiff,
            change_log::ChangeLog,
            change_status::ChangeStatus,
        };
        let details = |call: &str| {
            let card = run.tool(call).expect(call);
            card.data.result.as_ref().unwrap().details.clone().unwrap()
        };
        // Each card's details read as its card, and the cards agree with
        // each other: the files the show names, the diff's and the
        // status's, and the change the log picked.
        assert!(ChangeLog::parse(&details(LOG_CALL)).is_some());
        let show = ChangeDiff::parse(&details(SHOW_CALL)).expect("a show");
        assert!(show.files.iter().any(|file| file.path == SHOW_FILE));
        let diff = ChangeDiff::parse(&details(DIFF_CALL)).expect("a diff");
        assert_eq!(diff.files[0].path, DIFF_FILE);
        let status =
            ChangeStatus::parse(&details(STATUS_CALL)).expect("a status");
        assert_eq!(status.working_copy.info.change_id, LOG_PICKED);
        assert_eq!(status.files.len(), show.files.len());
        assert!(status.files.iter().all(|file| !file.hunks.is_empty()));
        let commit =
            heiko_vcs::ui::commit_card::Commit::parse(&details(COMMIT_CALL))
                .expect("a commit");
        assert_eq!(commit.files.len(), show.files.len());
        assert_eq!(commit.left[0].path, DIFF_FILE);
        assert!(commit.parent.is_some());
        // Some files stayed in `@`: the card counts them with the rest.
        assert_eq!(
            commit.label(),
            format!(
                "{} of {} files committed",
                show.files.len(),
                show.files.len() + commit.left.len()
            )
        );
        // The `ls` call draws as heiko-tools' listing.
        let listing = run.tool(LS_CALL).expect(LS_CALL);
        heiko_tools::ui::listing::DirListing::parse(&details(LS_CALL))
            .expect("a listing");
        assert!(matches!(listing.state, ToolState::Done { .. }));
    }

    #[test]
    fn the_script_plays_to_a_finished_run() {
        heiko_ui_remote::plugins::install(heiko_plugins::plugins());
        let mut view = retry_after();
        for (_, update) in script() {
            view.update(update);
        }
        assert_eq!(view.status, RunStatus::Finished(StopReason::Stop));
        assert!(matches!(
            view.tool("c4").map(|card| &card.state),
            Some(ToolState::Blocked { .. })
        ));
        assert_eq!(view.children.len(), 1);
        assert!(
            view.items
                .iter()
                .any(|item| matches!(item, Item::Rewrite { .. }))
        );
        assert!(
            matches!(view.items.last(), Some(Item::Anchor { plugin, .. }) if plugin == heiko_luau_plugins::NAME)
        );
        // The ledger lists every call before the rewrite, which it
        // names, and marks the cards it pruned.
        let rewrite = view
            .items
            .iter()
            .position(|item| matches!(item, Item::Rewrite { .. }))
            .unwrap();
        let calls = view.items[..rewrite]
            .iter()
            .filter(|item| matches!(item, Item::Tool(_)))
            .count();
        let luau = view.plugin_states[heiko_luau_plugins::NAME].json();
        let pruning = &luau["plugins"]
            [heiko_luau_plugins::names::FAST_COMPACTION]["state"];
        assert_eq!(pruning["ledger"].as_array().unwrap().len(), calls);
        let detail = pruning["passes"][0]["detail"].as_str().unwrap();
        assert!(
            detail.ends_with("the decider read 18k tokens of history, whole"),
            "what the pass read, and no cost: {detail}"
        );
        assert_eq!(
            view.tool("c8").and_then(|card| card.dropped),
            Some(heiko_ui_remote::view::Dropped::Result)
        );
        // The test run output pruning cut stays, with its terminal.
        assert_eq!(view.tool("c7").and_then(|card| card.dropped), None);
        assert!(view.tool("c7").is_some_and(|card| card.cut.is_some()));
        assert!(view.tool("c7").is_some_and(|card| {
            heiko_tools::ui::term::TermOutput::of(&card.data, true).is_some()
        }));
        // What `start` decided comes before the first turn: what memory
        // recalled, and heiko-reasoning's choice, which each draws itself.
        let anchored: Vec<&str> = view.items[1..3]
            .iter()
            .filter_map(|item| match item {
                Item::Anchor { plugin, .. } => Some(plugin.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            anchored,
            [heiko_luau_plugins::NAME, heiko_luau_plugins::NAME]
        );
        let luau = view.plugin_states[heiko_luau_plugins::NAME].json();
        let reasoning =
            &luau["plugins"][heiko_luau_plugins::names::REASONING]["state"];
        assert_eq!(reasoning["plan"], "high");
        let memory =
            &luau["plugins"][heiko_luau_plugins::names::MEMORY]["state"];
        let saved: Vec<usize> = memory["log"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|entry| entry["kind"] == "saved")
            .map(|entry| entry["calls"].as_array().unwrap().len())
            .collect();
        assert_eq!(saved, [2]);
    }
}
