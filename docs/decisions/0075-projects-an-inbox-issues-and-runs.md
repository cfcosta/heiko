# 0075: Projects, an inbox, issues and runs

- Status: accepted. Not built yet. When built it replaces the rail of
  repositories, Home's "Since" list and the sidebar's attention marks,
  and it changes the look that [0057](0057-the-interface-is-flat-and-printed.md)
  set. The chat's rules in
  [0074](0074-the-chat-is-one-line-through-the-turn.md) stay: one line
  through the turn, every row the same shape, raw tool names.
- Date: 2026-12-03

## Context

The person asked for the interface to be designed again from the start.
Six rounds of drawings followed on a canvas
(https://claude.ai/artifact/14bwR95zhJYqgNKdnZekse). The rounds that
failed say as much as the one that held:

- Borrowed themes read as skins. Screens built on one new idea (runs as
  lanes, the change graph as navigation, one large statement) read as
  gimmicks, and loud.
- The person asked for the calm of Linear and of Zed, chose Linear, and
  then asked to go further than a copy. They could not judge a look
  until the tool calls were drawn in it too.
- Small status words ("3 need you", "done", "Running") are to be used
  only when nothing better can say it.

While choosing between a list of runs and a page per run, the person
changed the model under both: the thing they switch between is a
project, a project has several repositories, and a project has issues
that the work belongs to.

## Decision

### A project holds the work

The switcher at the top of the sidebar selects a **project**. A project
has:

- several **repositories**;
- **issues**, on a board;
- **runs**;
- an **inbox**;
- one constitution, one memory, one set of suggestions and one set of
  MCP servers, shared by its repositories.

A run belongs to one project. It can change more than one of the
project's repositories. It starts in one repository, and it asks before
it works in another. That ask is an inbox item.

A branch and its unpushed changes belong to a repository, so they leave
the sidebar's header. They show on the project's Repositories screen, on
each run for the repositories it works in, and as an inbox item when
changes wait to be pushed.

### An issue is work that changes code

A run that only investigates has no issue. A run starts with no issue
unless it was started on one: from "Start a run" on a card, from an
issue named in the new run's sentence, or as a fork of a run that has
one. Then it joins that issue at once, even while it only reads. The
person or the agent can also make an issue for later, with no run.

A repository's main chat is a conversation, not work: it has no issue,
whatever is said in it, and its sub-agents have none from it. It never
shows on the board. A fork of it, or a run started from it, starts with
no issue as any new run does, and the agent in the main chat can still
file issues for later.

The agent decides at every turn. While it gathers what it needs there
is no issue. When its work turns to changing code, it opens the run's
issue with an issue tool, writing the title and description from what
it found: one call makes the issue, In progress, with the agent as its
maker, made in this run, and the run as its run. If an issue already
fits, the same tool joins it by its id instead. A run has one issue.
The run's instructions say so on every turn, in the same words.

A run with no issue is on no card, and proposes no move of its own: its
end and its landing ask the person nothing. It opens as its own page,
and once its agent opens an issue, the same page becomes that issue's,
on the run's tab.

The board has five columns: **Ready, In progress, To land, Blocked,
Done**. A card shows the issue's id, its title, its priority, who made
it, and each run that works on it with that run's status icon.

Opening an issue shows its title and description, then its runs as tabs
with the newest open. The run's activity is the chat of ADR 0074. A run
with an issue has no page of its own: opening it, from the sidebar, the
inbox or a card, opens its issue on that run's tab. The panel beside it shows the
issue's column, priority, maker and repositories, then the open run's
turn, model and context.

A card moves in two ways only:

- The person starts a run on a Ready issue, or a run's agent joins it.
  The issue moves to In progress at once.
- A run proposes every other move (to To land, to Done, to Blocked) as
  an inbox item, and the person confirms it. A run never moves a card
  by itself.

### The inbox is what waits on the person

Each project has one inbox, with two tabs: **Waiting** and **Done**. An
item is answered in place, with what it is about shown beside the list.
An answered item moves to Done.

The inbox holds:

- a run that asks a question, or asks to work in another repository;
- a run that stopped (stopped, failed, goal not met, out of budget),
  with continue and close, and fork when the run can be forked (only a
  top-level run can, [0016](0016-runs-nest-one-level.md));
- a run that is ready to land, with its changes;
- a proposed move of an issue;
- changes that are not pushed;
- issues that are ready to pick up;
- items from the constitution, memory, suggestions and MCP servers that
  need a decision.

A run that works and needs nothing is not in the inbox. A run is in the
inbox at most once, as the one thing it waits for. Enter opens the
selected item's issue in full, and Esc returns to the same row.

The sidebar shows the inbox's count of waiting items. Its rows for
issues, the constitution, memory and MCP servers carry counts only, and
no mark that asks for attention: what needs the person is in the inbox.

The sidebar's list is the project's runs, each with its status icon.
The number beside Issues counts the issues that are ready to pick up.

### An issue with no run, and the list

An issue with no run shows its title and description, then the new-run
composer with the issue already named in its sentence. Its panel shows
who made it, the run it was made in when the agent made it, and the
issues it blocks.

The List view shows the same issues as the board, grouped by column,
one row each: id, title, runs or "Start a run", priority, maker.

### The project's own screens

The constitution, memory and MCP servers keep what they hold today, in
this look, and belong to the project:

- A rule's two thresholds are two marks on a row of bars. A rule that
  is clear shows a check; a rule with flagged, blocked or held calls
  shows that state's own icon and its count. The screen's header names
  the three icons once, beside their totals.
- A held final answer is an inbox item: send it back, or let it
  through.
- A server that a project's file wants to start is an inbox item:
  approve, or not now. "This repository only" becomes "This project
  only".

### The phone

The phone draws the same model in one column. A bar at the bottom has
Inbox, Issues, Runs and More. The inbox is the list alone, and an item
opens to its answer. The board shows one column at a time, chosen from
a row of the five. An issue opens on its newest run, at the end.

When a run is ready in more than one repository, its card offers one
action that lands all of them and one action per repository.

### A new run

The composer asks what the run should do, then reads as one sentence
whose words are the things that can change: "for no issue in
heiko-agent from main with gpt-6.2-sol auto". A new run is no new issue:
the issue word names one the person picks, or none. Start begins the
run. "Save for later" makes the issue and no run.

### Marks say state, words say data

A state is shown by a mark, not by a word beside the name:

- a status is a rounded square icon: half filled for working, a check
  for done, a cross for stopped, a question mark for an ask, an arrow
  for ready to land;
- a count is a badge, in the action color when it needs the person;
- a control can carry the state: Push carries its count, and Stop means
  the call still runs;
- a measure is a row of bars (the constitution's probability, the
  context window).

Words stay where they are data: counts on tool rows, times, the labels
of a measure, property names, and a run's own last line.

### The look

Calm and dense, grown from Linear's:

- a blue-black ground with one rounded content panel;
- violet for actions and for what needs the person, lime for running
  and ready, pink for refused and stopped;
- a proportional face for reading and a code face for anything a tool
  wrote; tool names are in the code face;
- a tool call is one line on the turn's line: an icon, the tool's name,
  its subject and its count. An open call shows a card under its line:
  matches by file, a diff, or output.
- a call that makes calls, as codemode's script does, is one row too,
  its subject the calls in words (`read ×2, ls`) and its count how many.
  Open, its card holds its calls as ordinary rows, each drawn as its
  tool's row is; the script waits behind a button at the card's foot.

The canvas boards are the reference for sizes and colors until the
ui-kit holds them.

## Consequences

- The store needs projects, and issues that own runs. A repository is
  no longer the top of the tree.
- Every surface that says "repository" where it now means "project"
  changes its word.
- heiko-issues gains the To land column, the maker of an issue, and
  moves that wait for a confirmation.
- Each plugin that today sets an attention mark on a sidebar row sends
  an inbox item instead.
- Landing and the land queue work on several repositories for one run.
- The phone draws the same state (ADR 0045), so the inbox and the board
  are data, not views.

## Open

- The Graph and Beads views of issues, and the board's filters.
- The screen for suggestions, and its inbox item.
- Whether another project's waiting count shows in the switcher only,
  or also when that project is not open.
- Compaction's own card, in this look.
