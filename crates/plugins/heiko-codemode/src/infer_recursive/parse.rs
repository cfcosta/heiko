//! Input parsing and JSON schemas for single and batched `tools.infer` calls.

use heiko_ai::responses::request::ReasoningEffort;
use serde_json::{Map, Value, json};

use crate::inference::{InferRequest, parse_effort, parse_model_choice};

/// Maximum recursion depth for `tools.infer({ depth = ... })`.
pub const MAX_DEPTH: u8 = 3;

/// Maximum number of items in a single `tools.infer({ batch = { ... } })` call.
pub const MAX_BATCH_ITEMS: usize = 256;

/// Maximum concurrency allowed for a single batch call before applying the
/// shared admission semaphore.
pub const MAX_BATCH_CONCURRENCY: usize = 64;

/// One validated inference request with optional recursion depth.
#[derive(Debug, Clone, PartialEq)]
pub struct SingleInferRequest {
    pub request: InferRequest,
    pub depth: u8,
}

/// Validated batch of concurrent inference requests.
#[derive(Debug, Clone, PartialEq)]
pub struct BatchInferRequest {
    pub items: Vec<SingleInferRequest>,
    pub concurrency: Option<usize>,
}

/// Parsed input to `tools.infer`: either a single request or a parallel batch.
#[derive(Debug, Clone, PartialEq)]
pub enum InferInput {
    Single(SingleInferRequest),
    Batch(BatchInferRequest),
}

fn parse_depth(value: Option<Value>) -> Result<Option<u8>, String> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(num)) => {
            let Some(n) = num.as_u64() else {
                return Err("depth must be a non-negative integer".into());
            };
            Ok(Some(n.min(u64::from(u8::MAX)) as u8))
        }
        Some(_) => Err("depth must be a non-negative integer".into()),
    }
}

fn parse_concurrency(value: Option<Value>) -> Result<Option<usize>, String> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(num)) => {
            let Some(n) = num.as_u64() else {
                return Err("concurrency must be a positive integer".into());
            };
            if n == 0 || n as usize > MAX_BATCH_CONCURRENCY {
                return Err(format!(
                    "concurrency must be between 1 and {MAX_BATCH_CONCURRENCY}"
                ));
            }
            Ok(Some(n as usize))
        }
        Some(_) => Err("concurrency must be a positive integer".into()),
    }
}

fn parse_single_object(
    mut fields: Map<String, Value>,
    default_depth: u8,
    default_model: Option<&str>,
    default_effort: Option<ReasoningEffort>,
) -> Result<SingleInferRequest, String> {
    if let Some(key) = fields.keys().find(|key| {
        !matches!(
            key.as_str(),
            "task" | "context" | "schema" | "effort" | "model" | "depth"
        )
    }) {
        return Err(format!("unknown infer argument: {key}"));
    }
    let depth = parse_depth(fields.remove("depth"))?.unwrap_or(default_depth);
    let mut request = InferRequest::parse(Value::Object(fields))?;
    if request.model.is_none() {
        request.model = default_model.map(str::to_owned);
    }
    if request.effort.is_none() {
        request.effort = default_effort;
    }
    Ok(SingleInferRequest { request, depth })
}

/// Parses either a single `tools.infer` request or a `batch` request.
pub fn parse_infer_input(args: Value) -> Result<InferInput, String> {
    let Value::Object(mut fields) = args else {
        return Err("infer arguments must be an object".into());
    };
    let has_batch = fields.get("batch").is_some_and(|value| !value.is_null());
    if has_batch {
        if fields.contains_key("task")
            || fields.contains_key("context")
            || fields.contains_key("schema")
        {
            return Err(
                "cannot combine `batch` with single-request fields (`task`, `context`, `schema`)"
                    .into(),
            );
        }
        if let Some(key) = fields.keys().find(|key| {
            !matches!(
                key.as_str(),
                "batch" | "concurrency" | "model" | "effort" | "depth"
            )
        }) {
            return Err(format!("unknown infer argument: {key}"));
        }
        let concurrency = parse_concurrency(fields.remove("concurrency"))?;
        let default_model = parse_model_choice(fields.remove("model"))
            .map_err(str::to_owned)?;
        let default_effort =
            parse_effort(fields.remove("effort")).map_err(str::to_owned)?;
        let default_depth = parse_depth(fields.remove("depth"))?.unwrap_or(0);
        let Value::Array(raw_items) = fields.remove("batch").unwrap() else {
            return Err("batch must be an array of infer requests".into());
        };
        if raw_items.len() > MAX_BATCH_ITEMS {
            return Err(format!(
                "batch exceeds maximum of {MAX_BATCH_ITEMS} items"
            ));
        }
        let mut items = Vec::with_capacity(raw_items.len());
        for (idx, item) in raw_items.into_iter().enumerate() {
            let Value::Object(item_fields) = item else {
                return Err(format!("batch item {idx} must be an object"));
            };
            let parsed = parse_single_object(
                item_fields,
                default_depth,
                default_model.as_deref(),
                default_effort,
            )
            .map_err(|error| format!("batch item {idx}: {error}"))?;
            items.push(parsed);
        }
        Ok(InferInput::Batch(BatchInferRequest { items, concurrency }))
    } else {
        fields.remove("batch");
        let single = parse_single_object(fields, 0, None, None)?;
        Ok(InferInput::Single(single))
    }
}

/// Parameter schema for the unified `tools.infer` tool.
pub fn infer_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "task": {
                "type": "string",
                "description": "The independent task for single-request inference."
            },
            "context": {
                "description": "Explicit JSON context for single-request inference; null is allowed."
            },
            "schema": {
                "description": "Optional JSON Schema for the answer, or null."
            },
            "depth": {
                "type": "integer",
                "minimum": 0,
                "maximum": MAX_DEPTH,
                "description": "Optional recursion depth (0 = stateless leaf call, 1..=3 = nested codemode-only RLM loop)."
            },
            "effort": {
                "type": "string",
                "description": "Optional reasoning effort: none, minimal, low, medium, high, xhigh or max."
            },
            "model": {
                "type": "string",
                "description": "Optional model override by id or family."
            },
            "batch": {
                "type": "array",
                "description": "Batch of independent inference requests executed concurrently in input order.",
                "items": {
                    "type": "object",
                    "properties": {
                        "task": {"type": "string"},
                        "context": {},
                        "schema": {},
                        "depth": {
                            "type": "integer",
                            "minimum": 0,
                            "maximum": MAX_DEPTH
                        },
                        "effort": {"type": "string"},
                        "model": {"type": "string"}
                    },
                    "required": ["task", "context"],
                    "additionalProperties": false
                }
            },
            "concurrency": {
                "type": "integer",
                "minimum": 1,
                "maximum": MAX_BATCH_CONCURRENCY,
                "description": "Optional maximum concurrent batch items (bounded by the shared admission semaphore)."
            }
        },
        "additionalProperties": false
    })
}

/// What a recursive worker designated with `final_artifact`.
fn final_artifact_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "handle": {"type": "string"},
            "id": {"type": "string"},
            "digest": {"type": "string"},
            "size_bytes": {"type": "integer"}
        },
        "required": ["handle", "id", "digest", "size_bytes"]
    })
}

/// Output schema for `tools.infer`, covering both single and batch envelopes.
pub fn infer_output_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "ok": {"type": "boolean"},
            "value": {},
            "results": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "ok": {"type": "boolean"},
                        "value": {},
                        "trace_id": {"type": "string"},
                        "usage": {"type": "object"},
                        "error": {"type": ["string", "null"]},
                        "warning": {"type": ["string", "null"]},
                        "artifact": final_artifact_schema()
                    },
                    "required": ["ok", "value", "trace_id", "usage", "error"]
                }
            },
            "trace_id": {"type": "string"},
            "usage": {"type": "object"},
            "error": {"type": ["string", "null"]},
            "warning": {"type": ["string", "null"]},
            "artifact": final_artifact_schema(),
            "trace_available": {"type":"boolean","description":"Read this trace with tools.context({op=\"read\",trace_id=result.trace_id})."}
        },
        "required": ["ok", "usage"],
        "additionalProperties": false
    })
}
