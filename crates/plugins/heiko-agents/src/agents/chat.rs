//! The chat of an app (ADR 0096): one log, and for each agent a session
//! that reads it and answers in it.
//!
//! The log and the turns waiting for an answer change in one transaction.
//! The first turn of an app gets an offer before the host hears of it. So
//! heiko can close at any moment, and the next start finds the same offer,
//! the same words and the same session.

use anyhow::{Context, Result, ensure};
use heiko_agent::tool::RunId;
use heiko_ai::message::{EventCard, EventInput, EventKind, EventPreview};
use heiko_ui_plugin::{
    AgentName,
    Completion,
    Conversations,
    Ended,
    Turn,
    Waking,
    agents::{
        Actor,
        AgentId,
        Directory,
        Hop,
        apps::{AppId, Editor},
        chat::{AppChat, ChatTurn, Edit, Message, Said, Steps, mentions},
        work::Sender,
    },
    host::RequestId,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{SqliteConnection, types::Json};

use super::{Agents, work::WorkStore};
use crate::{NAME, clock};

/// What an interface gets of a chat, newest first.
const SHOWN: i64 = 100;
const SHOWN_BYTES: usize = 128 * 1024;
/// What an agent reads at once of what it has not heard.
const HEARD_BYTES: usize = 48 * 1024;
/// One message as an agent or an interface gets it.
const MESSAGE_BYTES: usize = 16 * 1024;
/// What one look at older messages returns.
const PAGE: i64 = 50;
/// How often heiko asks the host again to start one answer.
const TRIES: u8 = 3;
const RETRY: i64 = 30;
/// For how long a session that answered may still add to its answer.
const LATE: i64 = 3600;

/// What heiko tells an agent that it closed in the middle of an answer.
const CUT_OFF: &str = "heiko closed while you were answering, and cut that \
    turn off. What it did after its last stored step is not in this \
    conversation. Check where the work stands, then answer.";

/// One agent that has to answer.
struct Row {
    id: i64,
    agent: AgentId,
    hop: Option<Hop>,
    offer: Option<Offer>,
}

/// What the host was asked to start, and how far it got.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Offer {
    request: RequestId,
    run: String,
    /// The messages after `after`, up to `upto`.
    after: u64,
    upto: u64,
    stage: Stage,
    /// The first try was cut off, so this one says so.
    resumed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Stage {
    /// Not accepted yet. The host failed `tries` times.
    Offered {
        tries: u8,
        again: i64,
    },
    Accepted,
}

/// Whether the same chat can go on right away.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    Go,
    Wait,
}

fn event(app: &AppId, turn: i64) -> String {
    format!("{app}:{turn}")
}

/// The sessions that come back when heiko starts.
const SEATS: u32 = 50;

/// Adds one message to the log of `app`, and gives its number.
pub(super) async fn post(
    db: &mut SqliteConnection,
    app: &AppId,
    at: i64,
    said: &Said,
) -> Result<u64> {
    let number: i64 = sqlx::query_scalar(
        "INSERT INTO chat_message (app, number, at, said)
         SELECT ?1, 1 + COALESCE(MAX(number), 0), ?2, ?3
         FROM chat_message WHERE app = ?1
         RETURNING number",
    )
    .bind(app.as_str())
    .bind(at)
    .bind(Json(said))
    .fetch_one(db)
    .await?;
    Ok(number.try_into()?)
}

/// `agent` has to answer. A turn that did not start yet reads this message
/// too. The person's word starts the count of `hop` again.
async fn call(
    db: &mut SqliteConnection,
    app: &AppId,
    agent: AgentId,
    hop: Option<Hop>,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO chat_turn (app, agent, hop) VALUES (?, ?, ?)
         ON CONFLICT(app, agent) WHERE offer IS NULL DO UPDATE SET
         hop = CASE WHEN hop IS NULL OR excluded.hop IS NULL THEN NULL
               ELSE MAX(hop, excluded.hop) END",
    )
    .bind(app.as_str())
    .bind(agent.to_string())
    .bind(hop.map(|hop| i64::from(hop.get())))
    .execute(db)
    .await?;
    Ok(())
}

async fn done(db: &mut SqliteConnection, turn: i64) -> Result<()> {
    sqlx::query("DELETE FROM chat_turn WHERE id = ?")
        .bind(turn)
        .execute(db)
        .await?;
    Ok(())
}

async fn save(
    db: &mut SqliteConnection,
    turn: i64,
    offer: Option<&Offer>,
) -> Result<()> {
    sqlx::query("UPDATE chat_turn SET offer = ? WHERE id = ?")
        .bind(offer.map(Json))
        .bind(turn)
        .execute(db)
        .await?;
    Ok(())
}

type Waiting = (i64, String, Option<i64>, Option<Json<Offer>>);

fn row((id, agent, hop, offer): Waiting) -> Result<Row> {
    let hop = hop
        .map(|hop| {
            Hop::try_from(u8::try_from(hop)?).map_err(anyhow::Error::msg)
        })
        .transpose()?;
    Ok(Row {
        id,
        agent: agent.parse().map_err(anyhow::Error::msg)?,
        hop,
        offer: offer.map(|Json(offer)| offer),
    })
}

fn message(
    (number, at, Json(said)): (i64, i64, Json<Said>),
) -> Result<Message> {
    Ok(Message {
        number: number.try_into()?,
        at,
        when: String::new(),
        said,
    })
}

/// `text` cut to what one message may take, with a note of the rest.
fn clip(text: &mut String) {
    if text.len() <= MESSAGE_BYTES {
        return;
    }
    let whole = text.len();
    let mut cut = MESSAGE_BYTES;
    while !text.is_char_boundary(cut) {
        cut -= 1;
    }
    text.truncate(cut);
    text.push_str(&format!("… (cut: {whole} bytes in all)"));
}

/// A message as an agent reads it. Each is JSON, so no text can pass for
/// the words of somebody else.
fn heard(message: &Message) -> Value {
    match &message.said {
        Said::Person { text } => json!({"by": "person", "text": text}),
        Said::Agent { name, text, .. } => {
            json!({"by": "agent", "name": name, "text": text})
        }
        Said::App { text } => json!({"by": "app", "text": text}),
        Said::Heiko { text } => json!({"by": "heiko", "text": text}),
        Said::Changed { name, how, .. } => {
            let who = name.as_deref().unwrap_or("the person");
            let text = match how {
                Edit::Made => format!("{who} made this app"),
                Edit::Changed => format!("{who} published a new version"),
                Edit::Undone => {
                    format!("{who} brought the previous version back")
                }
            };
            json!({"by": "heiko", "text": text})
        }
    }
}

impl WorkStore {
    async fn first_turn(&self, app: &AppId) -> Result<Option<Row>> {
        let first: Option<Waiting> = sqlx::query_as(
            "SELECT id, agent, hop, offer FROM chat_turn WHERE app = ?
             ORDER BY offer IS NULL, id LIMIT 1",
        )
        .bind(app.as_str())
        .fetch_optional(&self.db)
        .await?;
        first.map(row).transpose()
    }

    async fn turns(&self, app: &AppId) -> Result<Vec<Row>> {
        let rows: Vec<Waiting> = sqlx::query_as(
            "SELECT id, agent, hop, offer FROM chat_turn WHERE app = ?
             ORDER BY offer IS NULL, id",
        )
        .bind(app.as_str())
        .fetch_all(&self.db)
        .await?;
        rows.into_iter().map(row).collect()
    }

    /// The apps where someone has to answer.
    async fn open_chats(&self) -> Result<Vec<AppId>> {
        let apps: Vec<String> =
            sqlx::query_scalar("SELECT DISTINCT app FROM chat_turn")
                .fetch_all(&self.db)
                .await?;
        apps.into_iter()
            .map(|app| app.try_into().map_err(anyhow::Error::msg))
            .collect()
    }

    /// The sessions of apps that have a turn going.
    pub(super) async fn answering(&self) -> Result<Vec<(AgentId, String)>> {
        let rows: Vec<(String, Json<Offer>)> = sqlx::query_as(
            "SELECT agent, offer FROM chat_turn WHERE offer IS NOT NULL",
        )
        .fetch_all(&self.db)
        .await?;
        rows.into_iter()
            .map(|(agent, Json(offer))| {
                Ok((agent.parse().map_err(anyhow::Error::msg)?, offer.run))
            })
            .collect()
    }

    /// The session `agent` has in the chat of `app`.
    async fn seat(
        &self,
        app: &AppId,
        agent: AgentId,
    ) -> Result<Option<String>> {
        let run: Option<Option<String>> = sqlx::query_scalar(
            "SELECT run FROM chat_seat WHERE app = ? AND agent = ?",
        )
        .bind(app.as_str())
        .bind(agent.to_string())
        .fetch_optional(&self.db)
        .await?;
        Ok(run.flatten())
    }

    /// The newest messages before `before`, oldest first.
    async fn messages(
        &self,
        app: &AppId,
        before: Option<u64>,
        limit: i64,
    ) -> Result<Vec<Message>> {
        let before = before.map_or(Ok(i64::MAX), i64::try_from)?;
        let rows: Vec<(i64, i64, Json<Said>)> = sqlx::query_as(
            "SELECT number, at, said FROM chat_message
             WHERE app = ? AND number < ? ORDER BY number DESC LIMIT ?",
        )
        .bind(app.as_str())
        .bind(before)
        .bind(limit)
        .fetch_all(&self.db)
        .await?;
        rows.into_iter().rev().map(message).collect()
    }

    /// What `agent` has to hear: what the others said in `after..=upto`.
    /// heiko's lines explain to the person why an answer is missing.
    async fn unheard(
        &self,
        app: &AppId,
        agent: AgentId,
        after: u64,
        upto: u64,
    ) -> Result<Vec<Message>> {
        let rows: Vec<(i64, i64, Json<Said>)> = sqlx::query_as(
            "SELECT number, at, said FROM chat_message
             WHERE app = ?1 AND number > ?2 AND number <= ?3
               AND said ->> '$.by' <> 'heiko'
               AND COALESCE(said ->> '$.agent',
                            said ->> '$.editor.agent', '') <> ?4
             ORDER BY number",
        )
        .bind(app.as_str())
        .bind(i64::try_from(after)?)
        .bind(i64::try_from(upto)?)
        .bind(agent.to_string())
        .fetch_all(&self.db)
        .await?;
        rows.into_iter().map(message).collect()
    }

    /// A turn that did not get an answer leaves the line that says why.
    async fn give_up(
        &self,
        app: &AppId,
        turn: i64,
        at: i64,
        why: String,
    ) -> Result<()> {
        let mut tx = self.write().await?;
        post(&mut tx, app, at, &Said::Heiko { text: why }).await?;
        done(&mut tx, turn).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Fixes what the agent hears before the host gets it.
    async fn offer(&self, app: &AppId, turn: &Row, run: String) -> Result<()> {
        let mut tx = self.write().await?;
        let upto: i64 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(number), 0) FROM chat_message WHERE app = ?",
        )
        .bind(app.as_str())
        .fetch_one(&mut *tx)
        .await?;
        let after: i64 = sqlx::query_scalar(
            "INSERT INTO chat_seat (app, agent, run, heard) VALUES (?,?,?,0)
             ON CONFLICT(app, agent) DO UPDATE SET run = excluded.run,
             -- A new session knows nothing of what the old one heard.
             heard = iif(run IS excluded.run, heard, 0),
             turns = iif(run IS excluded.run, turns, 0)
             RETURNING heard",
        )
        .bind(app.as_str())
        .bind(turn.agent.to_string())
        .bind(&run)
        .fetch_one(&mut *tx)
        .await?;
        let offer = Offer {
            request: RequestId::fresh(),
            run,
            after: after.try_into()?,
            upto: upto.try_into()?,
            stage: Stage::Offered { tries: 0, again: 0 },
            resumed: false,
        };
        save(&mut tx, turn.id, Some(&offer)).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn update(&self, turn: i64, offer: Option<&Offer>) -> Result<()> {
        save(&mut *self.db.acquire().await?, turn, offer).await
    }

    async fn accepted(
        &self,
        app: &AppId,
        turn: &Row,
        offer: Offer,
    ) -> Result<()> {
        let mut tx = self.write().await?;
        sqlx::query(
            "UPDATE chat_seat SET heard = ?, event = ?
             WHERE app = ? AND agent = ?",
        )
        .bind(i64::try_from(offer.upto)?)
        .bind(event(app, turn.id))
        .bind(app.as_str())
        .bind(turn.agent.to_string())
        .execute(&mut *tx)
        .await?;
        let offer = Offer {
            stage: Stage::Accepted,
            ..offer
        };
        save(&mut tx, turn.id, Some(&offer)).await?;
        tx.commit().await?;
        Ok(())
    }

    /// The messages of an answer, and who has to answer them.
    async fn answered(
        &self,
        app: &AppId,
        turn: &Row,
        at: i64,
        turns: u32,
        answer: Answer,
    ) -> Result<()> {
        let mut tx = self.write().await?;
        for said in &answer.said {
            post(&mut tx, app, at, said).await?;
        }
        for (agent, hop) in answer.calls {
            call(&mut tx, app, agent, Some(hop)).await?;
        }
        done(&mut tx, turn.id).await?;
        sqlx::query(
            "UPDATE chat_seat SET turns = ?, ended = ?
             WHERE app = ? AND agent = ?",
        )
        .bind(i64::from(turns))
        .bind(at)
        .bind(app.as_str())
        .bind(turn.agent.to_string())
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }
}

#[derive(Default)]
struct Answer {
    said: Vec<Said>,
    calls: Vec<(AgentId, Hop)>,
}

impl Agents {
    pub(super) fn name_of(&self, agent: AgentId) -> String {
        self.0.roster.lookup(agent).map_or_else(
            || "a removed agent".to_owned(),
            |profile| profile.name.as_str().to_owned(),
        )
    }

    /// The agents that `text` mentions. Another name is only a word.
    fn called(&self, text: &str) -> Vec<AgentId> {
        mentions(text)
            .into_iter()
            .filter_map(|name| AgentName::try_from(name).ok())
            .filter_map(|name| Some(self.0.roster.named(&name)?.id))
            .collect()
    }

    /// Who answers a message that mentions nobody: the last one that was
    /// called and still has to answer, or the last one that answered, or in a new chat the one that made the
    /// app. None when that agent is gone.
    async fn respondent(
        &self,
        app: &AppId,
        made_by: AgentId,
    ) -> Result<Option<AgentId>> {
        let working: Option<String> = sqlx::query_scalar(
            "SELECT agent FROM chat_turn WHERE app = ?
             ORDER BY id DESC LIMIT 1",
        )
        .bind(app.as_str())
        .fetch_optional(&self.0.work.db)
        .await?;
        let last: Option<String> = match working {
            Some(agent) => Some(agent),
            None => {
                sqlx::query_scalar(
                    "SELECT said ->> '$.agent' FROM chat_message
                     WHERE app = ? AND said ->> '$.by' = 'agent'
                     ORDER BY number DESC LIMIT 1",
                )
                .bind(app.as_str())
                .fetch_optional(&self.0.work.db)
                .await?
            }
        };
        let agent = match last {
            Some(agent) => agent.parse().map_err(anyhow::Error::msg)?,
            None => made_by,
        };
        Ok(self.0.roster.lookup(agent).map(|profile| profile.id))
    }

    /// The person writes in the chat of `app`.
    pub(super) async fn say_in_app(
        &self,
        app: AppId,
        text: &str,
    ) -> Result<()> {
        let installed = self
            .registry()
            .app(&app)
            .await?
            .with_context(|| format!("There is no app {app}"))?;
        let mut to = self.called(text);
        if to.is_empty() {
            to.push(
                self.respondent(&app, installed.made_by)
                    .await?
                    .context("Mention who should answer, for example @ceo")?,
            );
        }
        let now = self.0.clock.now();
        let mut tx = self.0.work.write().await?;
        let said = Said::Person {
            text: text.to_owned(),
        };
        let number = post(&mut tx, &app, now, &said).await?;
        for agent in to {
            call(&mut tx, &app, agent, None).await?;
        }
        seen(&mut tx, &app, number).await?;
        tx.commit().await?;
        self.0.env.refresh();
        let mut tasks = self.0.tasks.lock().await;
        self.start_chat(&mut tasks, app);
        Ok(())
    }

    /// The app leaves a note for the person.
    pub(super) async fn app_notes(
        &self,
        app: &AppId,
        text: &str,
    ) -> Result<()> {
        self.post_in(
            app,
            &Said::App {
                text: text.to_owned(),
            },
        )
        .await
    }

    /// The chat says who gave the app a new program.
    pub(super) async fn app_changed(
        &self,
        app: &AppId,
        editor: Editor,
        how: Edit,
    ) -> Result<()> {
        let name = editor.agent().map(|agent| self.name_of(agent));
        self.post_in(app, &Said::Changed { editor, name, how })
            .await
    }

    async fn post_in(&self, app: &AppId, said: &Said) -> Result<()> {
        let mut tx = self.0.work.write().await?;
        post(&mut tx, app, self.0.clock.now(), said).await?;
        tx.commit().await?;
        self.0.env.refresh();
        Ok(())
    }

    pub(super) async fn seen_in_app(
        &self,
        app: &AppId,
        number: u64,
    ) -> Result<()> {
        let mut tx = self.0.work.write().await?;
        seen(&mut tx, app, number).await?;
        tx.commit().await?;
        self.0.env.refresh();
        Ok(())
    }

    /// What an agent reads of a chat it may not be in.
    pub(super) async fn read_chat(
        &self,
        app: &AppId,
        before: Option<u64>,
    ) -> Result<Value> {
        ensure!(
            self.registry().app(app).await?.is_some(),
            "There is no app {app}"
        );
        let mut messages = self.0.work.messages(app, before, PAGE).await?;
        let listed = messages.iter_mut().map(|message| {
            if let Some(text) = message.text() {
                clip(text);
            }
            let mut line = heard(message);
            line["number"] = json!(message.number);
            line["at"] = json!(self.local_time(message.at));
            line
        });
        Ok(listed.collect())
    }

    /// The chat as the interfaces show it. None while nobody wrote.
    pub(super) async fn shown_chat(
        &self,
        app: &AppId,
        made_by: AgentId,
    ) -> Result<AppChat> {
        let work = &self.0.work;
        let mut messages = work.messages(app, None, SHOWN).await?;
        let mut left = SHOWN_BYTES;
        let mut first = messages.len();
        for message in messages.iter_mut().rev() {
            if let Some(text) = message.text() {
                clip(text);
                if text.len() > left {
                    break;
                }
                left -= text.len();
            }
            first -= 1;
        }
        messages.drain(..first);
        let today = self.local_time(self.0.clock.now());
        for message in &mut messages {
            let when = self.local_time(message.at);
            // `2027-01-02 10:32`: the date only when it is another day.
            message.when = match today.get(..10) == when.get(..10) {
                true => when.get(11..).unwrap_or_default().to_owned(),
                false => when.get(5..).unwrap_or_default().to_owned(),
            };
        }
        let seen: Option<i64> =
            sqlx::query_scalar("SELECT number FROM chat_seen WHERE app = ?")
                .bind(app.as_str())
                .fetch_optional(&work.db)
                .await?;
        let turns = work.turns(app).await?.into_iter().map(|turn| ChatTurn {
            agent: turn.agent,
            steps: turn
                .offer
                .filter(|offer| offer.stage == Stage::Accepted)
                .map(|offer| Steps {
                    run: RunId(offer.run.into()),
                    event: event(app, turn.id),
                }),
        });
        // A seat can move to a new session, and its old answers stay.
        let answered: Vec<String> = messages
            .iter()
            .filter_map(|message| match &message.said {
                Said::Agent { steps, .. } => steps.as_ref(),
                _ => None,
            })
            .map(|steps| steps.run.0.to_string())
            .collect();
        let sessions: Vec<String> = sqlx::query_scalar(
            "SELECT run FROM chat_seat
             WHERE app = ? AND run IS NOT NULL ORDER BY run",
        )
        .bind(app.as_str())
        .fetch_all(&work.db)
        .await?;
        Ok(AppChat {
            app: app.clone(),
            earlier: messages.first().is_some_and(|first| first.number > 1),
            messages,
            seen: seen.unwrap_or(0).try_into()?,
            turns: turns.collect(),
            answers: self.respondent(app, made_by).await?,
            sessions: sessions
                .into_iter()
                .chain(answered)
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .map(|run| RunId(run.into()))
                .collect(),
        })
    }

    pub(super) async fn dispatch_chats(
        &self,
        now: i64,
        tasks: &mut tokio::task::JoinSet<()>,
    ) {
        let agents = self.worker();
        self.0.chores.start(tasks, (), move |()| async move {
            let work = agents.dispatch_app_work(now).await;
            let late = if now % 5 == 0 {
                agents.late_answers(now).await
            } else {
                Ok(false)
            };
            for done in [work, late] {
                match done {
                    Ok(true) => agents.0.env.refresh(),
                    Ok(false) => {}
                    Err(error) => {
                        eprintln!("{NAME}: the chats of apps: {error:#}");
                    }
                }
            }
        });
        match self.0.work.open_chats().await {
            Ok(apps) => {
                for app in apps {
                    self.start_chat(tasks, app);
                }
            }
            Err(error) => {
                eprintln!("{NAME}: cannot read the chats of apps: {error:#}");
            }
        }
    }

    /// One task at a time takes the turns of a chat.
    fn start_chat(&self, tasks: &mut tokio::task::JoinSet<()>, app: AppId) {
        let agents = self.worker();
        self.0.chatting.start(tasks, app, move |app| async move {
            loop {
                match agents.chat_step(&app).await {
                    Ok(Next::Go) => agents.0.env.refresh(),
                    Ok(Next::Wait) => break,
                    Err(error) => {
                        eprintln!("{NAME}: the chat of {app}: {error:#}");
                        break;
                    }
                }
            }
        });
    }

    /// Why `agent` cannot take a turn now. Its use is counted again.
    async fn blocked(&self, agent: AgentId) -> Result<Option<&'static str>> {
        let kept = self.0.store.snapshot(agent).await?;
        if kept.paused() {
            return Ok(Some("it is paused"));
        }
        let now = self.0.clock.now();
        let since = clock::midnight(self.0.clock.as_ref(), now);
        let settings =
            self.roster().settings(agent).context("Unknown agent")?;
        let cap = kept.allowance(since, settings.daily_cap).limit();
        Ok(match self.measure_usage(agent, now, since).await.count {
            Ok(used) if used < cap => None,
            Ok(_) => Some("it used its tokens for today"),
            Err(_) => Some("its token use cannot be read"),
        })
    }

    /// Admits the offer of an app's chat. None when `request` is not one.
    pub(super) async fn admit_chat(
        &self,
        actor: Actor,
        run: &str,
        request: RequestId,
    ) -> Result<Option<bool>> {
        let rows: Vec<Waiting> = sqlx::query_as(
            "SELECT id, agent, hop, offer FROM chat_turn
             WHERE agent = ? AND offer IS NOT NULL",
        )
        .bind(actor.id.to_string())
        .fetch_all(&self.0.work.db)
        .await?;
        for turn in rows {
            let turn = row(turn)?;
            let offered = turn.offer.is_some_and(|offer| {
                offer.request == request
                    && offer.run == run
                    && offer.stage != Stage::Accepted
            });
            if offered {
                ensure!(turn.hop == actor.via, "This turn has another origin");
                return Ok(Some(self.blocked(actor.id).await?.is_none()));
            }
        }
        Ok(None)
    }

    async fn chat_step(&self, app: &AppId) -> Result<Next> {
        let work = &self.0.work;
        let Some(turn) = work.first_turn(app).await? else {
            return Ok(Next::Wait);
        };
        let Some(chats) = self.0.env.conversations() else {
            return Ok(Next::Wait);
        };
        let now = self.0.clock.now();
        let name = self.name_of(turn.agent);
        if self.0.roster.lookup(turn.agent).is_none() {
            let why = "The agent that had to answer was removed.".to_owned();
            work.give_up(app, turn.id, now, why).await?;
            return Ok(Next::Go);
        }
        let Some(offer) = &turn.offer else {
            return self.offer_chat(app, &turn, &name, &*chats).await;
        };
        if offer.stage == Stage::Accepted {
            let ended = match chats.ended(turn.agent, &offer.run).await {
                Ok(Some(ended)) => ended,
                Ok(None) => return Ok(Next::Wait),
                Err(error) => {
                    let why = format!("{name}'s answer is lost: {error:#}");
                    work.give_up(app, turn.id, now, why).await?;
                    return Ok(Next::Go);
                }
            };
            return self.end_chat(app, &turn, offer, &name, ended).await;
        }
        self.begin_chat(app, &turn, offer, &name, &*chats).await
    }

    async fn offer_chat(
        &self,
        app: &AppId,
        turn: &Row,
        name: &str,
        chats: &dyn Conversations,
    ) -> Result<Next> {
        let work = &self.0.work;
        let now = self.0.clock.now();
        if let Some(why) = self.blocked(turn.agent).await? {
            let why = format!("{name} did not answer: {why}.");
            work.give_up(app, turn.id, now, why).await?;
            return Ok(Next::Go);
        }
        let seat = work.seat(app, turn.agent).await?;
        match chats.app_chat(turn.agent, app, seat.as_deref()).await {
            Ok(run) => work.offer(app, turn, run).await?,
            Err(error) => {
                let why = format!("{name} could not answer: {error:#}");
                work.give_up(app, turn.id, now, why).await?;
            }
        }
        Ok(Next::Go)
    }

    async fn begin_chat(
        &self,
        app: &AppId,
        turn: &Row,
        offer: &Offer,
        name: &str,
        chats: &dyn Conversations,
    ) -> Result<Next> {
        let work = &self.0.work;
        let now = self.0.clock.now();
        let Stage::Offered { tries, again } = offer.stage else {
            return Ok(Next::Wait);
        };
        if chats
            .received(turn.agent, &offer.run, offer.request)
            .await?
        {
            work.accepted(app, turn, offer.clone()).await?;
            return Ok(Next::Go);
        }
        if now < again {
            return Ok(Next::Wait);
        }
        if let Some(why) = self.blocked(turn.agent).await? {
            let why = format!("{name} did not answer: {why}.");
            work.give_up(app, turn.id, now, why).await?;
            return Ok(Next::Go);
        }
        let heard = work
            .unheard(app, turn.agent, offer.after, offer.upto)
            .await?;
        // It already read these words in the turn before this one.
        if heard.is_empty() && !offer.resumed {
            let mut db = work.db.acquire().await?;
            done(&mut db, turn.id).await?;
            return Ok(Next::Go);
        }
        let settings = self
            .roster()
            .settings(turn.agent)
            .context("Unknown agent")?;
        let result = chats
            .turn(Turn {
                request: offer.request,
                run: offer.run.clone(),
                input: self.chat_input(app, turn.id, offer.resumed, heard),
                actor: Actor {
                    id: turn.agent,
                    via: turn.hop,
                },
                model: settings.model_in(&self.live_models()),
                effort: settings.effort,
            })
            .await;
        match result {
            Ok(Waking::Started) => {
                work.accepted(app, turn, offer.clone()).await?;
                Ok(Next::Go)
            }
            Ok(Waking::Busy) => Ok(Next::Wait),
            // The session is closed. Another one hears the chat again.
            Ok(Waking::Gone) if tries < TRIES => {
                let run = chats.app_chat(turn.agent, app, None).await?;
                let offer = Offer {
                    request: RequestId::fresh(),
                    run,
                    after: 0,
                    stage: Stage::Offered {
                        tries: tries + 1,
                        again,
                    },
                    ..offer.clone()
                };
                work.reseat(app, turn, &offer).await?;
                Ok(Next::Go)
            }
            Ok(Waking::Gone) => {
                let why =
                    format!("{name} could not answer: its session closed.");
                work.give_up(app, turn.id, now, why).await?;
                Ok(Next::Go)
            }
            Err(error) if tries + 1 < TRIES => {
                eprintln!("{NAME}: {name} in the chat of {app}: {error:#}");
                let offer = Offer {
                    stage: Stage::Offered {
                        tries: tries + 1,
                        again: now.saturating_add(RETRY),
                    },
                    ..offer.clone()
                };
                work.update(turn.id, Some(&offer)).await?;
                Ok(Next::Wait)
            }
            Err(error) => {
                let why = format!("{name} could not answer: {error:#}");
                work.give_up(app, turn.id, now, why).await?;
                Ok(Next::Go)
            }
        }
    }

    async fn end_chat(
        &self,
        app: &AppId,
        turn: &Row,
        offer: &Offer,
        name: &str,
        ended: Ended,
    ) -> Result<Next> {
        let work = &self.0.work;
        let now = self.0.clock.now();
        if ended.completion == (Completion::Interrupted {}) && !offer.resumed {
            let offer = Offer {
                request: RequestId::fresh(),
                after: offer.upto,
                resumed: true,
                stage: Stage::Offered { tries: 0, again: 0 },
                ..offer.clone()
            };
            work.update(turn.id, Some(&offer)).await?;
            return Ok(Next::Go);
        }
        let steps = Steps {
            run: RunId(offer.run.as_str().into()),
            event: event(app, turn.id),
        };
        let answer = self.answer_of(turn, name, steps, ended.completion);
        work.answered(app, turn, now, ended.turns, answer).await?;
        Ok(Next::Go)
    }

    /// What the end of a turn puts in the chat. Only a whole answer can
    /// bring in another agent.
    fn answer_of(
        &self,
        turn: &Row,
        name: &str,
        steps: Steps,
        completion: Completion,
    ) -> Answer {
        let (text, why) = match completion {
            Completion::Done { text } => (text, None),
            Completion::Failed { error, partial } => (
                partial.unwrap_or_default(),
                Some(format!("{name} could not finish: {}", error.trim())),
            ),
            Completion::Cancelled { text } => {
                (text, Some(format!("{name} was stopped.")))
            }
            Completion::Limit { text, .. } => {
                (text, Some(format!("{name} reached the limit of one turn.")))
            }
            Completion::Interrupted {} => (
                String::new(),
                Some(format!("heiko closed again while {name} answered.")),
            ),
        };
        let mut answer = Answer::default();
        let whole = why.is_none();
        let text = text.trim();
        if !text.is_empty() {
            answer.said.push(Said::Agent {
                agent: turn.agent,
                name: name.to_owned(),
                text: text.to_owned(),
                steps: Some(steps),
            });
        }
        if let Some(text) = why {
            answer.said.push(Said::Heiko { text });
        } else if text.is_empty() {
            answer.said.push(Said::Heiko {
                text: format!("{name} finished without an answer."),
            });
        }
        if !whole {
            return answer;
        }
        let mut others = self.called(text);
        others.retain(|agent| *agent != turn.agent);
        if others.is_empty() {
            return answer;
        }
        let me = Actor {
            id: turn.agent,
            via: turn.hop,
        };
        match me.forward() {
            Ok(hop) => {
                answer.calls =
                    others.into_iter().map(|agent| (agent, hop)).collect();
            }
            Err(_) => answer.said.push(Said::Heiko {
                text: format!(
                    "The agents called each other {} times, so heiko stopped \
                     here. Write a message to go on.",
                    Hop::LIMIT
                ),
            }),
        }
        answer
    }

    fn chat_input(
        &self,
        app: &AppId,
        turn: i64,
        resumed: bool,
        mut messages: Vec<Message>,
    ) -> EventInput {
        let offset = |at| self.0.clock.offset(at);
        let time = |at| crate::event::clock(at, offset(at));
        let count = messages.len();
        let mut left = HEARD_BYTES;
        let mut lines = Vec::new();
        for message in messages.iter_mut().rev() {
            if let Some(text) = message.text() {
                clip(text);
            }
            let line = format!("{} {}", time(message.at), heard(message));
            if line.len() > left && !lines.is_empty() {
                break;
            }
            left = left.saturating_sub(line.len());
            lines.push(line);
        }
        lines.reverse();
        let mut text = format!("[chat of the app {app} · {count}]");
        if resumed {
            text.push('\n');
            text.push_str(CUT_OFF);
        }
        let hidden = count - lines.len();
        if let Some(first) = messages
            .get(hidden)
            .filter(|_| hidden > 0)
            .map(|m| m.number)
        {
            text.push_str(&format!(
                "\n{hidden} earlier messages are left out. Read them with \
                 tools.app_chat({{app=\"{app}\",before={first}}})."
            ));
        }
        for line in lines {
            text.push('\n');
            text.push_str(&line);
        }
        let at = messages.last().map_or(self.0.clock.now(), |last| last.at);
        EventInput {
            text,
            card: EventCard {
                span: time(at),
                events: vec![EventPreview {
                    kind: EventKind::App,
                    trigger: app.as_str().to_owned(),
                    id: event(app, turn),
                    time: time(at),
                }],
                omitted: 0,
            },
        }
    }

    /// A session can go on after its answer, when something it waited for
    /// arrives. What it says then follows the answer.
    pub(super) async fn late_answers(&self, now: i64) -> Result<bool> {
        let Some(chats) = self.0.env.conversations() else {
            return Ok(false);
        };
        let seats: Vec<(String, String, String, i64, String)> = sqlx::query_as(
            "SELECT app, agent, run, turns, event FROM chat_seat AS seat
             WHERE ended > ? AND run IS NOT NULL AND event IS NOT NULL
               AND NOT EXISTS (SELECT 1 FROM chat_turn AS turn
                   WHERE turn.app = seat.app AND turn.agent = seat.agent
                     AND turn.offer IS NOT NULL)",
        )
        .bind(now.saturating_sub(LATE))
        .fetch_all(&self.0.work.db)
        .await?;
        let mut changed = false;
        for (app, agent, run, turns, event) in seats {
            let id: AgentId = agent.parse().map_err(anyhow::Error::msg)?;
            let Some(ended) = chats.ended(id, &run).await? else {
                continue;
            };
            if i64::from(ended.turns) <= turns {
                continue;
            }
            let app: AppId = app.try_into().map_err(anyhow::Error::msg)?;
            let mut tx = self.0.work.write().await?;
            let fresh = sqlx::query(
                "UPDATE chat_seat SET turns = ?, ended = ?
                 WHERE app = ? AND agent = ? AND turns = ?",
            )
            .bind(i64::from(ended.turns))
            .bind(now)
            .bind(app.as_str())
            .bind(&agent)
            .bind(turns)
            .execute(&mut *tx)
            .await?
            .rows_affected();
            if fresh > 0
                && let Completion::Done { text } = ended.completion
                && !text.trim().is_empty()
            {
                let said = Said::Agent {
                    agent: id,
                    name: self.name_of(id),
                    text: text.trim().to_owned(),
                    steps: Some(Steps {
                        run: RunId(run.into()),
                        event,
                    }),
                };
                post(&mut tx, &app, now, &said).await?;
                changed = true;
            }
            tx.commit().await?;
        }
        Ok(changed)
    }

    /// The sessions of the chats, those that answered last first.
    pub(crate) async fn seats(&self) -> Result<Vec<RunId>> {
        let runs: Vec<String> = sqlx::query_scalar(
            "SELECT run FROM chat_seat WHERE run IS NOT NULL
             ORDER BY ended IS NULL DESC, ended DESC LIMIT ?",
        )
        .bind(SEATS)
        .fetch_all(&self.0.work.db)
        .await?;
        Ok(runs.into_iter().map(|run| RunId(run.into())).collect())
    }

    /// The work that apps gave has no agent's tick to go out with.
    pub(super) async fn dispatch_app_work(&self, now: i64) -> Result<bool> {
        let senders: Vec<String> = sqlx::query_scalar(
            "SELECT DISTINCT sender FROM handoff WHERE due <= ?",
        )
        .bind(now)
        .fetch_all(&self.0.work.db)
        .await?;
        let mut changed = false;
        for sender in senders {
            if let Ok(app) = AppId::try_from(sender) {
                changed |= self.dispatch_work(&Sender::App(app), now).await?;
            }
        }
        Ok(changed)
    }
}

async fn seen(
    db: &mut SqliteConnection,
    app: &AppId,
    number: u64,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO chat_seen (app, number) VALUES (?, ?)
         ON CONFLICT(app) DO UPDATE SET number = MAX(number, excluded.number)",
    )
    .bind(app.as_str())
    .bind(i64::try_from(number)?)
    .execute(db)
    .await?;
    Ok(())
}

impl WorkStore {
    async fn reseat(
        &self,
        app: &AppId,
        turn: &Row,
        offer: &Offer,
    ) -> Result<()> {
        let mut tx = self.write().await?;
        sqlx::query(
            "UPDATE chat_seat SET run = ?, heard = 0, turns = 0, ended = NULL
             WHERE app = ? AND agent = ?",
        )
        .bind(&offer.run)
        .bind(app.as_str())
        .bind(turn.agent.to_string())
        .execute(&mut *tx)
        .await?;
        save(&mut tx, turn.id, Some(offer)).await?;
        tx.commit().await?;
        Ok(())
    }
}
