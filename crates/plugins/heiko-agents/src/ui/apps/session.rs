//! Per-window app navigation. Only an in-flight action owns a receipt.
//! A reply may arrive after the person has moved to a different app.

use heiko_ui_plugin::client_surface::{
    ActionResult,
    OperationId,
    SaveDocument,
    submission::Resolution,
};
use serde::{Deserialize, Serialize};
use statig::{
    Outcome::{self, Handled, Super, Transition},
    blocking::StateMachine,
    state_machine,
};

use crate::{
    Act,
    AgentId,
    NAME,
    apps::{AppId, Edition, Export, Label, Sheet, Submit, Target},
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
    AskToRestore(Edition),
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

fn send(effect: &mut Effect, act: Act, drafts: Vec<Draft>) -> Outcome<State> {
    let request = OperationId::new();
    *effect = Effect::Send(request, act);
    Transition(State::sending(request, drafts))
}

#[state_machine(
    initial = "State::ready()",
    state(derive(Serialize, Deserialize)),
    visibility = "pub(super)"
)]
impl Panel {
    #[state(superstate = "editing")]
    fn ready() -> Outcome<State> {
        Super
    }

    #[state(superstate = "editing")]
    fn rejected(message: &mut String) -> Outcome<State> {
        let _ = message;
        Super
    }

    #[state(superstate = "editing")]
    fn unconfirmed() -> Outcome<State> {
        Super
    }

    #[superstate]
    fn editing(
        &mut self,
        event: &Event<'_>,
        context: &mut Effect,
    ) -> Outcome<State> {
        match event {
            Event::Select(page) => {
                *context = Effect::Select((*page).clone());
                Transition(State::ready())
            }
            Event::Invalid(reason) => {
                Transition(State::rejected((*reason).into()))
            }
            Event::Press(agent, submit, drafts) => send(
                context,
                Act::SubmitApp {
                    agent: *agent,
                    submit: submit.clone(),
                },
                drafts.clone(),
            ),
            Event::Export(agent, export) => {
                let request = OperationId::new();
                *context = Effect::Send(
                    request,
                    Act::ExportApp {
                        agent: *agent,
                        export: export.clone(),
                    },
                );
                Transition(State::exporting(request, export.target.app.clone()))
            }
            Event::AskToRestore(version) => {
                Transition(State::confirming(*version))
            }
            _ => Handled,
        }
    }

    #[state]
    fn confirming(
        version: &mut Edition,
        event: &Event<'_>,
        context: &mut Effect,
    ) -> Outcome<State> {
        match event {
            Event::Cancel => Transition(State::ready()),
            Event::Restore(agent, target) if target.version == *version => {
                send(
                    context,
                    Act::RevertApp {
                        agent: *agent,
                        target: target.clone(),
                    },
                    Vec::new(),
                )
            }
            Event::Restore(..) => Transition(State::rejected(
                "This app changed. Review it again before restoring.".into(),
            )),
            _ => Handled,
        }
    }

    /// Only the initiating window can redeem a table. Replace its
    /// network receipt with a fresh, local one for the save picker.
    #[state]
    fn exporting(
        request: &mut OperationId,
        app: &mut AppId,
        event: &Event<'_>,
        context: &mut Effect,
    ) -> Outcome<State> {
        match event {
            Event::Table(id, reply) if id == request => {
                let Ok(table) = Sheet::deserialize(*reply) else {
                    return Transition(State::rejected(
                        "The export is not a valid table.".into(),
                    ));
                };
                let local = OperationId::new();
                *context = Effect::Save(SaveDocument {
                    plugin: NAME,
                    request: local,
                    file_name: format!("{}.csv", app.as_str()),
                    contents: table.csv(),
                });
                Transition(State::sending(local, vec![]))
            }
            Event::Finished(done) if done.request == *request => {
                let error =
                    done.error().map(String::from).unwrap_or_else(|| {
                        "The export did not arrive. Try again.".into()
                    });
                Transition(State::rejected(error))
            }
            _ => Handled,
        }
    }

    #[state]
    fn sending(
        request: &mut OperationId,
        drafts: &mut Vec<Draft>,
        event: &Event<'_>,
        context: &mut Effect,
    ) -> Outcome<State> {
        match event {
            Event::Finished(done) if done.request == *request => {
                match done.outcome {
                    Resolution::Unconfirmed => Transition(State::unconfirmed()),
                    Resolution::Rejected(message) => {
                        Transition(State::rejected(message.into()))
                    }
                    Resolution::Applied => {
                        *context = Effect::Clear(std::mem::take(drafts));
                        Transition(State::ready())
                    }
                }
            }
            _ => Handled,
        }
    }
}
