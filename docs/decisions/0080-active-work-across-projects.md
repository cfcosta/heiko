# 0080: Active work across projects

- Status: accepted. Adds to [0075](0075-projects-an-inbox-issues-and-runs.md),
  which scopes the inbox, the runs and the board to the open project.
- Date: 2026-12-11

## Context

ADR 0075 puts everything under the open project: its inbox, its runs in
the sidebar, its board. A person with runs in three projects must open
each project to see whether one of them asks, failed or is done. There
is no single place to see the runs that are going, nor to stop or close
one without opening its project first (#131).

## Decision

A page, **Active work**, lists every open run of every project the
person keeps, in three lanes:

- **Needs you**: the run asks, would conflict, is ready to land, failed,
  was cut off when heiko closed, or said something not read yet.
- **Working**: it is going.
- **Idle**: it stopped and waits for the person's next message.

Within a lane, rows follow the order of the projects in the switcher,
then the sidebar's order of runs. A row shows the run's mark, its title,
its project and its issue. Pressing it opens the run in its own project:
the open project changes to the run's. A live run has Stop (a cancel,
the same as the run's own); one that is not live has Close (the Class A
close of the sidebar, synced to every device).

Not listed: closed runs, runs that landed, merged or were dropped,
sub-agents (they are their parent's, as in the sidebar), and runs of a
hidden project.

The list is derived from the synced state (`ActiveWork::of`): it is
the same on every device and does not depend on the open project. Only
the unread count is per device, as everywhere else.

On the desktop the page is a quick row under Inbox in the sidebar, with
the number of runs that need the person as its badge, or with none, how
many are open. On the phone it is the first entry of More and is in the
search palette.

## Consequences

- One more route, `Route::Active`, under the More tab. No state is
  added: the page is a view of runs, closes and the catalog.
- The per-project inbox stays: it is where the person answers. Active
  work is where they look across projects and act on whole runs.
- A run's lane is not stored, so a run moves between lanes as its
  status and attention change, with nothing to keep in step.
