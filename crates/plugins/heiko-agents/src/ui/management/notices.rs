//! A question belongs to one agent, even when two inboxes use the same notice ID.
use heiko_ui_plugin::{
    agents::{
        Choices,
        work::{CheckoutListing, RepositoryDecision},
    },
    client_surface::{
        ClientActionHost,
        ClientSurfaceHost,
        InputKind,
        InputSlot,
        MountedNativeSlot,
        NativeSlot,
        display_capped as display,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{
    AgentPage,
    ClientSurfaceExt,
    Controls,
    KEY,
    NAME,
    Submission,
    Target,
};
use crate::{
    AgentAction,
    AgentId,
    MessageText,
    NoticeId,
    NoticeKind,
    Overview,
};
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(deny_unknown_fields)]
pub(super) struct NoticeTarget {
    agent: AgentId,
    notice_id: NoticeId,
}

impl NoticeTarget {
    pub(super) fn input_key(self) -> String {
        format!("agent-answer/{}/{}", self.agent, self.notice_id)
    }
    fn slot(self) -> String {
        format!(
            "native/agent-notice-answer/{}/{}",
            self.agent, self.notice_id
        )
    }
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum NoticeBody<'a> {
    Note { text: &'a str },
    Repository { repo: &'a str, clone_required: bool },
    Choices { text: &'a str, choices: &'a Choices },
    FreeText { text: &'a str, can_submit: bool },
}

#[derive(Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum NoticeDelivery {
    Ready,
    Pending,
    Failed { error: String },
}

#[derive(Serialize)]
pub(super) struct AgentNoticeRow<'a> {
    agent_name: &'a str,
    #[serde(flatten)]
    target: NoticeTarget,
    #[serde(flatten)]
    body: NoticeBody<'a>,
    delivery: NoticeDelivery,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Response {
    Dismiss,
    Repository(RepositoryDecision),
    Choose(MessageText),
    Submit,
}

impl NoticeTarget {
    fn from_input(key: &str) -> Option<Self> {
        let (agent, notice) =
            key.strip_prefix("agent-answer/")?.split_once('/')?;
        Some(Self {
            agent: agent.parse().ok()?,
            notice_id: notice.parse().ok()?,
        })
    }

    fn kind(self, data: &Overview, page: AgentPage) -> Option<&NoticeKind> {
        data.notice_agents(page.notice_scope()?)
            .find(|a| a.id == self.agent)?
            .notices
            .iter()
            .find(|n| n.id == self.notice_id)
            .map(|n| &n.kind)
    }

    pub(super) fn respond(
        self,
        host: &mut dyn ClientActionHost,
        controls: &mut Controls,
        data: &Overview,
        page: AgentPage,
        response: Response,
    ) -> Option<()> {
        let notice = self.notice_id;
        let kind = self.kind(data, page)?;
        let action = match (kind, response) {
            (
                NoticeKind::Note | NoticeKind::Reminder { .. },
                Response::Dismiss,
            ) => AgentAction::Dismiss(notice),
            (NoticeKind::Repository { .. }, Response::Repository(decision)) => {
                AgentAction::Repository { notice, decision }
            }
            (NoticeKind::Choices { .. }, Response::Choose(answer))
                if kind.accepts(&answer) =>
            {
                AgentAction::Answer { notice, answer }
            }
            (NoticeKind::FreeText, Response::Submit) => AgentAction::Answer {
                notice,
                answer: MessageText::try_from(
                    host.plugin_input_draft(&self.input_key())?,
                )
                .ok()?,
            },
            _ => return None,
        };
        let request = controls.begin(host, Target::Notice(self))?;
        host.emit_plugin_act_with_request(
            NAME,
            json!(action.for_agent(self.agent)),
            Some(request),
        );
        Some(())
    }

    fn mount(self) -> MountedNativeSlot {
        let key = self.input_key();
        let input = InputSlot {
            dom_key: key.clone(),
            field_key: key,
            label: format!("{} answer for {}", self.agent, self.notice_id),
            placeholder: "Your answer".into(),
            kind: InputKind::Line(String::new()),
            on_change: None,
            on_submit: Some(json!({
                "kind": "agent_notice",
                "target": self,
                "reply": "submit",
            })),
        };
        MountedNativeSlot::keyed(
            self.slot(),
            NativeSlot::BoundInput {
                surface: KEY,
                input,
            },
        )
    }
}

pub(super) fn can_edit(host: &dyn ClientSurfaceHost, key: &str) -> bool {
    let Some(target) = NoticeTarget::from_input(key) else {
        return false;
    };
    let Some(page) = AgentPage::current(host) else {
        return false;
    };
    let Some(catalog) = host.catalog_plugin_data(NAME) else {
        return false;
    };
    matches!(target.kind(catalog.get(), page), Some(NoticeKind::FreeText))
        && !host
            .local_ui::<Controls>(NAME, KEY)
            .requests
            .get(&Target::Notice(target))
            .is_some_and(Submission::pending)
}

impl Controls {
    pub(super) fn notices<'a>(
        &self,
        host: &dyn ClientSurfaceHost,
        data: &'a Overview,
        page: AgentPage,
        slots: &mut Vec<MountedNativeSlot>,
    ) -> Vec<AgentNoticeRow<'a>> {
        let mut rows = Vec::new();
        let Some(scope) = page.notice_scope() else {
            return rows;
        };
        for agent in data.notice_agents(scope) {
            for notice in &agent.notices {
                let target = NoticeTarget {
                    agent: agent.id,
                    notice_id: notice.id,
                };
                let delivery = match self.requests.get(&Target::Notice(target))
                {
                    Some(save) if save.pending() => NoticeDelivery::Pending,
                    Some(save) if let Some(error) = save.error() => {
                        NoticeDelivery::Failed {
                            error: display(error, 240),
                        }
                    }
                    _ => NoticeDelivery::Ready,
                };
                let text = notice.text.as_str();
                let body = match &notice.kind {
                    NoticeKind::Note | NoticeKind::Reminder { .. } => {
                        NoticeBody::Note { text }
                    }
                    NoticeKind::Repository { request } => {
                        NoticeBody::Repository {
                            repo: request.repo.as_str(),
                            clone_required: matches!(
                                request.listing,
                                CheckoutListing::Unlisted
                            ),
                        }
                    }
                    NoticeKind::Choices { choices } => {
                        NoticeBody::Choices { text, choices }
                    }
                    NoticeKind::FreeText => {
                        slots.push(target.mount());
                        let can_submit = host
                            .plugin_input_draft(&target.input_key())
                            .is_some_and(|raw| {
                                MessageText::try_from(raw).is_ok()
                            });
                        NoticeBody::FreeText { text, can_submit }
                    }
                };
                rows.push(AgentNoticeRow {
                    target,
                    agent_name: &agent.name,
                    body,
                    delivery,
                });
            }
        }
        rows
    }
}
