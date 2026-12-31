# 0093: A tab is a thing with its session

- Status: accepted, 2026-12-31. Not built yet. The order of work is in
  [the plan](../plan-tabs.md).
- Extends [0091](0091-agent-workspaces.md) (agents own apps) and
  [0089](0089-plugins-own-their-client-surfaces.md). Keeps the chat's
  rules in [0074](0074-the-chat-is-one-line-through-the-turn.md).
- Replaces the separate Review & ship screen of
  [0082](0082-review-and-ship-binds-validation-to-a-revision.md). Its
  rule that a validation is bound to a revision stays.

## Context

The person was asked what heiko is and said: "heiko is an app platform
with agents on it. They create applications, we use those applications
inside the system, and the agents do shit with them." They liked apps as
tabs, and asked for one thing: "think hard about how does it fit in a
great harness".

The interface does not answer that today.

- **An app and the work on it are apart.** A chat rail stands beside an
  app, but its steps do not lead to what they changed in it. An app does
  not show which step changed a record.
- **A change to an app cannot be seen.** An agent hands a proposal to the
  app's owner. The person sees one line that says so. They cannot open
  the new version, read its code or see its tests before it is live.
- **A change to a repository is in three places.** The transcript has
  the diff, the Review & ship screen has the buttons, and the run's
  Details panel has the rest.
- **One screen at a time.** Opening a second app or a run replaces the
  first. The way back is a stack of screens, lost on a restart.

## Decision

### A tab is a thing and the session that works on it

A **thing** is what the work is about:

| Thing                    | Its pages                       | Its session                   |
| ------------------------ | ------------------------------- | ----------------------------- |
| An app                   | The pages the app declares      | The owner's saved chat        |
| A change to an app       | The app's pages, code and tests | The session that proposed it  |
| A change to a repository | Changes and Checks              | The run                       |

A run without a checkout has no thing. Its tab is the session alone.

A change to an app is not a second tab. It opens in the app's own tab,
which then has four views: **Now**, **New**, **Code** and **Tests**.

Screens without a session (Issues, Memory, Skills, MCP servers, Plugins,
Phones, Models and accounts) are not tabs. They open from the sidebar
over the tab that was open, and the way back leads to it.

### The two halves point at each other

- A step that changed the thing leads to the change: an `app_press` row
  to the record, a `vcs_diff` row to the diff, a test run to Checks.
- A record that an agent changed carries the agent's face. It leads to
  the step.
- A record can be attached to a message. The agent gets the app, the
  page and the record, not a picture of the screen.

### Three sizes

A tab shows the thing alone, both halves, or the session alone. Each tab
keeps its own size. The session alone is the chat of ADR 0074 in its
full measure. A phone shows one half at a time and switches between them.

### A change to an app is reviewed like code

The person sees the new version with a copy of the current records, its
code against the published code, and its tests. **Publish** installs
exactly the revision they looked at. If the app changed since the
proposal, Publish is refused and the owner is asked to bring the change
up to date. **Undo** is `app_revert`, which keeps the records.

Publishing by hand is new. The owner agent can still publish on its own,
as it does today. The two take the same path and the same tests.

### Tabs are the computer's saved state

The open tabs, their order and their sizes are kept with the rest of the
interface's saved state and survive a restart. They hold ids and never
contents. The tab on show is the one of the open screen, so it is not
kept twice. A tab whose app or run is gone does not show. It stays saved,
because the catalog arrives after the tabs do, and a removed app can come
back. Closing a tab does not end or hide its session.

A paired phone keeps its own tabs in the same state and never writes the
computer's. Its menu lists them first.

## Alternatives considered

- **An activity list for each app.** It would be a second account of
  what the session already says. The steps lead into the app instead.
- **The chat first, with apps opening beside it.** That is a chat
  harness. The person rejected it as "like normal".
- **Every screen a tab.** Settings have no session, so half of the tab
  would be empty.
- **A tab for each proposal.** The person compares it with the app they
  use, so the two must take turns in the same place.

## Consequences

- Route and back stack stop being the only record of where the person
  is. A tab owns the pages under it.
- The client needs a proposal's view, files and tests. Today it gets the
  title and the summary only.
- The host needs a run's diff and checks as data outside the transcript.
- `app_press` must say which record it changed. An app says so by giving
  a page or a card a `record`, as an editor page can today.
- The Review & ship screen goes away once Changes and Checks do its work.

## Left for later

- Two tabs side by side.
- Tabs that follow the person from the desktop to the phone.
- Apps shown as live tiles.
