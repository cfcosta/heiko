# Public API

These excerpts cover the Rust [agent and session API](../../crates/heiko-agent/src/agent.rs).
See the [session tests](../../crates/heiko-agent/tests/sessions.rs) for complete
examples of typed results, limits and resuming a conversation.

## Clients and store

```rust
let chatgpt = heiko_ai::chatgpt::ChatGpt::new(heiko_ai::chatgpt::Store::open_default()?);
let account = chatgpt.active()?.expect("signed in"); // an AccountId from a finished sign-in
let llm = heiko_ai::client::OpenAi::chatgpt(chatgpt, account);
let store = heiko_store_sqlite::open("runs.db").await?; // a heiko_store::Store
let test_store = heiko_store_sqlite::memory().await?;
```

`Agent::new` takes any [`Llm`](../../crates/heiko-ai/src/llm.rs) by value.
Create [`OpenAi`](../../crates/heiko-ai/src/client.rs) inside a Tokio runtime.
Clones share the connection pool. The ChatGPT client needs a
[sign-in with plan usage enabled](chatgpt-sign-in.md). `OpenAi::refusal()`
reports the latest refusal until a response completes.

For offline tests, [`heiko_testing::scripted::ScriptedModel`](../../crates/heiko-testing/src/lib.rs)
records requests and returns scripted turns. Its clones share one queue.
Use a separate model per run when parallel tests need independent scripts.

## Agent

```rust
// Selected methods. Agent is immutable and cheap to clone.

impl Agent {
    pub fn new(llm: impl Llm) -> Self;
    pub fn name(self, name: &str) -> Self;
    pub fn model(self, id: &str) -> Self;
    pub fn instructions(self, text: impl Into<String>) -> Self;
    pub fn reasoning(self, effort: ReasoningEffort) -> Self;
    pub fn tool(self, t: impl AgentTool) -> Self;
    pub fn tools(self, ts: impl IntoIterator<Item = Arc<dyn AgentTool>>) -> Self;
    pub fn plugin(self, p: impl Plugin) -> Self;
    pub fn limits(self, l: Limits) -> Self;
    pub fn retry(self, p: RetryPolicy) -> Self;       // 3 attempts, 2 s base
    pub fn warmup(self, on: bool) -> Self;            // generate:false on first use
    pub fn clock(self, clock: Clock) -> Self;         // message timestamps for deterministic tests

    pub fn start(&self, input: impl Into<Prompt>, store: &Store) -> Run;
    pub async fn run(&self, input: impl Into<Prompt>, store: &Store) -> Result<Outcome, AgentError>;
    pub async fn run_typed<T>(&self, input: impl Into<Prompt>, store: &Store) -> Result<Typed<T>, AgentError>
    where T: DeserializeOwned + JsonSchema;
    pub fn resume(&self, run: &RunId) -> Resumed;
}
```

`Prompt` starts, resumes or steers a session. Strings convert directly.
Use `Prompt::new(text).images(images)` to send images after the text.

`start` creates a new session. `resume(&id).run(prompt, &store)` continues
a finished session with its transcript, turn numbers and cumulative usage.
Each start has its own limits. Use `Run::steer` to send more input to a
live run. Trying to resume it returns
`AgentError::Store(StoreError::StillRunning(_))`.

The [desktop host](../../crates/heiko-ui/src/host/entering.rs) uses
`NewSession::owned(origin)` to reserve a run ID before the first prompt.
The [session origin](../../crates/heiko-identity/src/lib.rs) fixes the
owner and optional single checkout. A named agent receives automatic
wakeups in its Inbox. Work on a checkout runs in a separate session.

## Run and Outcome

```rust
impl Run {
    pub fn id(&self) -> RunId;
    pub fn events(&mut self) -> impl Stream<Item = RunEvent> + '_;
    pub fn steer(&self, msg: impl Into<Prompt>);
    pub fn control(&self) -> RunControl;
    pub fn cancel(&self);
    pub async fn outcome(self) -> Result<Outcome, AgentError>;
}

pub struct Outcome {
    pub run: RunId,
    pub text: String,
    pub stop: StopReason,        // Stop | Limit(LimitKind) | Cancelled | Error(String)
    pub usage: Usage,            // includes usage.cost
    pub request: Settings,       // last request settings
    pub finish_reports: Vec<(Arc<str>, serde_json::Value)>,
}

pub struct Typed<T> { pub value: T, pub outcome: Outcome }
impl<T: Serialize> Typed<T> { pub fn json(&self) -> String; }
```

## Tools

The [tool API](../../crates/heiko-agent/src/tool.rs) includes the
`typed` adapter for tools with a Rust argument type.

```rust
#[async_trait]
pub trait AgentTool: Send + Sync + 'static {
    fn name(&self) -> &str;
    fn description(&self) -> &str;
    fn parameters(&self) -> &serde_json::Value;           // strict form when supported
    fn execution_mode(&self) -> ExecutionMode { ExecutionMode::Parallel }
    fn exposure(&self) -> Exposure { Exposure::Direct }      // Direct, Nested or ModelOnly
    fn output_schema(&self) -> Option<&Value> { None }       // the shape of `structured`
    fn mutates(&self, _args: &Value) -> Option<std::path::PathBuf> { None }
    async fn call(&self, args: Value, ctx: ToolCtx) -> Result<ToolOutput, ToolError>;
}

pub struct ToolOutput {
    pub content: Vec<InputBlock>,     // what the model sees
    pub details: Option<Value>,       // for interfaces and plugins
    pub structured: Option<Value>,    // for a calling tool
}

#[async_trait]
pub trait TypedTool: Send + Sync + 'static {
    type Args: DeserializeOwned + JsonSchema + Send;
    const NAME: &'static str;
    const DESCRIPTION: &'static str;
    async fn call(&self, args: Self::Args, ctx: ToolCtx) -> Result<ToolOutput, ToolError>;
}

pub struct ToolCtx { pub cancel: CancellationToken, pub updates: ToolUpdates, pub run: RunId, /* private fields */ }
```

[`ToolError`](../../crates/heiko-agent/src/error.rs) accepts I/O, JSON
and Tokio join errors through `?`, as well as `String` and `&str` messages.
Wrap other errors with `ToolError::other`. The model reads the error's
`Display` as the tool result. `ToolError::output(ToolOutput)` keeps the
output's text and details, as `exec_command` does for a non-zero exit.

`PluginError` also converts store errors and `PluginCtx::ask`'s `AskError`.
The loop reports hook failures as `RunEvent::PluginError` with their
chain of sources.

## Plugins

[`Plugin` and `PluginRun`](../../crates/heiko-agent/src/plugin.rs) can
inspect and block calls. For [nested calls](plugins.md#nested-calls) made
with `ToolCtx::call(name, args)`, `parent` identifies the calling tool's
invocation.

```rust
pub struct ToolCall { pub id: String, pub name: String, pub args: Value, pub parent: Option<String> }
pub enum Decision { Allow, Block(String) }   // a Block's reason is the result the model sees
```

## Limits

```rust
Limits::default()
    .max_turns(30)
    .max_tokens(400_000)
    .timeout(Duration::from_secs(900))
```

Token and turn limits are checked after every turn against actual usage.
The [token limit](../../crates/heiko-agent/src/limits.rs) includes input,
output and cached tokens.
The timeout also interrupts model warm-up, streaming and retry waits.
Already running tools finish cooperatively, and persistence and plugin
cleanup can extend past the limit.

## Typed results

`run_typed::<T>` produces the model's answer as a value of type `T`.

1. It derives the schema of `T` with `schemars`.
2. The [strict schema rewrite](../../crates/heiko-agent/src/schema.rs)
   inlines local references, requires every property, represents optional
   fields as nullable and sets `additionalProperties: false`. Recursive
   types fail with `AgentError::OutputSchema` before inference.
3. It sends the result as `text: { format: { type: "json_schema", name,
   schema, strict: true } }`.

Tools stay available during a typed run. Only the final message must
match `T`. A final message that does not parse fails the run with
`AgentError::Output`, which keeps the `Outcome`.

## Examples

### Typed pipeline with parallel steps

```rust
#[derive(Deserialize, Serialize, JsonSchema)]
struct Changes { features: Vec<String>, fixes: Vec<String>, breaking: Vec<String> }
#[derive(Deserialize, JsonSchema)]
struct Review { approved: bool, problems: Vec<String> }

let changes = scanner.run_typed::<Changes>("v1.4.0..v1.5.0", &store).await?;
let (terse, detailed) = tokio::try_join!(
    writer.run(format!("Terse style.\n{}", changes.json()), &store),
    writer.run(format!("Detailed style.\n{}", changes.json()), &store),
)?;
for draft in [&terse, &detailed] {
    let review = reviewer
        .run_typed::<Review>(format!("{}\n---\n{}", changes.json(), draft.text), &store)
        .await?;
    if review.value.approved { return Ok(draft.text.clone()); }
}
```

### Stream a run and continue the conversation

Read [events](../../crates/heiko-agent/src/event.rs) before calling
`outcome()`, which drops any unread events.

```rust
use futures_util::StreamExt;
use heiko_agent::{agent::Agent, event::RunEvent};

let agent = Agent::new(llm);
let mut run = agent.start("Explain retry jitter.", &store);
while let Some(event) = run.events().next().await {
    if let RunEvent::TextDelta { delta, .. } = event {
        print!("{delta}");
    }
}
let first = run.outcome().await?;
let next = agent.resume(&first.run).run("Give an example.", &store).await?;
```

### Test a conversation offline

The [scripted model](../../crates/heiko-scripted/src/lib.rs) runs without
credentials. Use `block_on_io` with the [SQLite store](../../crates/heiko-store-sqlite/src/lib.rs).

```rust
#[test]
fn a_reply_stays_in_the_same_session() {
    use heiko_agent::agent::Agent;
    use heiko_testing::{block_on_io, scripted::ScriptedModel};

    block_on_io(async {
        let store = heiko_store_sqlite::memory().await.unwrap();
        let llm = ScriptedModel::new()
            .turn(|t| t.text("Which day?"))
            .turn(|t| t.text("Tuesday."));
        let agent = Agent::new(llm.clone());
        let first = agent.run("Plan a meeting.", &store).await.unwrap();
        let next = agent.resume(&first.run).run("Tuesday", &store).await.unwrap();
        assert_eq!(next.run, first.run);
        assert_eq!(next.text, "Tuesday.");
        llm.assert_exhausted();
    });
}
```

See the [plugin tests](../../crates/heiko-agent/tests/plugin.rs) for
scripted tool calls and guards.
