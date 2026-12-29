//! One checkout's first input. The session claim fences manual follow-ups.
//! Observing a terminal state twice never republishes its effects.

use heiko_ui_plugin::{
    agents::{
        MessageText,
        work::{
            Brief,
            CheckoutResult,
            Decision,
            Progress,
            Review,
            ReviewId,
            Submission,
        },
    },
    host::RequestId,
};
use serde::{Deserialize, Serialize};
use statig::{
    Outcome::{self, Handled, Transition},
    blocking::StateMachine,
    state_machine,
};

pub(super) type Attempt = StateMachine<Flow>;

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Flow;

pub(super) enum Input<'a> {
    Submit(&'a Submission),
    Finish(&'a CheckoutResult, ReviewId),
    Decide(ReviewId, &'a Decision),
    Resume,
}

enum Effect {
    Saved,
    Answer(MessageText),
    Replay,
    Refused(&'static str),
}

/// The host checked the current subject and brief before presenting the
/// decision. Only a complete review of this receipt can finish the work.
#[derive(Serialize, Deserialize)]
pub(super) struct Checked {
    review: Review,
    decision: Decision,
}

impl Checked {
    fn answer(&self) -> &MessageText {
        match &self.decision {
            Decision::Accept { answer, .. } => answer,
            Decision::Reject { reason } => reason,
        }
    }

    fn new(
        review: &Review,
        decision: &Decision,
        brief: &Brief,
    ) -> Result<Self, &'static str> {
        if let Decision::Accept { findings, .. } = decision
            && !findings.covers(brief)
        {
            return Err("Give a review finding for every outcome in order");
        }
        Ok(Self {
            review: review.clone(),
            decision: decision.clone(),
        })
    }
}

pub(super) struct Context<'a> {
    brief: &'a Brief,
    effect: Effect,
}

impl Context<'_> {
    fn save(&mut self, next: State) -> Outcome<State> {
        self.effect = Effect::Saved;
        Transition(next)
    }

    fn replay(&mut self) -> Outcome<State> {
        self.effect = Effect::Replay;
        Handled
    }

    fn refuse(&mut self, reason: &'static str) -> Outcome<State> {
        self.effect = Effect::Refused(reason);
        Handled
    }
}

#[state_machine(
    initial = "State::running()",
    state(derive(Serialize, Deserialize)),
    visibility = "pub(super)"
)]
impl Flow {
    #[state]
    fn running(event: &Input<'_>, context: &mut Context<'_>) -> Outcome<State> {
        match *event {
            Input::Submit(Submission::Candidate(candidate))
                if !candidate.evidence.covers(context.brief) =>
            {
                context
                    .refuse("Give one observation for every outcome in order")
            }
            Input::Submit(report) => {
                context.save(State::submitted(report.clone()))
            }
            Input::Finish(result, _) => {
                context.save(State::attention(result.clone(), None))
            }
            _ => context.refuse("The worker is still running"),
        }
    }

    #[state]
    fn submitted(
        report: &Submission,
        event: &Input<'_>,
        context: &mut Context<'_>,
    ) -> Outcome<State> {
        match *event {
            Input::Submit(same) if same == report => context.replay(),
            Input::Finish(result, receipt) => match (result, report) {
                (
                    CheckoutResult::Completed { .. },
                    Submission::Candidate(candidate),
                ) => context.save(State::reviewable(Review {
                    receipt,
                    candidate: candidate.clone(),
                })),
                _ => context.save(State::attention(
                    result.clone(),
                    Some(report.clone()),
                )),
            },
            _ => context.refuse("The worker already submitted a report"),
        }
    }

    #[state]
    fn reviewable(
        review: &Review,
        event: &Input<'_>,
        context: &mut Context<'_>,
    ) -> Outcome<State> {
        match *event {
            Input::Decide(receipt, decision) if receipt == review.receipt => {
                match Checked::new(review, decision, context.brief) {
                    Ok(checked) => {
                        context.effect =
                            Effect::Answer(checked.answer().clone());
                        Transition(State::decided(checked))
                    }
                    Err(reason) => context.refuse(reason),
                }
            }
            Input::Decide(..) => {
                context.refuse("That review belongs to another candidate")
            }
            Input::Resume => context.save(State::superseded(review.clone())),
            Input::Finish(..) => context.replay(),
            Input::Submit(_) => context.refuse("This worker already finished"),
        }
    }

    #[state]
    fn decided(
        checked: &Checked,
        event: &Input<'_>,
        context: &mut Context<'_>,
    ) -> Outcome<State> {
        match *event {
            Input::Decide(receipt, decision)
                if (receipt, decision)
                    == (checked.review.receipt, &checked.decision) =>
            {
                context.replay()
            }
            _ => closed(event, context),
        }
    }

    #[state(local_storage(
        "result: CheckoutResult",
        "report: Option<Submission>"
    ))]
    fn attention(
        event: &Input<'_>,
        context: &mut Context<'_>,
    ) -> Outcome<State> {
        closed(event, context)
    }

    #[state(local_storage("review: Review"))]
    fn superseded(
        event: &Input<'_>,
        context: &mut Context<'_>,
    ) -> Outcome<State> {
        closed(event, context)
    }
}

fn closed(event: &Input<'_>, context: &mut Context<'_>) -> Outcome<State> {
    match event {
        Input::Finish(..) | Input::Resume => context.replay(),
        _ => context.refuse("This assignment is closed"),
    }
}

impl State {
    pub(super) fn watching(&self) -> bool {
        matches!(self, Self::Running {} | Self::Submitted { .. })
    }

    pub(super) fn progress(&self) -> Progress {
        match self {
            Self::Running {} => Progress::Running,
            Self::Submitted { .. } => Progress::Submitted,
            Self::Reviewable { review } => Progress::Review(review.clone()),
            Self::Attention { result, report } => Progress::Attention {
                result: result.clone(),
                report: report.clone(),
            },
            Self::Decided { checked } => Progress::Decided {
                review: checked.review.clone(),
                decision: checked.decision.clone(),
            },
            Self::Superseded { .. } => Progress::Superseded,
        }
    }
}

pub(super) enum Write {
    Save,
    Finished(CheckoutResult),
    Reply(MessageText),
}

pub(super) fn step(
    attempt: &mut Attempt,
    brief: &Brief,
    input: &Input<'_>,
) -> anyhow::Result<Option<Write>> {
    let mut context = Context {
        brief,
        effect: Effect::Replay,
    };
    attempt.handle_with_context(input, &mut context);
    match context.effect {
        Effect::Saved => Ok(Some(match input {
            Input::Finish(result, _) => Write::Finished((*result).clone()),
            _ => Write::Save,
        })),
        Effect::Answer(text) => Ok(Some(Write::Reply(text))),
        Effect::Replay => Ok(None),
        Effect::Refused(reason) => anyhow::bail!(reason),
    }
}

pub(super) fn finish(result: &CheckoutResult) -> Input<'_> {
    Input::Finish(result, ReviewId(RequestId::fresh()))
}
