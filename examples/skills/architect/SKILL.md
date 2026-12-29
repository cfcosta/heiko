---
name: architect
description: 'Load before writing code that crosses a function boundary, for "architect this" or "design this", or when jumping to code would lock in the wrong shape. Makes you ground in the code, sketch two or more distinct designs as types and signatures, screen them for red flags, then build to the sketch.'
---

# Architect

Sketch the types, function signatures, interfaces and data shapes, and module boundaries first, with unimplemented bodies and pseudocode. Compare at least two whole designs. Then fill in the code against the sketch you chose, and stay alert to the moment the sketch stops fitting.

Write the phases into your notes as a numbered checklist and tick each off as you finish it: Ground, Sketch, Agree, Implement, Scrap.

## Phase A: Ground the problem

Build a real mental model of every system the new code touches. Load the `how` skill and run it over those subsystems. Naming a file is not grounding. Produce the explanation `how` prescribes. If the design changes who owns what, or which layer does what, also load the `why` skill and run it on the current shape, so its rationale becomes a constraint and not a guess.

Skip Phase A only when the work is greenfield, with no surrounding system to integrate with.

## Phase B: Sketch

Design it twice. Require at least two structurally distinct candidates before you choose, even when the first looks good enough. They must be whole-shape alternatives, not point fixes inside one shape.

A candidate is a design package: the caller's usage written first, then the type sketch derived from it (types, signatures, a module map, bodies that only raise a "not implemented" error, in whatever form the repository's language uses), and a rationale shaped by `references/rationale-template.md`.

Write both briefs before sketching. Use `references/runner-prompt.md` and give each a distinct starting point, such as one type that owns state versus data transformed by pure functions. Keep candidate sketches in your notes.

When available, use Codemode for parallel read-only sketches of larger designs with `tools.infer({batch = briefs})`. Each item has a `task` with the filled brief and `context` with the same constraints and relevant source. Use `depth = 1` for read-only exploration when a repository tree is available. Check every result and sketch any missing candidate yourself.

Screen every candidate against `references/design-red-flags.md` before you choose. Assume the next contributor is an agent that sees only the files it opened, copies the nearest example, and takes the shortest path that compiles. Prefer the design where a change that looks right from one file is right for the whole repository.

Check each sketch against real callers in the current checkout. Compare the viable candidates on interface depth. Prefer the design that hides more complexity behind a smaller, simpler public interface. A rich interface can keep call chains short by concentrating capability instead of scattering it across layers.

## Phase C: Agree

By default, go straight to implementation with the synthesized design.

Pause when the person requested a checkpoint or only they can weigh a product or API tradeoff. Give each option and its cost, with your recommendation first.

Record the synthesis decision in the rationale. For adversarial review before implementation, run the `interrogate` skill on the sketch.

If the person pushes back on the shape, at a checkpoint or later, treat that as Phase A evidence. Ground again and run Phase B again before you write more code.

## Phase D: Implement against the sketch

Implement the chosen design and run its checks in the current checkout. Compare the result with the sketch. If a function needs a parameter the sketch did not foresee, ask yourself whether the sketch was wrong, the requirement was missed, or the implementation is overreaching. Say which in your reply or commit message.

## Phase E: Scrap when the architecture is wrong

If implementation keeps producing friction the sketch cannot absorb, throw the sketch out. Do not bolt fixes onto a wrong design.

The signal is a pattern, not one instance:

- The same shape of workaround appears in unrelated code.
- Several unrelated edge cases each need a special-case branch.
- Types need escape hatches to compile: unchecked casts, a forced unwrap of a value the design said always exists, optional fields that are always set in practice, a dynamic "any" type, an unsafe block the design did not call for.
- The "we need a lock" reflex appears where the sketch said the state was not shared.
- Callers must know the abstraction's internal rules to use it.
- Two or more independent Phase D deviations have the same shape.

Use judgment. A few edge cases do not condemn an architecture. Some problems are complex. Complexity in the data is not complexity in the design.

When you scrap:

1. Run the `how` skill again over what has been built.
2. Redesign as if the new constraints had been there on day one.
3. Subtract before you add. The new sketch should be smaller than the old one before it grows.
4. Return to Phase B.

## Outputs

The caller's usage, written first, and the type sketch derived from it. One file of new types and signatures for a small change. A module map plus type definitions for larger work. The rationale ships with it, shaped by `references/rationale-template.md`, including the usage and the synthesis decision.
