//! A window keeps its draft until the exact operation succeeds. An
//! acknowledged operation without a result must be checked before retrying.

use std::marker::PhantomData;

use serde::{Deserialize, Serialize};
use statig::{
    Outcome::{self, Handled, Transition},
    blocking::StateMachine,
    state_machine,
};

use super::{OperationId, PluginActionFinished, canonical_digest};

pub const UNCONFIRMED: &str = "The result is unknown. Check whether the change went through before trying again.";

#[derive(Clone, Copy)]
pub enum Resolution<'a> {
    Applied,
    Rejected(&'a str),
    Unconfirmed,
}

/// Local completion, including a result lost during a full phone resync.
#[derive(Clone, Copy)]
pub struct ActionResult<'a> {
    pub plugin: &'a str,
    pub request: OperationId,
    pub outcome: Resolution<'a>,
}

impl<'a> From<&'a PluginActionFinished> for ActionResult<'a> {
    fn from(done: &'a PluginActionFinished) -> Self {
        Self {
            plugin: &done.plugin,
            request: done.request,
            outcome: done
                .error
                .as_deref()
                .map_or(Resolution::Applied, Resolution::Rejected),
        }
    }
}

impl<'a> ActionResult<'a> {
    pub fn error(self) -> Option<&'a str> {
        match self.outcome {
            Resolution::Applied => None,
            Resolution::Rejected(message) => Some(message),
            Resolution::Unconfirmed => Some(UNCONFIRMED),
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Submission<R: Clone + 'static = ()>(StateMachine<Flow<R>>);

#[derive(Clone, Serialize, Deserialize)]
struct Flow<R>(PhantomData<R>);

impl<R: Clone + 'static> Default for Submission<R> {
    fn default() -> Self {
        Self(StateMachine::default())
    }
}

impl<R> Default for Flow<R> {
    fn default() -> Self {
        Self(PhantomData)
    }
}

#[derive(Default)]
pub enum Reply<R> {
    #[default]
    Unrelated,
    Keep,
    Clear(Option<R>),
}

enum Event<'a, R> {
    Start(&'a str, OperationId, Option<String>),
    Invalid(&'a str),
    Receipt(&'a str, OperationId, R),
    Finish(ActionResult<'a>),
}

#[state_machine(
    initial = "State::editing()",
    state(derive(Clone, Serialize, Deserialize))
)]
impl<R> Flow<R>
where
    R: Clone + 'static,
{
    #[state(superstate = "editable")]
    fn editing() -> Outcome<State<R>> {
        statig::Outcome::Super
    }

    #[state(superstate = "editable")]
    fn rejected(message: &mut String) -> Outcome<State<R>> {
        let _ = message;
        statig::Outcome::Super
    }

    #[state(superstate = "editable")]
    fn unconfirmed() -> Outcome<State<R>> {
        statig::Outcome::Super
    }

    #[superstate]
    fn editable(event: &Event<'_, R>) -> Outcome<State<R>> {
        match event {
            Event::Start(plugin, id, draft) => Transition(State::sending(
                (*plugin).into(),
                *id,
                draft.clone(),
                None,
            )),
            Event::Invalid(message) => {
                Transition(State::rejected((*message).into()))
            }
            _ => Handled,
        }
    }

    #[state]
    fn sending(
        plugin: &mut String,
        request: &mut OperationId,
        draft: &mut Option<String>,
        receipt: &mut Option<R>,
        event: &Event<'_, R>,
        context: &mut Reply<R>,
    ) -> Outcome<State<R>> {
        let _ = draft;
        match event {
            Event::Receipt(name, id, value)
                if *name == plugin && id == request =>
            {
                *context = Reply::Keep;
                receipt.get_or_insert_with(|| value.clone());
                Handled
            }
            Event::Finish(done)
                if done.plugin == plugin && done.request == *request =>
            {
                *context = Reply::Keep;
                match done.outcome {
                    Resolution::Applied => {
                        *context = Reply::Clear(receipt.take());
                        Transition(State::editing())
                    }
                    Resolution::Rejected(reason) => {
                        Transition(State::rejected(reason.into()))
                    }
                    Resolution::Unconfirmed => Transition(State::unconfirmed()),
                }
            }
            _ => Handled,
        }
    }
}

impl<R: Clone + 'static> Submission<R> {
    fn apply(&mut self, event: Event<'_, R>) -> Reply<R> {
        let mut reply = Reply::Unrelated;
        self.0.handle_with_context(&event, &mut reply);
        reply
    }

    pub fn pending(&self) -> bool {
        matches!(self.0.state(), State::Sending { .. })
    }

    pub fn error(&self) -> Option<&str> {
        match self.0.state() {
            State::Rejected { message } => Some(message),
            State::Unconfirmed {} => Some(UNCONFIRMED),
            _ => None,
        }
    }

    pub fn begin<A>(
        &mut self,
        plugin: &str,
        action: Result<A, String>,
        draft: impl Serialize,
    ) -> Option<(OperationId, A)> {
        if self.pending() {
            return None;
        }
        match action {
            Ok(action) => {
                let id = OperationId::new();
                self.apply(Event::Start(
                    plugin,
                    id,
                    Some(canonical_digest(draft)),
                ));
                Some((id, action))
            }
            Err(error) => {
                self.apply(Event::Invalid(&error));
                None
            }
        }
    }

    pub fn receive(&mut self, plugin: &str, id: OperationId, value: R) -> bool {
        matches!(self.apply(Event::Receipt(plugin, id, value)), Reply::Keep)
    }

    pub fn finish<T: Serialize>(
        &mut self,
        done: &ActionResult<'_>,
        current: impl FnOnce() -> T,
    ) -> Reply<R> {
        let State::Sending { draft, .. } = self.0.state() else {
            return Reply::Unrelated;
        };
        let sent = draft.clone();
        let reply = self.apply(Event::Finish(*done));
        if matches!(reply, Reply::Clear(_))
            && sent.is_some_and(|d| d != canonical_digest(current()))
        {
            Reply::Keep
        } else {
            reply
        }
    }
}

impl Submission {
    pub fn started(plugin: &str, id: OperationId) -> Self {
        let mut save = Self::default();
        save.apply(Event::Start(plugin, id, None));
        save
    }

    pub fn failed(error: &str) -> Self {
        let mut save = Self::default();
        save.apply(Event::Invalid(error));
        save
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_matching_receipt_can_release_an_unchanged_draft() {
        let mut save = Submission::<u32>::default();
        let (request, _) = save.begin("team", Ok(()), "first").unwrap();
        assert!(save.begin("team", Ok(()), "again").is_none());
        assert!(!save.receive("other", request, 1));
        assert!(save.receive("team", request, 2));
        let mut save: Submission<u32> =
            serde_json::from_value(serde_json::to_value(save).unwrap())
                .unwrap();
        assert!(save.receive("team", request, 3));
        let done = ActionResult {
            plugin: "team",
            request,
            outcome: Resolution::Applied,
        };
        assert!(matches!(
            save.finish(
                &ActionResult {
                    plugin: "other",
                    ..done
                },
                || "first"
            ),
            Reply::Unrelated
        ));
        assert!(save.pending());
        let mut edited = save.clone();
        assert!(matches!(edited.finish(&done, || "next"), Reply::Keep));
        assert!(!edited.pending());
        assert!(matches!(
            save.finish(&done, || "first"),
            Reply::Clear(Some(2))
        ));
    }

    #[test]
    fn a_lost_or_rejected_result_releases_only_the_matching_request_for_review()
    {
        let mut save = Submission::<()>::default();
        let (request, _) = save.begin("team", Ok(()), "draft").unwrap();
        let lost = ActionResult {
            plugin: "team",
            request,
            outcome: Resolution::Unconfirmed,
        };
        assert!(matches!(save.finish(&lost, || "draft"), Reply::Keep));
        assert!(!save.pending());
        assert_eq!(save.error(), Some(UNCONFIRMED));
        let (retry, _) = save.begin("team", Ok(()), "draft").unwrap();
        assert_ne!(request, retry);
        assert!(matches!(
            save.finish(
                &ActionResult {
                    outcome: Resolution::Applied,
                    ..lost
                },
                || "draft"
            ),
            Reply::Unrelated
        ));
        assert!(save.pending());
        assert!(matches!(
            save.finish(
                &ActionResult {
                    request: retry,
                    outcome: Resolution::Rejected("edit"),
                    ..lost
                },
                || "draft"
            ),
            Reply::Keep
        ));
        assert_eq!(save.error(), Some("edit"));
    }
}
