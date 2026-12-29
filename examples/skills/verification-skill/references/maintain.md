# Maintain mode

An upkeep pass on a `verify-<app>` skill and its feature map. The unit of rigor is the feature, not every sentence. Cover every feature file from source and drive every feature live, without turning every bullet into a separate run.

## Outcomes

Pick one and say which:

- **clean**: every feature got source and live coverage, and nothing needs changing. No commits.
- **changed**: you verified the documentation, harness or map corrections in the current checkout.
- **blocked**: coverage could not finish, or a correction could not be verified safely. Say exactly what blocked it.

## Edit scope

Edit only the verification skill's own folder: its `SKILL.md`, `features/`, and the helpers it owns. Never edit product code in this mode. A behavior the map describes that the app no longer has is either doc drift (fix the map) or a product regression (report it, and do not paper over it in the docs).

## The pass

Write these steps as a numbered checklist in your notes.

0. **Locate the target.** The skill to maintain is the project skill with launch and drive sections and a feature map, usually a `verify-*` folder. With several, `ask` which one. With none, switch to create mode instead of inventing a target.

1. **Index hygiene.** Read `features/README.md` and list the folder with `ls`. Fix missing, extra, duplicate, or dead entries. Keep it light. No generated inventory.

2. **Review source.** For each feature, record its current behavior, source paths and symbols, possible drift with file and line citations, and one live check. For a large map, batch independent read-only reviews in Codemode with `tools.infer({batch = reviews})` if available. Give each item a `task` requesting those four results and `context` with the feature text, relevant code and local edits. Set `depth = 1` to explore a supplied repository tree. Review any missing results yourself.

3. **Reconcile.** Check drift claims against the current checkout. Combine overlapping recipes where possible. Check recent changes for missing features with `vcs_log` and `vcs_show` when available. Require a concrete source path for each missing feature.

4. **Live pass.** Required even when the source looks clean. You do all the driving yourself. Follow the skill's own launch model: one long-lived instance driven one feature after another for servers and UIs, or a fresh isolated session per drive for short-lived CLIs. The skill's Launch section decides. Drive every feature at least once. Hold three invariants the whole pass, whatever fails:
   1. Never drive an instance you have not health-checked since it last did something surprising. Run Doctor before the first drive, on each fresh session where sessions are the unit, and again after any failed drive. Where Doctor cannot see the failure (a wedged UI on a healthy process), reset to a known state or relaunch instead of hoping.
   2. The evidence captured so far survives every cleanup. Check it at its named location. Do not assume it.
   3. Nothing a drive started outlives its usefulness. Clean failed-attempt residue whether the session is stuck, exited, or shared. For a shared instance, clean the residue, not the instance.

   A Doctor failure caused by drift in the skill is drift: fix it within the edit scope and retry once, restarting only what the fix invalidated, before you call the pass blocked. A feature that cannot be reached is `verified-unreachable` only with the concrete prerequisite (auth, an entitlement, an OS, external state) and the route you attempted. If the map omits that prerequisite, that is drift. Repeat the affected live check after every harness fix. Final teardown comes after the last drive of the run, re-proofs included, so nothing outlives the run. Evidence stays.

   For a desktop GUI, every drive runs inside the headless compositor from the skill's Launch section. If it does not come up, the pass is blocked. Never fall back to the person's display.

5. **Triage.** Each finding is one of three kinds:
   - **Doc drift**: the user-POV description is wrong or missing. Fix it.
   - **Harness gap**: the behavior works, but the harness cannot drive it. Fix it. A harness fix follows the helpers rule: scripts executable, invocation shown in the skill body.
   - **Product gap**: the app behavior is broken. Record it for the person, with the drive that shows it. Leave product code unchanged.

6. **Review corrections.** Re-read the diff in the current checkout. Follow repository instructions for commits. Include only proven corrections in any `vcs_commit`. Keep run notes in the reply.

## Reply

The outcome first. Then, per feature: source covered, live result (`verified`, `verified-unreachable` with the prerequisite, or failed), and any drift fixed. Then the product gaps, each with the drive that shows it.
