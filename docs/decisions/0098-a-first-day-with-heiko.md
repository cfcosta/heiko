# 0098: A first day with heiko

- Status: accepted
- Date: 2027-01-02
- Extends: [0045](0045-everything-is-a-plugin.md),
  [0094](0094-every-conversation-is-with-an-agent.md),
  [0096](0096-apps-belong-to-no-agent.md)
- Boards: `docs/design/0098`

## Context

The first run said "Meet your team", then offered three sign-ins and an
empty chat. One of its three steps, "Create your first agent", was untrue:
heiko makes `ceo` itself. Somebody without one of the three accounts could
not go on, and somebody with one was left in front of an empty chat and had
to know what to ask for. Most people do not.

## Decision

- **Connect a model first, from almost anywhere.** One page offers the
  sign-ins (ChatGPT, OpenRouter, Google when its client is approved), what
  is already on this computer, and 45 providers that take an API key.
- **heiko always runs its own loop.** No provider is another agent's command
  line. A provider is offered only when heiko can call its models itself
  with its own tools. A plan whose owner does not let other apps use it
  (Claude Pro and Max) is not offered.
- **Three wire formats cover them all**: Responses (OpenAI, Azure), Messages
  (Anthropic, MiniMax) and chat completions (everybody else). A provider is
  a row in a catalog, not a plugin. One plugin, `heiko-keys`, holds every
  key.
- **The catalog ships with heiko.** `scripts/update-model-providers.py` makes
  it from [models.dev](https://models.dev) (MIT). Only models that can call
  tools are in it: an agent can do nothing with the others.
- **A key is tried before it is kept.** Connecting sends one request for one
  token. A refused key is not saved, and the person sees why.
- **A model is named `provider:model`.** The same model is sold by many, and
  the person chose who to pay.
- **heiko looks for keys only on the page that offers them**, names the
  variable it found and never uses one until told to.
- **The first app is the Company dashboard.** heiko installs it when it makes
  `ceo`, once, as an app like any other: agents can change it, and a later
  heiko does not write over their version. It is the first thing on the
  screen after connecting, and where Back leads when nothing is behind a
  page.
- **Nobody is asked for a goal.** The dashboard asks what the person does,
  with three answers to press and a field. `ceo` answers with a plan: a
  first job, who would do it and what they may use. Nothing starts before
  the person approves it.
- **The dashboard is about work, not counters.** It says what needs the
  person, who is working and on what, and what got finished, by name.

## Consequences

A provider that changes its address or its models needs a new release, or a
person who adds the address by hand. Providers that need more than a key
(Amazon Bedrock, Vertex AI, Cloudflare AI Gateway) are left out, and so is
Perplexity, whose models cannot call tools.

Anthropic ties a model's thinking to the exact conversation before it. heiko
edits old tool output to save context, so it asks for thinking that no longer
fits to be dropped instead of refused.
