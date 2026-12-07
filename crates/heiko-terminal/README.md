# heiko-terminal

A terminal for tool output. It emulates a terminal with libghostty-vt and
holds the pure parts of drawing one. heiko uses it so that command output
looks like a real terminal (colors, progress bars, redraws) in the
interface, while the model reads plain text. The crate depends on no other
heiko crate and does no I/O, so it builds on every target libghostty-vt
does, phones and the web included.

## What it provides

| Item                                 | What it is                                                                                  |
| ------------------------------------ | ------------------------------------------------------------------------------------------- |
| `Terminal`                           | The emulator. Feed bytes with `write`; read `text` (plain), `vt` (replayable) or `snapshot` |
| `Options`, `Size`                    | How to create a `Terminal`, and its size in cells (`Size::TOOL` is 120×40)                  |
| `Screen`, `Line`, `TextRun`, `Style` | A styled snapshot of the terminal, as plain data that crosses threads                       |
| `Palette`                            | The colors a view draws in                                                                  |
| `Scroller`, `ScrollTo`               | Which rows a view shows: following the end, or pinned at a row                              |
| `Selection`, `Point`, `text_of`      | Selecting cells and reading their text                                                      |
| `glyph`, `layout`                    | Pure drawing helpers: box and block glyphs as shapes, and a row's runs                      |
| `Error`                              | Why a call failed: libghostty-vt, or a write to a frozen view                               |

`Terminal` wraps libghostty-vt, which is not thread-safe, so it is neither
`Send` nor `Sync`. Create it on the thread that uses it. `Screen` and
`Line` are plain data.

## How it fits

No heiko crate is below it. `heiko-terminal-pty` runs programs under a
Unix pseudo-terminal on top of it, and `heiko-tools-host` runs
`exec_command`'s commands through that. `heiko-ui-kit` draws a terminal
with `TerminalView` and carries the terminal palette in its theme, and
`heiko-ui-remote` draws command cards with the view.

`Scroller` is a two-state machine (`statig`): it follows the end, keeping
its top at the last full page as rows come, or it is pinned at a top row
of its own. Whatever leaves it at the last full page makes it follow
again.

libghostty-vt comes from the Nix flake through pkg-config, never from git
and Zig at build time. Build inside the dev shell (`nix develop`).

## Usage

Feed a terminal output and read it back:

```rust
use heiko_terminal::{Options, Terminal};

let mut terminal = Terminal::new(Options::default())?;
terminal.write(b"\x1b[1;32mok\x1b[0m\r\n")?;
assert_eq!(terminal.text()?.trim_end(), "ok");
```

## Testing

```sh
cargo nextest run --release -p heiko-terminal
```

`tests/terminal.rs` and `tests/drawing.rs` hold Hegel property tests (plain
output round trips through `Terminal::text`, recording keeps every row) and
example tests for redraws, colors, wide characters, scrollback and replay.
`tests/scroll.rs` runs `Scroller` as a Hegel state machine against the
arithmetic it replaced, across growing and shrinking scrollback, resizes,
the wheel, Home, End and jumps.

## Further reading

- [docs/reference/terminal.md](../../docs/reference/terminal.md): the view
  and its pure parts
- [docs/decisions/0010-terminal-rendering.md](../../docs/decisions/0010-terminal-rendering.md)
