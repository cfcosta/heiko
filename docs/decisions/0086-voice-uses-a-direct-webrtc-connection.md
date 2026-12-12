# 0086 — Voice uses a direct WebRTC connection

- Status — proposed
- Date — 2026-12-12

## Context

A person should be able to talk to a Heiko run and hear its replies using
their ChatGPT subscription, with no OpenAI API key. Heiko's existing
[Sign in with ChatGPT](0011-sign-in-with-chatgpt.md) integration uses the
public Responses API. OpenAI's documented flow excludes audio input and
transcription. [OpenAI integration limits](https://developers.openai.com/siwc/token-sharing-open-source/preview-limitations)

The DeepSeek Harness live voice plugin uses a Codex OAuth grant to open a
direct call to OpenAI's Codex voice service. A browser WebRTC peer sends
and receives audio. DSH handles signaling and the WebSocket control
connection, then hands coding requests to its own active session. The
architecture requires zero running Codex processes. [DSH Live Voice](https://github.com/aa2246740/dsh-livevoice/tree/66a83058cb449ef15608573ca48eddbafb84f57c)

## Decision

- **Make voice an opt-in native plugin, disabled by default.** Add a
  setting and a control beside the composer of an existing run. Start a
  call only after an explicit action. Show connecting, ready, muted,
  disconnected, and error states. Keep the first prototype on desktop.
- **Use a local browser panel for WebRTC.** The panel captures the
  microphone, negotiates an Opus audio track and the event data channel,
  then plays audio from OpenAI. Gate microphone transmission on both
  transport readiness and the service's session-ready event. Close the
  peer and release tracks on hang-up, panel close, plugin disable, or
  connection failure. Use the browser's device and permission APIs.
  [DSH WebRTC peer](https://github.com/aa2246740/dsh-livevoice/blob/66a83058cb449ef15608573ca48eddbafb84f57c/src/client/webrtc.ts)
- **Keep signaling and credentials in the Rust plugin.** Bind the local
  panel to loopback and scope its control access to the current call.
  The host exchanges the SDP offer and answer with the Codex voice
  service and owns the WebSocket control connection. The browser sends
  audio directly to OpenAI and receives no OAuth credentials. An existing
  Codex login is a candidate credential source. Detect missing, expired,
  and rejected credentials separately. Verify which account grants work.
  [DSH signaling](https://github.com/aa2246740/dsh-livevoice/blob/66a83058cb449ef15608573ca48eddbafb84f57c/src/signaling.ts)
  · [DSH control connection](https://github.com/aa2246740/dsh-livevoice/blob/66a83058cb449ef15608573ca48eddbafb84f57c/src/sideband.ts)
- **Bind each call to its starting Heiko run.** Keep partial transcripts
  in memory. For dictation, let the person put a final transcript into
  the editable composer draft. For live delegation, send explicit
  requests through Heiko's normal send, queue, or steer path. Deduplicate
  handoffs within a call and keep tool execution and approvals in Heiko.
  Return the corresponding run result to the voice session. A tab switch
  does not retarget a call. Ending a call leaves submitted work in its run.

## First milestone

Open one direct call from one Heiko run with a signed-in account, receive
one final user transcript, and play one spoken reply. Verify that closing
the panel or losing the connection releases the microphone. Add composer
dictation and live delegation after this media and authentication path
works.

## Consequences

The browser panel uses the same WebRTC primitives as DSH and lets Heiko
defer a native audio and WebRTC stack. The normal run plugin interfaces
provide settings and a composer band for the controls.

The Codex voice endpoint is an internal service. Account entitlement,
usage metering, and OpenAI authorization for the direct third-party route
remain unverified. The opt-in flag controls activation. Public
authorization for Heiko's use would need separate confirmation. [OpenAI sign-in terms](https://openai.com/policies/sign-in-with-chatgpt-terms/)
