# heiko-skills

A skill is a folder with a `SKILL.md` file. YAML frontmatter gives its
name and description. The rest of the file holds the instructions.
A message beginning with `/name` requests that skill. The `/` menu of an
agent's chat lists every skill the agent has.

The four built-in skills cover agent workspaces, apps, context
management and recursive analysis. Add [optional skills](../../examples/skills/)
to the workspace that needs them.

## Where Heiko looks

- An agent uses `skills/` inside [its own workspace](../../docs/decisions/0091-agent-workspaces.md).
  The host mounts it at `/home/agent/skills`. The agent can save a
  procedure with `save_skill`. The next session lists it.
- Every agent can use the person's skills in `~/.agents/skills/`. No agent
  can change them.
- Every agent can use the [bundled skills](skills/) and the skills that
  other plugins supply in `data/skills`. For skills with one name, the agent's own
  comes first, then the person's, then a bundled one. It takes the place of
  the entire folder, including references and examples.

Each owner has a separate search index and command menu. The scanner
does not read a checkout. The prompt lists names and descriptions: the
agent's own, then the bundled ones, then the person's. The ones that do not
fit appear by name in a compact footer.
Use `search_skills` to find a skill by description or body.

## Load a skill in Codemode

```luau
local guide = tools.skill({name = "heiko-agents"})
local checks = tools.skill({name = "heiko-agents", reference = "references/checks.md"})
return {guide = guide.instructions, checks = checks.instructions}
```

The same tool can load a named Markdown reference without shell or
checkout access. Give a path under the skill's `references/` directory.
For Luau examples, `tools.skill_example({name = "heiko-apps", example = "customers"})`
returns a copy of the source and tests in `files`. The
[app skill](skills/heiko-apps/SKILL.md) shows how to use that copy.

## Tests

```sh
heiko-plugin test plugins/heiko-skills
cargo test -p heiko-built-in-tests --test built_in -- skills::
cargo test -p heiko-agents --test tests -- a_skill_can_load a_learned_skill
```

The [plugin tests](tests/) exercise loading, search, the menu and
fixtures. The [library checks](../../crates/heiko-built-in-tests/tests/skills/)
scan the shipped folders and check links. The agent tests use the real
private mount and Codemode.

See the [plugin reference](../../docs/reference/plugins.md) and
[third-party notices](../../THIRD_PARTY_NOTICES.md) for details of
the package and the optional skills adapted from pstack and humanizer.
