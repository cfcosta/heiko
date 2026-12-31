# 0094: Every conversation is with an agent

- Status: accepted, 2026-12-31.
- Revises [0091](0091-agent-workspaces.md) (a person had a personal
  workspace) and [0092](0092-named-agents-delegate-work-and-share-evidence.md)
  (a worker had no shell).

## Context

heiko had two kinds of owner: named agents, and **Personal**, a workspace
with an assistant that belonged to no agent. Once a `ceo` existed heiko hid
Personal from the sidebar, but Ctrl+N and **New run** still opened it.

The person asked "how many employees do you have now" there, and then asked
it to have the programmers build a tool. Personal is not on the team. It
could not see an agent or send one a message, so it filed an issue nobody
was assigned to. The person believed they were talking to the `ceo`.

They decided: "I don't like personal, imho you should always be talking
with either the CEO or an employee directly."

## Decision

### An owner is an agent

- Every session, issue, memory, setting and app belongs to one agent.
  There is no other owner, and no fallback for a missing one.
- A host always has an agent. It creates `ceo` when it has none, and the
  last agent cannot be removed.
- The interface opens on `ceo`, or on the first agent if none has that
  name. Until the host has said who its agents are, the interface shows no
  workspace.

### New work starts in an agent's chat

- **New run is gone**, with its page, its launches and its shortcut's
  destination. Ctrl+N, the `+` button and search open the chat of the agent
  you are on.
- Coding work starts by asking an agent. It files the issue and starts a
  change on a repository it may use. On an issue the button is **Ask agent**.
- You can still write to a change while it works, in its own session. It
  goes on with the model in its agent's settings, whichever device writes.
- `heiko-ask` is removed. Only Personal could load it. Agents ask with their
  own `ask`, which reaches the person away from the chat too.

### A change has a shell

Only Personal could run commands, so without it nobody could build or test
anything.

- A session with a checkout runs commands **as the person**, with every file
  and key they can reach, as Personal did. direnv applies as before.
- **Local changes** in an agent's settings is what allows it, for each agent
  and repository. It says so, and so does the card that asks for it.
- A session without a checkout, such as an agent's Inbox, has no shell.

## Consequences

- An agent can start a change with nobody watching: from a timer, a GitHub
  event or another agent's message. With **Local changes** on, text from
  those places can lead to a command run as the person. The person was told
  this, was offered the sandbox that agents' MCP servers use, and chose the
  full shell.
- Turning **Local changes** off stops new changes. Sessions already started
  keep their checkout and shell.
- A plugin's `audience = "interactive"` is gone with the sessions it named.
- Every agent reads the person's skills in `~/.agents/skills/`, which only
  Personal did, and writes none of them. The person chose this over picking
  skills for each agent. A skill of the agent's own hides one of the
  person's with its name, and the person's hides one of heiko's. In the
  instructions the agent's come first, then heiko's, then as many of the
  person's as fit. The rest are named, and `search_skills` finds them.
- MCP servers set up for a repository, with a relative working directory,
  run for an agent in its private home, as all its servers do.

## Alternatives

- **Let Personal reach the team.** It would still be a second assistant that
  looks like the `ceo` and is not.
- **New run asks which agent.** Talking directly to a coding session was
  worth less than having one place to start work.
- **A sandbox for commands, with its own permission.** Safer. Builds that
  need the person's caches, keys or services would fail in it.
