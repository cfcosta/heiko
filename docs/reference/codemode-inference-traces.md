# Codemode inference traces

Each valid `tools.infer` call has a UUID. The host stores private records
under the Codemode plugin in the session that opened the trace.

1. `started` keeps the task, context, optional schema, model and effort.
2. `attempt` reserves the next number on this trace before the provider
   opens. Each retry consumes a call.
3. `finished` stores the selected result or error, bounded raw output and
   one report per reservation in order. An interrupted attempt can leave
   an empty slot. Each final or partial charge appears only in its report.

The host derives total usage and completeness from the reports. A
`finished` record can still contain an incomplete attempt. Raw text up
to 64 KiB uses `full`. Longer output uses `prefix` at a UTF-8 boundary.

The caller receives the selected value or error, a trace ID and usage.
The host stores private tasks, context, schemas and raw answers in the
session's plugin records. The UI renders the public call result and
progress. It does not copy the inference log into the run snapshot.
A recursive helper can also publish a readable, session-scoped transcript
for `tools.context({op = "read", trace_id = id})`.

A failed start write stops the call before the provider opens. If the
host cannot write the terminal record, the caller receives an error with
the trace ID. A reservation without a final SDK report blocks later
admissions. This includes open failures because the host cannot tell
whether the provider accepted a request. The host charges reported
usage once, including partial usage. SDK defaults with zero usage are
insufficient evidence of zero provider cost.

On activation the plugin reconstructs usage and call counts for the
session. Incomplete usage prevents further admissions. A recorded start
without a reservation spends no calls. Malformed records fail activation.
A resumed session receives a new monotonic deadline and retains its
remaining call, token and cost allowances.
