# Model providers

heiko runs its own loop with its own tools, and can think with a model from
almost anywhere ([ADR 0098](../decisions/0098-a-first-day-with-heiko.md)).
Connect one on the first page heiko opens, or later under **Models and
accounts → Add a provider**. Connect as many as you like.

| How             | What it takes                                                                        |
| --------------- | ------------------------------------------------------------------------------------ |
| Sign in         | [ChatGPT](chatgpt-sign-in.md) or OpenRouter. Google AI Ultra waits for its approval. |
| An API key      | A key of one of the 45 providers in the list                                         |
| Your own server | Ollama or LM Studio on this computer, or the address of any OpenAI-compatible server |

A plan whose owner does not let other apps use it is not offered: for Claude,
use an Anthropic key or OpenRouter.

## Keys

- A key is tried before it is kept. heiko asks the provider for a few tokens,
  which costs next to nothing, and hangs up as soon as it answers. A key that
  is refused is not saved, and the page says why.
- A kept key is in `model-providers.json` in heiko's configuration folder,
  which only you can read. It never reaches an agent, an app, a plugin's Luau
  or a phone. Keys are typed on the computer that keeps them.
- When heiko's environment holds a key the page knows, such as
  `ANTHROPIC_API_KEY`, the page names the variable and uses it only after
  **Use it**. heiko looks only while that page is open.
- **Remove** on the Models screen forgets a key. Runs that use one of its
  models then stop with an error that says so.

## Models

Models of a provider are named `provider:model`, such as `groq:` followed by
the name Groq gives it, since the same model is sold by many. The list comes
with heiko, from [models.dev](https://models.dev), and holds only models that
can call tools. `python3 scripts/update-model-providers.py` refreshes it.

## Servers of your own

heiko finds Ollama at `http://127.0.0.1:11434` and LM Studio at
`http://127.0.0.1:1234`. For another server, choose **Add** next to **Another
address**, and give it a name and the address that ends in `/v1`. The key is
optional.

An agent needs a large context. Ollama cuts a conversation off at the context
it was started with, without an error: start it with
`OLLAMA_CONTEXT_LENGTH=65536` or more.

## For developers

The catalog is `heiko_ai::providers`, and `heiko_ai::keyed` holds the clients:
chat completions, Messages and Responses. The `heiko-keys` plugin keeps the
keys and fills `heiko.provider`. `heiko_ui_plugin::keys` is what the page and
the plugin say to each other. A test or a demo gives the host a `Computer` of
its own, so it never reads the real environment.
