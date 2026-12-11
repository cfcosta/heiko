# 0079: The person edits and triages issues without a run

- Status: accepted. Amends "A card moves in two ways only" of
  [0075](0075-projects-an-inbox-issues-and-runs.md); keeps
  [0077](0077-pr-centric-multi-repo-landing-and-issues.md)'s columns.
- Date: 2026-12-11

## Context

ADR 0075 let an issue change only through a run: a run starting on a
Ready issue moved it to In progress, and every other move was proposed
by a run and confirmed by the person. The person could make an issue
("Save for later") and start a run on it, and nothing else. To fix a
typo in a title, lower a priority, close a duplicate, or set an issue
aside because it waits on someone outside heiko, they had to start a
run and ask its agent to do it (#130).

A run proposes moves because it acts for the person and may be wrong.
The person is the one who confirms those moves; there is nobody to
confirm the person's own.

## Decision

### Edit

An issue's page has an Edit button. It opens a form in place of the
title and the description, with Save and Cancel. The plugin's `edit`
action changes the title, the description, the priority, the type and
the labels; never the column, the runs, the maker or the links. The
priority is a row of five marks under the title, P0 to P4: pressing one
saves it at once.

The form is UI state (ADR 0045): whether it is open is a key the issue
plugin keeps in the synced UI state, `issue-edit.<id>`, and its two
fields are synced drafts. A phone and the desktop show the same open
form with the same words in it.

### Triage

The person moves an issue by hand, with the plugin's `triage` action:

- to **Ready** from any other column (Reopen from Done, Unblock from
  Blocked, Back to Ready from In progress or In review);
- to **Blocked** from Ready, In progress or In review, with what it
  waits for;
- to **Done** from any other column, with why; an epic only once its
  children are Done.

In progress and In review stay a run's: a run starting puts an issue in
In progress, and a run's proposal, confirmed, in In review. The person
never moves an issue there by hand.

The plugin lists, on each issue of its book, the moves it offers
(`IssueHead::triage`); heiko draws them as buttons and knows no rule of
its own. A hand move answers the move a run proposed for the same issue:
that move goes. The runs of an issue stay its runs whatever column it
is moved to.

## Consequences

- An issue's column now changes in four places: a run starting on it, a
  run's agent opening or joining it, the person confirming a proposed
  move, and the person moving it by hand.
- heiko-issues' lifecycle model (`tests/lifecycle.luau`) holds edits and
  hand moves to the same model as every other change.
