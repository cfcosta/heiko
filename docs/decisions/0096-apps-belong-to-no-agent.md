# 0096: Apps belong to no agent

- Status: accepted and built, 2027-01-02, in the order of
  [the plan](../plan-apps.md).
- Replaces the ownership of apps in [0091](0091-agent-workspaces.md),
  proposals for apps in [0092](0092-named-agents-delegate-work-and-share-evidence.md)
  and the "owner's saved chat" of an app in
  [0093](0093-a-tab-is-a-thing-with-its-session.md). A tab is still a
  thing with its session.

## Context

An app lives in the workspace of the agent that made it. Only that agent
can change it, and its chat stands beside the app. So selecting an agent
opens a page with a list of apps, or an empty one, where the person
expects the chat.

The person asked for three things:

1. "The apps should be independent of agents, every agent should be able
   to see and change all the apps."
2. "When I select an agent in the sidebar, it should show the full chat
   window."
3. "Inside an app I should be able to have like an 'app chat' [...] I can
   @mention the agents for them to respond (and all share the
   conversation context)."

## Decision

### An app stands on its own

An app has one ID in the whole of heiko, one source folder, one set of
records and one history. Removing an agent leaves every app in place.

Every agent can list, read, edit, test, publish, press and revert every
app, records included. A save and a publication carry the revision they
started from, so two agents cannot overwrite each other. The second one
reads again and merges.

A change is live once its tests pass against the current records. The
app keeps who published it. **Undo** brings back the previous version and
keeps the records. It also keeps a draft that nobody published yet, and
the agent that wrote it has to read it again before it can publish. There
are no proposals for apps, and a handoff names an app instead of sharing
a copy of its source.

heiko has room for 50 apps. An app that cannot be read is left out, with
a line in the log, and the others stay.

### An agent's page is its chat

Selecting an agent opens its chat in full width. The page with its apps
is gone. Its routines and its status are in its settings.

### An app has one chat

The chat belongs to the app. It holds what the person and the agents
said, in order, and each answer leads to its steps.

Each agent answers from a session of its own for that app, with its own
model, memory, tools and daily limit. Before it answers, it receives
every message since its last turn, with the name of who wrote it. It
does not receive the steps of another agent, only what was said.

Who answers:

- The agents the message @mentions, in the order of the mentions.
- With no mention, the agent that was called last and still has to answer.
  When nobody has to, the agent that answered last. In a new chat, the
  agent that first published the app. The message box shows the name.
- When that agent is gone, nobody, and the box asks for a mention.

An agent can @mention another. Each such message is one step further from
the person, by the count that messages between agents already have, and
heiko delivers nothing past its limit. The chat then says that it stopped.
A message from the person starts the count again.

One agent answers at a time. The next one therefore reads the answer
before it.

An agent that is paused or has spent its day does not answer, and the
chat says why. It hears those words the next time it answers. An answer
that a restart cut off goes on once by itself.

A session in the chat of an app has the tools of an agent, except those
that only its Inbox has, such as starting a change in a repository. It
hands that work over, or the person asks in the agent's own chat.

The sessions are in no list of sessions. Active work shows one while it
works, by the name of its app. What the agents and the app wrote counts
at the app in the sidebar, and gives a notice, until the person has seen
it.

### An app acts as itself

Notes, handoffs and messages that an app makes carry the app's name. An
app names the agent whose issue or memory it writes. It has no default.

An app can call an MCP server only after the person allows that server
for that app. A new version keeps what the person allowed. The first call
of a server fails and asks on the app's page. **Not now** forgets the
question, so the app can ask again.

What an app hands to an agent comes back as an answer in the app's chat.

Some effects change what an agent may do, or speak for the person:
`create_agent`, `configure_agent`, `allow_more`, `resume`,
`answer_notice` and `dismiss_notice`. They run only when the person
presses the button. When an agent presses it, the press fails and nothing
is saved. Without this rule, an agent could raise its own limit through
an app.

## Alternatives considered

- **One session that changes agents.** An agent's model, tools, memory
  and limit belong to its session. They would have to change between two
  turns, and the token count of one agent would hold another's.
- **A session per agent without a shared chat.** The agents would not
  know what was said to the others, which is the point of the request.
- **Apps owned by ceo.** That is the same ownership with one owner.

## Consequences

- An agent can read the records of every app. Private records have no
  place in an app that not every agent may see.
- Any agent can break an app for all of them. Tests against the current
  records and Undo are the protection.
- `app_checkout`, `app_propose` and `app_review` go away, with the New,
  Code and Tests views of a proposal.
- There is no code that reads the old layout. An installed app is moved
  by hand once.
