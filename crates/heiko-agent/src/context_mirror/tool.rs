use std::sync::{Arc, Mutex};

use heiko_store::Revision;
use serde_json::{Value, json};

use super::{
    Access,
    Clock,
    TraceWriter,
    View,
    edit::{Action, Request},
};
use crate::tool::{AgentTool, ToolCtx, ToolError, ToolOutput};

pub(super) struct Context {
    access: Arc<Mutex<Access>>,
    clock: Clock,
    traces: TraceWriter,
    parameters: Value,
    output: Value,
}

impl Context {
    pub(super) fn new(
        access: Arc<Mutex<Access>>,
        clock: Clock,
        traces: TraceWriter,
    ) -> Self {
        let parameters = json!({
            "type":"object",
            "properties":{
                "op":{"type":"string","enum":["read","note","prune","summarize","rewind"]},
                "trace_id":{"type":"string","description":"Read a recursive inference by its trace_id."},
                "offset":{"type":"integer","minimum":0,"description":"Read from this byte offset."},
                "revision":{"type":"integer","minimum":1,"description":"Revision of the view to edit."},
                "ids":{"type":"array","items":{"type":"integer","minimum":1},"description":"Exchange IDs in displayed order."},
                "after":{"type":"integer","minimum":1,"description":"Last exchange to keep on rewind."},
                "text":{"type":"string","description":"Note or summary of at most 8192 bytes."}
            },
            "required":["op"],"additionalProperties":false,
        });
        Self {
            access,
            clock,
            traces,
            parameters,
            output: json!({
                "type":"object",
                "properties":{
                    "text":{"type":"string"},
                    "revision":{"type":"integer"},
                    "trace_id":{"type":"string"},
                    "next_revision":{"type":"integer"},
                    "next_offset":{"type":["integer","null"]},
                    "queued":{"type":"boolean"}
                },
                "additionalProperties":false,
            }),
        }
    }
}

#[async_trait::async_trait]
impl AgentTool for Context {
    fn name(&self) -> &str {
        "context"
    }
    fn description(&self) -> &str {
        "Read the working transcript or queue one edit per turn. Use op=read with optional offset and trace_id (read-only inference). \
        Use revision for an edit in the same batch, or next_revision on the next turn. \
        note adds text. prune removes ids. summarize replaces consecutive ids with text. \
        rewind keeps through after and adds text. Edits affect model context only. \
        They cannot undo tool effects or remove the current request."
    }
    fn parameters(&self) -> &Value {
        &self.parameters
    }
    fn output_schema(&self) -> Option<&Value> {
        Some(&self.output)
    }
    fn execution_mode(&self) -> crate::tool::ExecutionMode {
        crate::tool::ExecutionMode::Sequential
    }
    async fn call(
        &self,
        args: Value,
        _ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let request: Request =
            serde_json::from_value(args).map_err(|error| error.to_string())?;
        let (trace, offset) = {
            let mut state = self.access.lock().expect("not poisoned");
            let (view, next) = match &*state {
                Access::Available { view, next } => (view, *next),
                Access::Queued(_) => {
                    return Err(
                        "a context edit is already queued for this batch"
                            .into(),
                    );
                }
                _ => {
                    return Err(
                        "context is unavailable outside the current tool batch"
                            .into(),
                    );
                }
            };
            match view.compile(request, (self.clock)())? {
                Action::Page(offset) => return view.page(offset, next),
                Action::Trace(id, offset) => (id, offset),
                Action::Queue(edit) => {
                    *state = Access::Queued(edit);
                    return Ok(ToolOutput {
                        structured: Some(json!({"queued":true})),
                        ..ToolOutput::text(
                            "Context edit queued for the end of this tool batch.",
                        )
                    });
                }
            }
        };
        let (text, next) = self.traces.read(trace, offset).await?;
        Ok(page(
            json!({"text":text,"trace_id":trace,"next_offset":next}),
        ))
    }
}

impl View {
    fn page(
        &self,
        offset: usize,
        next: Revision,
    ) -> Result<ToolOutput, ToolError> {
        if !self.text.is_char_boundary(offset) {
            return Err(
                "read offset must be a UTF-8 boundary in this view".into()
            );
        }
        let end = self.text.floor_char_boundary(
            (offset + super::traces::PAGE).min(self.text.len()),
        );
        let value = json!({
            "revision":self.revision,"next_revision":next,
            "text":&self.text[offset..end],
            "next_offset":(end<self.text.len()).then_some(end),
        });
        Ok(page(value))
    }
}

fn page(value: Value) -> ToolOutput {
    ToolOutput {
        structured: Some(value.clone()),
        ..ToolOutput::text(value.to_string())
    }
}
