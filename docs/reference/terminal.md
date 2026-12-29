# Command streaming

Personal work with a checkout can use `exec_command` and `write_stdin`.
The [PTY reader](../../crates/heiko-terminal-pty/src/run.rs) starts one
Unix process group with a 120 × 40 terminal. It streams the bytes in
order and drains trailing output after the parent exits. An idle timeout
prevents a grandchild holding the terminal open from delaying completion.

The [command tool](../../crates/plugins/heiko-tools/src/exec.rs) cleans
escape sequences and decodes split UTF-8 characters across reads.
The UI receives plain text as it arrives and process metadata when the
call returns. [Output limits](tools.md#processes) apply to unread and
returned text. Interactive input, cancellation, and background completion
use the process handle independently of the visible card.
