//! A readable projection of the working context. The file has no authority.
//! A model can propose one structured edit against the view it was given.
//! Only the loop can apply it, after persisting the complete tool batch.

mod edit;
mod tool;

use std::{
    fmt::Write as _,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use edit::Queued;
use heiko_ai::message::{AssistantBlock, InputBlock, Message, UserContent};
use heiko_store::{MessageId, Positions, Revision};

use crate::{
    context::Exchanges,
    plugin::{Rewrite, RunPlan},
    runner::Clock,
};

pub const PLUGIN_NAME: &str = "heiko-context-mirror";
pub const MIRROR_REL_PATH: &str = ".heiko/context.md";

struct Group {
    id: MessageId,
    rows: std::ops::Range<usize>,
    protected: bool,
}

struct View {
    revision: Revision,
    groups: Vec<Group>,
    text: Arc<str>,
}

#[derive(Default)]
enum Access {
    #[default]
    Closed,
    Rendered(View),
    Available {
        view: View,
        next: Revision,
    },
    Queued(Queued),
}

pub(crate) struct ContextMirror {
    path: PathBuf,
    access: Arc<Mutex<Access>>,
}

impl ContextMirror {
    pub(crate) fn install(
        root: &Path,
        plan: &mut RunPlan,
        clock: Clock,
    ) -> Self {
        let access = Arc::new(Mutex::new(Access::Closed));
        plan.add_tool(Arc::new(tool::Context::new(access.clone(), clock)));
        Self {
            path: root.join(MIRROR_REL_PATH),
            access,
        }
    }

    pub(crate) async fn write(
        &self,
        messages: &[Message],
        positions: &Positions,
        active: Option<MessageId>,
    ) -> Result<(), String> {
        *self.access.lock().expect("not poisoned") = Access::Closed;
        let view = View::render(messages, positions, active)?;
        let text = view.text.clone();
        *self.access.lock().expect("not poisoned") = Access::Rendered(view);
        heiko_ai::files::write_private_async(&self.path, text.as_bytes())
            .await
            .map_err(|error| error.to_string())
    }

    /// A complete batch adds its assistant and one result per call. A
    /// steer or compaction after the batch invalidates the forecast.
    pub(crate) fn begin_batch(&self, calls: usize) {
        let mut state = self.access.lock().expect("not poisoned");
        if let Access::Rendered(view) = std::mem::take(&mut *state) {
            let next = Revision(view.revision.0 + 1 + calls);
            *state = Access::Available { view, next };
        }
    }

    pub(crate) fn end_batch(&self, length: usize) -> Option<Rewrite> {
        match std::mem::take(&mut *self.access.lock().expect("not poisoned")) {
            Access::Queued(edit) => Some(edit.finish(length)),
            _ => None,
        }
    }
}

impl View {
    fn render(
        messages: &[Message],
        positions: &Positions,
        active: Option<MessageId>,
    ) -> Result<Self, String> {
        let exchanges =
            Exchanges::parse(messages).map_err(|error| error.to_string())?;
        let revision = positions.revision();
        let mut text = format!("# Context · revision {}\n", revision.0);
        let mut groups = Vec::new();
        for rows in exchanges.iter() {
            let id = positions.ids()[rows.start];
            let protected = Some(id) == active;
            let label = if protected {
                " · current request (protected)"
            } else {
                ""
            };
            let _ = writeln!(text, "\n## Exchange {}{label}", id.0);
            for message in &messages[rows.clone()] {
                render_message(&mut text, message);
            }
            groups.push(Group {
                id,
                rows,
                protected,
            });
        }
        Ok(Self {
            revision,
            groups,
            text: text.into(),
        })
    }
}

/// A recursive inference has a separate, read-only trace.
pub async fn write_crew_mirror(
    root: &Path,
    trace: uuid::Uuid,
    messages: &[Message],
) -> std::io::Result<String> {
    let relative = format!(".heiko/crew/{trace}/context.md");
    let mut text = String::from("# Inference trace\n");
    for message in messages {
        render_message(&mut text, message);
    }
    heiko_ai::files::write_private_async(
        &root.join(&relative),
        text.as_bytes(),
    )
    .await?;
    Ok(relative)
}

fn render_message(text: &mut String, message: &Message) {
    fn body(out: &mut String, value: &str) {
        for line in value.lines() {
            let _ = writeln!(out, "> {line}");
        }
    }
    fn blocks(out: &mut String, blocks: &[InputBlock]) {
        for block in blocks {
            match block {
                InputBlock::Text(value) => body(out, &value.text),
                InputBlock::Image(image) => {
                    let _ = writeln!(out, "> [image {}]", image.mime_type);
                }
            }
        }
    }
    match message {
        Message::User(user) => {
            text.push_str("\n### User\n");
            match &user.content {
                UserContent::Text(value) => body(text, value),
                UserContent::Blocks(input) => blocks(text, input),
            }
        }
        Message::Assistant(reply) => {
            text.push_str("\n### Assistant\n");
            for block in &reply.content {
                match block {
                    AssistantBlock::Text(value) => body(text, &value.text),
                    AssistantBlock::Thinking(_) => {}
                    AssistantBlock::ToolCall(call) => {
                        let _ = writeln!(
                            text,
                            "> Tool {} ({})",
                            call.name, call.id
                        );
                        body(
                            text,
                            &serde_json::to_string(&call.arguments)
                                .expect("JSON arguments serialize"),
                        );
                    }
                }
            }
        }
        Message::ToolResult(result) => {
            let _ = writeln!(
                text,
                "\n### {} ({}){}",
                result.tool_name,
                result.tool_call_id,
                if result.is_error { " · failed" } else { "" }
            );
            if result.tool_name == "context" {
                text.push_str("> [context operation]\n");
            } else {
                blocks(text, &result.content);
            }
        }
    }
}

/// An overflow may evict one complete tool batch before any later steer.
pub(crate) fn rollback_range(
    messages: &[Message],
) -> Option<std::ops::Range<usize>> {
    let exchange = Exchanges::parse(messages)
        .ok()?
        .iter()
        .rev()
        .find(|range| !matches!(messages[range.start], Message::User(_)))?;
    (exchange.len() > 1 && exchange.start > 0).then_some(exchange)
}

#[cfg(test)]
mod tests;
