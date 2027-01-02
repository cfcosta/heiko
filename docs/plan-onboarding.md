# Plan: a first day with heiko (ADR 0098)

Each step lands on `main` by itself, with its tests and docs.

1. **Clients.** `heiko-ai`: the provider catalog and its script, the chat
   completions and Messages clients, Responses with a key. Replayed and
   property-tested streams; any split of the bytes gives the same events.
2. **Keys.** The `heiko-keys` plugin: connect, check, keep, remove; keys found
   in the environment; Ollama and LM Studio on this computer; another
   address. Its models in the picker and on the Models page.
3. **Connect a model.** The first page of the setup, on a computer and on a
   phone, and the same page under Models → Add a provider.
4. **Company dashboard.** What an app can read about work (sessions, finished
   work, spend by hour), a chart of who worked when, and the app itself,
   installed with `ceo`.
5. **The question and the plan.** What the person does, `ceo`'s plan as a
   thing to approve, and what approving it starts.
6. **Look at it.** The whole first run in the built app with an empty data
   folder, live with a real model, on a computer and a phone. README.
