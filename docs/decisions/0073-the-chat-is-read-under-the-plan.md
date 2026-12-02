# 0073: The chat is read, and its calls stand under the plan

- Status: accepted. Supersedes the look of
  [0060](0060-tool-calls-stand-on-a-spine.md) (the spine, the numbered
  squares, the kinds' colors on a call's name) and changes
  [0064](0064-a-tool-gives-its-step-and-the-host-draws-it.md)'s line. It
  keeps both ADRs' contracts: a tool still gives a `Step`, and the host
  still draws it.
- Date: 2026-12-02

## Context

On 2026-12-01 the person named three things wrong with the chat:

- **What is not a message has no standard.** A tool call is a `Step`
  the host draws, but everything else is a free tree: memory's kanji and
  slips, the watcher's headline and printed button, the goal's squares,
  a landing's ruled card, a rewrite's centred line. Each opens its own
  way, with nine wordings for it (`show`, `open`, `fold`, `show all`,
  `code`, `learn more`, a square, a path, and a line with no word).
- **The person's message and the composer are huge.** The message is
  24 px and the composer 19 px, beside answers at 15 px.
- **The window's width is not used.** The chat is a 760 px column in a
  window whose header spans 1040 px.

A sweep of the code also found why opening things breaks: the
transcript list is never told that a row changed height, so a row that
opens or folds off screen leaves a gap or a jump.

Twelve rounds of drawings followed, on a canvas
(https://claude.ai/artifact/AWkS21xQFLuf1N1UeU2hMQ). What the person
said of them decides this ADR:

- every call as a line of name, subject and receipt is "so damn
  crowded", and has "a lot of text that I don't feel that we need";
- there must be no "special" things: one look for all that is not a
  message;
- the app's own flat, printed look stays;
- the drawing chosen is **the plan**: the agent's own list of steps is
  the chat's structure, and its calls sit under the step they served.

## Decision

### Words first

The person's message, heiko's own messages and the model's answers are
what the chat is for. All three are set at 16 px. The chat's column
starts at the header's left edge and is at most 860 px wide, and the
composer is in the same column at the same size.

### A call is a name and what it acted on

A call's line is two things: the tool's name, its underscores written
as spaces, and the step's `subject`. Both are in the sans face; the
name is soft, the subject dim until the call is open.

The line ends with nothing, unless there is something to act on or to
worry about:

- a `Diff` receipt: `+3 −1`;
- a `Stamp` receipt in a warning or danger tone, and the step's
  `failed`;
- `waits on you`, for a call that waits on the person;
- the step's `action`, and the badges other plugins put on the call.

Counts and measures (`7 lines`, `4.0 KB of 18 KB`) and stamps that say
all is well (`exit 0`, `started`) are not drawn. A tool still gives
them: the compare screen and the phone's notices read them.

Color on a call means state: red for a call that failed or was refused,
orange for one that waits on the person. A tool's kind no longer colors
its name, and a call has no numbered square and no spine.

### Calls stand under the plan

The calls between two things that are not calls are still one stretch.
A stretch has a head line and, under it, its calls as an indented list
behind a hairline.

A call's `Step` may give a **heading**: the words of the plan's step
that starts with this call, and whether that step is done. heiko-todo
gives one for each `todo_write` that puts a step in progress. A heading
holds until the next one, or the person's next message.

- A stretch under a heading has the heading as its head: a check square
  (ticked once the step is done, outlined while it is the one worked
  on), the step's words, and `N steps`.
- A call that gives a heading starts a new stretch, so one stretch never
  holds two steps of the plan.
- A stretch with no heading has a head that says only `N steps`.

The head folds and opens its stretch, as before. A stretch of one call
with no heading has no head.

heiko-todo keeps its band over the composer while steps are left: that
is where the steps still to come show. The line it left in the chat for
a finished list goes, since the plan is now in the chat.

### What a plugin says is a line of words

A plugin's note in the chat is no longer a tree. It is:

- `text`: one sentence, as `Recalled 3 notes`;
- `tone`, when it warns or failed;
- `body`, a tree that shows once the person opens the note;
- `actions`, buttons drawn as links at the line's end.

The host draws it as one dim line. heiko's own items are drawn the same
way: reasoning, a rewrite, a retry, a stop, a landing and a finished
fork.

All built-in plugins move to it: memory, goal, reasoning, constitution,
watcher and fast-compaction. The kanji, slips and stamps they drew in
the chat go.

### One thing is loud

A call that waits on the person is drawn under an orange rule with its
question and its buttons. Nothing else in the chat has a rule of its
own.

### Opening works

One wording opens and folds everything: `open` and `fold`. Whatever
changes a row's height tells the transcript list, so rows off screen
are measured again.

## Alternatives considered

- **One line per call, with a receipt, in a gutter with a spine** (the
  canvas's 6c). The person liked its look and then found it held too
  much text.
- **A sentence per stretch.** It reads well, but a sentence that says
  more than counts needs a model to write it.
- **A strip of ticks and a row of figures per turn.** It has almost no
  words, and so it does not say what was done.
- **Standing state in a column beside the chat.** It took 320 px from
  the chat and was judged crowded.

## Consequences

- A run with no plan shows `N steps` heads and nothing else, which is
  less than today's verbs (`read · grep · edit ×2`).
- What a call returned is one click away, not on its line.
- A plugin can no longer draw anything it likes in the chat. One that
  needs more than a sentence puts it in the note's body.
- ADR 0060's kinds stay in the code for the compare screen and the
  plugin page, but the chat does not show them.
- The goal's banner, the issue's band, the crew's tray and what takes
  the composer's place (ask, direnv) keep their look. They are for a
  later ADR.

## Steps

All done on 2026-12-02.

1. The host's own drawing: sizes, the column, a call's line, a
   stretch's head, the list told of height changes.
2. The heading: `Step::heading`, the Luau overlay, heiko-todo.
3. Notes as lines: the contract, the host's own items, and the built-in
   plugins.
4. The phone, the demo, the screenshots and the reference pages.

Left for later: the cards after a chat's last item (a landing, the
queue, conflicts on main, a push, an interrupted run) keep their rules
and titles, and a note's open state is still kept by its place in the
chat, not by what it is.
