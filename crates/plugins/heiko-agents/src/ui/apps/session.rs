//! Per-window app navigation. Only the sending state owns a receipt.
//! A reply may arrive after the person has moved to a different app.

use heiko_ui_plugin::client_surface::{OperationId, PluginActionFinished};
use serde::{Deserialize, Serialize};
use statig::{
    Outcome::{self, Handled, Super, Transition},
    blocking::StateMachine,
    state_machine,
};

use crate::{
    Act,
    AgentId,
    apps::{Edition, Label, Submit, Target},
};

pub(super) type Session = StateMachine<Panel>;

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Panel {
    pub page: Option<Label>,
}

/// Hold fingerprints only. The shell owns the actual text.
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Draft {
    pub field: String,
    pub fingerprint: String,
}

pub(super) enum Event<'a> {
    Invalid(&'static str),
    Select(&'a Label),
    Press(AgentId, Submit, Vec<Draft>),
    AskToRestore(Edition),
    Cancel,
    Restore(AgentId, Target),
    Finished(&'a PluginActionFinished),
}

#[derive(Default)]
pub(super) enum Effect {
    #[default]
    None,
    Send(OperationId, Act),
    Clear(Vec<Draft>),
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

    #[superstate]
    fn editing(
        &mut self,
        event: &Event<'_>,
        context: &mut Effect,
    ) -> Outcome<State> {
        match event {
            Event::Select(page) => {
                self.page = Some((*page).clone());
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

    #[state]
    fn sending(
        request: &mut OperationId,
        drafts: &mut Vec<Draft>,
        event: &Event<'_>,
        context: &mut Effect,
    ) -> Outcome<State> {
        match event {
            Event::Finished(done) if done.request == *request => match &done
                .error
            {
                Some(message) => Transition(State::rejected(message.clone())),
                None => {
                    *context = Effect::Clear(std::mem::take(drafts));
                    Transition(State::ready())
                }
            },
            _ => Handled,
        }
    }
}
