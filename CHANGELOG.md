# Changelog

All notable changes to heiko are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.1.0] - Unreleased

Initial public release of heiko on Linux desktop, alongside a sideloaded
Android debug preview companion app.

### Added

- **Desktop Rune workspace (`heiko`):** Parallel coding-agent runs backed by
  isolated Jujutsu (`jj-lib`) workspaces per chat, landing queue with
  conflict resolution, inline diff/code review, pull request drafting,
  embedded `libghostty-vt` terminal output, history, and full-text search.
- **Malleable plugin architecture (`heiko-plugin` CLI & Luau plugins):**
  Full-Elm coroutine/mailbox Luau runtime with symmetric capabilities,
  built-in plugins (including `heiko-ask`, `heiko-compaction`, `heiko-compaction-chain`,
  `heiko-constitution`, `heiko-fast-compaction`, `heiko-github`, `heiko-goal`,
  `heiko-issues`, `heiko-memory`, `heiko-notify`, `heiko-reasoning`,
  `heiko-skills`, `heiko-suggestions`, `heiko-titles`, `heiko-todo`,
  `heiko-tree-compaction`, `heiko-watcher`), user plugin installation/forking,
  and `heiko-plugin check|test|new|install|types`.
- **Sandboxed tools & integrations:** `bubblewrap` (`bwrap`) sandboxing for
  agent shell commands, `direnv` environment consent, MCP server management,
  and TypeSafe System One decider integration (`heiko-decide`).
- **Offline-first sync & Android debug preview (`heiko-phone`):**
  Canonical CBOR v4 wire protocol (`heiko-remote`), causal delta-state CRDTs
  with Eg-walker draft merging and BLAKE3 Merkle reconciliation
  (`heiko-crdt`), QR-code TLS pairing, and sideloaded arm64 Android preview
  APK with launcher icon.
- **Packaging & release automation:** Reproducible Nix flake packages
  (`.#heiko`, `.#heiko-phone-apk`) and GitHub Release workflow with SHA-256
  checksums.
