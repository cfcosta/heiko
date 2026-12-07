# heiko-terminal-pty

Runs a program under a Unix pseudo-terminal and streams what it writes,
through [heiko-terminal](../heiko-terminal/README.md). The program gets a
real terminal of a fixed size, so it prints colors and progress bars; a
recording `heiko_terminal::Terminal` on a thread of its own turns its
output into plain text for the model and a replay for the interface.

This is the Unix-only half of the terminal (`rustix` pseudo-terminals,
`libc` signals, tokio processes), kept apart so heiko-terminal and the
interface crates build on every target.

## What it provides

| Item                                 | What it is                                                                                       |
| ------------------------------------ | ------------------------------------------------------------------------------------------------ |
| `Command`                            | A builder that runs a program under a pseudo-terminal (`interactive` puts stdin on it)           |
| `Run`, `Event`, `Finished`, `Replay` | A running command, its ordered events (`Output`, `Text`, `Screen`, `Exit`) and how it ended      |
| `Killer`, `Input`                    | Kill a run's whole process group, or write to an interactive command's terminal, from any thread |
| `DEFAULT_*`                          | The idle wait after exit, the preview interval and the replay cap                                |

## How it fits

It depends on heiko-terminal alone. `heiko-tools-host` runs
`exec_command`'s commands through `Command` (interactive ones too, for
`write_stdin`).

The terminal thread's bookkeeping is sans-IO and tested apart from real
processes: `Preview` is a `statig` machine (`current` / `stale`) that says
when an `Event::Screen` goes out (after output, at most once per
interval, never with nothing new), and `Capture` keeps the raw output for
`Replay::Stream` while it fits the cap.

## Usage

```rust
use heiko_terminal::Size;
use heiko_terminal_pty::{Command, Event};

let mut run = Command::new("ls")
    .arg("-la")
    .arg("--color=always")
    .size(Size::TOOL)
    .spawn()?;
let mut text = String::new();
while let Some(event) = run.next().await {
    match event {
        Event::Text(rows) => text.push_str(&rows),
        Event::Exit(Ok(finished)) => text.push_str(&finished.text),
        Event::Exit(Err(error)) => eprintln!("{error}"),
        Event::Output(_) | Event::Screen(_) => {}
    }
}
```

`Command::spawn` needs a tokio runtime with I/O enabled. Each
`Event::Output` holds the exact bytes the program wrote; write them to a
terminal view to show the run live.

## Testing

```sh
cargo nextest run --release -p heiko-terminal-pty
```

`tests/run.rs` runs real processes under a pseudo-terminal. `src/stream.rs`
holds Hegel state-machine tests of `Preview` against the flags it replaced
and properties of `Capture`, with example tests for their edges.
