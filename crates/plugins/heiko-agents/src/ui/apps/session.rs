//! Per-window app navigation. Only an in-flight action owns a receipt.
//! A reply may arrive after the person has moved to a different app.

use heiko_ui_plugin::client_surface::{
    ActionResult,
    ClientActionHost,
    OperationId,
    SaveDocument,
    submission::{Reply, Submission},
};
use serde::{Deserialize, Serialize};
use statig::{
    Outcome::{self, Handled, Super, Transition},
    blocking::StateMachine,
    state_machine,
};

use crate::{
    Act,
    AgentAction,
    AgentId,
    NAME,
    apps::{AppId, Export, Label, Sheet, Submit, Target, ViewVersion},
};

pub(super) type Session = StateMachine<Panel>;

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Panel;

/// Hold fingerprints only. The shell owns the actual text.
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Draft {
    pub field: String,
    pub fingerprint: String,
    pub keep: bool,
}

pub(super) enum Event<'a> {
    Invalid(&'static str),
    Select(&'a Label),
    Press(AgentId, Submit, Vec<Draft>),
    Export(AgentId, Export),
    Table(OperationId, &'a serde_json::Value),
    AskToRestore(ViewVersion),
    Cancel,
    Restore(AgentId, Target),
    Finished(&'a ActionResult<'a>),
}

#[derive(Default)]
pub(super) enum Effect {
    #[default]
    None,
    Select(Label),
    Send(OperationId, Act),
    Clear(Vec<Draft>),
    Save(SaveDocument),
}

/// The app decides what a success releases. The shared submission owns the
/// request, its failure and the ability to recover after a lost reply.
#[derive(Clone, Serialize, Deserialize)]
pub(super) enum Release {
    Fields(Vec<Draft>),
    Export(AppId),
}

type Save = Submission<Release>;

fn send(effect: &mut Effect, act: Act, release: Release) -> Outcome<State> {
    let request = OperationId::new();
    *effect = Effect::Send(request, act);
    Transition(State::form(Save::tracking(NAME, request, Some(release))))
}

#[state_machine(
    initial = "State::form(Save::default())",
    state(derive(Serialize, Deserialize)),
    visibility = "pub(super)"
)]
impl Panel {
    #[state(superstate = "receiving")]
    fn form(
        save: &mut Save,
        event: &Event<'_>,
        context: &mut Effect,
    ) -> Outcome<State> {
        match event {
            _ if save.pending() => Super,
            Event::Select(page) => {
                *context = Effect::Select((*page).clone());
                Handled
            }
            Event::Invalid(reason) if save.request().is_none() => {
                Transition(State::form(Save::failed(reason)))
            }
            Event::Press(agent, submit, drafts) => send(
                context,
                AgentAction::SubmitApp(submit.clone()).for_agent(*agent),
                Release::Fields(drafts.clone()),
            ),
            Event::Export(agent, export) => send(
                context,
                AgentAction::ExportApp(export.clone()).for_agent(*agent),
                Release::Export(export.target.app.clone()),
            ),
            Event::AskToRestore(version) => {
                Transition(State::confirming(*version, std::mem::take(save)))
            }
            _ => Super,
        }
    }

    #[state(superstate = "receiving")]
    fn confirming(
        version: &mut ViewVersion,
        save: &mut Save,
        event: &Event<'_>,
        context: &mut Effect,
    ) -> Outcome<State> {
        match event {
            Event::Cancel => Transition(State::form(std::mem::take(save))),
            Event::Restore(agent, target) if target.version == *version => {
                send(
                    context,
                    AgentAction::RevertApp(target.clone()).for_agent(*agent),
                    Release::Fields(Vec::new()),
                )
            }
            Event::Restore(..) if save.request().is_none() => {
                Transition(State::form(Save::failed(
                    "This app changed. Review it again before restoring.",
                )))
            }
            Event::Restore(..) => Transition(State::form(std::mem::take(save))),
            _ => Super,
        }
    }

    // Changing tabs or opening a confirmation never supersedes a send.
    #[superstate]
    fn receiving(
        save: &mut Save,
        event: &Event<'_>,
        context: &mut Effect,
    ) -> Outcome<State> {
        match event {
            Event::Finished(done) => {
                match save.finish(done, || ()) {
                    Reply::Clear(Some(Release::Fields(drafts))) => {
                        *context = Effect::Clear(drafts)
                    }
                    Reply::Clear(Some(Release::Export(_))) => {
                        *save = Save::failed(
                            "The export did not arrive. Try again.",
                        );
                    }
                    _ => {}
                }
                Handled
            }
            Event::Table(request, raw) => {
                let Some(Release::Export(app)) = save.receipt(*request) else {
                    return Handled;
                };
                let Ok(table) = Sheet::deserialize(*raw) else {
                    return Transition(State::form(Save::failed(
                        "The export is not a valid table.",
                    )));
                };
                let local = OperationId::new();
                *context = Effect::Save(SaveDocument {
                    plugin: NAME,
                    request: local,
                    file_name: format!("{}.csv", app.as_str()),
                    contents: table.csv(),
                });
                Transition(State::form(Save::tracking(NAME, local, None)))
            }
            _ => Handled,
        }
    }
}

impl State {
    pub(super) fn submission(&self) -> &Save {
        match self {
            State::Form { save } | State::Confirming { save, .. } => save,
        }
    }

    fn request(&self) -> Option<OperationId> {
        self.submission().request()
    }
}

/// Keep a reverse lookup only while this session can consume the receipt.
/// Opening a local dialog replaces the export's network request.
pub(super) fn step(
    host: &mut dyn ClientActionHost,
    key: &str,
    session: &mut Session,
    event: Event<'_>,
) -> Effect {
    let old = session.state().request();
    let mut effect = Effect::None;
    session.handle_with_context(&event, &mut effect);
    let next = session.state().request();
    if next != old {
        if let Some(request) = old {
            host.local_ui_remove(NAME, &request.to_string());
        }
        if let Some(request) = next {
            host.save_local_ui(NAME, &request.to_string(), &key);
        }
    }
    host.save_local_ui(NAME, key, session);
    effect
}

#[test]
fn resync_during_a_local_file_dialog_keeps_waiting_for_its_own_result() {
    use heiko_ui_plugin::client_surface::submission::Resolution;
    let mut session = Session::default();
    let mut effect = Effect::None;
    let export: Export = serde_json::from_value(serde_json::json!({
        "target":{"app":"stock","version":"0199b283-f06a-722b-8c75-476700ee0200"},
        "page":1,"download":1
    })).unwrap();
    let version = export.target.version;
    session.handle_with_context(
        &Event::Export(AgentId::allocate(), export),
        &mut effect,
    );
    let Effect::Send(remote, _) = effect else {
        panic!("missing export request")
    };
    session.handle_with_context(
        &Event::Finished(&ActionResult {
            plugin: NAME,
            request: remote,
            outcome: Resolution::Unconfirmed,
        }),
        &mut Effect::None,
    );
    assert_eq!(session.state().request(), Some(remote));
    let mut session: Session =
        serde_json::from_value(serde_json::to_value(session).unwrap()).unwrap();
    let other = Label::try_from("Orders".to_string()).unwrap();
    session.handle_with_context(&Event::Select(&other), &mut effect);
    assert!(matches!(effect, Effect::Select(ref title) if title == &other));
    assert_eq!(session.state().request(), Some(remote));
    session.handle_with_context(&Event::AskToRestore(version), &mut effect);
    assert_eq!(session.state().request(), Some(remote));
    let table = serde_json::json!({"columns":["Item"],"rows":[["Pen"]]});
    session.handle_with_context(&Event::Table(remote, &table), &mut effect);
    let Effect::Save(dialog) = effect else {
        panic!("missing save dialog")
    };
    let mut finish = |request, outcome| {
        session.handle_with_context(
            &Event::Finished(&ActionResult {
                plugin: NAME,
                request,
                outcome,
            }),
            &mut Effect::None,
        );
        session.state().request() == Some(dialog.request)
    };
    assert!(finish(remote, Resolution::Unconfirmed));
    assert!(!finish(dialog.request, Resolution::Applied));
    assert!(
        matches!(session.state(), State::Form {save} if save.request().is_none() && save.error().is_none())
    );
}
