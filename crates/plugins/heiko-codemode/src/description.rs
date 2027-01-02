//! The `codemode` tool's description and argument text. Fixed for the
//! agent: it never lists tools, so the prompt cache holds across runs
//! and as servers connect.

/// The plugin's name, under which its store records are kept.
pub use heiko_luau::PLUGIN;

/// The tool's name.
pub const NAME: &str = "codemode";

/// The description of the `code` argument.
pub const CODE_DESCRIPTION: &str = "Raw Luau source (function body; `return` works). \
Use `=` in tables (`{ cmd = [=[...]=] }`), never `:`; wrap shell commands/regexes/multiline strings \
in `[=[ ... ]=]` (never backticks or `'''`/`\"\"\"`). Optional first line: `-- @options: {\"max_output_tokens\": 1000, \"timeout_ms\": 60000}`.";

/// pi's `DESCRIPTION_INTRO`, rewritten and tightened for Luau.
pub const INTRO: &str = r#"Run Luau code to orchestrate and compose tool calls
- Fresh sandbox (256 MB memory limit; no direct file I/O, processes, network, or timers).
- Callable tools live on `tools` (e.g. `tools.read({ path = "a.txt" })`, `tools.mcp__linear__list_issues`), taking one table and returning a table or string. Errors raise; catch with `pcall`.
- `edit`, `write`, and `ask` are top-level only (call outside `codemode`).
- Tool calls have real side effects; partial failures are not rolled back. When the script ends, in-flight calls are cancelled.
- Defaults: `max_output_tokens = 10000`, no timeout.

Globals:
- `parallel(f1, f2, ...)` / `parallel_settled(...)`: run functions concurrently in order (`parallel_settled` returns `{ ok, value | error }`).
- `map(items, fn, concurrency?)`: concurrent array map (default 4, range 1..32, max 10000 items) returning `{ ok, value | error }` records.
- `store(key, value)` / `load(key)`: persist JSON values across `codemode` turns (large values spill to `heiko-artifacts`; `nil` deletes; kept only on success).
- `artifacts.write(data, label?)`: write string/JSON to `heiko-artifacts`, returning `{ handle = "art:<id>", id, digest, size_bytes, lines }`.
- `artifacts.read_range(handle, offset?, limit?, encoding?)`: read a bounded `utf8`/`base64` byte slice from an authorized `art:<id>`.
- `final_artifact(handle)`: designate an authorized `art:<id>` as the script's symbolic final output without regenerating its bytes inline.
- `require(name)`: load `<workspace>/.heiko/lib/<name>.luau` (cached per VM; path traversal and cycles rejected).
- `tools.infer({ task, context, schema?, depth?, model? })` or `tools.infer({ batch = { ... }, concurrency?, model? })`: isolated inference (single or concurrent batch). `depth = 0` is a fast-tier leaf call; `depth = 1..3` runs an isolated `codemode`-only loop (`depth - 1`, no filesystem/shell/`spawn`). Prefer `batch` over sequential small calls.
- `ALL_TOOLS`, `search_tools(query, { limit?, namespace? })`, `describe_tool(name)`, `describe_namespace(name)`.
- `text(v)`, `print(...)`, `image(item)`, `exit()`, `json.encode(v)`, `json.decode(s)` (max 1 MiB), `json.null`, `array({})`."#;

/// The `Decide:` section, when the plugin has a decider.
pub const DECIDE: &str = r#"Decide:
- `decide` asks the decider, a classifier model, typed questions about a state. `state` is any JSON value; `question` is the instructions. Each call is one request; at most 4 run at once. A failed request raises an error.

```luau
type Probabilities = { [string]: number }
decide.predicate(args: { state: any, question: string, yes: string?, no: string? }): { probability: number }
decide.choice(args: { state: any, question: string, options: { [string]: string } }): { choice: string, confidence: number, probabilities: Probabilities }
decide.score(args: { state: any, question: string, levels: { string } }): { score: number, confidence: number, probabilities: Probabilities }
decide.ask(args: { state: any, questions: { [string]: { kind: "predicate" | "choice" | "score", question: string, yes: string?, no: string?, options: { [string]: string }?, levels: { string }? } } }): { [string]: any }
```
- `choice` takes 1 to 255 options; `score` takes 2 to 10 levels, lowest first, and its `score` is 0 for the lowest level.
- `decide.ask` asks several questions in one request and returns each answer under its id."#;

/// Said when the plugin has no decider.
pub const NO_DECIDE: &str =
    "The decider is not available in this run: `decide` is nil.";

/// The closing paragraph.
pub const NOT_DECLARED: &str = "Workspace, shell, version-control, issue, memory, todo, and MCP tools run through scripts on `tools` rather than as top-level tools: their signatures are listed in the run's context, and every callable tool appears in the global `ALL_TOOLS`. Find unlisted tools with the global `search_tools(query)`, inspect one with `describe_tool(name)`, and read a server's instructions with `describe_namespace(name)` (these are globals, not fields on `tools`). Call `skill` itself, outside a script, so that the guide arrives whole.";

/// The tool's whole description.
pub fn description(has_decide: bool) -> String {
    let decide = if has_decide { DECIDE } else { NO_DECIDE };
    format!("{INTRO}\n\n{decide}\n\n{NOT_DECLARED}")
}
