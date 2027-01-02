//! The chat of an app (ADR 0096): the order of answers, what each agent
//! hears, and what stops it.

use std::{collections::BTreeMap, sync::atomic::Ordering};

use heiko_agents::AgentId;
use heiko_ui_plugin::{
    Completion,
    agents::{
        Hop,
        apps::{AppId, Editor},
        chat::{AppChat, Edit, Message, Said},
        work::Sender,
    },
};

use super::*;

struct Chat {
    /// Lives as long as the agents that file issues in it.
    _tracker: Option<heiko_luau_plugins::registry::Registry>,
    f: Fixture,
    app: AppId,
    team: Vec<AgentId>,
}

const NAMES: [&str; 3] = ["greet", "atlas", "fern"];

const PUBLISH: &str = r#"
local draft = tools.workspace_read({app="notes"})
draft.files = tools.app_guide({}).example.files
tools.app_publish(tools.workspace_save(draft).revision)
return true
"#;

impl Chat {
    fn new() -> Self {
        let f = Fixture::with(QUIET);
        let mut team = vec![f.id()];
        for name in &NAMES[1..] {
            team.push(f.create(name, "Build apps").id);
        }
        let _: bool = script(&f, "greet", PUBLISH);
        Self {
            _tracker: None,
            f,
            app: AppId::try_from("notes".to_owned()).unwrap(),
            team,
        }
    }

    fn act(&self, action: AppAction) -> anyhow::Result<()> {
        block_on_io(self.f.agents.act(Act::App(action))).map(drop)
    }

    fn say(&self, text: &str) -> anyhow::Result<()> {
        self.act(AppAction::Say {
            app: self.app.clone(),
            text: text.to_owned().try_into().unwrap(),
        })
    }

    fn shown(&self) -> AppChat {
        block_on_io(self.f.agents.overview()).chats.remove(0)
    }

    /// What was said, with who said it.
    fn lines(&self) -> Vec<String> {
        self.shown().messages.iter().map(line).collect()
    }

    fn working(&self) -> Option<(String, AgentId)> {
        let seats = self.f.host.conversation.seats.lock().unwrap();
        seats.working().map(|(run, seat)| (run.clone(), seat.agent))
    }

    fn end(&self, completion: Completion) {
        let (run, _) = self.working().expect("somebody answers");
        let mut seats = self.f.host.conversation.seats.lock().unwrap();
        seats.end(&run, completion);
    }

    fn answer(&self, text: &str) {
        self.end(Completion::Done { text: text.into() });
        self.f.tick();
    }

    fn pause(&self, who: usize, control: DeliveryControl) {
        let act = AgentAction::Delivery(control).for_agent(self.team[who]);
        block_on_io(self.f.agents.act(act)).unwrap();
    }
}

fn line(message: &Message) -> String {
    match &message.said {
        Said::Person { text } => format!("person: {text}"),
        Said::Agent { name, text, .. } => format!("{name}: {text}"),
        Said::App { text } => format!("app: {text}"),
        Said::Heiko { text } => format!("heiko: {text}"),
        Said::Changed { name, how, .. } => {
            format!("{} {how:?}", name.as_deref().unwrap_or("person"))
        }
    }
}

/// The words that one turn brought, without the heading.
fn words(turn: &Turn) -> Vec<Value> {
    turn.input
        .text
        .lines()
        .filter_map(|line| line.split_once(" {"))
        .filter_map(|(_, json)| serde_json::from_str(&format!("{{{json}")).ok())
        .collect()
}

fn texts(turn: &Turn) -> Vec<String> {
    words(turn)
        .iter()
        .map(|word| word["text"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn the_agents_a_message_mentions_answer_in_order_and_read_each_other() {
    let chat = Chat::new();
    chat.say("@atlas count them, then @fern check").unwrap();
    chat.f.tick();
    assert_eq!(chat.working().unwrap().1, chat.team[1]);
    let shown = chat.shown();
    let waiting: Vec<_> = shown.turns.iter().map(|turn| turn.agent).collect();
    assert_eq!(waiting, [chat.team[1], chat.team[2]]);
    assert!(shown.turns[0].steps.is_some());
    assert!(shown.turns[1].steps.is_none());
    let atlas = block_on_io(chat.f.agents.overview());
    assert_eq!(atlas.agent("atlas").unwrap().status, Status::Working);

    chat.answer("There are 3");
    assert_eq!(chat.working().unwrap().1, chat.team[2]);
    chat.answer("3 is right");
    assert!(chat.working().is_none());
    assert_eq!(
        chat.lines(),
        [
            "greet Made",
            "person: @atlas count them, then @fern check",
            "atlas: There are 3",
            "fern: 3 is right",
        ]
    );
    let turns = chat.f.turns();
    assert_eq!(
        words(&turns[1]),
        [
            json!({"by":"heiko", "text":"greet made this app"}),
            json!({"by":"person", "text":"@atlas count them, then @fern check"}),
            json!({"by":"agent", "name":"atlas", "text":"There are 3"}),
        ]
    );
    // The answer leads to the event it belongs to.
    let Said::Agent { steps, .. } = &chat.shown().messages[2].said else {
        panic!("an answer");
    };
    let steps = steps.as_ref().unwrap();
    assert_eq!(&*steps.run.0, turns[0].run);
    assert_eq!(steps.event, turns[0].input.card.events[0].id);
}

#[test]
fn without_a_mention_the_last_agent_goes_on_and_hears_only_what_is_new() {
    let chat = Chat::new();
    assert_eq!(chat.shown().answers, Some(chat.team[0]));
    chat.say("hi").unwrap();
    chat.f.tick();
    assert_eq!(chat.working().unwrap().1, chat.team[0]);
    chat.answer("hello");
    chat.say("@fern you too").unwrap();
    chat.f.tick();
    assert_eq!(chat.shown().answers, Some(chat.team[2]));
    chat.answer("hey");
    chat.say("and again").unwrap();
    chat.f.tick();
    assert_eq!(chat.working().unwrap().1, chat.team[2]);
    let turns = chat.f.turns();
    assert_eq!(texts(&turns[2]), ["and again"]);
    assert_eq!(turns[1].run, turns[2].run);
}

#[test]
fn a_message_during_an_answer_waits_for_it_and_no_second_turn_starts() {
    let chat = Chat::new();
    chat.say("@atlas first").unwrap();
    chat.f.tick();
    chat.say("second").unwrap();
    chat.say("third").unwrap();
    chat.f.tick();
    assert_eq!(chat.f.turns().len(), 1);
    assert_eq!(chat.shown().turns.len(), 2);
    chat.answer("one");
    let turns = chat.f.turns();
    assert_eq!(texts(&turns[1]), ["second", "third"]);
    chat.answer("two");
    assert!(chat.working().is_none());
    assert!(chat.shown().turns.is_empty());
}

#[test]
fn agents_that_call_each_other_stop_at_the_limit_until_the_person_writes() {
    let chat = Chat::new();
    chat.say("@atlas start").unwrap();
    chat.f.tick();
    for _ in 0..=Hop::LIMIT {
        let (_, agent) = chat.working().expect("the chain goes on");
        let other = if agent == chat.team[1] {
            "fern"
        } else {
            "atlas"
        };
        chat.answer(&format!("@{other} your turn"));
    }
    assert!(chat.working().is_none());
    let last = chat.lines().pop().unwrap();
    assert!(last.starts_with("heiko: The agents called each other 8 times"));
    let hops: Vec<_> = chat.f.turns().iter().map(|t| t.actor.via).collect();
    assert_eq!(hops[0], None);
    assert_eq!(hops.len(), 1 + usize::from(Hop::LIMIT));
    chat.say("@fern go on").unwrap();
    chat.f.tick();
    assert_eq!(chat.f.turns().last().unwrap().actor.via, None);
}

#[test]
fn an_agent_that_cannot_answer_says_why_and_the_next_one_answers() {
    let chat = Chat::new();
    chat.pause(1, DeliveryControl::Pause);
    chat.say("@atlas and @fern").unwrap();
    chat.f.tick();
    assert_eq!(chat.working().unwrap().1, chat.team[2]);
    assert_eq!(
        chat.lines().last().unwrap(),
        "heiko: atlas did not answer: it is paused."
    );
    chat.end(Completion::Failed {
        error: "no network".into(),
        partial: Some("I found @atlas".into()),
    });
    chat.f.tick();
    // Half an answer calls nobody.
    assert!(chat.working().is_none());
    let lines = chat.lines();
    assert_eq!(lines[lines.len() - 2], "fern: I found @atlas");
    assert_eq!(
        lines.last().unwrap(),
        "heiko: fern could not finish: no network"
    );
    // What it missed is still there when it is called again.
    chat.pause(1, DeliveryControl::Resume);
    chat.say("@atlas now").unwrap();
    chat.f.tick();
    let turns = chat.f.turns();
    assert_eq!(
        texts(turns.last().unwrap()),
        [
            "greet made this app",
            "@atlas and @fern",
            "I found @atlas",
            "@atlas now"
        ]
    );
}

#[test]
fn an_agent_over_its_daily_limit_does_not_answer() {
    let chat = Chat::new();
    let cap = Settings::default().daily_cap;
    chat.f.host.charge(chat.team[0], MONDAY_EIGHT, cap);
    chat.say("hi").unwrap();
    chat.f.tick();
    assert!(chat.working().is_none());
    assert_eq!(
        chat.lines().last().unwrap(),
        "heiko: greet did not answer: it used its tokens for today."
    );
}

#[test]
fn an_answer_that_heiko_cut_off_goes_on_once() {
    let chat = Chat::new();
    chat.say("@atlas look").unwrap();
    chat.f.tick();
    chat.end(Completion::Interrupted {});
    chat.f.tick();
    let turns = chat.f.turns();
    assert_eq!(turns.len(), 2);
    assert!(turns[1].input.text.contains("heiko closed while you were"));
    assert!(texts(&turns[1]).is_empty());
    assert_eq!(
        turns[0].input.card.events[0].id,
        turns[1].input.card.events[0].id
    );
    chat.end(Completion::Interrupted {});
    chat.f.tick();
    assert!(chat.working().is_none());
    assert!(
        chat.lines()
            .pop()
            .unwrap()
            .starts_with("heiko: heiko closed")
    );
}

#[test]
fn a_closed_session_is_replaced_and_the_new_one_hears_the_whole_chat() {
    let chat = Chat::new();
    chat.say("@atlas one").unwrap();
    chat.f.tick();
    chat.answer("1");
    {
        let mut seats = chat.f.host.conversation.seats.lock().unwrap();
        seats
            .by_run
            .values_mut()
            .for_each(|seat| seat.closed = true);
    }
    chat.say("two").unwrap();
    chat.f.tick();
    let turns = chat.f.turns();
    assert_ne!(turns[0].run, turns[1].run);
    assert_eq!(
        texts(&turns[1]),
        ["greet made this app", "@atlas one", "two"]
    );
    // The steps of the first answer are still in the chat.
    let sessions = chat.shown().sessions;
    for turn in &turns {
        assert!(sessions.iter().any(|run| *run.0 == *turn.run));
    }
}

#[test]
fn what_a_session_says_after_its_answer_follows_in_the_chat() {
    let chat = Chat::new();
    chat.say("@atlas build it").unwrap();
    chat.f.tick();
    chat.answer("It builds");
    let run = chat.f.turns()[0].run.clone();
    chat.f.host.conversation.seats.lock().unwrap().end(
        &run,
        Completion::Done {
            text: "It passed".into(),
        },
    );
    for _ in 0..10 {
        chat.f.clock.advance(1);
        chat.f.tick();
    }
    let lines = chat.lines();
    assert_eq!(
        lines[lines.len() - 2..],
        ["atlas: It builds", "atlas: It passed"]
    );
}

#[test]
fn nobody_answers_when_the_last_agent_is_gone_and_the_words_stay_in_the_box() {
    let chat = Chat::new();
    chat.say("@nobody hi").unwrap();
    chat.f.tick();
    assert_eq!(chat.working().unwrap().1, chat.team[0]);
    chat.answer("hi");
    let unknown = AppAction::Say {
        app: AppId::try_from("sales".to_owned()).unwrap(),
        text: "hi".to_owned().try_into().unwrap(),
    };
    assert!(chat.act(unknown).is_err());
}

#[test]
fn the_chat_keeps_what_the_person_has_seen() {
    let chat = Chat::new();
    assert!(!chat.shown().unseen().next().is_some());
    chat.say("hi").unwrap();
    chat.f.tick();
    assert!(!chat.shown().unseen().next().is_some());
    chat.answer("hello");
    let shown = chat.shown();
    assert!(shown.unseen().next().is_some());
    let (app, number) = (chat.app.clone(), shown.last());
    chat.act(AppAction::Seen { app, number }).unwrap();
    assert!(!chat.shown().unseen().next().is_some());
    // An older window cannot bring the mark back.
    let app = chat.app.clone();
    chat.act(AppAction::Seen { app, number: 1 }).unwrap();
    assert_eq!(chat.shown().seen, number);
}

#[test]
fn a_change_of_the_program_shows_in_the_chat_with_who_did_it() {
    let chat = Chat::new();
    let _: bool = script(
        &chat.f,
        "atlas",
        r#"
local draft = tools.workspace_read({app="notes"})
draft.files["app.luau"] = draft.files["app.luau"]:gsub("Notes", "Calls")
tools.app_publish(tools.workspace_save(draft).revision)
return true
"#,
    );
    chat.act(AppAction::Undo(chat.f.app().target)).unwrap();
    assert_eq!(
        chat.lines(),
        ["greet Made", "atlas Changed", "person Undone"]
    );
    let Said::Changed { editor, how, .. } = &chat.shown().messages[2].said
    else {
        panic!("a change");
    };
    assert_eq!((editor, how), (&Editor::Person, &Edit::Undone));
    let read: Value =
        script(&chat.f, "fern", r#"return tools.app_chat({app="notes"})"#);
    assert_eq!(read[1]["text"], "atlas published a new version");
    assert_eq!(read[1]["number"], 2);
}

const ACTIONS: &str = r#"
local ui = require("heiko").ui
local buttons = {
    {"Note", {effect="notify", text="Two are late"}},
    {"Ask", {effect="say", agent="atlas", text="Look at it"}},
    {"Give", {effect="handoff", to="atlas", key="late", brief={title="Call them"}}},
    {"Hire", {effect="create_agent", name="eve", purpose="Call people"}},
    {"Sync", {effect="mcp_call", tool="mcp__crm__sync", args={}}},
}
return {
    init = function() return {pressed = 0} end,
    update = function(data, action)
        return {pressed = data.pressed + 1}, {buttons[tonumber(action)][2]}
    end,
    view = function()
        local pieces = {}
        for at, button in buttons do
            pieces[at] = ui.button(button[1], tostring(at), {})
        end
        return {title="Tools", pages={{title="All", body=ui.stack(pieces)}}}
    end,
}
"#;

const ACTIONS_TEST: &str = r#"
local t = require("heiko").test
local app = require("app")
t.case("starts at zero", function() t.equal(app.init().pressed, 0) end)
"#;

fn press(f: &Fixture, button: u16) -> heiko_agents::apps::Submit {
    heiko_agents::apps::Submit {
        target: f.app().target,
        page: 1.try_into().unwrap(),
        button: button.try_into().unwrap(),
        fields: Default::default(),
    }
}

fn pressed(f: &Fixture) -> Value {
    let read: Value =
        script(f, "fern", r#"return tools.app_read({app="tools"})"#);
    read["data"]["pressed"].clone()
}

fn with_actions() -> Chat {
    let f = Fixture::with(QUIET);
    let tracker = common::issue_tracker(f._home.path());
    assert!(f.host.tracker.set(tracker.tracker()).is_ok());
    let mut team = vec![f.id()];
    for name in &NAMES[1..] {
        team.push(f.create(name, "Build apps").id);
    }
    let code = format!(
        "local draft = tools.workspace_read({{app=\"tools\"}})\n\
         draft.files = {{[\"app.luau\"] = {}, [\"tests/app.luau\"] = {}}}\n\
         tools.app_publish(tools.workspace_save(draft).revision)\nreturn true",
        json!(ACTIONS),
        json!(ACTIONS_TEST),
    );
    let _: bool = script(&f, "greet", &code);
    Chat {
        _tracker: Some(tracker),
        f,
        app: AppId::try_from("tools".to_owned()).unwrap(),
        team,
    }
}

#[test]
fn an_app_acts_in_its_own_name() {
    let chat = with_actions();
    let f = &chat.f;
    chat.act(AppAction::Submit(press(f, 1))).unwrap();
    assert_eq!(chat.lines().last().unwrap(), "app: Two are late");
    assert!(f.agent().notices.is_empty());
    assert_eq!(chat.shown().unseen().count(), 1);

    chat.act(AppAction::Submit(press(f, 2))).unwrap();
    let said = f.host.conversation.messages.lock().unwrap()[0].2.clone();
    assert!(said.starts_with("From the app Tools (tools):"), "{said}");

    chat.act(AppAction::Submit(press(f, 3))).unwrap();
    f.tick();
    f.clock.advance(30);
    f.tick();
    let offer: Value =
        serde_json::from_str(&heard(&f.turns()[0])[0].1).unwrap();
    assert_eq!(offer["request"], json!({"sender":"tools", "key":"late"}));
    assert_eq!(offer["app"], "tools");
    let overview = block_on_io(f.agents.overview());
    let given = &overview.handoffs[0];
    assert_eq!(given.sender, Sender::App(chat.app.clone()));
    assert_eq!(overview.sender(&given.sender), Some("Tools"));
    let reply = json!({"request": offer["request"], "summary": "Called both"});
    call_as(f, "atlas", "agent_reply", reply).unwrap();
    assert_eq!(
        chat.lines().last().unwrap(),
        "atlas: **Call them**\n\nCalled both"
    );
}

#[test]
fn an_agent_cannot_press_what_only_the_person_may_do() {
    let chat = with_actions();
    let f = &chat.f;
    let press_by = |button: u16| {
        let args = json!({
            "target": f.app().target, "page": 1, "button": button,
        });
        call_as(f, "atlas", "app_press", args)
    };
    let refused = press_by(4).err().unwrap();
    assert!(refused.contains("Only the person can press"), "{refused}");
    assert_eq!(pressed(f), 0);
    assert!(f.agents.identity("eve").is_err());
    // A message that an agent's press sends goes on with its chain.
    press_by(2).unwrap();
    assert!(f.host.conversation.messages.lock().unwrap().is_empty());
    f.tick();
    f.clock.advance(30);
    f.tick();
    let turn = f.turns().pop().unwrap();
    assert_eq!(turn.actor.id, chat.team[1]);
    assert_eq!(turn.actor.via, Some(Hop::FIRST));

    chat.act(AppAction::Submit(press(f, 4))).unwrap();
    assert!(f.agents.identity("eve").is_ok());
}

#[test]
fn an_app_uses_a_server_only_after_the_person_allows_it() {
    let chat = with_actions();
    let f = &chat.f;
    *f.host.mcp_servers.lock().unwrap() =
        Some(["crm".to_owned(), "crm-old".to_owned()].into());
    f.host.answer("mcp__crm__sync", Ok(json!("done")));
    let sync = || chat.act(AppAction::Submit(press(f, 5)));
    let refused = format!("{:#}", sync().unwrap_err());
    assert!(refused.contains("may not use crm yet"), "{refused}");
    assert_eq!(pressed(f), 0);
    assert!(f.host.called.lock().unwrap().is_empty());
    assert_eq!(f.app().servers, BTreeMap::from([("crm".into(), false)]));

    let allow = |allow| {
        let (app, server) = (chat.app.clone(), "crm".to_owned());
        chat.act(AppAction::Server { app, server, allow }).unwrap();
    };
    allow(Some(true));
    sync().unwrap();
    assert_eq!(pressed(f), 1);
    let called = f.host.called.lock().unwrap().clone();
    assert_eq!(called[0].0, Sender::App(chat.app.clone()));

    // A new program keeps what the person allowed.
    let _: bool = script(
        f,
        "fern",
        r#"
local draft = tools.workspace_read({app="tools"})
draft.files["app.luau"] = draft.files["app.luau"]:gsub("Sync", "Sync now")
tools.app_publish(tools.workspace_save(draft).revision)
return true
"#,
    );
    assert_eq!(f.app().servers, BTreeMap::from([("crm".into(), true)]));
    allow(None);
    assert!(f.app().servers.is_empty());
    assert!(sync().is_err());
}

/// Any order of messages, answers, restarts and lost replies. Each session
/// hears every word of the others once and in order, one agent answers at a
/// time, and every call ends with an answer or a line that says why not.
#[hegel::test(test_cases = 60)]
fn every_word_reaches_each_session_once_and_in_order(tc: hegel::TestCase) {
    use hegel::generators::{self as gs, Generator as _};

    #[derive(Clone, Debug)]
    enum Op {
        Say(Vec<usize>),
        Tick,
        Answer(Vec<usize>),
        Fail,
        CutOff,
        /// The host accepts the next turn, and heiko does not hear it.
        LoseReply,
        Refuse(bool),
        Pause(usize, bool),
        Close,
        Restart,
    }

    let who = || gs::integers::<usize>().max_value(NAMES.len() - 1);
    let some = || gs::vecs(who()).max_size(2);
    let ops = tc.draw(
        gs::vecs(hegel::one_of![
            some().map(Op::Say),
            some().map(Op::Say),
            gs::just(Op::Tick),
            gs::just(Op::Tick),
            gs::just(Op::Tick),
            some().map(Op::Answer),
            some().map(Op::Answer),
            gs::just(Op::Fail),
            gs::just(Op::CutOff),
            gs::just(Op::LoseReply),
            gs::booleans().map(Op::Refuse),
            hegel::tuples!(who(), gs::booleans())
                .map(|(who, pause)| Op::Pause(who, pause)),
            gs::just(Op::Close),
            gs::just(Op::Restart),
        ])
        .min_size(8)
        .max_size(40)
        .print_as_debug(),
    );
    let mut chat = Chat::new();
    let mut count = 0;
    let mut text = |called: &[usize]| {
        count += 1;
        let names: String = called
            .iter()
            .map(|who| format!(" @{}", NAMES[*who]))
            .collect();
        format!("w{count}{names}")
    };
    let conversation = chat.f.host.conversation.clone();
    for op in ops {
        tc.note(&format!("{op:?}"));
        match op {
            Op::Say(called) => chat.say(&text(&called)).unwrap(),
            Op::Tick => chat.f.tick(),
            Op::Answer(called) => {
                if chat.working().is_some() {
                    let text = text(&called);
                    chat.end(Completion::Done { text });
                }
            }
            Op::Fail => {
                if chat.working().is_some() {
                    chat.end(Completion::Failed {
                        error: "broken".into(),
                        partial: Some(text(&[])),
                    });
                }
            }
            Op::CutOff => {
                if chat.working().is_some() {
                    chat.end(Completion::Interrupted {});
                }
            }
            Op::LoseReply => {
                conversation.lose_reply.store(true, Ordering::SeqCst);
            }
            Op::Refuse(refuse) => {
                conversation.refuse.store(refuse, Ordering::SeqCst);
            }
            Op::Pause(who, pause) => chat.pause(
                who,
                if pause {
                    DeliveryControl::Pause
                } else {
                    DeliveryControl::Resume
                },
            ),
            Op::Close => {
                let mut seats = conversation.seats.lock().unwrap();
                seats
                    .by_run
                    .values_mut()
                    .filter(|seat| seat.ended.is_some())
                    .for_each(|seat| seat.closed = true);
            }
            Op::Restart => chat.f.agents = chat.f.restarted(),
        }
        let seats = conversation.seats.lock().unwrap();
        let working = seats.by_run.values().filter(|seat| seat.ended.is_none());
        assert!(working.count() <= 1);
    }
    // Everything heals, and the chat runs to its end.
    conversation.refuse.store(false, Ordering::SeqCst);
    conversation.lose_reply.store(false, Ordering::SeqCst);
    for _ in 0..80 {
        if chat.working().is_some() {
            chat.end(Completion::Done { text: text(&[]) });
        }
        chat.f.clock.advance(31);
        chat.f.tick();
        if chat.working().is_none() && chat.shown().turns.is_empty() {
            break;
        }
    }
    let shown = chat.shown();
    assert!(chat.working().is_none());
    assert!(shown.turns.is_empty(), "{:?}", shown.turns);
    let numbers: Vec<_> = shown.messages.iter().map(|m| m.number).collect();
    assert_eq!(numbers, (1..=shown.last()).collect::<Vec<_>>());

    // What each session heard is a prefix of what the others said.
    let mut sessions: BTreeMap<_, (AgentId, Vec<String>)> = BTreeMap::new();
    for turn in chat.f.turns() {
        assert!(!words(&turn).is_empty() || turn.input.text.contains("closed"));
        let session = sessions
            .entry(turn.run.clone())
            .or_insert_with(|| (turn.actor.id, Vec::new()));
        session.1.extend(texts(&turn));
    }
    let said_by_others = |agent: AgentId| {
        shown
            .messages
            .iter()
            .filter_map(move |message| match &message.said {
                Said::Person { text } => Some(text.clone()),
                Said::Agent {
                    agent: by, text, ..
                } if *by != agent => Some(text.clone()),
                Said::Changed { editor, .. }
                    if editor.agent() != Some(agent) =>
                {
                    Some("greet made this app".to_owned())
                }
                _ => None,
            })
    };
    for (run, (agent, heard)) in sessions {
        let all: Vec<_> = said_by_others(agent).take(heard.len()).collect();
        assert_eq!(heard, all, "{run}");
    }
    // Every agent the person called has a later line: its answer, or why
    // there is none.
    for (at, message) in shown.messages.iter().enumerate() {
        let Said::Person { text } = &message.said else {
            continue;
        };
        for name in NAMES {
            if !text.contains(&format!("@{name}")) {
                continue;
            }
            let after = shown.messages[at..].iter().any(|m| match &m.said {
                Said::Agent { name: by, .. } => by == name,
                Said::Heiko { text } => text.contains(name),
                _ => false,
            });
            assert!(after, "{name} never answered {text}");
        }
    }
}
