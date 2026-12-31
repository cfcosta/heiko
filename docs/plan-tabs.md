# Plan: build ADR 0093

The order of work for
[ADR 0093](decisions/0093-a-tab-is-a-thing-with-its-session.md). The
boards are in `docs/design/0093/`.

Each step can ship alone. It ends with a look at the real app on the
desktop, the tests it touches, workspace-wide clippy and one commit per
change. No step keeps a shim for what it replaces.

## 1. Tabs (built 2026-12-31)

- `heiko-ui-state`: the workspace holds the open tabs. A tab names an
  app (its owner and id) or a run. Opening a thing that has a tab shows
  that tab. Opening another adds one after it. Closing the one on show
  shows its neighbour, or the default screen when none is left.
- The tabs are saved with the interface's state and read at launch.
- `window.state.tabs` and a tab strip in `client/default/src/tabs.luau`.
- The sidebar lists every agent's apps, not only the selected agent's.
- Laws in the headless model: at most one tab per thing, at most one tab
  for each thing on show, and a save followed by a load gives the same
  tabs.

## 2. Three sizes (built 2026-12-31)

- Each tab keeps its size: thing, both or session.
- The control sits at the end of the strip and shows for a tab with two
  halves. A window under 1120 px has room for one half at a time.
- A chat that is not on screen keeps its replies unread.

## 3. A repository change is a thing (built 2026-12-31)

- The host gives a run's changed files and its last test runs as data.
- Pages Changes and Checks beside the session. A run with a checkout
  gets the three sizes.
- The actions of Review & ship move there, and that screen is deleted.

## 4. Steps lead to the thing (built 2026-12-31)

- An app names its records: `record` on a card or a timeline entry,
  `records` on a table. The host compares how they are drawn before and
  after a press, and keeps the step that pressed.
- A step shows the records it changed. Each one opens its page and marks
  it. The agent's face on a record leads back to the step, in the chat
  beside the app or in the session that did it.
- `heiko --demo --snap` takes `--script` and `--at`, for a picture after
  a click.

## 5. A change to an app

- The host gives clients an open proposal: its view on a copy of the
  current records, its files against the published ones, and its tests.
- Views Now, New, Code and Tests. Publish by hand, bound to the
  revision on show. Undo.

## 6. Point at a record

- A card or a row can be attached to a message. The agent gets the app,
  the page and the record.

## 7. The look

- The sizes of the boards: 27 px sidebar rows, 13 px text, hairlines
  between panels, one accent for each app, a face for each agent.
- The built-in screens in the sidebar on every workspace.

## 8. The phone

- One half at a time, with a switch. Tabs in the drawer.
