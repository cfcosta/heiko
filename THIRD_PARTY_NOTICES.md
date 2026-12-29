# Third-party notices

heiko is under the MIT license ([LICENSE](LICENSE)). It includes work from
the projects below, under their own licenses. Rust dependencies come
with their own license files and are not listed here.

## pi

<https://github.com/earendil-works/pi>. Parts of heiko are ported from
pi, and keep its behaviour, limits and some of its text:

- `heiko-ai`: its message types and events, the Responses stream, retries
  and cost.
- `heiko-agent`: the agent loop, its events, argument validation and the
  strict schema rewrite.
- `heiko-compaction`: the summary compaction, its prompts and format.
- `heiko-tools`: `read`, `write`, `edit`, `ls`, `grep` and `find`,
  with their truncation, paths, file locks and image handling.
- `heiko-codemode` and `heiko-codemode-host`: pi's Codemode
  (`packages/codemode`), rewritten for Luau.
- `heiko-testing`: the scripted model.

MIT License

Copyright (c) 2025 Mario Zechner

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.

## pstack

<https://github.com/cursor/plugins/tree/main/pstack>. The optional skills
in [examples/skills](examples/skills/) include adaptations of pstack’s
coding and review guides for Heiko’s tools.

MIT License

Copyright (c) 2026 Lauren Tan

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.

## humanizer

<https://github.com/blader/humanizer>. [Optional humanizer](examples/skills/humanizer/)
adapts version 2.4.1 of this skill.

MIT License

Copyright (c) 2025 Siqi Chen

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.

## jj

<https://github.com/jj-vcs/jj>. Heiko embeds `jj-lib` 0.47.0, and
`heiko-vcs-host`'s `config` module ports jj-cli 0.46.0's config loading (`cli/src/config.rs`): where the
person's and the system's config files are, the layers the environment
sets, and the order the layers stack in, so heiko follows the person's jj
config as jj does. It copies jj-cli's default values for the settings
heiko reads (`cli/src/config/misc.toml` and `revsets.toml`), and ports
its alias loading. `snapshot_config` ports jj-cli's snapshot options
(`cli/src/cli_util.rs`: auto-tracking, the new-file size limit and the
Git excludes), `revsets` its parsing of revsets from the config, and
`project/push.rs` the private-commit check and signing on push of
`jj git push` (`cli/src/commands/git/push.rs`).

Copyright 2020 The Jujutsu Authors

Licensed under the Apache License, Version 2.0 (the "License");
you may not use this file except in compliance with the License.
You may obtain a copy of the License at

https://www.apache.org/licenses/LICENSE-2.0

Unless required by applicable law or agreed to in writing, software
distributed under the License is distributed on an "AS IS" BASIS,
WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
See the License for the specific language governing permissions and
limitations under the License.

## gpui-mobile

<https://github.com/longbridge/gpui-mobile>.
`crates/heiko-phone/android/app/src/main/java/dev/gpui/mobile/GpuiInputActivity.java`
is adapted from `example/android` at commit `9075e3a` under the Apache-2.0
license option.

Copyright Longbridge Technology Pte. Ltd. and gpui-mobile contributors

Licensed under the Apache License, Version 2.0 (the "License");
you may not use this file except in compliance with the License.
You may obtain a copy of the License at

https://www.apache.org/licenses/LICENSE-2.0

Unless required by applicable law or agreed to in writing, software
distributed under the License is distributed on an "AS IS" BASIS,
WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
See the License for the specific language governing permissions and
limitations under the License.

## Retired fast compaction plugin

The former `heiko-fast-compaction` plugin ported decision logic from
three MIT-licensed projects. The original notices are preserved at
`plugins/heiko-fast-compaction/THIRD_PARTY_NOTICES.md` in revision
`8599b3b71cfe`, before the plugin was retired.

## Fonts

`heiko-ui-kit-rune` builds these fonts into the app. They are under the SIL
Open Font License 1.1, whose text must go with any copy of heiko that
includes them:

- Instrument Sans, Copyright 2022 The Instrument Sans Project Authors
  (<https://github.com/Instrument/instrument-sans>):
  [crates/heiko-ui-kit-rune/assets/fonts/OFL-InstrumentSans.txt](crates/heiko-ui-kit-rune/assets/fonts/OFL-InstrumentSans.txt).
- JetBrains Mono, Copyright 2020 The JetBrains Mono Project Authors
  (<https://github.com/JetBrains/JetBrainsMono>):
  [crates/heiko-ui-kit-rune/assets/fonts/OFL-JetBrainsMono.txt](crates/heiko-ui-kit-rune/assets/fonts/OFL-JetBrainsMono.txt).

## Designs followed, not copied

These shaped how parts of heiko work. No code or text of theirs is in heiko.

- OptChat by Victor Taelin
  (<https://gist.github.com/VictorTaelin/91837951a5ce5b38f341ec1ba1df6449>):
  the tree of summaries in `heiko-tree-compaction`, and the rules the
  compaction and memory prompts follow. Those prompts are heiko's own
  words.
- Codex's unified exec (<https://github.com/openai/codex>): how
  `exec_command` and `write_stdin` behave.
