//! A real slot filler receives each desktop notice. Its click callback must
//! open the intended page even when the agent has never started a chat.

use std::sync::{Arc, Mutex, mpsc};

use heiko_agent::{
    event::{RunEvent, StopReason},
    tool::RunId,
};
use heiko_agents::{AgentId, Status};
use heiko_ui::notify::Notifier;
use heiko_ui_plugin::{
    notify::{NOTIFY, Notice, Notify},
    slots::Fills,
};
use heiko_ui_state::route::Route;

#[derive(Default)]
struct Opens(Mutex<Vec<Notice>>);

impl Notify for Opens {
    fn show(&self, notice: Notice, opened: Box<dyn FnOnce() + Send>) {
        self.0.lock().unwrap().push(notice);
        opened();
    }
}

struct Desktop {
    slots: Arc<Mutex<Fills>>,
    opens: Arc<Opens>,
    clicks: mpsc::Receiver<Route>,
    notifier: Notifier,
}

impl Desktop {
    fn new() -> Self {
        let slots = Arc::new(Mutex::new(Fills::default()));
        let opens = Arc::new(Opens::default());
        let (clicked, clicks) = mpsc::channel();
        let mut notifier = Notifier::new(Arc::clone(&slots), move |route| {
            clicked.send(route).unwrap()
        });
        notifier.set_focused(false);
        Self {
            slots,
            opens,
            clicks,
            notifier,
        }
    }

    fn enable(&self) {
        let mut slots = self.slots.lock().unwrap();
        slots.filling("opens", &[NOTIFY.name().to_owned()]);
        slots.fill(&NOTIFY, Arc::clone(&self.opens) as Arc<dyn Notify>);
    }
}

/// An agent with these notices, in these states.
fn agent_with(
    id: heiko_agents::AgentId,
    status: heiko_agents::Status,
    notices: Vec<heiko_agents::Notice>,
) -> heiko_agents::Overview {
    heiko_agents::Overview {
        agents: vec![heiko_agents::Agent {
            id,
            name: "triage".into(),
            purpose: String::new(),
            status,
            triggers: Vec::new(),
            versions: Vec::new(),
            used_today: 1_000_000,
            grant: heiko_agents::DailyGrant {
                since: 0,
                tokens: 0,
            },
            queued: 0,
            last: None,
            settings: heiko_agents::Settings {
                model: Some("gpt-6-luna".into()),
                ..heiko_agents::Settings::default()
            },
            chat: None,
            secrets: Default::default(),
            sandbox: None,
            notices,
            scheduled: Vec::new(),
            apps: Vec::new(),
        }],
        ..heiko_agents::Overview::default()
    }
}

/// What waits on the person among `overview`'s agents, as heiko-agents
/// lists it.
fn waits(
    overview: &heiko_agents::Overview,
) -> Vec<(&'static str, heiko_ui_plugin::Waiting)> {
    vec![(heiko_agents::NAME, heiko_agents::alert::waiting(overview))]
}

fn left(id: &str, choices: Option<Vec<String>>) -> heiko_agents::Notice {
    heiko_agents::Notice {
        id: heiko_agents::NoticeId::allocate(),
        at: 0,
        text: format!("notice {id}").try_into().unwrap(),
        kind: choices.map_or(heiko_agents::NoticeKind::Note, |options| {
            heiko_agents::NoticeKind::question(options).unwrap()
        }),
    }
}

fn agent_page(id: AgentId) -> Route {
    Route::Plugin {
        plugin: heiko_agents::NAME.to_owned(),
        page: "agents".into(),
        params: [("agent".to_owned(), id.to_string())].into(),
    }
}

#[test]
fn an_agent_without_a_chat_can_reach_the_person_after_a_rename() {
    let mut desktop = Desktop::new();
    desktop.enable();
    let id = AgentId::allocate();
    let mut overview = agent_with(id, Status::Waiting, Vec::new());
    desktop.notifier.waiting(&waits(&overview));
    overview.agents[0].notices.push(left("timer", None));
    desktop.notifier.waiting(&waits(&overview));
    overview.agents[0].name = "renamed".into();
    desktop.notifier.waiting(&waits(&overview));
    assert_eq!(
        desktop.opens.0.lock().unwrap().as_slice(),
        [Notice {
            title: "triage says".into(),
            body: "notice timer".into()
        }]
    );
    assert_eq!(
        desktop.clicks.try_iter().collect::<Vec<_>>(),
        [agent_page(id)]
    );

    // Reusing the old name and notice id for another agent is independent.
    let other = AgentId::allocate();
    let mut another = agent_with(other, Status::Waiting, Vec::new());
    overview.agents.append(&mut another.agents);
    desktop.notifier.waiting(&waits(&overview));
    overview.agents[1].notices.push(left("timer", None));
    desktop.notifier.waiting(&waits(&overview));
    assert_eq!(
        desktop.clicks.try_iter().collect::<Vec<_>>(),
        [agent_page(other)]
    );
}

#[test]
fn notes_questions_and_cap_notify_once_and_focus_suppresses_the_edge() {
    let mut desktop = Desktop::new();
    desktop.enable();
    let id = AgentId::allocate();
    let notifier = &mut desktop.notifier;
    notifier.waiting(&waits(&agent_with(id, Status::Waiting, Vec::new())));
    let mut overview = agent_with(
        id,
        Status::Waiting,
        vec![left("n1", None), left("n2", Some(vec!["Yes".into()]))],
    );
    notifier.waiting(&waits(&overview));
    notifier.waiting(&waits(&overview));
    overview.agents[0].status = Status::AtCap;
    notifier.set_focused(true);
    notifier.waiting(&waits(&overview));
    notifier.set_focused(false);
    notifier.waiting(&waits(&overview));
    assert_eq!(desktop.opens.0.lock().unwrap().len(), 2);
    overview.agents[0].status = Status::Waiting;
    notifier.waiting(&waits(&overview));
    overview.agents[0].status = Status::AtCap;
    notifier.waiting(&waits(&overview));
    let shown = desktop.opens.0.lock().unwrap();
    let said: Vec<_> = shown
        .iter()
        .map(|notice| (notice.title.as_str(), notice.body.as_str()))
        .collect();
    assert_eq!(
        said,
        [
            ("triage says", "notice n1"),
            ("triage asks you", "notice n2"),
            (
                "triage reached its cap",
                "It reached today's allowance; its events wait for tomorrow or for you"
            ),
        ]
    );
    assert_eq!(
        desktop.clicks.try_iter().collect::<Vec<_>>(),
        vec![agent_page(id); 3]
    );
}

#[test]
fn only_live_visible_failures_go_to_the_active_slot() {
    let mut desktop = Desktop::new();
    let run = RunId("chat".into());
    let event = |stop| RunEvent::RunEnd {
        run: run.clone(),
        stop,
        cost: 0.0,
    };
    let failure = event(StopReason::Error("private model output".into()));
    let visible = |_: &RunId| Some("Fix the tests".to_owned());
    desktop.notifier.event(&failure, visible);
    desktop.enable();
    desktop.notifier.event(&event(StopReason::Stop), visible);
    desktop
        .notifier
        .event(&event(StopReason::Cancelled), visible);
    desktop.notifier.event(&failure, |_| None);
    desktop.notifier.set_focused(true);
    desktop.notifier.event(&failure, visible);
    desktop.notifier.set_focused(false);
    assert!(desktop.clicks.try_recv().is_err());
    desktop.notifier.event(&failure, visible);
    assert_eq!(
        desktop.opens.0.lock().unwrap().as_slice(),
        [Notice {
            title: "Fix the tests failed".into(),
            body: "The session stopped with an error.".into(),
        }]
    );
    assert_eq!(
        desktop.clicks.try_iter().collect::<Vec<_>>(),
        [Route::Run(run)]
    );
}
