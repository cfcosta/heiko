# 0074: The chat is one line through the turn

- Status: accepted. Supersedes "Calls stand under the plan" and the
  sizes of [0073](0073-the-chat-is-read-under-the-plan.md). It keeps
  0073's lean call line, its notes as lines of words, and its rule that
  color means state.
- Date: 2026-12-02

## Context

The day ADR 0073 landed, the person read the chat it made and said all
of it "feels very hard to read". Asked what made it so, they named two
things: there is **no room to breathe**, and **everything looks the
same**; the tool calls most of all. The chat they read with ease is
Claude's own: large words, wide spacing.

A review of 0073 found the causes. The dim ink that carried every
subject, note and count is 4.10:1 on the ground, under the 4.5:1 that
small text needs. Rows were 30 px apart. A note, a call and a head were
all one grey line of 13 px text.

It also found that the plan's heads were less than they looked. A head
has a step's words only when the model wrote a plan and a step starts
there. Most stretches have none, and say "8 steps". The person, shown
this, said they did not understand the groups, and chose a chat with
none.

Three more rounds of drawings followed, on a canvas
(https://claude.ai/artifact/NANbkzWmCsx7T29HSv2vH8). The person chose
board G: a line through the turn.

## Decision

### A line runs through the turn

From under the person's message to the turn's end, one thin vertical
line runs down the chat's left. What the agent did is a **row** on it,
with a small square point where the row meets the line. What the agent
said stands beside the line with no point. The person's message is a
raised block that breaks the line.

A point's color is the row's state: the quiet line color for a row
that is done, bright for a call whose body is open, red for one that
failed or was refused, orange for one that waits on the person, a
note's tone for a note that warns. A row that stands for hidden rows
has a hollow point.

### Every row is the same row

A row is a name, what it is about, and what it ends with.

- **A call**: the tool's name as the model called it (`vcs_diff`,
  `exec_command`) in the code face, then its subject, then what 0073
  left at the end of a line.
- **What a plugin says**: the plugin's name where a tool's name goes
  (`goal`, `memory`), its sentence, its actions.
- **What heiko says of the run**: `reasoning`, `retry`, `landed`,
  `fork`, the run's stop, a rewrite, the same way.

No row has capitals, a kanji, a rule or a box of its own. Rows that
follow one another touch; there is no head over them.

### No groups

A stretch of calls has no head line: no step of the plan, no count, no
check square. `Step::heading` and a Luau call's `heading` are removed.
The plan is what its tool shows: a call like any other.

A stretch of more than four calls, once something follows it and none
of its calls is still going, shows its first three calls and one row
that says how many more there are. A call that failed, was refused or
flagged, or waits on the person always shows. The row opens the
stretch; an opened stretch ends with a row that folds it again.

### Words have room

The person's message and the agent's words are 17 px, with a line
height of 1.6 to 1.7, in a measure of 720 px. A row is 42 px tall on a
desktop and 36 px on a phone. Between words and rows there are 28 px.
A row's name is in the text ink and its subject in the soft ink; the
dim ink is for nothing a person must read.

## Alternatives considered

- **Boxes, a dark band, type alone, a margin of labels, calls as
  tags** (boards A to E). The person liked each less than the line.
- **Heads only where the model wrote a plan.** It leaves two kinds of
  chat, one with heads and one without, for a thing the model does now
  and then.
- **Friendly tool names** (`vcs diff`). The person asked for the names
  as they are.

## Consequences

- The chat is about one and a half times as tall for the same turn.
- Whoever reads a plan reads it in its call's body, or in the todo
  band; the chat no longer says which step a call served.
- A plugin's `heading` on a call is no longer read. No plugin outside
  this repository gave one.

## Left for later

- The cards at the chat's end (a landing, the queue, conflicts, the
  last push, an interrupted run) stand on the line but keep their own
  looks.
- A note's open state is still kept by the row's index.
- Push and Send keep the offset print.
