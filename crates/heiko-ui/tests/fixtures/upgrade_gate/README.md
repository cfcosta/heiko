# Upgrade Gate (#414) Frozen Fixtures

Anonymized pre-migration fixtures consumed by `crates/heiko-ui/tests/client_upgrade_gate.rs`:

- `legacy_outbox_v1.hex`: canonical CBOR v1 `outbox.cbor` recorded prior to the
  client-services outbox extension (`replica = 09..09`, `target_host = 05..05`,
  `last = 41`, one unsent legacy delivery `41` with payload `"legacy"`).
- `legacy_manifest.json`: anonymized pre-migration paired workspace parameters
  (paired host, project, run, active shared editor draft, disabled built-in
  override, and legacy collaborative field draft).
