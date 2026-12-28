# Codemode inference traces

Each `tools.infer` call returns an opaque `trace_id`. Its private provenance is
stored as `heiko-codemode` plugin records under outer `kind = "inference"`:

1. `phase = "started"` stores the trace ID, owning `RunId`, task, context,
   optional schema, model, and reasoning effort before admission or model work.
2. `phase = "attempt"` reserves a numbered provider attempt before the
   provider can open or respond. Retries each get a reservation and consume a
   call. An open failure has an admitted attempt without a terminal response;
   the provider may still have accepted the request.
3. `phase = "finished"` stores the same ID, selected value or error, bounded
   raw provider text, every attempt's outcome and SDK usage value, summed
   reported usage, and a completion flag. A stored terminal record can have
   `complete = false` when an attempt's final usage is unknown.

Raw output is limited to a UTF-8 prefix of 64 KiB with
`raw_output_truncated = true` when shortened. The `finished` phase means the
trace's terminal record was stored. Its `complete` field means every reserved
attempt received a final SDK report. It does not claim the provider's raw
output is complete.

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
