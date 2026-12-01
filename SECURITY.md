# Security Policy

## Supported Versions

| Version | Supported |
| ------- | --------- |
| `0.1.x` | Yes       |

## Reporting a Vulnerability

Please **do not** report security vulnerabilities through public GitHub issues.

Instead, report them privately using GitHub Security Advisories:
<https://github.com/cfcosta/heiko/security/advisories/new>

Include as much detail as you can to help reproduce the issue (heiko version,
OS/environment, affected crate or plugin, and minimal reproduction steps).

## Security Boundaries & Notes

- **Credentials:** Sign-in tokens and API keys are stored under
  `$XDG_CONFIG_HOME/heiko` (falling back to `~/.config/heiko`) with
  restrictive directory/file permissions (`0700`/`0600`) and are never
  written to repository trees or logs.
- **Command sandboxing:** Agent shell tools execute inside a `bubblewrap`
  (`bwrap`) sandbox scoped to the run's workspace, and Luau plugins declare
  explicit capability grants (`uses.*`) enforced by the host.
- **Phone pairing:** The desktop host serves paired phones over mutual-trust
  TLS pinned by certificate fingerprint during QR/manual pairing.
- **Android debug preview APK:** The `v0.1.x` Android companion APK is a
  sideloaded debug preview signed with the repository's public
  `debug.keystore` so preview builds upgrade cleanly in place. Do not treat
  debug-signed builds as signed store releases.
