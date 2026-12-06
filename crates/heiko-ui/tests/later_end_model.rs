//! A command a run leaves running with `notify` (ADR 0038) ends in the
//! row of the `exec_command` call that started it, on the computer and on
//! a phone, live and after heiko starts again: the real host, its real
//! tools and real processes, a model that answers when the test says,
//! and a phone through the real feed.
//!
//! The run starts background commands; they end in any order, with any
//! code, while the run is idle (heiko wakes it with a turn of its own) or
//! working (heiko steers it), or the run polls one to its end
//! (`write_stdin` reads the end to the model, and heiko wakes nothing).
//! heiko starts again while the run is idle.
//!
//! - No message stands for an end: no item of the person's, nor of
//!   heiko's, on any device, live or rebuilt from the store.
//! - Each end lands in exactly the call that started its process: that
//!   card's later end is the process's, and no other card's changes.
//! - The row reads the same everywhere: the phone shows what the
//!   computer does, and the row the tools' plugin draws says the end
//!   (`exit 1`, red) or, while the process runs, only its working mark.
//! - The model hears each end it was woken for in the words it always
//!   heard, and none a call already read to it.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use hegel::{HealthCheck, TestCase, generators as gs};
use heiko_tools::ui::output_card;
use heiko_ui_plugin::{Later, ProjectId, step::Receipt, tree::Tone};
use heiko_ui_remote::view::{Item, RunView, ToolCard};
use serde_json::json;
use sync::{Keep, Net, Reply, Who, assert_synced};

use crate::sync;

/// What the person's message starts the chat with, and finds it by.
const MARK: &str = "watch the builds";

/// How a background command stands, as the model keeps it.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Stands {
    /// It runs: its row goes.
    Running,
    /// It ended with this code.
    Ended { code: i64 },
    /// heiko started again while it ran: it ended with that heiko, unseen.
    Gone,
}

struct Builds {
    net: Net,
    project: ProjectId,
    /// Where the commands look for the word to end.
    flags: tempfile::TempDir,
    /// Each command by its tag, in the order the run started them.
    commands: Vec<(String, Stands)>,
    /// The run waits for the model.
    working: bool,
    /// The notes heiko woke the run with, in the model's words.
    notes: Vec<String>,
    /// What the person said to the chat, in order.
    said: Vec<String>,
}

/// The command tagged `tag`: it waits for its flag file, then for the
/// seconds its delay file says, if any, then exits with the code the flag
/// holds.
fn command(flags: &std::path::Path, tag: &str) -> String {
    let flag = flags.join(format!("end-{tag}"));
    let delay = flags.join(format!("delay-{tag}"));
    let (flag, delay) = (flag.display(), delay.display());
    format!(
        "while [ ! -e {flag} ]; do sleep 0.02; done; \
         sleep $(cat {delay} 2>/dev/null || echo 0); exit $(cat {flag})"
    )
}

/// Writes `text` to `flags`' file `name` whole: a command never reads it
/// half written.
fn put(flags: &std::path::Path, name: &str, text: &str) {
    let path = flags.join(name);
    let part: PathBuf = path.with_extension("part");
    std::fs::write(&part, text).unwrap();
    std::fs::rename(&part, &path).unwrap();
}

/// The exec_command call that starts `tag`'s command, left running and
/// to be told of.
fn exec(flags: &std::path::Path, tag: &str) -> Reply {
    Reply::Tool {
        name: "exec_command".into(),
        args: json!({ "cmd": command(flags, tag), "notify": true,
                      "yield_time_ms": 250 }),
    }
}

/// The note heiko wakes the model with as process `process` running
/// `cmd` ends with `code`: the words the model always read.
fn note(process: i64, cmd: &str, code: i64) -> String {
    format!(
        "Process {process} (`{cmd}`) exited with code {code}. write_stdin \
         with process_id {process} reads its output."
    )
}

impl Builds {
    fn new() -> Self {
        heiko::install();
        let net = Net::new(1, Keep::Disk);
        let project = net.host.project_of("repo").expect("listed");
        let mut builds = Self {
            net,
            project,
            flags: tempfile::tempdir().unwrap(),
            commands: Vec::new(),
            working: false,
            notes: Vec::new(),
            said: vec![MARK.into()],
        };
        let project = builds.project.clone();
        builds
            .net
            .new_chat_in(Who::Computer, &project, "repo", MARK.into());
        builds.working = true;
        builds.start("a");
        builds.start("b");
        builds.answer(Reply::Text);
        builds.net.settle();
        builds
    }

    /// The working run's model starts `tag`'s command in the background.
    fn start(&mut self, tag: &str) {
        assert!(self.working);
        let reply = exec(self.flags.path(), tag);
        self.answer(reply);
        self.commands.push((tag.to_owned(), Stands::Running));
    }

    /// The working run's model answers with `reply`.
    fn answer(&mut self, reply: Reply) {
        let text = reply == Reply::Text;
        assert!(self.net.gate.answer_for(MARK, reply), "the run waits");
        self.net.host_settles();
        // A turn that ends with text ends the run, unless it was steered.
        self.working = self.net.gate.waits_for(MARK);
        if !text {
            assert!(self.working, "a tool call goes on to the next turn");
        }
    }

    /// The chat, as `who` shows it.
    fn chat(&mut self, who: Who) -> RunView {
        self.net
            .device(who)
            .runs()
            .into_iter()
            .find(|view| {
                view.items.iter().any(
                    |item| matches!(item, Item::User(text) if text == MARK),
                )
            })
            .expect("the chat shows")
    }

    /// The card of the call that started `tag`'s command.
    fn card_of(view: &RunView, flags: &std::path::Path, tag: &str) -> ToolCard {
        let cmd = command(flags, tag);
        view.items
            .iter()
            .find_map(|item| match item {
                Item::Tool(card)
                    if card.tool == "exec_command"
                        && card.args()["cmd"] == json!(cmd) =>
                {
                    Some((**card).clone())
                }
                Item::Tool(card) if card.tool == "codemode" => {
                    heiko_codemode::ui::calls(&card.call_id, &card.data)
                        .rows
                        .iter()
                        .find_map(|row| {
                            let inner = ToolCard::inner(
                                &heiko_codemode::ui::inner(row),
                            );
                            (inner.tool == "exec_command"
                                && inner.args()["cmd"] == json!(cmd))
                            .then_some(inner)
                        })
                }
                _ => None,
            })
            .expect("its call shows")
    }

    /// The process `tag`'s command runs as, as its call said.
    fn process_of(&mut self, tag: &str) -> i64 {
        let view = self.chat(Who::Computer);
        let card = Self::card_of(&view, self.flags.path(), tag);
        let result = card.data.result.as_ref().expect("the call returned");
        result.details.as_ref().unwrap()["term"]["process"]
            .as_i64()
            .expect("left running")
    }

    /// `tag`'s command ends with `code`; returns once the computer shows
    /// it in the call's row.
    fn end(&mut self, tag: &str, code: i64) {
        put(self.flags.path(), &format!("end-{tag}"), &code.to_string());
        self.shown(tag);
    }

    /// Returns once the computer shows `tag`'s end in its call's row.
    fn shown(&mut self, tag: &str) {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            self.net.host_settles();
            let view = self.chat(Who::Computer);
            let card = Self::card_of(&view, self.flags.path(), tag);
            if card.data.later.is_some() {
                break;
            }
            assert!(Instant::now() < deadline, "{tag}'s end never showed");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn running(&self) -> Vec<String> {
        self.commands
            .iter()
            .filter(|(_, stands)| *stands == Stands::Running)
            .map(|(tag, _)| tag.clone())
            .collect()
    }

    fn set(&mut self, tag: &str, stands: Stands) {
        for (kept, was) in &mut self.commands {
            if kept == tag {
                *was = stands;
            }
        }
    }

    /// Every law, once everything arrived.
    fn check(&mut self) {
        self.net.settle();
        let chat = self.chat(Who::Computer);
        // The phone's rows are the computer's, item by item.
        let mirrored = self.chat(Who::Phone(0));
        for (ours, theirs) in chat.items.iter().zip(&mirrored.items) {
            assert_eq!(theirs, ours, "the phone shows an item otherwise");
        }
        assert_eq!(mirrored.items.len(), chat.items.len());
        let computer = self.net.computer.synced();
        let phone = self.net.phones[0].synced();
        assert_synced("the phone", &computer, &phone);
        // No message stands for an end, the person's or heiko's.
        let person: Vec<&String> = chat
            .items
            .iter()
            .filter_map(|item| match item {
                Item::User(text) => Some(text),
                Item::Heiko(text) => panic!("heiko's message shows: {text}"),
                _ => None,
            })
            .collect();
        assert_eq!(person, self.said.iter().collect::<Vec<_>>());
        // Each end is in the row of the call that started its process.
        let mut ends = 0;
        for (tag, stands) in self.commands.clone() {
            let card = Self::card_of(&chat, self.flags.path(), &tag);
            let process = card
                .data
                .result
                .as_ref()
                .unwrap()
                .details
                .as_ref()
                .unwrap()["term"]["process"]
                .as_i64()
                .unwrap();
            let row = output_card::card("exec_command", &card.data, false);
            assert!(
                !row.receipt.iter().any(|part| part.text() == "running"),
                "the word running: {row:?}"
            );
            match stands {
                Stands::Running => {
                    assert_eq!(card.data.later, None, "{tag} runs");
                    assert!(row.going, "{tag}'s row goes");
                    assert_eq!(
                        row.receipt,
                        [Receipt::measure(format!("process {process}"))]
                    );
                }
                Stands::Gone => {
                    assert_eq!(card.data.later, Some(Later::Unseen), "{tag}");
                    assert!(!row.going, "{tag} went with heiko");
                }
                Stands::Ended { code, .. } => {
                    ends += 1;
                    let term = &card
                        .data
                        .later
                        .as_ref()
                        .and_then(Later::ended)
                        .expect("its end")["term"];
                    assert_eq!(term["process"], json!(process), "{tag}");
                    assert_eq!(term["exitCode"], json!(code), "{tag}");
                    assert!(!row.going);
                    let tone = if code == 0 { Tone::Good } else { Tone::Bad };
                    assert_eq!(
                        row.receipt[0],
                        Receipt::stamp(format!("exit {code}"), tone)
                    );
                    assert_eq!(
                        row.failed,
                        (code != 0).then(|| format!("exit {code}"))
                    );
                }
            }
        }
        // No other call's card holds an end.
        let others = chat
            .items
            .iter()
            .map(|item| match item {
                Item::Tool(card) if card.tool == "codemode" => {
                    usize::from(
                        card.data
                            .later
                            .as_ref()
                            .and_then(Later::ended)
                            .is_some(),
                    ) + heiko_codemode::ui::calls(&card.call_id, &card.data)
                        .rows
                        .iter()
                        .filter(|row| {
                            row.name != "exec_command"
                                && row
                                    .later
                                    .as_ref()
                                    .and_then(Later::ended)
                                    .is_some()
                        })
                        .count()
                }
                Item::Tool(card) => usize::from(
                    card.tool != "exec_command"
                        && card
                            .data
                            .later
                            .as_ref()
                            .and_then(Later::ended)
                            .is_some(),
                ),
                _ => 0,
            })
            .sum::<usize>();
        assert_eq!(others, 0, "an end in another call's row");
        let held = chat
            .items
            .iter()
            .map(|item| match item {
                Item::Tool(card) if card.tool == "codemode" => {
                    heiko_codemode::ui::calls(&card.call_id, &card.data)
                        .rows
                        .iter()
                        .filter(|row| {
                            row.later.as_ref().and_then(Later::ended).is_some()
                        })
                        .count()
                }
                Item::Tool(card) => usize::from(
                    card.data.later.as_ref().and_then(Later::ended).is_some(),
                ),
                _ => 0,
            })
            .sum::<usize>();
        assert_eq!(held, ends, "one end in each row, in no other");
        // An idle run read every note heiko woke it with, word for word.
        if !self.working {
            let heard = self.net.gate.heard.lock().unwrap().clone();
            for said in &self.notes {
                assert!(
                    heard.iter().any(|text| text == said),
                    "the model never heard {said:?}: {heard:#?}"
                );
            }
        }
        let heard = self.net.gate.heard.lock().unwrap().clone();
        assert!(
            !heard.iter().any(|text| {
                text.contains("reads its output") && !self.notes.contains(text)
            }),
            "the model heard an end a call read to it: {heard:#?}"
        );
    }
}

#[hegel::state_machine]
impl Builds {
    /// A command ends, with any code. An idle run is woken with a turn of
    /// heiko's, which the test then lets end; a working one is steered.
    #[rule(weight = 4)]
    fn a_command_ends(&mut self, tc: TestCase) {
        let running = self.running();
        if running.is_empty() {
            return;
        }
        let tag = tc.draw(gs::sampled_from(running));
        let code = tc.draw(gs::sampled_from(vec![0_i64, 1, 2]));
        let was_working = self.working;
        self.ends_now(&tag, code);
        if !was_working {
            assert!(self.working, "heiko woke the idle run");
        }
    }

    /// The person asks the idle run for more: it works.
    #[rule(weight = 2)]
    fn the_person_asks(&mut self, _tc: TestCase) {
        if self.working {
            return;
        }
        let run = self.chat(Who::Computer).id;
        let text = format!("and the docs {}", self.said.len());
        self.net.say_to(Who::Computer, &run, text.clone());
        self.said.push(text);
        self.net.host_settles();
        self.working = self.net.gate.waits_for(MARK);
        self.check();
    }

    /// The working run's model starts one more command.
    #[rule(weight = 1)]
    fn the_run_starts_another(&mut self, _tc: TestCase) {
        if !self.working || self.commands.len() >= 4 {
            return;
        }
        let tag = ["c", "d"][self.commands.len() - 2];
        self.start(tag);
        self.check();
    }

    /// The working run polls a command to its end: the poll reads the end
    /// to the model, and heiko wakes nothing.
    #[rule(weight = 2)]
    fn the_run_polls_one_to_its_end(&mut self, tc: TestCase) {
        let running = self.running();
        if !self.working || running.is_empty() {
            return;
        }
        let tag = tc.draw(gs::sampled_from(running));
        let code = tc.draw(gs::sampled_from(vec![0_i64, 3]));
        let process = self.process_of(&tag);
        // It ends a moment after the poll starts: the poll reads the end.
        put(self.flags.path(), &format!("delay-{tag}"), "0.8");
        put(self.flags.path(), &format!("end-{tag}"), &code.to_string());
        self.answer(Reply::Tool {
            name: "write_stdin".into(),
            args: json!({ "process_id": process, "yield_time_ms": 10_000 }),
        });
        self.shown(&tag);
        self.set(&tag, Stands::Ended { code });
        self.check();
    }

    /// The working run's turn ends.
    #[rule(weight = 3)]
    fn the_turn_ends(&mut self, _tc: TestCase) {
        if !self.working {
            return;
        }
        self.answer(Reply::Text);
        self.check();
    }

    /// heiko closes and starts again while the run is idle: what still
    /// ran ended with it.
    #[rule(weight = 1)]
    fn heiko_starts_again(&mut self, _tc: TestCase) {
        if self.working {
            return;
        }
        self.heiko_starts_again_now();
    }
}

#[hegel::test(test_cases = 12, suppress_health_check = [HealthCheck::TooSlow])]
fn a_background_command_ends_in_its_own_row(tc: TestCase) {
    hegel::stateful::machine(Builds::new()).steps(10).run(tc);
}

/// The model's first case: heiko starts again while both commands run.
/// Their rows said they ended unseen with `null`, which the wire to the
/// phone read back as no end at all, so the phone's rows went on.
#[test]
fn heiko_starts_again_while_both_run() {
    let mut builds = Builds::new();
    builds.heiko_starts_again_now();
}

/// The model's second case: a command ends while the run is idle, the
/// turn heiko woke it with ends, and heiko starts again. The test's model
/// forgot what it heard with the heiko before; it hears across starts.
#[test]
fn heiko_starts_again_after_a_woken_turn() {
    let mut builds = Builds::new();
    builds.ends_now("a", 0);
    while builds.working {
        builds.answer(Reply::Text);
    }
    builds.check();
    builds.heiko_starts_again_now();
}

/// The person's case: two background nix builds, processes 1 and 2 here,
/// one ending while the run is idle and one while it works, each in its
/// own row, with exit 1 red.
#[test]
fn two_builds_end_idle_and_working() {
    let mut builds = Builds::new();
    builds.ends_now("b", 1);
    assert!(builds.working, "heiko woke the idle run");
    builds.ends_now("a", 0);
    // The run reads the steer as its turn ends, and goes on.
    while builds.working {
        builds.answer(Reply::Text);
    }
    builds.check();
}

/// The model's third case: heiko starts again, the person resumes the
/// chat, and the new session starts another command whose `call_id`
/// repeats `call_1`. Its end and result belong to the new card, not the
/// earlier session's card of the same id.
#[test]
fn heiko_starts_again_then_starts_another_command() {
    let mut builds = Builds::new();
    builds.heiko_starts_again_now();
    let run = builds.chat(Who::Computer).id;
    let text = format!("and the docs {}", builds.said.len());
    builds.net.say_to(Who::Computer, &run, text.clone());
    builds.said.push(text);
    builds.net.host_settles();
    builds.working = builds.net.gate.waits_for(MARK);
    builds.check();
    builds.start("c");
    builds.check();
    builds.ends_now("c", 0);
    while builds.working {
        builds.answer(Reply::Text);
    }
    builds.check();
    builds.heiko_starts_again_now();
}

impl Builds {
    fn heiko_starts_again_now(&mut self) {
        self.net.restart();
        for tag in self.running() {
            self.set(&tag, Stands::Gone);
        }
        self.check();
    }

    fn ends_now(&mut self, tag: &str, code: i64) {
        let process = self.process_of(tag);
        self.end(tag, code);
        self.notes
            .push(note(process, &command(self.flags.path(), tag), code));
        self.set(tag, Stands::Ended { code });
        self.working = self.net.gate.waits_for(MARK);
        self.check();
    }
}
