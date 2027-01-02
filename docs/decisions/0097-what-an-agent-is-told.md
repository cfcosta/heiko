# 0097: What an agent is told

- Status: accepted
- Date: 2027-01-02
- Extends: [0092](0092-named-agents-delegate-work-and-share-evidence.md),
  [0094](0094-every-conversation-is-with-an-agent.md),
  [0096](0096-apps-belong-to-no-agent.md)

## Context

The prompts grew one feature at a time, and the app changed under them.
In real sessions of a team:

- The guide to teams was 18 KB and a tool's output is cut at 16 KiB. Every
  agent that loaded it got its start, and the advice on how to read the
  rest gave pieces that were cut again.
- Agents were sent to screens that are gone, and told the person to write
  to their "Inbox", a name the person never sees.
- No prompt said what heiko is, who leads the team, or that the person
  wants results. Asked to start a company, the lead asked what to sell.

## Decision

- **One opening, by kind of session.** `heiko-ui`'s `prompt.rs` says who the
  agent is, what heiko is, how to work, how to write, and where this
  session is: its own chat, the chat of an app, a checkout or a side
  chat. It is the same every turn, for the prompt cache.
- **Each plugin adds only what its tools need**, for the session it is in.
  The agents plugin says when to load each guide, who leads, and that a
  result for a teammate goes through `agent_reply`.
- **Guides arrive whole.** A tool can declare `whole`. The model calls such
  a tool itself and its output stays in the conversation up to 64 KiB.
  `skill` does. heiko's own guides stay under 15 KiB, with a reference for
  each part that only some work needs.
- **heiko says what is still owed.** When the result of passed-on work
  reaches an agent, the event lists the requests it has not answered
  itself. Closing such an issue returns its request with a reminder.
- **The name on the screen is the name in the prompt.** Tests refuse a guide
  or a prompt that names a screen that is gone.
- **Prompts are rehearsed.** A change to them is compared on a real model
  with the version before it (see [testing](../reference/testing.md)).

## Consequences

A wording change costs plan quota to judge, and one run proves little. A
long guide of the person's own, past 64 KiB, is still cut, and the notice
now gives a size to read in that is not cut again.
