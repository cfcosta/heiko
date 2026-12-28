# Agent loop

The loop is inherited from pi's `agentLoop`
(`packages/agent/src/agent-loop.ts`). The ordering guarantees below are
part of heiko-agent's contract. Where heiko-agent intentionally differs from
pi, a note says so.

## One run

The default driver is `runner::driver::Kernel`. A host can install a
driver with `Agent::with_loop`, including a plugin that fills `heiko.loop`.
Every driver receives one `LoopRun<'run>` with the prepared prompt and
history. Its `begin()` commits the prompt and returns a `RunningSession`.
The driver can inspect `turn()` and `transcript()` between steps.

```rust
let mut session = run.begin().await?;
loop {
    match session.advance().await? {
        Step::Continue(next) => session = next,
        Step::Finished(result) => return Ok(result),
    }
}
```

Each step consumes the session. A finished step carries a
`RunResult<'run>` tied to the same run record by a successful terminal
write. A driver cannot advance that session again, choose a different
stop reason, or substitute a result from another run. An `IdleRun` can
only compact the stored context. The same generated model checks the
default and stepwise drivers in `heiko_agent::testing::loop_model`.

0. Before the run: store it as `running`, start each plugin in
   registration order (`Plugin::start` may change the input, the
   context before it, the instructions and the reasoning effort), then
   open the session with the resulting settings. A plugin that fails to
   start fails the run, which is stored as `failed`
   ([plugins.md](plugins.md)).
1. Store the input and its plugin records atomically. Include any context
   the plugins added before the user's words. Then emit `RunStart`. A
   failed resume before this write restores the prior completion.
2. **Turn loop:**
   1. Emit `TurnStart`.
   2. Build the request from the run's fixed instructions and tools, the
      transcript, and `text.format` if the run is typed. Send it on the
      run's lane.
   3. Stream the response. Each `AssistantEvent` is wrapped as a
      `RunEvent::Message*` and delivered to plugins and subscribers, in
      order and awaited.
   4. After retries, parse the response. A failed or aborted response
      becomes an interrupted exchange. Duplicate call IDs within a
      response also interrupt it before any tool starts.
   5. If a response hit the output limit with calls pending, give each
      an error result asking the model to reissue smaller arguments.
   6. Run the remaining executable calls (see Tool execution).
   7. Persist the closed turn and its usage in one transaction. A steer
      that cuts the response before any block finishes still costs a
      turn. It contributes no empty assistant row.
   8. Check limits and cancellation.
   9. Emit `TurnEnd`.
   10. If the run is continuing, accept at most one steer. Store the
       message, then emit `Steered`. A steer the run could not store
       stays unread.
   11. No tool calls and no steering: ask each plugin's `before_stop`,
       in order. The first that continues adds its text as a user
       message, stores it and then emits `Continued`, up to
       `Limits::max_continuations` times (default 3) per run. A plugin
       error there is reported as `PluginError` and counts as letting
       the run stop.
   12. Offer the context to each plugin's `rewrite_context`, in order
       (the order they were added). The first rewrite is checked, stored as a
       `context` entry with its messages, and becomes the transcript;
       the next request goes in full.
   13. Loop while the model called tools, steering added messages, or a
       plugin continued the run.
3. Store the run's completion before emitting `RunEnd`. Its text comes
   from the last assistant message committed during this start. A resume
   that produces no assistant message returns empty text even if history
   contains an earlier answer. Call each plugin's `finish` and return the
   outcome. If the driver subsequently fails, the supervisor preserves
   the stored completion.

## External agents

The kernel commits the input before handing an `ExternalRunSession` to
a CLI adapter. Both drivers share the turn counter, history, charge
ledger, persistence, continuation hooks and completion path. A CLI can
report results in any order. The session records each started ID once
per batch and derives the tool name from the start. The last result
closes the batch. On cancellation, only outstanding calls get an error
result. Usage reported after the final result is charged without
advancing the counter again.

Each start has its own turn, token, time and continuation limits. The
session counts turns after commit and includes reported plugin usage.
On resume, event numbers continue from the stored turn count. The CLI
adapter uses `wait_for_io` for both reading stdout and waiting for exit.
Cancellation or the session deadline can interrupt either wait. An
adapter finishes processing a line it has already received, including
any storage writes. The session can charge CLI usage only once the CLI
reports it.

## Tool execution

- **Preparation is sequential and follows source order.** For each call:
  1. Look the tool up among the tools declared to the model (`Direct`
     and `ModelOnly`). An unknown tool, or a `Nested` one, yields an
     immediate error result.
  2. Run `prepare_arguments`, if the tool defines it.
  3. Run the coercion pass, then JSON-schema validation. A failure
     yields an error result carrying the validation message.
  4. Run the plugins' `before_tool` seams in registration order:
     - the first plugin that blocks wins;
     - a plugin that returns an error also blocks the call;
     - mutated arguments are validated again. **Deliberate difference
       from pi:** pi runs mutated arguments without validating them again,
       and a test pins that (`agent-loop.test.ts:480`). heiko-agent
       validates them, so a plugin cannot pass the tool arguments that
       the tool's schema rejects.
- **Execution is parallel** across the prepared calls. A tool whose
  `execution_mode()` is `Sequential` makes the whole batch sequential.
  A `Grouped` tool's calls run together, apart from the batch's other
  calls: the batch runs in groups (each grouped tool's calls, and all
  the other calls), one after another, in the order their first calls
  come. `spawn` is grouped, so a sub-agent starts from a working copy
  no other tool is editing.
- **Calls that change one file run in order.** A tool says which file a
  call changes (`AgentTool::mutates`, `write` and `edit` do). The loop
  queues each such call behind the last one made to change the same
  file, in the order the calls were made, before its task starts; it
  waits for that call to end, and other calls run beside it, as pi's
  `file-mutation-queue.ts` does. Nested calls share the batch's queue.
- **Events:** `ToolStart` in source order; `ToolUpdate` while a tool
  runs; `ToolEnd` in completion order.
- **Result messages** are appended in source order.
- **Errors:** a tool that returns `Err` produces a result with
  `is_error = true`. Its text is the error message. A
  `ToolError::Output` carries a whole output instead: the result is
  that output, content and `details`, with `is_error = true` (a failed
  `exec_command` keeps its terminal this way).
- **After each tool:** the plugins' `after_tool_result` seams may patch
  the output field by field.
- **Updates after completion:** a tool that sends updates after its
  future has resolved has those updates ignored.
- **Nested calls:** a running tool can call another with
  `ToolCtx::call`. The loop takes the call while it waits on the batch,
  in the same `select!`, and prepares it as above (lookup among the
  tools callable from tools, repair, validation, `before_tool`), then
  runs it next to the batch's calls. Its events carry the caller's id
  as `parent`, and its id is `<parent>/<n>`. `after_tool_result` runs
  on it, and its result goes back to the caller, never into the
  transcript.
  The batch ends once every call and every nested call has ended. See
  [plugins.md](plugins.md), "Nested calls".

## Coercion before validation

heiko-agent reproduces pi's `validateToolArguments`
(`packages/ai/src/utils/validation.ts:317`):

1. Clone the arguments.
2. `null` on an optional property counts as absent.
3. Lenient conversion as typebox `Value.Convert` does it:
   - a string that parses as a number becomes a number where the schema
     says `number` or `integer`;
   - `"true"` and `"false"` become booleans;
   - a single value becomes a one-element array where the schema says
     `array`.
4. Validate against the compiled schema.

Without the coercion pass, heiko-agent would reject tool calls that pi
accepts today.

## Steering

`Run::steer(msg)` queues a prompt for the active turn. The loop takes
one prompt after the current tool batch, or at once if no batch is
running. It stores the input before emitting `Steered`. A closed turn
returns unread prompts to the front of its session queue in order.

The host opens the steering channel after the first stored message.
It queues each live input and its acknowledgement together. The client
uses the same request ID to distinguish that acknowledgement from the
later read receipt, even if several messages have identical text.
Starting a new turn still happens asynchronously per session.

The inference role for a person, a Heiko report, a background result
and a plugin continuation is `user`. The transcript stores the source
with the input. The interface displays a background result on the tool
card and attributes a plugin continuation to the plugin.

A message that comes while a response streams cuts it short, as Codex's
instant interrupt does (`codex-rs/core/src/session/turn.rs`,
`run_sampling_request`): the person should not wait for the rest of an
answer they moved on from. What finished in the response is kept: its
reasoning, text and tool calls that ended, and the text of an open text
block as far as it streamed. An open reasoning block or tool call is
dropped, since it cannot go back to the model. The kept tool calls run,
then the message is the one the drain takes. A response cut before
anything in it finished leaves no partial response in the transcript.
See `openai-websocket.md` for provider cancellation.

## Cancellation

- Each run owns a `CancellationToken`. Its tool batch receives a child
  token.
- The provider stream is dropped inside `select!`.
- Tools receive the token and must observe it. The loop never drops
  their futures.
- **Deliberate difference from pi:** when a run is cancelled mid-batch,
  every tool call that has no result yet gets a synthetic error result
  ("cancelled"). The transcript never holds orphaned tool calls. pi
  leaves those calls without results (`agent-loop.ts:572`) and repairs
  them later.

## Inference deadline

A run with a timeout shares one absolute deadline across warm-up, model
requests, context repairs and backoff. The runner stops reading a timed-out
response, stores the partial message as aborted, skips its tools and ends
with `Limit(Time)`. Usage already reported is still charged. Hooks and
already running tools retain their cooperative cancellation semantics.

## Retries

- A transient refusal before acceptance or a failed connection before
  dispatch can retry. Quota and billing failures stop immediately. A lost
  connection after dispatch, a provider acknowledgment or streamed content
  rules out automatic replay.
- The default policy allows three attempts per input, including a
  WebSocket recovery. Exponential backoff uses full jitter, a two-second
  base and a 60-second cap. Configure it with `Agent::retry(RetryPolicy)`.
  Honor the longest valid `Retry-After` or `retry-after-ms` delay. If it
  exceeds the cap, return the failure. The wait starts on receipt of
  the hint. A context rewrite changes the input and starts a fresh
  per-input budget.
- All runs using clones of the same built-in client share an additional
  limit on retries, reconnects and fallback. The default bucket holds 16
  reservations and refills at four per second. First attempts remain
  available. When the bucket is empty, the current failure is returned
  and the attempt records `retry_limited`. A reserved retry spends its
  token even if the caller cancels the subsequent wait.
- The provider assigns the error class where the delivery phase and
  provider code are known. The reader also stops after any content, even
  if an adapter labels the error retryable. Context repair can only
  restart an empty response.
- The runner charges every reported usage. A retried failure adds no
  separate transcript entry or turn. Each delayed retry is announced with a
  `RunEvent::Retry { turn, attempt, delay, error }` inside the turn. A
  cancel during the backoff ends the run as cancelled. The compaction
  summary request uses the same policy.
- **Context overflow** (`context_length_exceeded`): offer the context to
  the plugins' `rewrite_context`, in order; after a rewrite,
  retry once. With no rewrite, the run fails, and the plugins' errors
  join its error. See [`compaction.md`](compaction.md).

## Events

```rust
pub enum RunEvent {
    RunStart   { run: RunId, parent: Option<RunId>, agent: Arc<str> },
    TurnStart  { run: RunId, turn: u32 },
    TextDelta  { run: RunId, parent: Option<RunId>, delta: String },
    ThinkingDelta { run: RunId, delta: String },
    ToolCallDelta { run: RunId, call_id: String, json_fragment: String },
    ToolStart  { run: RunId, call_id: String, tool: Arc<str>, args: Value, parent: Option<String> },
    ToolUpdate { run: RunId, call_id: String, partial: Arc<ToolOutput>, parent: Option<String> },
    ToolEnd    { run: RunId, call_id: String, output: Arc<ToolOutput>, is_error: bool, parent: Option<String> },
    TurnEnd    { run: RunId, turn: u32, usage: Usage },
    ContextRewritten { run: RunId, plugin: Arc<str>, tokens_before: u64, tokens_after: u64, trigger: Trigger },  // between turns, in an overflowing turn, or alone for an idle run
    Retry      { run: RunId, turn: u32, attempt: u32, delay: Duration, error: String },
    Continued  { run: RunId, plugin: Arc<str>, message: String },  // between turns
    PluginReport { run: RunId, plugin: Arc<str>, body: Value },  // before the event it explains
    PluginCharged { run: RunId, plugin: Arc<str>, usage: Usage },  // a plugin's own usage, before the next event
    PluginError { run: RunId, plugin: Arc<str>, message: String },
    RunEnd     { run: RunId, parent: Option<RunId>, stop: StopReason, cost: f64 },
}
```

Events from a child run carry `parent`, so one subscriber can follow a
whole workflow tree. A nested tool call's events carry the id of the
call that made it as their `parent`; the model's calls have none.
