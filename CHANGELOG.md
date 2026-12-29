# Changelog

All notable changes to heiko are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.1.0] - Unreleased

### Added

- **Persistent agents.** Give each agent a name, a role and its own
  Inbox, memory, skills and issue tracker. Agents can work in parallel
  and hand off issues. Your personal workspace stays separate.
- **Programs and apps.** Agents can write Luau programs, test changes
  and publish interactive apps to desktop and paired Android phones.
  Timers and granted integrations can deliver reminders and check for
  updates between conversations.
- **Conversations.** Find past conversations by owner, follow active
  work across the team and respond to requests for your input.
- **Model accounts.** Sign in through ChatGPT, OpenRouter or Google.
  Choose a default model and set individual agents’ preferences.
- **Repository work.** Start without a checkout. Use Git or Jujutsu for
  changes, review diffs, and publish a reviewed revision to a pull
  request. Grant GitHub reads, local changes, publication and merge
  separately for each agent.
- **Tools and plugins.** Stream command output from a personal checkout,
  connect MCP servers, or build, test and install a Luau plugin with
  `heiko-plugin`.
- **Distribution.** Nix packages the desktop app and the Android
  preview. See the [installation and pairing guide](README.md#run-heiko).
