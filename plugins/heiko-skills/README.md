# heiko-skills

Skills: instructions an agent loads when a task calls for them. A skill
is a folder in the person's skills folder (`~/.agents/skills`, the one
other agents read too) holding a `SKILL.md`: YAML frontmatter with a
`name` and a `description`, then the instructions. A run's instructions
list each skill by name and description. The model loads one with the
`skill` tool when a task fits it, and reads or runs the folder's other
files with the usual tools. The list costs a line per skill; a skill's
instructions cost nothing until it is loaded.

A Luau package of heiko's own (ADR 0050, gap K).

| File                  | What it is                                                                                     |
| --------------------- | ---------------------------------------------------------------------------------------------- |
| `src/plugin.luau`     | The plugin: `start`'s list, the `skill` tool and its card, `app`, `page`, the `/name` commands |
| `src/scan.luau`       | Reading the folders: what makes a skill, why a folder is not one, and the list                 |
| `skills/`             | The skills heiko ships, read where the package is installed                                    |
| `tests/scan.luau`     | The folders' rules, as cases and properties, on fake files                                     |
| `tests/plugin.luau`   | The run, the page and the commands, on fake files                                              |
| `tests/inbox.luau`    | The folders that are no skill as one item in the inbox, as a property and on a screen          |
| `tests/loop.luau`     | The list and the tool in a real run                                                            |
| `tests/fixtures.luau` | The demo's run that loaded a skill                                                             |

Skills are listed in a flat alphabetical index (`- <name> (<path>): <description>`)
under `# Skills`, so the model can read any `SKILL.md` on demand (or call
`skill`) and prune its exchange with the `context` tool when no longer needed. A
message that starts with `/name` asks for that skill, and each skill but
`principle-*` is a `/name` command in the composer. Frontmatter keys heiko
does not act on, such as `allowed-tools`, show on the Skills page.

## Named agents

For a named agent, the host binds `skills` to that agent's own
`/home/agent/skills`. The agent can use `save_skill` to write
`skills/<name>/SKILL.md`. The next session lists it alongside shipped
skills, with a private skill taking precedence on a name collision.
Search indexes belong to individual owners. Private skills stay out of
the shared Skills page and command menu. No checkout is scanned.

## Personal sessions

`uses.files` names three folders: `skills`, the person's, as the host
has it; `package/skills`, those this package ships; and `data/skills`,
those other plugins put in heiko's data folder (heiko-plugins' and
heiko-agents' own). A skill of the person's with the same name as one heiko
ships is offered instead. The folders are read as each run starts, so a
skill added during a run is listed the next time; `app` reads them again
for the sidebar's count, the page and the commands, at most once a
second. The folders there that are no skill are one item in every
project's inbox (`app.inbox`, ADR 0075), each with why the model is not
offered it and the way to its folder; the item is gone once each is
fixed or removed. The sidebar's row counts the skills and carries no
mark.

## The skills it ships

`skills/` holds procedures such as `how`, `why`, `architect`,
`arena`, `interrogate`, `tdd` and `humanizer`. They are adapted from
pstack and humanizer (see THIRD_PARTY_NOTICES.md) to heiko's tools:
sub-agents, commits and landing, `ask`, `schedule` and `/goal`. A skill
is added by adding its folder.

## Testing

```sh
target/release/heiko-plugin test plugins/heiko-skills   # its Luau tests, no compiling
target/release/heiko-plugin test plugins/heiko-skills --bless   # writes its fixtures anew
cargo nextest run --release -p heiko-built-in-tests -E 'test(/^skills::/)'
```

The first runs its cases, properties and loops, and checks the fixture
`tests/fixtures.luau` makes. The second set reads real folders through
the host's YAML parser: every folder written is a skill or a problem,
never both and never lost, however the frontmatter is written; every
skill the package ships is offered, every skill and reference it names
is there, and none assumes one language or another harness.

## Further reading

- [0050: heiko's own plugins, in Luau](../../docs/decisions/0050-heiko-s-plugins-in-luau.md), gap K
- [Plugins: Luau packages](../../docs/reference/plugins.md)
