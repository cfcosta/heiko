# heiko-compaction

This [Luau plugin](heiko.toml) keeps a session within the model’s context
window. It can shorten repeated or oversized tool results before asking
for a summary. It keeps recent turns intact. On the next compaction it
updates the last summary and carries forward the file lists.

The [hooks](src/plugin.luau) call [the compaction rules](src/compaction.luau).
The host archives removed rows and provides a separate receipt. A session
can read the original messages through Codemode, including after resuming
from an idle compaction.

Models can also propose [typed context edits](../../docs/reference/compaction.md#editing-the-working-context)
with `tools.context`. The runner owns those edits and the readable mirror.

## Tests

```sh
heiko-plugin test plugins/heiko-compaction
cargo nextest run -p heiko --test tests -E 'test(/^compaction::/)'
```

[Rule tests](tests/rules.luau) cover cut points, prompts and file lists.
[Plugin tests](tests/plugin.luau) exercise the hooks and verify that an
archive receipt alone never triggers a summary request. [Loop tests](tests/loop.luau)
use a scripted model. [Host tests](../../crates/heiko-host-app/tests/compaction.rs)
cover repeated compaction, archive access, idle cache reuse and cancellation.
