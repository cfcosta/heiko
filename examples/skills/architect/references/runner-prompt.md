# Architect candidate brief

Prepare one brief per candidate. Include the task, the Phase A evidence and the rationale template.

---

Design for {TASK} starting from {STARTING_POINT}. Use the supplied evidence and constraints. Return the caller’s usage, types, signatures, module map and rationale as text. Use pseudocode or unimplemented bodies. Leave files unchanged.

Apply the following discipline. The candidates are compared on these axes to pick a base.

- **Caller's usage first.** Write the README-style usage and two or three real call sites before the types, then derive the type sketch from them. The usage is the spec. The two must agree, so reconcile the sketch to the usage, not the reverse.
- **Data structures first.** Get the core types right and the code becomes obvious. Trace each dominant access pattern through the proposed structure. If the answer is "we'll add a map, index or cache later", the structure is wrong.
- **Interface depth.** Compare the capability hidden behind the public interface with the size of that interface. Prefer a simple interface that pulls complexity into the callee, even when the implementation becomes less simple. Do not put transport or wire types in the public API. Parse into domain types behind the interface.
- **Shared state.** If two actors might both write, ask "what happens?" If the answer isn't "nothing", default to per-actor state with a merge at the read boundary.
- **Visible boundaries.** Unimplemented bodies, `// TODO` pseudocode for tricky logic, doc comments stating intent and invariants. A reader should be able to trace data from input to output by reading types and signatures alone.
- **Invariants in types.** Hard-to-misuse types beat runtime checks, and runtime checks beat prose comments.
- **Validate at boundaries, trust types inside.** Business logic as pure functions. The shell stays thin.
- **One source of truth per invariant.** Derive instead of syncing.
- **Idempotent state transitions** where they apply. Ask what happens if the operation runs twice or crashes halfway.
- **Short call chains.** If tracing the flow needs more than three files, flatten the hierarchy.

Develop this starting point fully. Explain the tradeoffs that would make you reject it.

Trace the sample calls through the proposed signatures. Report any mismatch, missing evidence and checks the implementer still needs to run.
