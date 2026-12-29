# Code Mode artifact retention and inspection

## Inspection

Finished `read` cards report the artifact ID, SHA-256 digest, byte size,
source, and observed source completeness. A failed publication reports its
error. The model and card receive bounded output, not the complete artifact
bytes. Command output is not published as an artifact.

The run inspector lists the run's scoped grants from its serialized `heiko-tools`
state. Live record folding and reloaded record folding use the same serde
state. A preview action names the run, artifact ID, byte offset, and UTF-8 or
base64 encoding. The [host](../../crates/plugins/heiko-tools/src/half.rs)
looks up the ID in that session’s persisted grants, then returns at most
1,024 source bytes. UTF-8 previews end at a codepoint boundary. Base64
previews cover binary bytes. Each inspector entry
keeps only its latest bounded preview. Missing storage, missing bytes, invalid
UTF-8, and unauthorized IDs return an explicit error. A phone can deserialize
the grant state without the filesystem artifact crate.

`source_complete` describes the observed source boundary. For `read`, `true`
means the display reader reached its selected range and continuation boundary;
it does not establish that immutable bytes were published. Only an artifact reference with a persisted grant identifies readable bytes.
`artifact_error` is authoritative when publication fails, including missing
storage or a file changed after display.

## Maintenance API

[`Bytes::prune_with_roots`](../../crates/heiko-artifacts/src/lib.rs)
works on one byte store. The caller must hold a `PublicationLease`
while collecting every retained `Artifact` reference and pruning.
The storage layer cannot tell whether a caller omitted a live grant.
A card or current transcript alone can omit earlier records. There is
no automatic host sweep.

Marking checks each root's ID, size and SHA-256 digest before sweeping
unreferenced, atomically published `.blob` objects. Quota accounting scans remaining published files after a
restart, counting separate object IDs even if their digests match. Private
staging files are not swept because an active writer can own one.

`publish_leased_reader` keeps the publication lock through the following
durable grant record write. A maintenance pass therefore observes either the
recorded grant or no published object from that writer. A cancelled operation
may leave an ungranted published object; a later explicit maintenance pass
can reclaim it.
