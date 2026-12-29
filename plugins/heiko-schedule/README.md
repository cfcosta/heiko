# heiko-schedule

A chat wakes itself later, once, with a note to itself (ADR 0039). The
model calls `schedule` with a name, a note and when: `in` a while
(`90m`, `2h`, `3d`) or `on` a local date and time. When it comes, the
chat takes a turn of heiko's whose message is the note, after any turn
going ends. `scheduled` lists what waits, `unschedule` cancels one, and
the person sees each in the chat's inspector, under Follow-ups, and may
move it to another time or cancel it there. The person schedules their
own follow-ups there too: a note, and a quick time or a typed one.
It is a Luau plugin heiko comes with (ADR 0050): this folder is its
package, with the tests and the fixtures the demo shows of it.

## What it provides

| File                    | What it is                                                                |
| ----------------------- | ------------------------------------------------------------------------- |
| `src/plugin.luau`       | The tools, `start`, the person's actions, the `wake` job and the view     |
| `src/wake.luau`         | The limits, names, the lifecycle machine, and the message a chat wakes on |
| `tests/follow_ups.luau` | The person's follow-ups, and the lifecycle machine on hegel               |
| `tests/ui.luau`         | The demo's follow-up screens, rendered, on the desktop and a phone        |
| `tests/plugin.luau`     | The tools, the job, `start` and the view, as cases                        |
| `tests/wake.luau`       | Names and the message, as properties                                      |
| `tests/wakes.luau`      | Waking against a model, with heiko closing as it wakes chats              |
| `tests/owners.luau`     | Model tests for wake-ups in separate workspaces                           |
| `fixtures/`             | What the demo shows of it, and what it declares                           |

## How it fits

The [job](src/plugin.luau) checks each owner’s store once a second.
Follow-ups use the key `wake/<chat>/<name>` within that store.
Due notes for a chat travel together. If a turn is already running, the
notes wait. A successful start clears only the entries that still match
the delivered notes. Rescheduling a note during delivery preserves the new
time. If the host stops between starting a turn and clearing its notes,
the same notes can arrive again.

This plugin supplies one-time follow-ups for interactive chats. For a
recurring activity, use the named agent’s [program](../heiko-skills/skills/heiko-agents/SKILL.md#reminders-and-scheduled-work).

## Testing

```sh
target/release/heiko-plugin test plugins/heiko-schedule   # its Luau tests, no compiling
target/release/heiko-plugin test plugins/heiko-schedule --bless   # writes its fixtures anew
cargo nextest run --release -p heiko-built-in-tests -E 'test(/^schedule::/)'
```

The first runs its Luau tests as heiko loads it, and checks the fixtures
`tests/fixtures.luau` makes are those in `fixtures/`. The third wakes a
chat through the real host: a chat's tool keeps the wake-up, the job
wakes the chat on it in the host's local time, and the turn it starts
may open the same store.
