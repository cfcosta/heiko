# heiko-terminal-pty

Runs a Unix process group under a fixed-size pseudo-terminal.
Call `Command::spawn` and take an optional `Input` and a `Killer` before
passing the run to `Run::stream`. The callback receives ordered bytes.
The returned exit status completes the stream.

See [command streaming](../../docs/reference/terminal.md) and the
[process tests](tests/run.rs).
