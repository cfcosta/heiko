use std::{
    fs,
    io::{self, Cursor, Read},
    os::unix::fs::PermissionsExt,
    sync::{Arc, Barrier},
    thread,
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use hegel::{TestCase, generators as gs};
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

use super::{Artifact, Bytes, Encoding, Error, MAX_RANGE_BYTES, Quotas};

fn objects(storage: &tempfile::TempDir) -> Vec<String> {
    fs::read_dir(storage.path().join("objects"))
        .unwrap()
        .filter_map(|entry| {
            let name = entry.unwrap().file_name().into_string().unwrap();
            name.ends_with(".blob").then_some(name)
        })
        .collect()
}

fn storage(quotas: Quotas) -> (tempfile::TempDir, Bytes) {
    let directory = tempfile::tempdir().unwrap();
    let bytes = Bytes::new(directory.path(), quotas).unwrap();
    (directory, bytes)
}

fn published(input: &[u8]) -> (tempfile::TempDir, Bytes, Artifact) {
    let (directory, bytes) = storage(Quotas::default());
    let artifact = bytes
        .publish_reader(Cursor::new(input.to_vec()), &CancellationToken::new())
        .unwrap();
    (directory, bytes, artifact)
}

#[test]
fn utf8_pages_end_on_codepoint_boundaries_and_never_stall() {
    let input = "Aé🦀Z";
    let (_directory, bytes, artifact) = published(input.as_bytes());
    let cancel = CancellationToken::new();
    let first = bytes
        .read_range(&artifact, 0, 2, Encoding::Utf8, &cancel)
        .unwrap();
    assert_eq!(first.data, "A");
    assert_eq!(first.next_offset, Some(1));
    assert!(!first.complete);
    assert!(matches!(
        bytes.read_range(&artifact, 2, 3, Encoding::Utf8, &cancel),
        Err(Error::Utf8Start)
    ));
    assert!(matches!(
        bytes.read_range(&artifact, 1, 1, Encoding::Utf8, &cancel),
        Err(Error::Utf8LimitTooSmall)
    ));
    let second = bytes
        .read_range(&artifact, 1, 5, Encoding::Utf8, &cancel)
        .unwrap();
    assert_eq!(second.data, "é");
    assert_eq!(second.next_offset, Some(3));
    let last = bytes
        .read_range(&artifact, 3, 5, Encoding::Utf8, &cancel)
        .unwrap();
    assert_eq!(last.data, "🦀Z");
    assert!(last.eof);
    assert!(!last.complete);
}

#[test]
fn invalid_bytes_cancellation_and_missing_files_fail_explicitly() {
    let (directory, bytes, artifact) = published(&[b'a', 0xff, b'z']);
    let cancel = CancellationToken::new();
    assert!(matches!(
        bytes.read_range(&artifact, 0, 3, Encoding::Utf8, &cancel),
        Err(Error::InvalidUtf8)
    ));
    let (_truncated_dir, truncated_bytes, truncated) =
        published(&[b'a', 0xf0, 0x9f]);
    assert!(matches!(
        truncated_bytes.read_range(&truncated, 0, 3, Encoding::Utf8, &cancel),
        Err(Error::InvalidUtf8)
    ));
    let stopped = CancellationToken::new();
    stopped.cancel();
    assert!(matches!(
        bytes.read_range(&artifact, 0, 1, Encoding::Base64, &stopped),
        Err(Error::Cancelled)
    ));
    let path = directory
        .path()
        .join("objects")
        .join(format!("{}.blob", artifact.id()));
    fs::remove_file(&path).unwrap();
    assert!(matches!(
        bytes.read_range(&artifact, 0, 1, Encoding::Base64, &cancel),
        Err(Error::MissingArtifact)
    ));
    fs::write(path, [0; 4]).unwrap();
    assert!(matches!(
        bytes.read_range(&artifact, 0, 1, Encoding::Base64, &cancel),
        Err(Error::InvalidArtifact)
    ));
}

#[test]
fn maximum_range_reads_exactly_65536_bytes() {
    let input = vec![0x80; MAX_RANGE_BYTES as usize + 1];
    let (_directory, bytes, artifact) = published(&input);
    let page = bytes
        .read_range(
            &artifact,
            0,
            MAX_RANGE_BYTES,
            Encoding::Base64,
            &CancellationToken::new(),
        )
        .unwrap();
    assert_eq!(
        STANDARD.decode(page.data).unwrap(),
        input[..MAX_RANGE_BYTES as usize]
    );
    assert_eq!(page.next_offset, Some(MAX_RANGE_BYTES as u64));
    assert!(!page.complete);
}

/// Whatever the bytes and the encoding, a limit outside 1 to
/// [`MAX_RANGE_BYTES`] is refused, and so is an offset past the end, the
/// edges of each as often as the rest.
#[hegel::test]
fn limits_and_offsets_outside_the_artifact_are_refused(tc: TestCase) {
    let source: String = tc.draw(gs::text().max_size(64));
    use hegel::generators::Generator as _;
    let encoding = tc.draw(
        gs::sampled_from(vec![Encoding::Base64, Encoding::Utf8])
            .print_as_debug(),
    );
    let (_directory, bytes, artifact) = published(source.as_bytes());
    let size = source.len() as u64;
    let read = |offset: u64, limit: u32| {
        bytes.read_range(
            &artifact,
            offset,
            limit,
            encoding,
            &CancellationToken::new(),
        )
    };
    if tc.draw(gs::booleans()) {
        let limit = tc.draw(hegel::one_of!(
            gs::sampled_from(vec![0, MAX_RANGE_BYTES + 1, u32::MAX]),
            gs::integers::<u32>().min_value(MAX_RANGE_BYTES + 1),
        ));
        let offset = tc.draw(gs::integers::<u64>().max_value(size));
        assert!(matches!(read(offset, limit), Err(Error::InvalidLimit)));
    } else {
        let past = tc.draw(hegel::one_of!(
            gs::sampled_from(vec![1_u64, u64::MAX - size]),
            gs::integers::<u64>().min_value(1).max_value(1 << 40),
        ));
        let limit =
            tc.draw(gs::integers().min_value(1).max_value(MAX_RANGE_BYTES));
        assert!(matches!(
            read(size + past, limit),
            Err(Error::OffsetOutOfRange)
        ));
    }
}

// Inventory: arbitrary bytes/offsets/limits compare with an independent slice
// and base64 oracle; valid Unicode pages concatenate to the source, including
// limits inside a codepoint. Offsets and limits are valid by construction, so
// neither property rejects cases. Small vectors shrink to empty/minimal pages.
// CI uses the workspace hegel.toml ci profile and its deterministic seed;
// no local case override or persistent CI database is needed.
#[hegel::test]
fn base64_ranges_match_independent_slices(tc: TestCase) {
    let input: Vec<u8> = tc.draw(gs::vecs(gs::integers::<u8>()).max_size(256));
    let offset_seed: u16 = tc.draw(gs::integers());
    let offset = usize::from(offset_seed) % (input.len() + 1);
    // Half the time a limit within what is left past the offset, or one
    // byte over it, so pages end short of the end as often as at it.
    let left = (input.len() - offset) as u32;
    let limit: u32 = if tc.draw(gs::booleans()) {
        tc.draw(hegel::one_of!(
            gs::sampled_from(vec![1, left.max(1), left + 1]),
            gs::integers().min_value(1).max_value(left + 1),
        ))
    } else {
        tc.draw(gs::integers().min_value(1).max_value(MAX_RANGE_BYTES))
    };
    let expected_end = (offset + limit as usize).min(input.len());
    let (_directory, bytes, artifact) = published(&input);
    let range = bytes
        .read_range(
            &artifact,
            offset as u64,
            limit,
            Encoding::Base64,
            &CancellationToken::new(),
        )
        .unwrap();
    assert_eq!(
        STANDARD.decode(range.data).unwrap(),
        input[offset..expected_end]
    );
    assert_eq!(range.id, artifact.id());
    assert_eq!(range.offset, offset as u64);
    assert_eq!(range.size_bytes, input.len() as u64);
    assert_eq!(
        range.next_offset,
        (expected_end < input.len()).then_some(expected_end as u64)
    );
    assert_eq!(range.eof, expected_end == input.len());
    assert_eq!(range.complete, offset == 0 && expected_end == input.len());
}

#[hegel::test]
fn unicode_pages_concatenate_without_losing_codepoints(tc: TestCase) {
    let source: String = tc.draw(gs::text().max_size(96));
    let limit: u32 = tc.draw(gs::integers().min_value(4).max_value(25));
    let (_directory, bytes, artifact) = published(source.as_bytes());
    let mut offset = 0;
    let mut joined = String::new();
    loop {
        let page = bytes
            .read_range(
                &artifact,
                offset,
                limit,
                Encoding::Utf8,
                &CancellationToken::new(),
            )
            .unwrap();
        joined.push_str(&page.data);
        if page.eof {
            assert_eq!(page.next_offset, None);
            break;
        }
        let next = page.next_offset.unwrap();
        assert!(next > offset);
        offset = next;
    }
    assert_eq!(joined, source);
}

struct ChunkedReader {
    bytes: Cursor<Vec<u8>>,
    splits: Vec<u16>,
    next_split: usize,
}

impl Read for ChunkedReader {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        let split =
            self.splits[self.next_split % self.splits.len()] as usize + 1;
        self.next_split += 1;
        let count = output.len().min(split);
        self.bytes.read(&mut output[..count])
    }
}

// Property inventory: bounded raw bytes plus UTF-8 bytes survive publication
// and private read exactly; an independent one-shot SHA-256 is the digest
// oracle, while input length is the size oracle. Chunk boundaries also probe
// streaming reads that split multibyte Unicode sequences.
// Generator plan: generate all inputs valid by construction (0..4096 bytes,
// 0..64 Unicode characters, 1..12 split widths); small vectors and widths
// shrink toward an empty/one-chunk counterexample, with no rejected cases.
// CI: the workspace hegel.toml selects Hegel's deterministic ci profile,
// disables its example database, and suppresses TooSlow. No per-test count.
#[hegel::test]
fn bounded_bytes_round_trip(tc: TestCase) {
    let mut input: Vec<u8> =
        tc.draw(gs::vecs(gs::integers::<u8>()).max_size(4096));
    let unicode: String = tc.draw(gs::text().max_size(64));
    let splits: Vec<u16> = tc.draw(
        gs::vecs(gs::integers::<u16>().max_value(11))
            .min_size(1)
            .max_size(8),
    );
    input.extend_from_slice(unicode.as_bytes());

    let (_directory, bytes) = storage(Quotas {
        max_artifact_bytes: 8192,
        total_bytes: 8192,
    });
    let reader = ChunkedReader {
        bytes: Cursor::new(input.clone()),
        splits,
        next_split: 0,
    };
    let artifact = bytes
        .publish_reader(reader, &CancellationToken::new())
        .unwrap();
    let mut actual = Vec::new();
    bytes
        .open_object(&artifact)
        .unwrap()
        .read_to_end(&mut actual)
        .unwrap();

    assert_eq!(actual, input);
    assert_eq!(artifact.size_bytes(), input.len() as u64);
    let expected_digest: String = Sha256::digest(&input)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(artifact.digest(), expected_digest);
    assert_eq!(artifact.id().len(), 36);
}

#[test]
fn failed_and_cancelled_streams_leave_no_object() {
    struct FailingReader(bool);
    impl Read for FailingReader {
        fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
            if self.0 {
                Err(io::Error::other("reader failed"))
            } else {
                self.0 = true;
                output[0] = b'a';
                Ok(1)
            }
        }
    }

    let (directory, bytes) = storage(Quotas {
        max_artifact_bytes: 2,
        total_bytes: 10,
    });
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    assert!(matches!(
        bytes.publish_reader(Cursor::new(b"a"), &cancelled),
        Err(Error::Cancelled)
    ));
    assert!(matches!(
        bytes.publish_reader(FailingReader(false), &CancellationToken::new()),
        Err(Error::Io(_))
    ));
    assert!(matches!(
        bytes.publish_reader(Cursor::new(b"abc"), &CancellationToken::new()),
        Err(Error::ArtifactTooLarge)
    ));
    assert!(objects(&directory).is_empty());
    assert_eq!(
        fs::read_dir(directory.path().join("objects"))
            .unwrap()
            .count(),
        0
    );
}

#[test]
fn cancellation_after_a_read_prevents_publication() {
    struct CancellingReader(CancellationToken);
    impl Read for CancellingReader {
        fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
            output[0] = 1;
            self.0.cancel();
            Ok(1)
        }
    }
    let (directory, bytes) = storage(Quotas::default());
    let cancellation = CancellationToken::new();
    assert!(matches!(
        bytes.publish_reader(
            CancellingReader(cancellation.clone()),
            &cancellation
        ),
        Err(Error::Cancelled)
    ));
    assert!(objects(&directory).is_empty());
}

#[test]
fn total_quota_counts_published_bytes_after_restart() {
    let (directory, bytes) = storage(Quotas {
        max_artifact_bytes: 6,
        total_bytes: 10,
    });
    let first = bytes
        .publish_reader(Cursor::new(b"123456"), &CancellationToken::new())
        .unwrap();
    let reopened = Bytes::new(
        directory.path(),
        Quotas {
            max_artifact_bytes: 6,
            total_bytes: 10,
        },
    )
    .unwrap();
    assert_eq!(
        reopened
            .open_object(&first)
            .unwrap()
            .metadata()
            .unwrap()
            .len(),
        6
    );
    assert!(matches!(
        reopened
            .publish_reader(Cursor::new(b"12345"), &CancellationToken::new()),
        Err(Error::TotalQuotaExceeded)
    ));
    assert_eq!(objects(&directory).len(), 1);
    let second = reopened
        .publish_reader(Cursor::new(b"1234"), &CancellationToken::new())
        .unwrap();
    assert_ne!(first.id(), second.id());
    assert_eq!(objects(&directory).len(), 2);
}

#[test]
fn concurrent_handles_do_not_over_admit() {
    let (directory, first) = storage(Quotas {
        max_artifact_bytes: 6,
        total_bytes: 10,
    });
    let second = Bytes::new(
        directory.path(),
        Quotas {
            max_artifact_bytes: 6,
            total_bytes: 10,
        },
    )
    .unwrap();
    let barrier = Arc::new(Barrier::new(3));
    let workers = [first, second].map(|bytes| {
        let barrier = barrier.clone();
        thread::spawn(move || {
            barrier.wait();
            bytes.publish_reader(
                Cursor::new(b"123456"),
                &CancellationToken::new(),
            )
        })
    });
    barrier.wait();
    let results = workers.map(|worker| worker.join().unwrap());
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|result| matches!(result, Err(Error::TotalQuotaExceeded)))
            .count(),
        1
    );
    assert_eq!(objects(&directory).len(), 1);
}

#[test]
fn published_files_are_private_and_read_only() {
    let (directory, bytes) = storage(Quotas::default());
    let artifact = bytes
        .publish_reader(Cursor::new(b"private"), &CancellationToken::new())
        .unwrap();
    let path = directory
        .path()
        .join("objects")
        .join(format!("{}.blob", artifact.id()));
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o400
    );
    assert_eq!(
        fs::metadata(directory.path().join("objects"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
}

/// The rule metadata is read by: an ID in a UUID's canonical form,
/// lowercase and hyphenated, of version 7 and the standard variant
/// (`8`, `9`, `a` or `b` first in its fourth group); a digest of 64
/// lowercase hex digits.
fn readable(id: &str, digest: &str) -> bool {
    let hex = |byte: u8| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte);
    let id_ok = id.len() == 36
        && id.bytes().enumerate().all(|(at, byte)| match at {
            8 | 13 | 18 | 23 => byte == b'-',
            14 => byte == b'7',
            19 => b"89ab".contains(&byte),
            _ => hex(byte),
        });
    id_ok && digest.len() == 64 && digest.bytes().all(hex)
}

/// An ID as a caller might hand one: any UUID version and variant, in
/// every form `Uuid::parse_str` takes, one character changed, or a path.
fn drawn_id(tc: &TestCase) -> String {
    let mut raw: [u8; 16] = tc.draw(gs::arrays(gs::integers::<u8>()));
    let version: u8 = tc.draw(hegel::one_of!(
        gs::just(7_u8),
        gs::integers::<u8>().max_value(15)
    ));
    raw[6] = (raw[6] & 0x0f) | (version << 4);
    let uuid = uuid::Uuid::from_bytes(raw);
    let hyphenated = uuid.hyphenated().to_string();
    match tc.draw(gs::integers::<u8>().max_value(7)) {
        0 | 1 => hyphenated,
        2 => uuid.simple().to_string(),
        3 => uuid.urn().to_string(),
        4 => uuid.braced().to_string(),
        5 => hyphenated.to_uppercase(),
        6 => {
            let at = tc.draw(gs::integers::<usize>().max_value(35));
            let with: char = tc.draw(gs::sampled_from(vec![
                '0', '7', 'a', 'f', 'g', 'A', 'F', '-', '/', '.', ' ',
            ]));
            let mut chars: Vec<char> = hyphenated.chars().collect();
            chars[at] = with;
            chars.into_iter().collect()
        }
        _ => tc.draw(hegel::one_of!(
            gs::sampled_from(vec![
                "../victim".to_owned(),
                "/etc/passwd".to_owned(),
                format!("../{hyphenated}"),
                format!("{hyphenated}/.."),
                format!("{hyphenated}.blob"),
                String::new(),
            ]),
            gs::text().max_size(40)
        )),
    }
}

/// A digest: lowercase hex digits, 63 to 65 of them or any count; 64
/// with one changed to an upper-case digit, `g`, or a path's character;
/// or a path.
fn drawn_digest(tc: &TestCase) -> String {
    let lower = "0123456789abcdef".chars().collect::<Vec<_>>();
    let hex = |length: usize| -> Vec<char> {
        (0..length)
            .map(|_| tc.draw(gs::sampled_from(lower.clone())))
            .collect()
    };
    match tc.draw(gs::integers::<u8>().max_value(3)) {
        0 => tc.draw(gs::sampled_from(vec![
            "../bad".to_owned(),
            format!("../{}", "a".repeat(61)),
            format!("/{}", "a".repeat(63)),
            String::new(),
        ])),
        1 => hex(tc.draw(gs::sampled_from(vec![63_usize, 64, 65])))
            .into_iter()
            .collect(),
        2 => hex(tc.draw(gs::integers::<usize>().max_value(80)))
            .into_iter()
            .collect(),
        _ => {
            let mut digest = hex(64);
            let at = tc.draw(gs::integers::<usize>().max_value(63));
            digest[at] = tc.draw(gs::sampled_from(vec![
                'A', 'F', 'g', 'G', '/', '.', ' ', '-',
            ]));
            digest.into_iter().collect()
        }
    }
}

/// Metadata reads back exactly when its ID and digest keep the rule, the
/// same through JSON both ways; any other is refused as invalid metadata,
/// not for some other field.
#[hegel::test]
fn metadata_reads_back_only_with_a_canonical_v7_id_and_a_lowercase_digest(
    tc: TestCase,
) {
    // Half the time each field is one a publication makes, so the other
    // alone decides.
    let id = if tc.draw(gs::booleans()) {
        let raw: [u8; 10] = tc.draw(gs::arrays(gs::integers::<u8>()));
        let millis = tc.draw(gs::integers::<u64>().max_value((1 << 48) - 1));
        uuid::Builder::from_unix_timestamp_millis(millis, &raw)
            .into_uuid()
            .hyphenated()
            .to_string()
    } else {
        drawn_id(&tc)
    };
    let digest = if tc.draw(gs::booleans()) {
        let bytes: Vec<u8> =
            tc.draw(gs::vecs(gs::integers::<u8>()).max_size(8));
        Sha256::digest(bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    } else {
        drawn_digest(&tc)
    };
    let size_bytes: u64 = tc.draw(gs::integers());
    let value = serde_json::json!({
        "id": id,
        "digest": digest,
        "size_bytes": size_bytes,
    });
    match serde_json::from_value::<Artifact>(value.clone()) {
        Ok(artifact) => {
            assert!(readable(&id, &digest), "read {id:?} {digest:?}");
            assert_eq!(artifact.id(), id);
            assert_eq!(artifact.digest(), digest);
            assert_eq!(artifact.size_bytes(), size_bytes);
            assert_eq!(serde_json::to_value(&artifact).unwrap(), value);
        }
        Err(why) => {
            assert!(!readable(&id, &digest), "refused {id:?} {digest:?}");
            assert_eq!(why.to_string(), Error::InvalidArtifact.to_string());
        }
    }
}

/// Published metadata reads back; a path, another form of the same UUID,
/// an upper-case or a short digest is refused, and the stored bytes stay.
#[test]
fn published_metadata_reads_back_and_a_path_in_it_does_not() {
    let (directory, bytes) = storage(Quotas::default());
    let artifact = bytes
        .publish_reader(Cursor::new(b"a"), &CancellationToken::new())
        .unwrap();
    let value = serde_json::to_value(&artifact).unwrap();
    assert_eq!(
        serde_json::from_value::<Artifact>(value.clone()).unwrap(),
        artifact
    );
    let uuid = uuid::Uuid::parse_str(artifact.id()).unwrap();
    let mut refused = vec![
        ("id", "../victim".to_owned()),
        ("id", artifact.id().to_uppercase()),
        ("id", uuid.simple().to_string()),
        ("id", uuid.urn().to_string()),
        ("id", uuid.braced().to_string()),
        ("digest", artifact.digest().to_uppercase()),
        ("digest", "../bad".to_owned()),
    ];
    refused.push(("digest", artifact.digest()[1..].to_owned()));
    // Version 7 still, but not the standard variant.
    let mut other_variant = artifact.id().to_owned();
    other_variant.replace_range(19..20, "c");
    refused.push(("id", other_variant));
    for (field, text) in refused {
        let mut changed = value.clone();
        changed[field] = serde_json::json!(text);
        assert!(
            matches!(
                serde_json::from_value::<Artifact>(changed),
                Err(why) if why.to_string() == Error::InvalidArtifact.to_string()
            ),
            "{field} {text:?}"
        );
    }
    assert_eq!(objects(&directory).len(), 1);
}

#[test]
fn prune_preserves_roots_reclaims_orphans_and_recomputes_quota_after_restart() {
    let (directory, bytes) = storage(Quotas {
        max_artifact_bytes: 6,
        total_bytes: 10,
    });
    let retained = bytes
        .publish_reader(Cursor::new(b"parent"), &CancellationToken::new())
        .unwrap();
    let orphan = bytes
        .publish_reader(Cursor::new(b"lost"), &CancellationToken::new())
        .unwrap();
    let lease = bytes.lock_publication().unwrap();
    let report = bytes.prune_with_roots([retained.clone()], &lease).unwrap();
    drop(lease);
    assert_eq!(report.removed_objects, 1);
    assert_eq!(report.reclaimed_bytes, 4);
    let reopened = Bytes::new(
        directory.path(),
        Quotas {
            max_artifact_bytes: 6,
            total_bytes: 10,
        },
    )
    .unwrap();
    assert_eq!(
        reopened
            .read_range(
                &retained,
                0,
                6,
                Encoding::Utf8,
                &CancellationToken::new()
            )
            .unwrap()
            .data,
        "parent"
    );
    assert!(matches!(
        reopened.read_range(
            &orphan,
            0,
            1,
            Encoding::Base64,
            &CancellationToken::new()
        ),
        Err(Error::MissingArtifact)
    ));
    assert!(
        reopened
            .publish_reader(Cursor::new(b"next"), &CancellationToken::new())
            .is_ok()
    );
}

#[test]
fn invalid_root_aborts_before_sweeping_any_object() {
    let (directory, bytes, retained) = published(b"root");
    let orphan = bytes
        .publish_reader(Cursor::new(b"orphan"), &CancellationToken::new())
        .unwrap();
    let mut corrupt = serde_json::to_value(&retained).unwrap();
    corrupt["digest"] = serde_json::json!(
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
    );
    let corrupt: Artifact = serde_json::from_value(corrupt).unwrap();
    let lease = bytes.lock_publication().unwrap();
    assert!(matches!(
        bytes.prune_with_roots([corrupt], &lease),
        Err(Error::InvalidRoot)
    ));
    drop(lease);
    assert_eq!(objects(&directory).len(), 2);
    assert!(
        bytes
            .read_range(
                &orphan,
                0,
                1,
                Encoding::Base64,
                &CancellationToken::new()
            )
            .is_ok()
    );
}

/// Whether another open file description could take the publication
/// lock now, without waiting: what a prune in another process would
/// find.
fn lock_is_free(directory: &tempfile::TempDir) -> bool {
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(directory.path().join(".publish.lock"))
        .unwrap();
    match file.try_lock() {
        Ok(()) => {
            let _ = file.unlock();
            true
        }
        Err(std::fs::TryLockError::WouldBlock) => false,
        Err(std::fs::TryLockError::Error(error)) => {
            panic!("unexpected try_lock error: {error}")
        }
    }
}

#[test]
fn publish_cancels_while_waiting_for_publication_lock() {
    let (_directory, bytes) = storage(Quotas::default());
    let _held = bytes.lock_publication().unwrap();
    let cancel = CancellationToken::new();
    let trigger = cancel.clone();
    let handle = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(20));
        trigger.cancel();
    });
    let err = bytes
        .publish_reader(Cursor::new(b"blocked"), &cancel)
        .unwrap_err();
    handle.join().unwrap();
    assert!(
        matches!(err, Error::Cancelled),
        "expected Cancelled, got {err:?}"
    );
}

/// A publication's lease holds the lock a prune takes until the grant
/// is written and the lease dropped, so a prune that follows sees the
/// grant; the prune's own lease holds the same lock while it sweeps.
#[test]
fn publication_lease_serializes_grant_before_prune_inventory() {
    let (directory, bytes) = storage(Quotas::default());
    assert!(lock_is_free(&directory));
    let (artifact, lease) = bytes
        .publish_leased_reader(
            Cursor::new(b"pending grant"),
            &CancellationToken::new(),
        )
        .unwrap();
    assert!(!lock_is_free(&directory), "held while the grant is written");
    let grants = vec![artifact.clone()]; // simulated durable grant
    drop(lease);
    assert!(lock_is_free(&directory));

    let maintenance = bytes.lock_publication().unwrap();
    assert!(!lock_is_free(&directory), "held while the prune sweeps");
    let report = bytes.prune_with_roots(grants, &maintenance).unwrap();
    assert_eq!(report.removed_objects, 0);
    drop(maintenance);
    assert!(lock_is_free(&directory));
    assert_eq!(
        bytes
            .read_range(
                &artifact,
                0,
                1024,
                Encoding::Utf8,
                &CancellationToken::new()
            )
            .unwrap()
            .data,
        "pending grant"
    );
}

/// What a test does to a store: publish bytes, prune keeping some of
/// what is live as roots (and perhaps one already gone), or open the
/// directory again as a new handle.
#[derive(Debug, Clone)]
enum Op {
    Publish(u8, usize),
    Prune(Vec<usize>, bool),
    Reopen,
}

hegel::pretty_print_as_debug!(Op);

#[hegel::composite]
fn op(tc: &TestCase) -> Op {
    match tc.draw(gs::integers::<u8>().max_value(3)) {
        0 | 1 => Op::Publish(
            tc.draw(gs::integers::<u8>()),
            tc.draw(gs::integers::<usize>().max_value(14)),
        ),
        2 => Op::Prune(
            tc.draw(gs::vecs(gs::integers::<usize>().max_value(7)).max_size(5)),
            tc.draw(gs::booleans()),
        ),
        _ => Op::Reopen,
    }
}

/// A prune keeps exactly its roots and what was published after it;
/// what it removes is what it reports, byte for byte; and the total
/// quota admits a publication exactly when it fits beside what is
/// live. A prune given a root that is gone already fails and removes
/// nothing. Every live artifact reads back whole, across reopening.
#[hegel::test(test_cases = 100)]
fn an_artifact_prune_keeps_the_roots_and_what_came_after(tc: TestCase) {
    let quotas = Quotas {
        max_artifact_bytes: 12,
        total_bytes: 30,
    };
    let ops: Vec<Op> = tc.draw(gs::vecs(op()).max_size(14));
    let (directory, mut bytes) = storage(quotas);
    let never = CancellationToken::new();
    let mut live: Vec<(Artifact, Vec<u8>)> = Vec::new();
    let mut gone: Vec<Artifact> = Vec::new();
    for op in ops {
        match op {
            Op::Publish(byte, size) => {
                let input = vec![byte; size];
                let held: u64 = live.iter().map(|(a, _)| a.size_bytes()).sum();
                let published =
                    bytes.publish_reader(Cursor::new(input.clone()), &never);
                if size as u64 > quotas.max_artifact_bytes {
                    assert!(matches!(published, Err(Error::ArtifactTooLarge)));
                } else if held + size as u64 > quotas.total_bytes {
                    assert!(
                        matches!(published, Err(Error::TotalQuotaExceeded)),
                        "{size} beside {held}: {published:?}"
                    );
                } else {
                    let artifact = published.unwrap();
                    assert_eq!(artifact.size_bytes(), size as u64);
                    live.push((artifact, input));
                }
            }
            Op::Prune(picks, with_gone) => {
                let mut roots: Vec<Artifact> = picks
                    .iter()
                    .filter_map(|at| live.get(*at).map(|(a, _)| a.clone()))
                    .collect();
                let dead = gone.first().filter(|_| with_gone).cloned();
                roots.extend(dead.clone());
                let lease = bytes.lock_publication().unwrap();
                let report = bytes.prune_with_roots(roots.clone(), &lease);
                drop(lease);
                if dead.is_some() {
                    assert!(matches!(report, Err(Error::InvalidRoot)));
                } else {
                    let (kept, removed): (Vec<_>, Vec<_>) =
                        live.drain(..).partition(|(artifact, _)| {
                            roots.iter().any(|root| root.id() == artifact.id())
                        });
                    let report = report.unwrap();
                    assert_eq!(report.removed_objects, removed.len() as u64);
                    assert_eq!(
                        report.reclaimed_bytes,
                        removed
                            .iter()
                            .map(|(a, _)| a.size_bytes())
                            .sum::<u64>()
                    );
                    gone.extend(removed.into_iter().map(|(a, _)| a));
                    live = kept;
                }
            }
            Op::Reopen => {
                bytes = Bytes::new(directory.path(), quotas).unwrap();
            }
        }
        let mut on_disk = objects(&directory);
        on_disk.sort();
        let mut want: Vec<String> = live
            .iter()
            .map(|(artifact, _)| format!("{}.blob", artifact.id()))
            .collect();
        want.sort();
        assert_eq!(on_disk, want);
        for (artifact, input) in &live {
            let range = bytes
                .read_range(
                    artifact,
                    0,
                    MAX_RANGE_BYTES,
                    Encoding::Base64,
                    &never,
                )
                .unwrap();
            assert_eq!(range.data, STANDARD.encode(input));
            assert!(range.complete);
        }
        for artifact in &gone {
            assert!(matches!(
                bytes.read_range(artifact, 0, 1, Encoding::Base64, &never),
                Err(Error::MissingArtifact)
            ));
        }
    }
}

#[test]
fn handle_and_read_bytes_verify_size_and_digest() {
    let (directory, bytes) = storage(Quotas::default());
    let cancel = CancellationToken::new();
    let payload = b"symbolic artifact payload \xf0\x9f\xa6\x80";
    let artifact = bytes.publish_bytes(payload, &cancel).unwrap();

    let handle = artifact.handle();
    assert_eq!(handle, format!("art:{}", artifact.id()));
    assert_eq!(super::strip_handle(&handle), artifact.id());
    assert_eq!(super::strip_handle(artifact.id()), artifact.id());

    let read = bytes
        .read_bytes(&artifact, payload.len() as u64, &cancel)
        .unwrap();
    assert_eq!(read, payload);

    assert!(matches!(
        bytes.read_bytes(&artifact, payload.len() as u64 - 1, &cancel),
        Err(Error::ArtifactTooLarge)
    ));

    // Corrupting the blob on disk with same length must fail closed on digest.
    let path = directory
        .path()
        .join("objects")
        .join(format!("{}.blob", artifact.id()));
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let mut bad = payload.to_vec();
    bad[0] ^= 0xff;
    fs::write(&path, &bad).unwrap();
    assert!(matches!(
        bytes.read_bytes(&artifact, payload.len() as u64, &cancel),
        Err(Error::InvalidArtifact)
    ));
}
