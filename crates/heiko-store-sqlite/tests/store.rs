//! The SQLite store (`heiko_store_sqlite`), checked against a `Vec`-based model over
//! random sequences of run creation, appends (context rewrites and plugin
//! records included) and finishes.
//!
//! These tests use a normal tokio runtime, not heiko-testing's paused one:
//! sqlx's SQLite driver waits on its own worker threads, and paused time
//! would jump forward during those waits and fire sqlx's timeouts.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use hegel::{
    TestCase,
    generators as gs,
    generators::{Generator as _, PrintableGenerator},
};
use heiko_store::{
    Append,
    Backend as _,
    Completion,
    ContextEdit,
    Entry,
    LastEdit,
    Message,
    MessageId,
    NewRun,
    OwnerId,
    PluginCost,
    RepoId,
    Revision,
    SessionOrigin,
    Slot,
    Spend,
    Store,
    StoreError,
    Trigger,
    TurnUsage,
};
use heiko_store_sqlite::SqliteStore;
use heiko_testing::block_on_io;
use serde_json::json;

#[derive(Debug, Clone)]
struct ModelRun {
    origin: Option<SessionOrigin>,
    agent: &'static str,
    own: Vec<Entry>,
    input: i64,
    output: i64,
    cost: f64,
    turns: i64,
    completion: Option<Completion>,
    model: &'static str,
    title: Option<String>,
    /// What each plugin charged: input, output and cost.
    plugins: BTreeMap<&'static str, (i64, i64, f64)>,
    /// When it was made, and last written to, in the machine's clock.
    created: u64,
    updated: u64,
}

#[derive(Default)]
struct Model {
    runs: BTreeMap<String, ModelRun>,
    /// Every write's tokens: the run, when, and how many.
    spend: Vec<(String, u64, i64)>,
    /// What plugins spent outside any run: the plugin, when, and USD.
    outside: Vec<(&'static str, u64, f64)>,
}

#[derive(Debug, PartialEq)]
struct View {
    latest: Option<LastEdit>,
    messages: Vec<(MessageId, Message)>,
    revision: Revision,
}
fn test_origin(owner: OwnerId, checkout: Option<RepoId>) -> SessionOrigin {
    match (owner, checkout) {
        (OwnerId::Nobody, _) => unreachable!("nobody owns no session"),
        (OwnerId::Agent(agent), None) => SessionOrigin::Inbox { agent },
        (OwnerId::Agent(agent), Some(checkout)) => SessionOrigin::Checkout {
            agent,
            checkout,
            delegation: heiko_identity::Delegation {
                issue: "task".to_owned().try_into().unwrap(),
                grant: heiko_store::RequestId::fresh().into(),
            },
        },
    }
}

fn owners() -> [OwnerId; 3] {
    [
        heiko_identity::sample::CEO,
        "agent-0199b283-f06a-722b-8c75-476700ee0000"
            .parse()
            .unwrap(),
        "agent-0199b283-f06a-722b-8c75-476700ee0001"
            .parse()
            .unwrap(),
    ]
}

fn owner_index() -> impl PrintableGenerator<usize> {
    gs::integers::<usize>().max_value(owners().len() - 1)
}

impl Model {
    /// Sessions last written to first,
    /// and by id, highest first, among those written to at once.
    fn recent_sessions(&self) -> Vec<String> {
        let mut runs: Vec<_> = self
            .runs
            .iter()
            .filter(|(_, r)| r.origin.is_some())
            .collect();
        runs.sort_by(|(a, ma), (b, mb)| {
            (mb.updated, b.as_str()).cmp(&(ma.updated, a.as_str()))
        });
        runs.into_iter().map(|(id, _)| id.clone()).collect()
    }

    /// The tokens `owner` used at `since` or later.
    fn tokens_since(&self, owner: OwnerId, since: u64) -> u64 {
        let tokens: i64 = self
            .spend
            .iter()
            .filter(|(run, at, _)| {
                *at >= since
                    && self.runs[run]
                        .origin
                        .as_ref()
                        .is_some_and(|o| o.owner() == owner)
            })
            .map(|(_, _, tokens)| tokens)
            .sum();
        u64::try_from(tokens).unwrap()
    }

    /// Every write at `since` or later in a session of an agent, in the
    /// order of the clock.
    fn spent_since(&self, since: u64) -> Vec<Spend> {
        let mut spent: Vec<_> = self
            .spend
            .iter()
            .filter(|(_, at, _)| *at >= since)
            .collect();
        spent.sort_by_key(|(_, at, _)| *at);
        spent
            .into_iter()
            .filter_map(|(run, at, tokens)| {
                let model = &self.runs[run];
                let origin = model.origin.as_ref()?;
                Some(Spend {
                    run: run.clone(),
                    agent: origin.owner().agent().map(|id| id.to_string()),
                    title: model.title.clone(),
                    // The model counts from the start of 2026.
                    at: 1_767_225_600 + (at / 1000) as i64,
                    tokens: u64::try_from(*tokens).unwrap(),
                })
            })
            .collect()
    }

    /// What each plugin charged the runs made at `since` or later.
    fn plugin_spend(&self, since: u64) -> Vec<(String, f64)> {
        let mut spend: BTreeMap<&str, f64> = BTreeMap::new();
        for m in self.runs.values().filter(|m| m.created >= since) {
            for (plugin, (_, _, usd)) in &m.plugins {
                *spend.entry(plugin).or_default() += usd;
            }
        }
        for (plugin, at, usd) in &self.outside {
            if *at >= since {
                *spend.entry(plugin).or_default() += usd;
            }
        }
        spend
            .into_iter()
            .map(|(plugin, usd)| (plugin.into(), usd))
            .collect()
    }

    /// Reference model using random access and a separate order check.
    fn transcript(&self, run: &str) -> Option<View> {
        let mut latest = None;
        let mut current = Vec::<(MessageId, Message)>::new();
        let mut issued = 0;
        let mut revision = 0;
        for entry in &self.runs[run].own {
            match entry {
                Entry::Plugin { .. } => continue,
                // This generator only emits text replies. Any generated
                // standalone tool result is corrupt, even if a later edit
                // would hide the invalid exchange from the working view.
                Entry::Message(heiko_messages::Message::ToolResult(_)) => {
                    return None;
                }
                Entry::Message(message) => {
                    issued += 1;
                    revision += 1;
                    current.push((MessageId(issued), message.clone()));
                }
                Entry::Context { plugin, edit } => {
                    revision += 1;
                    let kept = edit
                        .slots
                        .iter()
                        .filter_map(|slot| match slot {
                            Slot::Keep(i) => Some(*i),
                            Slot::Insert(_) => None,
                        })
                        .collect::<Vec<_>>();
                    if kept.windows(2).any(|w| w[0] >= w[1]) {
                        return None;
                    }
                    let mut next = Vec::new();
                    for slot in &edit.slots {
                        next.push(match slot {
                            Slot::Keep(i) => current.get(*i)?.clone(),
                            Slot::Insert(message) => {
                                issued += 1;
                                (MessageId(issued), (**message).clone())
                            }
                        });
                    }
                    current = next;
                    latest = Some(LastEdit {
                        plugin: plugin.clone(),
                        details: edit.details.clone(),
                        trigger: edit.trigger,
                    });
                }
            }
        }
        Some(View {
            latest,
            messages: current,
            revision: Revision(revision),
        })
    }

    fn records(&self, run: &str, plugin: &str) -> Vec<String> {
        self.plugin_entries(run, plugin)
            .into_iter()
            .map(|(_, body)| body)
            .collect()
    }

    fn plugin_entries(&self, run: &str, plugin: &str) -> Vec<(i64, String)> {
        self.runs[run]
            .own
            .iter()
            .enumerate()
            .filter_map(|(seq, e)| match e {
                Entry::Plugin { plugin: p, body } if p == plugin => {
                    Some((seq as i64, body.clone()))
                }
                _ => None,
            })
            .collect()
    }
}

fn entry() -> impl PrintableGenerator<Entry> {
    // Entry is heiko's own type, so its drawn values print through Debug.
    entry_unprinted().print_as_debug()
}

#[hegel::composite]
fn entry_unprinted(tc: &TestCase) -> Entry {
    let text: String = tc.draw(gs::text().max_size(12));
    let plugin = || {
        tc.draw(gs::sampled_from(vec![
            "memory".to_owned(),
            "prune".to_owned(),
        ]))
    };
    match tc.draw(gs::integers::<u8>().max_value(6)) {
        0 => Entry::Context {
            plugin: plugin(),
            edit: ContextEdit {
                base: Revision(0),
                details: json!({"ledger":text}),
                slots: tc
                    .draw(
                        gs::vecs(gs::optional(
                            gs::integers::<usize>().max_value(5),
                        ))
                        .max_size(5),
                    )
                    .into_iter()
                    .map(|slot| match slot {
                        Some(i) => Slot::Keep(i),
                        None => Slot::insert(heiko_store::Message::User(
                            heiko_store::UserMessage::new(
                                heiko_messages::UserContent::Text(text.clone()),
                                55,
                            ),
                        )),
                    })
                    .collect(),
                tokens_before: tc.draw(gs::integers::<u64>()),
                tokens_after: tc.draw(gs::integers::<u64>()),
                trigger: [
                    Trigger::Idle,
                    Trigger::Start,
                    Trigger::TurnEnd,
                    Trigger::Overflow,
                    Trigger::Model,
                ][tc.draw(gs::integers::<usize>().max_value(4))],
            },
        },
        1 => Entry::Plugin {
            plugin: plugin(),
            body: json!({ "note": text }).to_string(),
        },
        _ => {
            use heiko_messages::{
                AssistantMessage,
                InputBlock,
                Message,
                StopReason,
                ToolResultMessage,
                UserContent,
                UserMessage,
            };
            Entry::Message(match tc.draw(gs::integers::<u8>().max_value(2)) {
                0 => {
                    use heiko_messages::InputSource;
                    let source =
                        match tc.draw(gs::integers::<u8>().max_value(3)) {
                            0 => InputSource::Person,
                            1 => InputSource::Heiko,
                            2 => InputSource::Background,
                            _ => InputSource::Continuation(plugin()),
                        };
                    Message::User(UserMessage {
                        content: UserContent::Text(text),
                        timestamp: 5,
                        source,
                    })
                }
                1 => Message::Assistant(AssistantMessage {
                    content: vec![],
                    model: text,
                    response_id: None,
                    usage: Default::default(),
                    stop_reason: StopReason::Stop,
                    error_message: None,
                    timestamp: 8,
                }),
                _ => Message::ToolResult(ToolResultMessage {
                    tool_call_id: "call".into(),
                    tool_name: "tool".into(),
                    content: vec![InputBlock::text(text)],
                    details: Some(serde_json::Value::Null),
                    meter: None,
                    is_error: false,
                    timestamp: 9,
                }),
            })
        }
    }
}

/// Usage whose cost adds exactly in binary floating point, so the
/// model's sum and SQLite's agree bit for bit.
fn usage() -> impl PrintableGenerator<TurnUsage> {
    // TurnUsage is heiko's own type, so its drawn values print through Debug.
    usage_unprinted().print_as_debug()
}

#[hegel::composite]
fn usage_unprinted(tc: &TestCase) -> TurnUsage {
    TurnUsage {
        input_tokens: tc.draw(gs::integers::<u32>()),
        output_tokens: tc.draw(gs::integers::<u32>()),
        cost_usd: tc.draw(gs::integers::<u32>().max_value(4096)) as f64
            / 1024.0,
        turns: tc.draw(gs::integers::<u32>().max_value(1)),
    }
}

/// A time `ms` milliseconds into 2026, as the store stamps it.
fn stamp(ms: u64) -> String {
    let (day, ms) = (ms / 86_400_000, ms % 86_400_000);
    let (hour, ms) = (ms / 3_600_000, ms % 3_600_000);
    let (minute, ms) = (ms / 60_000, ms % 60_000);
    let (second, ms) = (ms / 1000, ms % 1000);
    assert!(day < 31, "the clock stays in January");
    format!(
        "2026-01-{:02}T{hour:02}:{minute:02}:{second:02}.{ms:03}Z",
        day + 1
    )
}

/// A store whose writes are stamped with `clock`'s time, in
/// milliseconds: see [`stamp`].
async fn clocked(clock: &Arc<AtomicU64>) -> Store {
    let clock = Arc::clone(clock);
    Arc::new(
        SqliteStore::memory()
            .await
            .unwrap()
            .with_clock(move || stamp(clock.load(Ordering::SeqCst))),
    )
}

/// An on-disk SQLite store stamped with `clock`, for reopen/WAL recovery tests.
async fn clocked_on_disk(
    path: &std::path::Path,
    clock: &Arc<AtomicU64>,
) -> Store {
    let clock = Arc::clone(clock);
    Arc::new(
        SqliteStore::open(path)
            .await
            .unwrap()
            .with_clock(move || stamp(clock.load(Ordering::SeqCst))),
    )
}

struct TempDbDir(std::path::PathBuf);

impl TempDbDir {
    fn new() -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir()
            .join(format!("heiko-store-model-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn db_path(&self) -> std::path::PathBuf {
        self.0.join("runs.db")
    }
}

impl Drop for TempDbDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The store and the model it must match, driven one operation at a
/// time: create a session, append a turn to
/// it or to a run that does not exist, finish it, or reopen it. Its
/// clock moves only before a write, and not always, so writes can share
/// a time.
struct StoreMachine {
    /// sqlx needs a real runtime, not a paused one; see the module docs.
    runtime: tokio::runtime::Runtime,
    store: Store,
    disk: Option<TempDbDir>,
    model: Model,
    /// Runs created so far, for fresh ids.
    created: usize,
    /// The store's clock, in milliseconds into 2026.
    clock: Arc<AtomicU64>,
}

impl StoreMachine {
    fn new() -> Self {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let clock = Arc::new(AtomicU64::new(0));
        let store = runtime.block_on(clocked(&clock));
        Self {
            runtime,
            store,
            disk: None,
            model: Model::default(),
            created: 0,
            clock,
        }
    }

    fn on_disk() -> Self {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let clock = Arc::new(AtomicU64::new(0));
        let disk = TempDbDir::new();
        let store = runtime.block_on(clocked_on_disk(&disk.db_path(), &clock));
        Self {
            runtime,
            store,
            disk: Some(disk),
            model: Model::default(),
            created: 0,
            clock,
        }
    }

    fn now(&self) -> u64 {
        self.clock.load(Ordering::SeqCst)
    }

    /// Before a write, time passes or it does not: a millisecond, a
    /// second either side of one, a minute, or up to a few hours. Now and
    /// then the wall clock steps back instead, as NTP or a reset RTC
    /// moves it.
    fn later(&self, tc: &TestCase) {
        if tc.draw(gs::booleans()) {
            let by = tc.draw(hegel::one_of!(
                gs::sampled_from(vec![1, 999, 1000, 60_000]),
                gs::integers::<u64>().min_value(1).max_value(10_000_000),
            ));
            if tc.draw(gs::integers::<u8>().max_value(7)) == 0 {
                let now = self.clock.load(Ordering::SeqCst);
                self.clock.store(now.saturating_sub(by), Ordering::SeqCst);
            } else {
                self.clock.fetch_add(by, Ordering::SeqCst);
            }
        }
    }

    /// A run the model knows, drawn; rejects the step when there is none.
    fn pick(&self, tc: &TestCase) -> String {
        tc.assume(!self.model.runs.is_empty());
        let ids: Vec<String> = self.model.runs.keys().cloned().collect();
        tc.draw(gs::sampled_from(ids))
    }

    fn create(&mut self, tc: &TestCase) {
        self.later(tc);
        // A drawn letter first, so the ids' order is not the order the
        // runs were made in.
        let letter = tc.draw(gs::sampled_from(vec!['a', 'b', 'c']));
        let id = format!("run_{letter}{}", self.created);
        self.created += 1;
        let agent = tc.draw(gs::sampled_from(vec!["lead", "coder"]));
        self.runtime
            .block_on(self.store.create_run(&NewRun {
                id: &id,
                agent,
                model: "gpt-5.5",
            }))
            .unwrap();
        let origin = tc.draw(gs::optional(owner_index())).map(|index| {
            test_origin(
                owners()[index],
                tc.draw(gs::booleans())
                    .then(|| RepoId(format!("repo-{letter}"))),
            )
        });
        if let Some(origin) = &origin {
            self.runtime
                .block_on(self.store.append(
                    Append::Open {
                        request: heiko_store::RequestId::fresh(),
                        run: &id,
                        origin,
                    },
                    &[],
                    TurnUsage::default(),
                    &[],
                ))
                .unwrap();
        }
        self.model.runs.insert(
            id,
            ModelRun {
                origin,
                agent,
                own: Vec::new(),
                input: 0,
                output: 0,
                cost: 0.0,
                turns: 0,
                completion: None,
                model: "gpt-5.5",
                title: None,
                plugins: BTreeMap::new(),
                created: self.now(),
                updated: self.now(),
            },
        );
    }
}

impl StoreMachine {
    fn batch(&self, run: &str, tc: &TestCase, max: usize) -> Vec<Entry> {
        let mut entries: Vec<Entry> = tc.draw(gs::vecs(entry()).max_size(max));
        let mut n = self.model.runs[run]
            .own
            .iter()
            .filter(|row| !matches!(row, Entry::Plugin { .. }))
            .count();
        for row in &mut entries {
            match row {
                Entry::Plugin { .. } => continue,
                Entry::Context { edit, .. } => edit.base = Revision(n),
                Entry::Message(_) => {}
            }
            n += 1;
        }
        entries
    }
}

#[hegel::state_machine]
impl StoreMachine {
    #[rule]
    fn create_session(&mut self, tc: TestCase) {
        self.create(&tc);
    }

    /// Appending returns the `seq` of the last entry the run now holds.
    #[rule]
    fn append(&mut self, tc: TestCase) {
        let run = self.pick(&tc);
        let entries = self.batch(&run, &tc, 3);
        let usage = tc.draw(usage());
        self.later(&tc);
        let last = self
            .runtime
            .block_on(self.store.append_turn(&run, &entries, usage))
            .unwrap();
        let now = self.now();
        self.model.spend.push((
            run.clone(),
            now,
            i64::from(usage.input_tokens) + i64::from(usage.output_tokens),
        ));
        let m = self.model.runs.get_mut(&run).unwrap();
        m.updated = now;
        m.own.extend(entries);
        assert_eq!(last, m.own.len() as i64 - 1, "last seq of {run}");
        m.input += i64::from(usage.input_tokens);
        m.output += i64::from(usage.output_tokens);
        m.cost += usage.cost_usd;
        m.turns += i64::from(usage.turns);
    }

    /// What an idle compaction made lands on a run at rest like a
    /// charged turn, and is refused on a running one, which keeps
    /// everything it had.
    #[rule]
    fn append_idle(&mut self, tc: TestCase) {
        let run = self.pick(&tc);
        let entries = self.batch(&run, &tc, 2);
        let total = tc.draw(usage());
        let plugins: Vec<(&'static str, TurnUsage)> = tc.draw(
            gs::vecs(hegel::tuples!(
                gs::sampled_from(vec!["heiko-compaction"]),
                usage(),
            ))
            .max_size(1),
        );
        self.later(&tc);
        let appended = self.runtime.block_on(self.store.append(
            heiko_store::Append::Idle(&run),
            &entries,
            total,
            &plugins,
        ));
        if self.model.runs[&run].completion.is_none() {
            assert!(
                matches!(appended, Err(StoreError::StillRunning(_))),
                "{appended:?}"
            );
            return;
        }
        appended.unwrap();
        let now = self.now();
        self.model.spend.push((
            run.clone(),
            now,
            i64::from(total.input_tokens) + i64::from(total.output_tokens),
        ));
        let m = self.model.runs.get_mut(&run).unwrap();
        m.updated = now;
        m.own.extend(entries);
        m.input += i64::from(total.input_tokens);
        m.output += i64::from(total.output_tokens);
        m.cost += total.cost_usd;
        m.turns += i64::from(total.turns);
        for (plugin, usage) in plugins {
            let line = m.plugins.entry(plugin).or_default();
            line.0 += i64::from(usage.input_tokens);
            line.1 += i64::from(usage.output_tokens);
            line.2 += usage.cost_usd;
        }
    }

    /// A plugin's host half spends outside any run: no run counts it,
    /// the plugin's spend from then on does.
    #[rule]
    fn charge_plugin(&mut self, tc: TestCase) {
        let plugin =
            tc.draw(gs::sampled_from(vec!["heiko-goal", "heiko-memory"]));
        let usage = tc.draw(usage());
        self.later(&tc);
        self.runtime
            .block_on(self.store.charge_plugin(plugin, usage))
            .unwrap();
        self.model
            .outside
            .push((plugin, self.now(), usage.cost_usd));
    }

    /// What plugins charged goes to the run's totals with the turn, and
    /// to each plugin's own line, adding up across writes.
    #[rule]
    fn append_charged(&mut self, tc: TestCase) {
        let run = self.pick(&tc);
        let entries = self.batch(&run, &tc, 2);
        let total = tc.draw(usage());
        let plugins: Vec<(&'static str, TurnUsage)> = tc.draw(
            gs::vecs(hegel::tuples!(
                gs::sampled_from(vec!["heiko-goal", "heiko-reasoning"]),
                usage(),
            ))
            .max_size(3),
        );
        self.later(&tc);
        self.runtime
            .block_on(self.store.append(
                heiko_store::Append::Turn(&run),
                &entries,
                total,
                &plugins,
            ))
            .unwrap();
        let now = self.now();
        self.model.spend.push((
            run.clone(),
            now,
            i64::from(total.input_tokens) + i64::from(total.output_tokens),
        ));
        let m = self.model.runs.get_mut(&run).unwrap();
        m.updated = now;
        m.own.extend(entries);
        m.input += i64::from(total.input_tokens);
        m.output += i64::from(total.output_tokens);
        m.cost += total.cost_usd;
        m.turns += i64::from(total.turns);
        for (plugin, usage) in plugins {
            let line = m.plugins.entry(plugin).or_default();
            line.0 += i64::from(usage.input_tokens);
            line.1 += i64::from(usage.output_tokens);
            line.2 += usage.cost_usd;
        }
    }

    #[rule]
    fn append_to_unknown_run(&mut self, tc: TestCase) {
        let entries: Vec<Entry> =
            tc.draw(gs::vecs(entry()).min_size(1).max_size(3));
        let usage = tc.draw(usage());
        let result = self.runtime.block_on(self.store.append_turn(
            "run_missing",
            &entries,
            usage,
        ));
        assert!(
            matches!(result, Err(StoreError::UnknownRun(_))),
            "{result:?}"
        );
    }

    /// Finishing a run that does not exist fails and changes nothing.
    #[rule]
    fn finish_unknown_run(&mut self, _tc: TestCase) {
        let outcome = self.runtime.block_on(self.store.finish_run(
            "run_missing",
            "m",
            &Completion::Done {
                text: "sentinel".into(),
            },
        ));
        assert!(
            matches!(outcome, Err(StoreError::UnknownRun(_))),
            "{outcome:?}"
        );
    }

    #[rule]
    fn finish(&mut self, tc: TestCase) {
        let run = self.pick(&tc);
        let text = tc.draw(gs::text().max_size(8));
        let completion = match tc.draw(gs::integers::<u8>().max_value(3)) {
            0 => Completion::Done { text },
            1 => Completion::Limit {
                kind: tc.draw(
                    gs::sampled_from(heiko_store::LimitKind::ALL.to_vec())
                        .print_as_debug(),
                ),
                text,
            },
            2 => Completion::Cancelled { text },
            _ => Completion::Failed {
                error: text,
                partial: tc.draw(gs::optional(gs::text().max_size(8))),
            },
        };
        self.later(&tc);
        let now = self.now();
        let m = self.model.runs.get_mut(&run).unwrap();
        let result = self.runtime.block_on(self.store.finish_run(
            &run,
            m.model,
            &completion,
        ));
        if m.completion.is_some() {
            assert!(
                matches!(result, Err(StoreError::AlreadyFinished(_))),
                "{result:?}"
            );
        } else {
            result.unwrap();
            m.updated = now;
            m.completion = Some(completion);
        }
    }

    /// A finished run reopens on a drawn model, without its result or
    /// error; a running one refuses.
    #[rule]
    fn reopen(&mut self, tc: TestCase) {
        let run = self.pick(&tc);
        let on = tc.draw(gs::sampled_from(vec!["gpt-5.5", "gpt-6-sol"]));
        self.later(&tc);
        let result = self.runtime.block_on(self.store.reopen_run(&run, on));
        let now = self.now();
        let m = self.model.runs.get_mut(&run).unwrap();
        if let Some(before) = m.completion.take() {
            let prior = result.unwrap();
            assert_eq!(prior.completion, before);
            assert_eq!(prior.model, m.model);
            assert_eq!(i64::from(prior.turns), m.turns);
            m.updated = now;
            m.model = on;
        } else {
            assert!(
                matches!(result, Err(StoreError::StillRunning(_))),
                "{result:?}"
            );
        }
    }

    /// A process opening the store marks the runs left running as
    /// interrupted, and no others; it says which. An interrupted run
    /// reopens like any finished one.
    #[rule]
    fn interrupt(&mut self, _tc: TestCase) {
        let ids = self
            .runtime
            .block_on(self.store.interrupt_running())
            .unwrap();
        let mut running: Vec<String> = Vec::new();
        for (id, m) in self.model.runs.iter_mut() {
            if m.completion.is_none() {
                m.completion = Some(Completion::Interrupted {});
                running.push(id.clone());
            }
        }
        running.sort();
        assert_eq!(ids, running);
    }

    /// Reopens an on-disk SQLite store (exercising WAL recovery across process
    /// restarts) and optionally runs `interrupt_running` just as startup does.
    #[rule]
    fn reopen_disk(&mut self, tc: TestCase) {
        let Some(disk) = &self.disk else {
            return;
        };
        let path = disk.db_path();
        self.store = self.runtime.block_on(clocked_on_disk(&path, &self.clock));
        if tc.draw(gs::booleans()) {
            let ids = self
                .runtime
                .block_on(self.store.interrupt_running())
                .unwrap();
            let mut running: Vec<String> = Vec::new();
            for (id, m) in self.model.runs.iter_mut() {
                if m.completion.is_none() {
                    m.completion = Some(Completion::Interrupted {});
                    running.push(id.clone());
                }
            }
            running.sort();
            assert_eq!(ids, running);
        }
    }

    /// Naming a run replaces its title and leaves everything else;
    /// naming one that does not exist fails.
    #[rule]
    fn name(&mut self, tc: TestCase) {
        let title = tc.draw(gs::text().min_size(1).max_size(8));
        if tc.draw(gs::booleans()) {
            let result = self
                .runtime
                .block_on(self.store.set_title("run_missing", &title));
            assert!(
                matches!(result, Err(StoreError::UnknownRun(_))),
                "{result:?}"
            );
            return;
        }
        let run = self.pick(&tc);
        self.runtime
            .block_on(self.store.set_title(&run, &title))
            .unwrap();
        self.model.runs.get_mut(&run).unwrap().title = Some(title);
    }

    /// History holds as many runs as asked, the newest first.
    #[rule]
    fn recent_sessions_up_to(&mut self, tc: TestCase) {
        let all = self.model.recent_sessions();
        let limit =
            tc.draw(gs::integers::<u32>().max_value(all.len() as u32 + 1));
        let runs = self
            .runtime
            .block_on(self.store.recent_sessions(limit))
            .unwrap();
        let ids: Vec<String> = runs.into_iter().map(|run| run.id).collect();
        assert_eq!(ids, all[..all.len().min(limit as usize)], "limit {limit}");
    }

    /// What some runs used, and what plugins charged, from a time on:
    /// one a write was stamped with, or a millisecond either side, so
    /// writes at the time itself count and the ones just before do not.
    #[rule]
    fn spend_since(&mut self, tc: TestCase) {
        let owner = owners()[tc.draw(owner_index())];
        let mut stamps: Vec<u64> = self
            .model
            .spend
            .iter()
            .map(|(_, at, _)| *at)
            .chain(self.model.runs.values().map(|m| m.created))
            .collect();
        stamps.push(self.now());
        let at = tc.draw(gs::sampled_from(stamps));
        let since =
            match tc.draw(gs::integers::<i8>().min_value(-1).max_value(1)) {
                -1 => at.saturating_sub(1),
                0 => at,
                _ => at + 1,
            };
        let (used, spend, spent) = self.runtime.block_on(async {
            (
                self.store.tokens_since(owner, &stamp(since)).await.unwrap(),
                self.store.plugin_spend(&stamp(since)).await.unwrap(),
                self.store.spent_since(&stamp(since)).await.unwrap(),
            )
        });
        assert_eq!(spent, self.model.spent_since(since));
        assert_eq!(used, self.model.tokens_since(owner, since), "{owner}");
        assert_eq!(spend, self.model.plugin_spend(since));
    }

    /// Every read matches the model, after every operation.
    #[invariant(always_run)]
    fn reads_match_the_model(&self, _tc: TestCase) {
        self.runtime.block_on(self.check_reads());
    }
}

impl StoreMachine {
    async fn check_reads(&self) {
        let (store, model) = (&self.store, &self.model);
        // A run that does not exist reads as none, with no transcript.
        assert_eq!(store.run("run_missing").await.unwrap(), None);
        assert_eq!(
            store.transcript("run_missing").await.unwrap(),
            heiko_store::Transcript::default()
        );
        for (id, m) in &model.runs {
            assert_eq!(
                store.transcript(id).await.ok().map(|view| View {
                    latest: view.latest().cloned(),
                    messages: view
                        .positions()
                        .ids()
                        .iter()
                        .copied()
                        .zip(view.iter().cloned())
                        .collect(),
                    revision: view.positions().revision(),
                }),
                model.transcript(id),
                "transcript of {id}"
            );
            assert_eq!(
                store.timeline(id).await.unwrap(),
                m.own,
                "timeline of {id}"
            );
            for plugin in ["memory", "prune"] {
                assert_eq!(
                    store.records(id, plugin).await.unwrap(),
                    model.records(id, plugin),
                    "{plugin} records of {id}"
                );
                // Everywhere, a run's own entries are its part.
                let own: Vec<String> = store
                    .plugin_entries_everywhere(plugin)
                    .await
                    .unwrap()
                    .into_iter()
                    .filter(|(run, _)| run == id)
                    .map(|(_, body)| body)
                    .collect();
                let entries: Vec<String> = model
                    .plugin_entries(id, plugin)
                    .into_iter()
                    .map(|(_, body)| body)
                    .collect();
                assert_eq!(own, entries, "{plugin} everywhere, in {id}");
                assert_eq!(
                    store.plugin_entries(id, plugin).await.unwrap(),
                    model.plugin_entries(id, plugin),
                    "{plugin} entries of {id}"
                );
            }
            let record = store.run(id).await.unwrap().expect("stored run");
            assert_eq!(record.completion, m.completion, "{id}");
            assert_eq!(
                (record.input_tokens, record.output_tokens),
                (m.input, m.output),
                "{id}"
            );
            assert_eq!(record.cost_usd, m.cost, "{id}");
            assert_eq!(i64::from(record.turns), m.turns, "{id}");
            assert_eq!(record.agent, m.agent);
            assert_eq!(record.origin, m.origin, "origin of {id}");
            assert_eq!(record.model, m.model, "{id}");
            assert_eq!(record.title, m.title, "title of {id}");
            assert_eq!(record.created_at, stamp(m.created), "made {id}");
            let costs: Vec<PluginCost> = m
                .plugins
                .iter()
                .map(|(plugin, (input, output, usd))| PluginCost {
                    plugin: (*plugin).into(),
                    input_tokens: *input,
                    output_tokens: *output,
                    cost_usd: *usd,
                })
                .collect();
            assert_eq!(
                store.plugin_costs(id).await.unwrap(),
                costs,
                "plugin costs of {id}"
            );
            let first = m.own.iter().find_map(|entry| match entry {
                Entry::Message(heiko_store::Message::User(user)) => {
                    Some(user.clone())
                }
                _ => None,
            });
            assert_eq!(
                store.first_prompt(id).await.unwrap(),
                first,
                "first prompt of {id}"
            );
        }
        let recent: Vec<String> = store
            .recent_sessions(u32::MAX)
            .await
            .unwrap()
            .into_iter()
            .map(|run| run.id)
            .collect();
        assert_eq!(recent, model.recent_sessions(), "history");
        let interrupted: Vec<_> = model
            .runs
            .iter()
            .filter(|(_, run)| {
                run.origin.is_some()
                    && run.completion == Some(Completion::Interrupted {})
            })
            .map(|(id, _)| id.clone())
            .collect();
        assert_eq!(store.interrupted_sessions().await.unwrap(), interrupted);
        // From each time a write or a run was stamped with on, and a
        // millisecond after it, so each boundary is crossed exactly.
        let mut stamps: Vec<u64> = model
            .spend
            .iter()
            .map(|(_, at, _)| *at)
            .chain(model.runs.values().map(|m| m.created))
            .flat_map(|at| [at, at + 1])
            .collect();
        stamps.sort_unstable();
        stamps.dedup();
        for since in stamps {
            for owner in owners() {
                assert_eq!(
                    store.tokens_since(owner, &stamp(since)).await.unwrap(),
                    model.tokens_since(owner, since),
                    "tokens for {owner} from {since}"
                );
            }
            assert_eq!(
                store.plugin_spend(&stamp(since)).await.unwrap(),
                model.plugin_spend(since),
                "plugin spend from {since}"
            );
        }
        // Every run started, and every charge outside one came, after
        // the epoch, so all of them count.
        assert_eq!(
            store.plugin_spend("1970").await.unwrap(),
            model.plugin_spend(0)
        );
        assert_eq!(
            store.plugin_spend("9999").await.unwrap(),
            Vec::new(),
            "no run started after"
        );
        // Every write's tokens, plugins' charges among them, are used
        // since the epoch; none of them later.
        for owner in owners() {
            let total: i64 = model
                .runs
                .values()
                .filter(|m| {
                    m.origin.as_ref().is_some_and(|o| o.owner() == owner)
                })
                .map(|m| m.input + m.output)
                .sum();
            assert_eq!(
                store.tokens_since(owner, "1970").await.unwrap(),
                u64::try_from(total).unwrap()
            );
            assert_eq!(store.tokens_since(owner, "9999").await.unwrap(), 0);
        }
    }
}

/// The model tests, which run in the Nightly tier by this module's
/// name (`.config/nextest.toml`).
mod store_model {
    use super::*;

    /// The store matches a `Vec`-based model over random sequences of
    /// operations: every read, after every operation.
    #[hegel::test(test_cases = 60)]
    fn store_matches_model(tc: TestCase) {
        hegel::stateful::machine(StoreMachine::new())
            .steps(25)
            .run(tc);
    }

    /// [`store_matches_model`] with more cases, for the nightly tier.
    #[hegel::test(profile = "nightly_slow")]
    #[ignore = "nightly"]
    fn store_matches_model_nightly(tc: TestCase) {
        hegel::stateful::machine(StoreMachine::new())
            .steps(25)
            .run(tc);
    }

    /// On-disk WAL SQLite store survives interleaved reopen and `interrupt_running`
    /// restarts while matching the reference model after every operation.
    #[hegel::test(test_cases = 25)]
    fn store_on_disk_reopen_matches_model(tc: TestCase) {
        hegel::stateful::machine(StoreMachine::on_disk())
            .steps(20)
            .run(tc);
    }

    /// Nightly twin of [`store_on_disk_reopen_matches_model`].
    #[hegel::test(profile = "nightly_slow")]
    #[ignore = "nightly"]
    fn store_on_disk_reopen_matches_model_nightly(tc: TestCase) {
        hegel::stateful::machine(StoreMachine::on_disk())
            .steps(25)
            .run(tc);
    }
}

/// Regression from `store_matches_model`: token counts used to be `i64`,
/// and a negative count drove the run total below `i64::MIN`, which
/// SQLite then refused as a REAL. Counts are unsigned now; the largest
/// ones still add up exactly.
#[test]
fn large_token_counts_add_exactly() {
    block_on_io(async {
        let store = heiko_store_sqlite::memory().await.unwrap();
        store
            .create_run(&NewRun {
                id: "r",
                agent: "a",
                model: "m",
            })
            .await
            .unwrap();
        let usage = TurnUsage {
            input_tokens: u32::MAX,
            output_tokens: u32::MAX,
            cost_usd: 0.0,
            turns: 0,
        };
        for _ in 0..3 {
            store.append_turn("r", &[], usage).await.unwrap();
        }
        let run = store.run("r").await.unwrap().unwrap();
        assert_eq!(run.input_tokens, 3 * i64::from(u32::MAX));
        assert_eq!(run.output_tokens, 3 * i64::from(u32::MAX));
    });
}

/// What runs used from a time on counts a write stamped at that very
/// time, its plugins' charges among it, and only the runs asked about.
#[test]
fn a_write_stamped_at_the_time_asked_from_counts() {
    block_on_io(async {
        let clock = Arc::new(AtomicU64::new(0));
        let store = clocked(&clock).await;
        let [mine, ours, peer] = owners();
        for (run, origin) in [
            ("main", test_origin(ours, Some(RepoId("lib".into())))),
            ("chat", test_origin(ours, None)),
            (
                "inbox",
                SessionOrigin::Inbox {
                    agent: ours.agent().unwrap(),
                },
            ),
            ("other", test_origin(peer, Some(RepoId("lib".into())))),
            (
                "me",
                SessionOrigin::Inbox {
                    agent: heiko_identity::sample::CEO_AGENT,
                },
            ),
        ] {
            store.create_run(&new_run(run)).await.unwrap();

            store
                .append(
                    Append::Open {
                        request: heiko_store::RequestId::fresh(),
                        run,
                        origin: &origin,
                    },
                    &[],
                    TurnUsage::default(),
                    &[],
                )
                .await
                .unwrap();
        }
        let cost = |tokens: u32| TurnUsage {
            input_tokens: tokens,
            ..TurnUsage::default()
        };
        store.append_turn("main", &[], cost(1000)).await.unwrap();
        clock.store(5, Ordering::SeqCst);
        store.append_turn("main", &[], cost(250)).await.unwrap();
        store
            .append(
                heiko_store::Append::Turn("chat"),
                &[],
                cost(500),
                &[("decide", cost(500))],
            )
            .await
            .unwrap();
        store.append_turn("other", &[], cost(8000)).await.unwrap();
        store.append_turn("me", &[], cost(600)).await.unwrap();
        store.append_turn("inbox", &[], cost(20)).await.unwrap();
        for (ms, used) in [(0, 1770), (4, 770), (5, 770), (6, 0)] {
            assert_eq!(
                store.tokens_since(ours, &stamp(ms)).await.unwrap(),
                used,
                "from {ms}"
            );
        }
        assert_eq!(store.tokens_since(peer, "1970").await.unwrap(), 8000);
        assert_eq!(store.tokens_since(mine, "1970").await.unwrap(), 600);
    });
}

#[test]
fn session_ownership_commits_once_with_the_first_input() {
    block_on_io(async {
        let dir = TempDbDir::new();
        let store = heiko_store_sqlite::open(dir.db_path()).await.unwrap();
        let run = "reserved";
        store.create_run(&new_run(run)).await.unwrap();
        let origin = test_origin(
            heiko_identity::sample::CEO,
            Some(RepoId("docs".into())),
        );
        let setup = |body: &str| Entry::Plugin {
            plugin: "setup".into(),
            body: body.into(),
        };
        store
            .append_turn(run, &[setup("{}")], TurnUsage::default())
            .await
            .unwrap();
        let before = store.run(run).await.unwrap().unwrap();
        assert!(before.origin.is_none());
        let prompt =
            Entry::Message(Message::User(heiko_store::UserMessage::new(
                heiko_messages::UserContent::Text("start".into()),
                42,
            )));
        let request = heiko_store::RequestId::fresh();
        let open = Append::Open {
            request,
            run,
            origin: &origin,
        };
        let charge = TurnUsage {
            input_tokens: 11,
            ..Default::default()
        };
        // The receipt fails after staging both the claim and the input.
        assert!(matches!(
            store
                .append(open, &[prompt.clone(), setup("{")], charge, &[])
                .await,
            Err(StoreError::Database(_))
        ));
        assert_eq!(store.run(run).await.unwrap().unwrap(), before);
        assert_eq!(store.launched(request).await.unwrap(), None);
        assert!(store.transcript(run).await.unwrap().is_empty());
        store
            .append(open, std::slice::from_ref(&prompt), charge, &[])
            .await
            .unwrap();
        drop(store);
        let store = heiko_store_sqlite::open(dir.db_path()).await.unwrap();
        let after = store.run(run).await.unwrap().unwrap();
        assert_eq!(after.origin, Some(origin.clone()));
        assert_eq!(after.input_tokens, 11);
        assert_eq!(
            store.launched(request).await.unwrap().as_ref(),
            Some(&after)
        );
        // A racing reservation must lose the entire transaction, including
        // its usage and first input, without disturbing the original run.
        let other = "competing";
        store.create_run(&new_run(other)).await.unwrap();
        let before = store.run(other).await.unwrap().unwrap();
        let competing = Append::Open {
            run: other,
            origin: &origin,
            request,
        };
        assert!(
            store
                .append(competing, std::slice::from_ref(&prompt), charge, &[])
                .await
                .is_err()
        );
        assert_eq!(store.run(other).await.unwrap().unwrap(), before);
        assert!(store.transcript(other).await.unwrap().is_empty());
        assert_eq!(
            store.launched(request).await.unwrap().as_ref(),
            Some(&after)
        );
        let chat = SessionOrigin::Inbox {
            agent: heiko_identity::sample::CEO_AGENT,
        };
        let retry = Append::Open {
            request: heiko_store::RequestId::fresh(),
            run,
            origin: &chat,
        };
        assert!(matches!(
            store.append(retry, &[], charge, &[]).await,
            Err(StoreError::NotReserved(_))
        ));
        assert_eq!(store.run(run).await.unwrap().unwrap(), after);
        let run = "standalone";
        store.create_run(&new_run(run)).await.unwrap();
        store.append_turn(run, &[prompt], charge).await.unwrap();
        assert!(matches!(
            store
                .append(
                    Append::Open {
                        request: heiko_store::RequestId::fresh(),
                        run,
                        origin: &chat
                    },
                    &[],
                    charge,
                    &[]
                )
                .await,
            Err(StoreError::NotReserved(_))
        ));
        assert_eq!(store.run(run).await.unwrap().unwrap().origin, None);
    });
}

/// Even a file with its constraints bypassed must not yield a plausible
/// state for a damaged session.
#[test]
fn a_run_row_the_store_never_writes_is_refused() {
    use sqlx::Connection as _;
    block_on_io(async {
        let dir = std::env::temp_dir()
            .join(format!("heiko-store-shape-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("runs.db");
        let _ = std::fs::remove_file(&path);
        let store = heiko_store_sqlite::open(&path).await.unwrap();
        store.create_run(&new_run("odd")).await.unwrap();
        let mut raw = sqlx::SqliteConnection::connect(&format!(
            "sqlite://{}",
            path.display()
        ))
        .await
        .unwrap();
        // The schema enforces who may attach plugin metadata, and JSON
        // decoding at the boundary refuses an incomplete user message.
        let insert = r#"INSERT INTO messages VALUES
                ('odd',0,'message',?1,'{"role":"user"}','now')"#;
        assert!(
            sqlx::query(insert)
                .bind("pretend")
                .execute(&mut raw)
                .await
                .is_err()
        );
        sqlx::query(insert)
            .bind(None::<String>)
            .execute(&mut raw)
            .await
            .unwrap();
        assert!(matches!(
            store.timeline("odd").await,
            Err(StoreError::Json(_))
        ));
        assert!(matches!(
            store.transcript("odd").await,
            Err(StoreError::Json(_))
        ));
        assert!(matches!(
            store.first_prompt("odd").await,
            Err(StoreError::Json(_))
        ));
        assert!(
            sqlx::query("UPDATE runs SET origin = '{}' WHERE id = 'odd'")
                .execute(&mut raw)
                .await
                .is_err()
        );
        sqlx::query("PRAGMA ignore_check_constraints = ON")
            .execute(&mut raw)
            .await
            .unwrap();
        for (origin, completion) in [
            (Some(r#"{"kind":"chat"}"#), None),
            (
                Some(
                    r#"{"kind":"agent-0199b283-f06a-722b-8c75-476700ee1000","grant":"x"}"#,
                ),
                None,
            ),
            (None, Some("{}")),
        ] {
            sqlx::query(
                "UPDATE runs SET origin = ?1, completion = ?2 WHERE id = 'odd'",
            )
            .bind(origin)
            .bind(completion)
            .execute(&mut raw)
            .await
            .unwrap();
            let read = store.run("odd").await;
            assert!(
                matches!(&read, Err(StoreError::CorruptRun(id)) if id == "odd"),
                "{read:?}"
            );
            assert!(matches!(
                store.retained_runs().await,
                Err(StoreError::CorruptHistory(_))
            ));
        }
        std::fs::remove_dir_all(&dir).unwrap();
    });
}

fn new_run(id: &str) -> NewRun<'_> {
    NewRun {
        id,
        agent: "a",
        model: "m",
    }
}

/// A write that finds the database's write lock held (here, by another
/// connection, as another process would) waits for it, and that wait is
/// what the stats report.
#[test]
fn waiting_for_the_write_lock_is_measured() {
    use sqlx::Connection;
    block_on_io(async {
        let dir = std::env::temp_dir()
            .join(format!("heiko-store-wait-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("runs.db");
        let _ = std::fs::remove_file(&path);
        let store = SqliteStore::open(&path).await.unwrap();
        store.create_run(&new_run("r")).await.unwrap();

        let mut other = sqlx::SqliteConnection::connect(&format!(
            "sqlite://{}",
            path.display()
        ))
        .await
        .unwrap();
        sqlx::query("BEGIN IMMEDIATE")
            .execute(&mut other)
            .await
            .unwrap();
        let held = std::time::Duration::from_millis(150);
        let release = tokio::spawn(async move {
            tokio::time::sleep(held).await;
            sqlx::query("COMMIT").execute(&mut other).await.unwrap();
        });
        store
            .append_turn("r", &[], TurnUsage::default())
            .await
            .unwrap();
        release.await.unwrap();

        let stats = store.writer_stats();
        assert_eq!(stats.writes, 2);
        assert!(stats.longest >= held / 2, "{stats:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    });
}

/// Session activity is ordered by time, then by id, including after an
/// older session receives a new entry.
#[test]
fn runs_stamped_at_once_list_by_id() {
    block_on_io(async {
        let clock = Arc::new(AtomicU64::new(0));
        let store = clocked(&clock).await;
        let origin = SessionOrigin::Inbox {
            agent: heiko_identity::sample::CEO_AGENT,
        };
        for run in ["c", "a", "b"] {
            store.create_run(&new_run(run)).await.unwrap();
            store
                .append(
                    Append::Open {
                        request: heiko_store::RequestId::fresh(),
                        run,
                        origin: &origin,
                    },
                    &[],
                    TurnUsage::default(),
                    &[],
                )
                .await
                .unwrap();
        }
        store.create_run(&new_run("d")).await.unwrap();
        let ids = |runs: Vec<heiko_store::RunRecord>| -> Vec<String> {
            runs.into_iter().map(|run| run.id).collect()
        };
        assert_eq!(ids(store.recent_sessions(2).await.unwrap()), ["c", "b"]);
        clock.store(1, Ordering::SeqCst);
        store
            .append_turn("a", &[], TurnUsage::default())
            .await
            .unwrap();
        assert_eq!(
            ids(store.recent_sessions(10).await.unwrap()),
            ["a", "c", "b"]
        );
        assert_eq!(
            ids(store.retained_runs().await.unwrap()),
            ["a", "b", "c", "d"]
        );
    });
}

/// A typed query reads, and only reads.
#[test]
fn typed_queries_only_read() {
    block_on_io(async {
        let store = heiko_store_sqlite::memory().await.unwrap();
        for id in ["a", "b", "c"] {
            store.create_run(&new_run(id)).await.unwrap();
        }
        let table = store
            .query("select id, agent, completion from runs order by id;", 2)
            .await
            .unwrap();
        assert_eq!(table.columns, ["id", "agent", "completion"]);
        assert_eq!(
            table.rows,
            [["a", "a", "NULL"], ["b", "a", "NULL"]]
                .map(|row| row.map(String::from))
        );
        assert!(table.truncated);
        let counted = store
            .query("select count(*) as n, 1.5 as x from runs", 10)
            .await
            .unwrap();
        assert_eq!(counted.rows, [["3", "1.5"].map(String::from)]);
        assert!(!counted.truncated);

        // Writing is refused, and the store still writes after.
        assert!(store.query("delete from runs", 10).await.is_err());
        assert!(store.query("select 1; delete from runs", 10).await.is_err());
        assert!(store.query("not sql", 10).await.is_err());
        store.create_run(&new_run("d")).await.unwrap();
        let after = store.query("select count(*) from runs", 10).await.unwrap();
        assert_eq!(after.rows, [["4"].map(String::from)]);
    });
}

/// Dropping a `query()` future after `PRAGMA query_only = ON` on the
/// single-connection `memory()` store must never leave subsequent writes
/// blocked, and `limit = usize::MAX` must not overflow.
#[test]
fn cancelled_query_on_memory_store_does_not_poison_writes() {
    use std::task::{Context, Poll, Waker};
    block_on_io(async {
        let store = heiko_store_sqlite::memory().await.unwrap();
        store.create_run(&new_run("a")).await.unwrap();
        // Poll a slow recursive CTE query until it is definitely in flight,
        // then drop the future mid-flight.
        {
            let mut fut = store.query(
                "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM c WHERE x < 50000000) SELECT sum(x) FROM c",
                10,
            );
            let waker = Waker::noop();
            let mut cx = Context::from_waker(waker);
            assert!(
                matches!(fut.as_mut().poll(&mut cx), Poll::Pending),
                "query must still be in flight when dropped"
            );
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            assert!(
                matches!(fut.as_mut().poll(&mut cx), Poll::Pending),
                "query finished before mid-flight cancellation could be tested"
            );
        }
        // Subsequent writes and `usize::MAX` limit must both work.
        store.create_run(&new_run("b")).await.unwrap();
        store
            .append_turn("b", &[], TurnUsage::default())
            .await
            .unwrap();
        let all = store
            .query("SELECT id FROM runs ORDER BY id", usize::MAX)
            .await
            .unwrap();
        assert_eq!(all.rows, [["a".to_owned()], ["b".to_owned()]]);
        assert!(!all.truncated);
    });
}

/// Any mix of normal queries, `usize::MAX` limits, mid-flight dropped
/// queries, and writes on `memory()` keeps the store writable and exact.
#[hegel::test(test_cases = 30)]
fn query_limits_and_cancelled_queries_never_poison_writes(tc: TestCase) {
    use std::task::{Context, Waker};
    let ops: Vec<u8> = tc.draw(
        gs::vecs(gs::integers::<u8>().max_value(3))
            .min_size(1)
            .max_size(12),
    );
    block_on_io(async {
        let store = heiko_store_sqlite::memory().await.unwrap();
        let mut created = 0usize;
        for (i, op) in ops.into_iter().enumerate() {
            match op {
                0 => {
                    let id = format!("r{i}");
                    store.create_run(&new_run(&id)).await.unwrap();
                    created += 1;
                }
                1 => {
                    let mut fut = store.query(
                        "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM c WHERE x < 50000) SELECT count(*) FROM c",
                        5,
                    );
                    let waker = Waker::noop();
                    let mut cx = Context::from_waker(waker);
                    let _ = fut.as_mut().poll(&mut cx);
                }
                2 => {
                    let table = store
                        .query("SELECT id FROM runs", usize::MAX)
                        .await
                        .unwrap();
                    assert_eq!(table.rows.len(), created);
                    assert!(!table.truncated);
                }
                _ => {
                    let table =
                        store.query("SELECT id FROM runs", 0).await.unwrap();
                    assert!(table.rows.is_empty());
                    assert_eq!(table.truncated, created > 0);
                }
            }
        }
        let final_id = "final";
        store.create_run(&new_run(final_id)).await.unwrap();
        assert!(store.run(final_id).await.unwrap().is_some());
    });
}

/// Pin: racing concurrent `reopen_run` calls lets exactly one succeed and
/// returns the exact record written by the winning update atomically.
#[test]
fn concurrent_reopen_run_allows_at_most_one_winner() {
    block_on_io(async {
        let dir = std::env::temp_dir()
            .join(format!("heiko-store-reopen-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("runs.db");
        let _ = std::fs::remove_file(&path);
        let store = heiko_store_sqlite::open(&path).await.unwrap();
        store.create_run(&new_run("r1")).await.unwrap();
        store
            .finish_run("r1", "m", &Completion::Done { text: "ok".into() })
            .await
            .unwrap();
        let mut tasks = Vec::new();
        for i in 0..8 {
            let store = store.clone();
            let model = format!("model-{i}");
            tasks.push(tokio::spawn(async move {
                let res = store.reopen_run("r1", &model).await;
                (model, res)
            }));
        }
        let mut winners = Vec::new();
        for task in tasks {
            let (model, res) = task.await.unwrap();
            match res {
                Ok(record) => {
                    assert_eq!(record.model, "m");
                    assert_eq!(
                        record.completion,
                        Completion::Done { text: "ok".into() }
                    );
                    winners.push(model);
                }
                Err(heiko_store::StoreError::StillRunning(id)) => {
                    assert_eq!(id, "r1");
                }
                Err(other) => panic!("unexpected error: {other:?}"),
            }
        }
        assert_eq!(winners.len(), 1);
        let claimed = store.run("r1").await.unwrap().unwrap();
        assert!(claimed.completion.is_none());
        assert_eq!(claimed.model, winners[0]);
    });
}

#[test]
fn a_stale_idle_edit_cannot_hide_a_completed_resume() {
    block_on_io(async {
        let store = heiko_store_sqlite::memory().await.unwrap();
        store.create_run(&new_run("chat")).await.unwrap();
        let prompt = |text: &str| {
            Entry::Message(Message::User(heiko_store::UserMessage::new(
                heiko_messages::UserContent::Text(text.to_owned()),
                42,
            )))
        };
        let done = Completion::Done {
            text: "done".into(),
        };
        store
            .append_turn("chat", &[prompt("original")], TurnUsage::default())
            .await
            .unwrap();
        store.finish_run("chat", "m", &done).await.unwrap();
        let base = store
            .transcript("chat")
            .await
            .unwrap()
            .positions()
            .revision();
        let edit = Entry::Context {
            plugin: "compact".into(),
            edit: ContextEdit {
                base,
                slots: vec![Slot::Keep(0)],
                trigger: Trigger::Idle,
                tokens_before: 10,
                tokens_after: 1,
                details: json!({}),
            },
        };
        store.reopen_run("chat", "m").await.unwrap();
        store
            .append_turn("chat", &[prompt("later")], TurnUsage::default())
            .await
            .unwrap();
        store.finish_run("chat", "m", &done).await.unwrap();
        let later = store.transcript("chat").await.unwrap();
        let record = store.run("chat").await.unwrap();
        let receipt = Entry::Plugin {
            plugin: "archive".into(),
            body: "{}".into(),
        };
        let result = store
            .append(
                heiko_store::Append::Idle("chat"),
                &[receipt, edit],
                TurnUsage {
                    input_tokens: 88,
                    ..Default::default()
                },
                &[],
            )
            .await;
        assert!(
            matches!(result, Err(StoreError::StaleContext(_))),
            "{result:?}"
        );
        assert_eq!(store.transcript("chat").await.unwrap(), later);
        assert_eq!(later.len(), 2);
        assert_eq!(store.run("chat").await.unwrap(), record);
        assert!(store.records("chat", "archive").await.unwrap().is_empty());
    });
}

#[test]
fn publication_replaces_one_state_without_writing_to_the_transcript() {
    block_on_io(async {
        let store = clocked(&Arc::new(AtomicU64::new(0))).await;
        assert!(matches!(
            store.set_publication("missing", "{}").await,
            Err(StoreError::UnknownRun(_))
        ));
        for id in ["a", "b", "c"] {
            store.create_run(&new_run(id)).await.unwrap();
        }
        store.set_publication("c", r#""opening""#).await.unwrap();
        store.set_publication("a", r#""pushing""#).await.unwrap();
        let closed = r#""closed""#;
        store.set_publication("c", closed).await.unwrap();
        assert!(store.set_publication("c", "{truncated").await.is_err());
        assert_eq!(
            store.publications().await.unwrap(),
            [
                ("a".into(), r#""pushing""#.into()),
                ("c".into(), closed.into())
            ]
        );
        assert_eq!(
            store
                .run("c")
                .await
                .unwrap()
                .unwrap()
                .publication
                .as_deref(),
            Some(closed)
        );
        assert!(store.timeline("c").await.unwrap().is_empty());
    });
}
