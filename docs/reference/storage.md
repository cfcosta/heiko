# Session storage

[Backend](../../crates/heiko-store/src/lib.rs) is the contract between
the host, agent loop and store. A `Store` shares a backend across runs.
The [SQLite implementation](../../crates/heiko-store-sqlite/src/lib.rs)
keeps one local database. Its [schema](../../crates/heiko-store-sqlite/schema.sql)
is the source of truth for both the application and the query checker.

## Session lifetime

1. `create_run` reserves an ID, agent and model. An unclaimed reservation
   stays out of the session list.
2. `Append::Open` commits a `SessionOrigin`, a unique launch request ID and
   the first batch together. Personal sessions can have one checkout.
   An agent session is an Inbox or an assigned checkout. Only the
   Inbox accepts event deliveries. A checkout started by the Inbox keeps
   its local issue and original grant together. A retry after a restart can
   find the accepted session by request ID. A failed write leaves the ID
   available for retry.
3. `Append::Turn` records entries, usage and plugin charges in one
   transaction. `Append::Idle` checks inside the write transaction that a
   background edit can still run while the session is idle.
4. `finish_run` records a typed `Completion`. A running session has no
   completion. At startup `interrupt_running` closes any unfinished runs
   before new work begins.
5. `reopen_run` claims a completed run and returns a `ResumePoint` with
   the previous model, turn count and outcome. The session keeps its
   owner and checkout across turns.

A session can have one publication. The host reads the saved publication
when reconciling an interrupted push or pull request.

## Delegated work

The [agents plugin](../../crates/plugins/heiko-agents/src/agents/work.rs)
keeps a private [work database](../../crates/plugins/heiko-agents/src/agents/work/schema.sql)
at `work/work.sqlite` inside its data directory. It records the original
Inbox, brief, worker report and decision for a checkout. The session
store still owns the launch receipt, transcript and completion. Before
another turn replaces that completion, the host preserves the worker’s
first result in the work database.

A transition that needs delivery writes its pending effect in the same
transaction. Each Inbox saves the delivered sequence together with its
events and notes. The host can retry after a lost acknowledgement
without repeating an answer, even if the person dismissed it. See
[ADR 0092](../decisions/0092-named-agents-delegate-work-and-share-evidence.md#implemented-checkout-lifecycle).

## History and costs

The `messages` table orders each run's entries by `seq`. A message adds
to the transcript. A context edit selects messages to keep and stores
any inserted messages in that same entry. A plugin record belongs to
its plugin. `timeline` shows all three kinds in order. `transcript`
replays the edits to give the model its current messages. The readable
context mirror is a rendering of that state.

The `runs` totals include plugin charges. `plugin_costs` attributes those
charges within a run. `spend` timestamps usage for owner-specific budget
queries. `plugin_usage` accounts for requests outside any run.

## Opening and checking the database

`open(path)` uses WAL, one writer and up to eight read-only connections.
`memory()` gives tests a private in-memory database with one shared pool.
Both execute the schema in a write transaction. Reopening a current
database leaves its tables and history intact. A schema change that
breaks the development database requires a fresh database.

From the repository root, refresh the checked query metadata after
changing the schema or a query. Commit the resulting
[.sqlx](../../crates/heiko-store-sqlite/.sqlx) files.

```sh
python3 scripts/prepare-sqlx.py
python3 scripts/prepare-sqlx.py --check
cargo nextest run -p heiko-store-sqlite
```

The helper creates a disposable SQLite database from the same schema.
Normal builds use the committed metadata and need no database server.
