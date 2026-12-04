# heiko-ask

The agent asks the person one to four questions and waits for the
answers. It is a Luau plugin heiko comes with (ADR 0050):
`plugins/heiko-ask`, its code in `src/plugin.luau`,
`src/ask.luau` and `src/panel.luau`. Decision:
[0019](../decisions/0019-ask-the-person.md).

## The tool

`ask` takes:

```json
{
  "questions": [
    {
      "question": "How should the ask tool wait for your answer?",
      "header": "Waiting",
      "options": [
        {
          "label": "Hold the call open (Recommended)",
          "description": "The answer comes back as the result.",
          "preview": "let (tx, rx) = oneshot::channel();"
        },
        { "label": "End the turn", "description": "Read it as the next message." }
      ],
      "multi_select": false
    }
  ]
}
```

- **Limits** (`ask.check`): 1 to 4 questions; a header of 1 to 12
  characters; 2 to 4 choices with labels that differ; no question
  repeated. No choice may be called "Other": the person can always
  write their own answer. Choices of a `multi_select` question have no
  preview. A question that breaks a limit is refused, and the model
  reads why; text is compared trimmed of Unicode's white space, and a
  header that is too long is quoted as the model wrote it, escapes and
  all.
- **Recommending:** the recommended choice goes first, its label ending
  in "(Recommended)".
- **The result** the model reads:

  ```text
  The person answered:
  "How should the ask tool wait for your answer?" = "Hold the call open (Recommended)"
    note: Cancel must drop the sender too.
  "Where else should a waiting question show?" = "Run list badge, Parent run, the tray icon"
  ```

  A checklist's answer is its labels in the question's order, then the
  person's own answer, joined by commas. Declining reads "The person
  declined to answer…". The answers as JSON (`{ call, answers }` or
  `{ call, declined }`) are in the result's `structured`.

- **Waiting:** the call answers `heiko.ask` with the questions, each
  taking the person's own answer, and holds until the person answers
  or declines, or the run is cancelled (an error: "The run was
  cancelled before the person answered."). The host checks the answers
  against what was asked, and the plugin's `answered` action takes them
  in the run and writes what the model reads.
- **Who calls it:** the model only (`model_only`): a script that ends
  drops the calls it made, with the person still answering. Sub-agents
  declare the tool, so their tools match their caller's and read its
  prompt cache (ADR 0022), but nobody watches them: a call fails with
  "A sub-agent has no one to ask: decide yourself, and say in your
  answer what you assumed and why." An agent's runs do not have it:
  they ask through heiko-agents' own `ask` (ADR 0037).

## State

The run's `model.calls`, in the order they asked: each `{ call,
ask, draft, focus, reply?, closed? }`.

- `draft`: the question in view (`tab`; one past the last is the
  review), each question's choice in focus, the choices picked, what
  the person wrote as their own answer and whether it counts, each
  note, and whether the note in view is open. Rows and tabs count
  from 0.
- `focus`: `{ panel, note }`, raised to give the ask or the note's
  field the keys once.
- `reply`: `{ answers }` or `{ declined = true }`, once answered.
- `closed`: it stopped waiting without a reply: the run ended
  (`run_end`, a cancelled run too), or a run went on from a history
  that left it waiting (`start`).

## The ask

While a call waits, its ask stands in the feed under the call's `ask`
row, which has the asks mark (the boards `inbox-ask` and `phone-ask`):
the view's `calls[call] = { waits, subject, body }`. The composer under
the run stays, and takes the person's own answer (`composer_answer`):
it says "Or answer in your own words". The ask takes the keys:

| Key   | On a question                                                         | On the review                         |
| ----- | --------------------------------------------------------------------- | ------------------------------------- |
| ↑ ↓   | move between the choices                                              |                                       |
| 1–9   | pick that choice (one answer: and go on)                              |                                       |
| Enter | pick the choice in focus (one answer: and go on); a checklist goes on | send, once every question is answered |
| Space | toggle the choice in focus                                            |                                       |
| ← →   | the question before or after; after the last, the review              | back                                  |
| n     | open the question's note                                              |                                       |

Each key and click is one of the plugin's actions on the run's state,
so the draft is the same on every device, and a phone may answer what
the computer started.

- **The ask's parts:** the question in the body face; its choices as
  buttons, the one picked primary, or, while none is, the one the
  question recommends (its "(Recommended)" left off the button), else
  the first; a quiet line saying what the choice in focus means, and
  its preview when the choices have previews; the person's own answer
  and the note, once written; and a foot: which question of how many
  ("1 of 3") when there are several, Add a note, Decline and Cancel the
  run as quiet small buttons, and Back and Next at its end. On a phone
  the choices stand one under the other, each the whole width and a
  finger tall.
- **A lone question** has no review: its answer, a click, a digit,
  Enter or the composer's words, answers the call. A lone checklist
  has Send at the foot's end, which answers once something is picked.
- **The person's own answer** is what they send from the composer
  while a question is in view: it answers that question (alongside the
  choices, in a checklist, where Remove drops it again) and goes on.
  On the review the composer steers the run again.
- **Notes** belong to a question's answer. Enter in the note keeps it,
  and Esc closes it. A kept note shows under the choices, and the
  foot's button says Edit the note.
- **Review:** "Send these answers?", Send answers primary once every
  question has an answer, and each header with its answer; Edit goes
  back to that question. Decline and Cancel the run are always there.
- **The ask takes the keys** as it first appears, and the note's field
  when it opens.
- **A key that crosses the answers** is dropped: an action counts only on the
  call the device that sent it showed waiting (`env.seen`). A device that had
  not seen the answers cannot take them back, nor act on the call that came
  after: its key changes nothing.
- **Sending** leaves the state as it is: the run takes the answers, and
  the ask goes once the call has them. Answers the host refuses (the
  call stopped waiting, or another device answered first) are the
  action's error, and the question stays in view.
- **Several runs:** each waiting call keeps its own draft, in its run.
  Of one run's calls that wait, the first has the ask; the others say
  "waiting for you".
- **The call** of an `ask` once answered shows the headers, and each
  answer with its note; once declined, "declined".
- **Elsewhere:** while a call waits, the view's `asks` is its first
  question, and its status says how many questions wait. The run's row
  in the sidebar has the asks mark, on a phone it says "Asks you a
  question", the project's inbox lists it with the run's feed and the
  ask, and a desktop notification shows the question while heiko's
  window is not focused ([attention.md](attention.md)).

## Code

- `src/ask.luau`: the limits and their check, whether answers fit,
  the text the model reads, and the draft and its keys.
- `src/escaped.luau`: the characters a quoted header writes as
  `\u{...}`.
- `src/panel.luau`: the ask and the call's body once answered
  (`panel.card`).
- `src/plugin.luau`: the tool, the actions, `start`, `run_end` and the
  view.
- `tests/`: the cases and properties, and `fixtures.luau`, which makes
  the demo's fixtures; `heiko-plugin test plugins/heiko-ask` runs them as
  heiko loads the plugin, and checks the fixtures it makes are those in
  `fixtures/`.
