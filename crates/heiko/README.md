# heiko

heiko on the computer: the desktop app. It opens `heiko-ui-rune`'s interface
over `heiko-ui-state`, starts `heiko-ui`'s host behind it, and links every
plugin's host half. With a ChatGPT sign-in that allows plan use, it runs a
real coding agent in the repositories cloned from GitHub. Without one, it opens
onboarding to sign in.

## What it provides

| Item          | What it is                                                                 |
| ------------- | -------------------------------------------------------------------------- |
| `heiko` (bin) | The app: parses its flags, starts a `Host` when signed in, opens a window  |
| `plugins`     | Every plugin `heiko-plugins` lists, each with its host half, as a Registry |
| `install`     | Installs `plugins` as the process's, once, before anything starts a host   |

The binary's flags:

| Flag              | What it does                                                        |
| ----------------- | ------------------------------------------------------------------- |
| `-h`, `--help`    | Prints usage and exits                                              |
| `-V`, `--version` | Prints the `heiko` version and exits                                |
| `--model <id>`    | The model; `gpt-6.2-sol` by default                                 |
| `--prompt <text>` | Starts a run with this task right away                              |
| `--demo`          | Replays the scripted session instead of running agents              |
| `--finished`      | Opens the demo already done                                         |
| `--open <screen>` | A demo screen from `heiko_demo::SCREENS`, or `page:<plugin>/<page>` |
| `--phone`         | The phone layout in a 390×844 frame                                 |
| `--frame <w>x<h>` | Lays out at exactly that size, to compare with the designs          |
| `--steps <n>`     | Stops the demo script after its first `n` updates                   |
| `--stress <n>`    | Opens the demo with `n` synthetic runs for UI performance profiling |
| `--reduce-motion` | No looping motion, and transitions as plain fades                   |

With a sign-in, `--open` takes only a plugin's page, such as
`page:heiko-mcp/servers?repo=` for the MCP servers outside a repository.
`HEIKO_REDUCE_MOTION=1` asks for reduced motion too (`0` asks for all of it),
then `"reduce_motion": true` in `interface.json`, then the desktop's
`enable-animations` setting.

## How it fits

It is the top of the stack and nothing depends on it. It builds on
`heiko-ui` (the host), `heiko-ui-state` (toolkit-free state), `heiko-ui-rune`
(the Rune interface), `heiko-plugins` (built-in UI halves), `heiko-ui-plugin`
(the registry), and Rune, and attaches every plugin's host half
(`heiko-*-host` crates and `host` features, including Luau) so neither
`heiko-ui` nor `heiko-ui-state` nor `heiko-ui-rune` depends on concrete
plugin crates (ADR 0030).

The phone build is a separate crate, `heiko-phone`. It brings its own
platform, so the desktop windowing dependency is left out on Android.

## Usage

Run from the repository's root:

```sh
cargo run --release -p heiko                        # sign in, then run agents
cargo run --release -p heiko -- --demo              # the scripted session
cargo run --release -p heiko -- --demo --open plugins
cargo run --release -p heiko -- --demo --phone      # the phone layout
nix run                                           # the packaged app
```

The nix package wraps the binary with Rune's graphics libraries on its library path
and `git` and `bwrap` (`bubblewrap`) on its `PATH`, since jj-lib's push runs
`git` (ADR 0023) and agent shell commands run in a `bwrap` sandbox. Under
plain `cargo run`, both must be on `PATH`.

## Testing

The crate's own tests cover CLI parsing and plugin wiring; the host and
interface suites live in `heiko-ui`, `heiko-ui-state`, and `heiko-ui-rune`:

```sh
cargo nextest run --release -p heiko -p heiko-ui -p heiko-ui-state -p heiko-ui-rune
```

## Further reading

- [crates/heiko-ui/README.md](../heiko-ui/README.md)
- [docs/decisions/0023-main-pushes-with-git-chat-prs-replay-onto-origin.md](../../docs/decisions/0023-main-pushes-with-git-chat-prs-replay-onto-origin.md)
- [docs/decisions/0030-host-halves-are-crates.md](../../docs/decisions/0030-host-halves-are-crates.md)
