//! Whether a key works, before it is kept (ADR 0098).
//!
//! Listing the models does not tell: some providers list them to anybody.
//! Only a real question does, so the check asks for a few tokens and hangs
//! up as soon as the provider starts to answer.

use std::time::Duration;

use heiko_ai_types::providers::{SoldModel, Tier};

use super::{Connection, Local};
use crate::{
    http::{self, Dialer, Request},
    message::{Message, UserContent, UserMessage},
    responses::request::Settings,
    retry::Recovery,
};

const TIMEOUT: Duration = Duration::from_secs(30);
const MAX_REFUSAL_BYTES: usize = 64 * 1024;
/// OpenAI takes no less than this.
const FEW_TOKENS: u32 = 16;

impl Connection {
    /// Asks a model for a few tokens over TLS or, here, plain HTTP. The
    /// error is for the person, and never holds the key.
    pub async fn check(&self) -> Result<(), String> {
        self.check_over(&Local).await
    }

    pub async fn check_over<D: Dialer>(
        &self,
        dialer: &D,
    ) -> Result<(), String> {
        let asked = tokio::time::timeout(TIMEOUT, self.ask_each(dialer)).await;
        asked
            .unwrap_or_else(|_| {
                Err(format!("{} did not answer in time.", self.name))
            })
            .map_err(|message| match &self.key {
                Some(key) => message.replace(key.as_str(), "…"),
                None => message,
            })
    }

    /// An account may lack one model and have the next, so up to three are
    /// asked. What is wrong with the key is wrong for all of them.
    async fn ask_each<D: Dialer>(&self, dialer: &D) -> Result<(), String> {
        let mut trouble = format!("{} has no model to try.", self.name);
        for model in self.samples() {
            let answer = self.ask(dialer, model).await.map_err(|error| {
                format!("Could not reach {}: {error}", self.name)
            })?;
            let Some((status, body)) = answer else {
                return Ok(());
            };
            let (_, message, refusal) = self.classify(status, &body);
            trouble = message;
            match refusal.map(|refusal| refusal.recovery) {
                Some(Recovery::SignInAgain) => {
                    return Err(format!(
                        "{} did not accept this key.",
                        self.name
                    ));
                }
                Some(Recovery::UsageLimit) => break,
                // Too many requests, or a bad minute: they know the key.
                _ if status == 429 || status >= 500 => return Ok(()),
                _ => {}
            }
        }
        Err(trouble)
    }

    fn samples(&self) -> Vec<&SoldModel> {
        let of = |tier| self.models.iter().find(|m| m.tier == Some(tier));
        let mut samples: Vec<_> = [Tier::Fast, Tier::Balanced, Tier::Deep]
            .into_iter()
            .filter_map(of)
            .collect();
        if samples.is_empty() {
            samples.extend(self.models.first());
        }
        samples
    }

    /// The status and the words of a refusal, or nothing for an answer.
    async fn ask<D: Dialer>(
        &self,
        dialer: &D,
        model: &SoldModel,
    ) -> std::io::Result<Option<(u16, String)>> {
        let settings = Settings {
            model: format!("{}:{}", self.provider, model.id),
            max_output_tokens: Some(FEW_TOKENS),
            ..Settings::default()
        };
        let question =
            Message::User(UserMessage::new(UserContent::Text("Hi".into()), 0));
        let body = self.body(&settings, &[question]);
        let request = Request::post_json(self.endpoint(), &body)
            .header("accept", "text/event-stream");
        let mut answer = http::open(dialer, &self.signed(request)).await?;
        if answer.is_success() {
            return Ok(None);
        }
        let status = answer.status;
        let body = answer.read_limited(MAX_REFUSAL_BYTES, TIMEOUT).await?;
        Ok(Some((status, String::from_utf8_lossy(&body).into_owned())))
    }
}
