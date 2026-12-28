//! What a Luau plugin asks of heiko's chats (`heiko.cmd.chats.start`,
//! `heiko.cmd.chats.steer`, `heiko.cmd.allow`, ADR 0048 & ADR 0067).

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use heiko_ui_plugin::Conversations;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::oneshot;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Start {
    text: String,
    issue: Option<heiko_ui_plugin::agents::work::IssueId>,
}

pub(crate) async fn start(
    chats: Option<&dyn Conversations>,
    place: &crate::place::Place,
    args: Value,
) -> Result<Value, String> {
    let chats = chats.ok_or("this host starts and steers no chats")?;
    let owner = place
        .owner
        .as_ref()
        .ok_or("starting work requires an owner")?;
    let Start { text, issue } =
        serde_json::from_value(args).map_err(|error| error.to_string())?;
    let run = chats
        .start(owner.clone(), text, issue)
        .await
        .map_err(|error| format!("{error:#}"))?;
    Ok(json!({ "run":run,"project":owner }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Steer {
    run: heiko_agent::tool::RunId,
    text: String,
}

pub(crate) async fn steer(
    chats: Option<&dyn Conversations>,
    place: &crate::place::Place,
    args: Value,
) -> Result<Value, String> {
    let chats = chats.ok_or("this host starts and steers no chats")?;
    let owner = place
        .owner
        .as_ref()
        .ok_or("steering a session requires an owner")?;
    let Steer { run, text } =
        serde_json::from_value(args).map_err(|error| error.to_string())?;
    chats
        .steer(owner.clone(), run.clone(), text)
        .await
        .map_err(|error| format!("{error:#}"))?;
    Ok(json!({ "run": run }))
}

/// What a run's tool asks the person to allow via `heiko.cmd.allow`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AllowRequest {
    /// What the card says it would do: "Start a chat on td-4e1b".
    pub title: String,
    /// More of it, in Markdown.
    #[serde(default)]
    pub text: String,
}

impl AllowRequest {
    pub fn parse(args: &Value) -> Result<Self, String> {
        serde_json::from_value(args.clone()).map_err(|error| {
            format!("`heiko.cmd.allow` is not an ask: {error}")
        })
    }
}

/// The person's answer to an ask.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    pub allowed: bool,
    /// Why not, when they said.
    #[serde(default)]
    pub reason: String,
}

/// The asks waiting for the person, by run and call. The first answer
/// takes one, from whichever device; the rest find it gone. Clones share
/// them.
pub type Allows = Waits<Answer>;

/// What a run's calls wait for the person on, by run and call, each
/// with `F`, what it asked; its answer is an `A`. The first answer takes
/// one, from whichever device; the rest find it gone. Clones share them.
pub struct Waits<A, F = ()>(Arc<Mutex<Pending<A, F>>>);

/// What each waiting call asked, and where its answer goes, by run and
/// call.
type Pending<A, F> = BTreeMap<(String, String), (F, oneshot::Sender<A>)>;

impl<A, F> Clone for Waits<A, F> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<A, F> Default for Waits<A, F> {
    fn default() -> Self {
        Self(Arc::default())
    }
}

impl<A, F> std::fmt::Debug for Waits<A, F> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Waits").field(&self.lock().len()).finish()
    }
}

/// One call waiting: dropped, as when its run ends, it waits no more.
pub struct Waiting<A, F = ()> {
    waits: Waits<A, F>,
    key: (String, String),
    answer: Option<oneshot::Receiver<A>>,
}

impl<A, F> Waiting<A, F> {
    /// The person's answer; `None` once no one can answer, as heiko closes.
    pub async fn answer(mut self) -> Option<A> {
        self.answer.take()?.await.ok()
    }
}

impl<A, F> Drop for Waiting<A, F> {
    fn drop(&mut self) {
        self.waits.lock().remove(&self.key);
    }
}

/// Why an answer found nothing to take.
const TAKEN: &str = "That was answered already, or its run ended before";

impl<A, F> Waits<A, F> {
    /// The call `call` of `run` waits for the person, having asked
    /// `asked`.
    pub fn wait(&self, run: &str, call: &str, asked: F) -> Waiting<A, F> {
        let (answer, receive) = oneshot::channel();
        let key = (run.to_owned(), call.to_owned());
        self.lock().insert(key.clone(), (asked, answer));
        Waiting {
            waits: self.clone(),
            key,
            answer: Some(receive),
        }
    }

    /// Gives the call `call` of `run` the person's answer, when it still
    /// waits for one and `fits` what it asked; one that does not fit
    /// leaves it waiting.
    pub fn answer_if(
        &self,
        run: &str,
        call: &str,
        answer: A,
        fits: impl FnOnce(&F) -> Result<(), String>,
    ) -> anyhow::Result<()> {
        let mut waiting = self.lock();
        let key = (run.to_owned(), call.to_owned());
        let (asked, _) =
            waiting.get(&key).ok_or_else(|| anyhow::anyhow!(TAKEN))?;
        fits(asked).map_err(anyhow::Error::msg)?;
        let (_, sender) = waiting.remove(&key).expect("found above");
        sender.send(answer).map_err(|_| anyhow::anyhow!(TAKEN))
    }

    /// Gives the call `call` of `run` the person's answer, when it still
    /// waits for one.
    pub fn answer(
        &self,
        run: &str,
        call: &str,
        answer: A,
    ) -> anyhow::Result<()> {
        self.answer_if(run, call, answer, |_| Ok(()))
    }

    /// The calls waiting, by run and call.
    pub fn waiting(&self) -> Vec<(String, String)> {
        self.lock().keys().cloned().collect()
    }

    /// Whether the call `call` of `run` waits.
    pub fn waits(&self, run: &str, call: &str) -> bool {
        self.lock().contains_key(&(run.to_owned(), call.to_owned()))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Pending<A, F>> {
        self.0.lock().expect("not poisoned")
    }
}
