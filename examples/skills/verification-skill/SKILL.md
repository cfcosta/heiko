---
name: verification-skill
description: "Load when a repository has no scripted way to drive its real app and prove behavior, or when asked to create, audit, or update its verify-<app> skill. Create mode writes the skill from the repository. Maintain mode drives every feature live and verifies corrections."
---

# Verification skill

Every serious project needs a scripted way to drive the real app and prove behavior: launch it, use a feature the way a person would, and capture evidence. This skill writes that as a project-local skill named `verify-<app>`, and keeps it honest as the app changes. Other skills point at it whenever they need proof on the real app.

You write the generated skill for the next agent, not for a human. It will be read cold, in the middle of a task, by an agent that has never seen the app.

## Pick the mode

Look for an existing verification skill: a `verify-*` folder in the repository's skills location, or any project skill with launch and drive sections and a feature map.

- None: **create** mode.
- One: **maintain** mode, unless the person asked for a new one.
- Several: `ask` which one to maintain, one option per skill.

## Where the skill lives

Use the repository's documented skills folder or the folder with its other skills. If it has none, create `skills/verify-<app>/`. Keep the feature map and helpers alongside the guide. A checkout doesn't install skills automatically.

- In a personal session, the person can link the verified folder from a stable checkout into `~/.agents/skills/`. Leave the choice to them. A temporary run directory is a poor link target.
- A named agent can remember its own procedure with `save_skill`. Follow the `heiko-agents` skill. Keep it self-contained and point to checkout-relative paths for the full map and helpers. The private skill becomes available in the agent's next session.

The generated `SKILL.md` has frontmatter with only `name: verify-<app>` and a `description` that starts with when to load it ("Load when you need to prove a change to <app>'s <web UI, CLI, or API> works...") and names the app and what a person uses it through. Without frontmatter the skill is never listed.

## Create mode

Work in the current checkout. Check the available tools first. A named agent may have file and VCS access without a shell. Use a granted test harness if one exists. Report which steps you could run and what still needs a compatible environment.

### 1. Interview the repository, not the person

Answer these from the code, and `ask` the person only for what you cannot observe.

- **Interface.** What does a person touch? A web UI, a CLI or TUI, a desktop app, an API, a library? A repository can have several. Pick the primary one and note the rest.
- **Run.** How does the app start locally? Prefer the command its instructions, README, or build files give. Note ports, environment variables, seed data, and auth.
- **Drive.** How can an agent interact with it? Existing harnesses first: end-to-end specs, expect scripts, PTY helpers, endpoints, a debug port, a demo or test mode. Only then pick a generic recipe from `references/harnesses.md` in this skill's folder.
- **Observe.** What evidence can be captured? Screenshots, terminal transcripts, response bodies, logs, exit codes, database state.
- **Isolate.** Can two instances run side by side (ports, data dirs, profiles)? If not, say so in the generated skill. Refusing to drive a shared instance beats corrupting the person's session.

If the checkout does not build or start as it is, fix that first or report it precisely. A skill written against a broken base teaches wrong steps. When an irrelevant missing asset blocks startup (a static dir the API never serves, a sample config), the generated skill may create it, marked as verification scaffolding, and remove it in cleanup.

### 2. Write the skill

Read `references/generated-skill.md` and write the six sections it specifies: Launch, Doctor, Drive, Evidence, Cleanup, Helpers. Ground each one in what the interview found. Leave no placeholders.

For a desktop GUI app on Linux, the generated skill runs the app inside a headless Wayland compositor (for example headless sway, with `grim` for screenshots) and **never falls back to the person's real display**. `references/harnesses.md` has the recipe and the guard that refuses to run when the headless socket is missing. On other platforms with no headless compositor, use the app's own test or demo mode, or stop and tell the person what is missing. Never capture the person's screen.

### 3. Seed the feature map

Create `features/README.md` in the skill's folder, plus one file per user-facing feature you can identify. Start with the top three to five, from routes, commands, menus, or docs. Follow the shape in `references/feature-map-example/README.md` and `references/feature-map-example/create-note.md`: a README index with baseline preconditions, driving conventions, and proof rules, then one file per feature. Each feature file answers, from the person's point of view: what the feature is, how to reach it, how to drive it with the harness, and what observable end state proves it works. It has exactly four H2 sections: `Sub-features`, `How to get to it (user POV)`, `Driving it with <harness>`, and `Gotchas`.

If the seed data lacks a precondition a journey needs, the journey reports a failure and the reason goes in that feature's `Gotchas`. Never weaken the journey to make it pass. The map is the repository's maintained verification source. A proof that drives one convenient entry point is incomplete when the map lists others.

### 4. Prove the generated skill

Run its own instructions end to end once: launch, doctor, drive one mapped feature, capture evidence, clean up. After cleanup, confirm the evidence still exists at the named location. A cleanup that eats the proof fails this step.

Fix what fails, and run the generated cleanup after every failed attempt too, so broken attempts do not strand processes and ports. A generated skill that was never run is a draft. If you proved it in a stand-in for the real target (a container instead of a fresh machine, a local stack instead of a remote one), list every setup step the stand-in did that the target will not. Those steps stay unverified.

### 5. Hand over the verified skill

Review the changes in the current checkout. Follow repository instructions for commits, scoping any `vcs_commit` to the verified skill files. Tell the person where the skill lives, how to load it in their session and what you proved.

If the person has agreed that a named teammate should own ongoing maintenance and `tools.agent_handoff` is available, follow the `heiko-agents` skill to open a local issue with the scope and acceptance criteria. Keep the current verification pass here.

## Maintain mode

Follow `references/maintain.md`. Check the index, review every feature against source, then drive each one live. Correct proven documentation and harness issues only within the verification skill's folder. Report product defects separately.
