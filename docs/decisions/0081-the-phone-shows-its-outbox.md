# 0081: The phone shows its outbox

- Status: accepted. Builds on the phone outbox of
  [0072](0072-delta-crdt-and-blake3-merkle-sync.md) (requests
  numbered by the phone's replica, kept until the computer takes
  them).
- Date: 2026-12-11

## Context

What the person does on a phone while the computer is out of reach
waits in the phone's durable outbox (`outbox.cbor`) and is sent, in
order, when the phone connects again. The person saw only a count,
"Pending sync: 3 waiting", on the paired screen, and not on the
unreachable one where it matters most. They could not tell what was
waiting, and could not do anything about it (#134).

Two cases left a request with no way out:

- The computer refuses to take a request (it cannot store it, or it
  fails each time): it closes the connection and the phone sends the
  same request again on the next one, forever. Every request after it
  waits behind it.
- Pairing with another computer drops every waiting request, since
  they were made for the old one. That happened silently.

## Decision

The phone's remote tells the interface the requests themselves, not
their number: for each, its number in the outbox, what it asks in
words ("Message: “ship it”", "Close the run"), the run it is for, and
how many times it was sent without being taken. The send count is kept
in memory only: it is about this session's tries, and a restart starts
it again.

The paired and the unreachable screens list them under **Waiting to
send**, oldest first, with:

- **Send now**: reach for the computer at once (the existing Retry),
  instead of waiting for the next backoff.
- **Discard** on each request: the phone drops it and never sends it.
  Its number stays used, so no later request takes its place, and the
  computer acknowledging a later request still takes every one before
  it. A request already on the wire may still be carried out; Discard
  only stops it being sent again.

A request sent more than once shows "sent N times", so the one that
holds up the others is visible. On the phone's header, a "N unsent"
mark opens that list whenever anything waits.

When pairing with another computer drops waiting requests, the phone
says how many in an alert.

Discarding a change the phone already made to its own synced state (a
Class A change, such as closing a run) does not undo it here: that
state is reconciled with the computer by the Class A exchange, not by
the request. The outbox is for requests; the state is the CRDT's.

## Consequences

- `PairingUpdate::Unsent` carries the list (`Vec<Waiting>`), and
  `Pairing::unsent` is that list. Neither is synced or persisted: they
  are the phone's own view of its outbox.
- `PairRequest::Discard(id)` and `Outbox::discard` are new. The outbox
  file's format does not change.
