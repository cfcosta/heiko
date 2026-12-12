use heiko_ui_client::bundle::{
    HEADER,
    MAX_BUNDLE_BYTES,
    Pin,
    Verified,
    bundle_digest,
};

const GOLDEN: &[u8] = include_bytes!("fixtures/client-v1.bundle");
const DIGEST: &str =
    "6e787ae5ca529d898fa28fcf268aa988ae0ad3669a7372fac2e9dff01dd9cf00";

#[test]
fn client_bundle_reader_verifies_the_producer_file_inventory() {
    let mut original = GOLDEN.to_vec();
    let verified = Verified::verify(&original, DIGEST).unwrap();
    assert_eq!(verified.digest(), DIGEST);
    assert_eq!(verified.metadata().package.as_str(), "layout");
    assert_eq!(verified.metadata().entry, "src/client.luau");
    let Pin::Available(tasks) = &verified.pins()["tasks"] else {
        panic!("tasks must be pinned");
    };
    assert_eq!(tasks.provider.as_str(), "provider");
    assert!(tasks.fingerprints_match());
    assert_eq!(u32::from(tasks.queries["list"].limit), 50);
    original.fill(0);
    assert_eq!(
        verified.files().collect::<Vec<_>>(),
        [
            ("assets/logo.txt", &b"Layout logo"[..]),
            ("src/client.luau", &b"return require('one')"[..]),
            ("src/one.luau", &b"return require('two')"[..]),
            ("src/two.luau", &b"return {}"[..]),
        ]
    );
    assert_eq!(
        verified.file("src/one.luau"),
        Some(&b"return require('two')"[..])
    );
    assert_eq!(verified.file("src/plugin.luau"), None);
}

fn fields() -> Vec<Vec<u8>> {
    let mut rest = &GOLDEN[HEADER.len()..];
    let mut fields = Vec::new();
    while !rest.is_empty() {
        let (length, after_length) = rest.split_at(8);
        let size = u64::from_be_bytes(length.try_into().unwrap()) as usize;
        let (field, tail) = after_length.split_at(size);
        fields.push(field.to_vec());
        rest = tail;
    }
    fields
}

fn archive(fields: &[Vec<u8>]) -> Vec<u8> {
    let mut archive = HEADER.to_vec();
    for field in fields {
        archive.extend((field.len() as u64).to_be_bytes());
        archive.extend(field);
    }
    archive
}

fn rejected(bytes: &[u8], why: &str) {
    let error = Verified::verify(bytes, &bundle_digest(bytes)).unwrap_err();
    assert!(error.contains(why), "expected {why:?}, got {error:?}");
}

#[test]
fn client_bundle_reader_rejects_structural_corruption_after_outer_hash_matches()
{
    for keep in 0..GOLDEN.len() {
        let cut = &GOLDEN[..keep];
        assert!(
            Verified::verify(cut, &bundle_digest(cut)).is_err(),
            "truncation to {keep}"
        );
    }
    let oversized = vec![0; MAX_BUNDLE_BYTES + 1];
    assert!(
        Verified::verify(&oversized, DIGEST)
            .unwrap_err()
            .contains("size limit")
    );
    let mut altered = GOLDEN.to_vec();
    *altered.last_mut().unwrap() ^= 1;
    assert!(
        Verified::verify(&altered, DIGEST)
            .unwrap_err()
            .contains("digest does not match")
    );
    rejected(&altered, "file hash does not match");
    let mut wrong_header = GOLDEN.to_vec();
    wrong_header[HEADER.len() - 1] = b'2';
    rejected(&wrong_header, "unsupported client bundle header");
    let mut trailing = GOLDEN.to_vec();
    trailing.push(0);
    rejected(&trailing, "trailing bytes");
    let mut huge_field = GOLDEN.to_vec();
    huge_field[HEADER.len()..HEADER.len() + 8].fill(0xff);
    assert!(
        Verified::verify(&huge_field, &bundle_digest(&huge_field)).is_err()
    );

    let check_fields = |index: usize, value: Vec<u8>, why: &str| {
        let mut changed = fields();
        changed[index] = value;
        rejected(&archive(&changed), why);
    };
    check_fields(2, 9_999_999u64.to_be_bytes().to_vec(), "file count");
    check_fields(
        9,
        b"src/client.luau".to_vec(),
        "duplicate client bundle path",
    );
    for path in [
        "/assets/logo.txt",
        "assets/../logo.txt",
        "assets//logo.txt",
        "src\\one.luau",
        "tests/one.luau",
    ] {
        check_fields(3, path.as_bytes().to_vec(), "invalid client bundle path");
    }
    check_fields(6, b"src/custom.luau".to_vec(), "missing the entry module");
}

#[test]
fn client_bundle_reader_rejects_invalid_metadata_or_pins_even_with_a_fresh_hash()
 {
    let metadata = String::from_utf8(fields()[0].clone()).unwrap();
    let pins = String::from_utf8(fields()[1].clone()).unwrap();
    let check_json = |index: usize, json: String, why: &str| {
        let mut changed = fields();
        changed[index] = json.into_bytes();
        rejected(&archive(&changed), why);
    };
    check_json(
        0,
        metadata.replace("\"api\":1", "\"api\":2"),
        "unsupported client API",
    );
    check_json(
        0,
        metadata.replace("src/client.luau", "../client.luau"),
        "entry path",
    );
    check_json(0, metadata.replace("0.1.0", "0.x.0"), "package or version");
    check_json(
        0,
        metadata.replace("\"tasks\":", "\"heiko\":"),
        "exactly one pin",
    );
    check_json(
        1,
        pins.replace("\"limit\":50", "\"limit\":49"),
        "pin does not match",
    );
    check_json(
        1,
        pins.replace("checklist.tasks", "checklist.other"),
        "pin does not match",
    );
    check_json(1, "{}".to_owned(), "exactly one pin");
    check_json(
        1,
        r#"{"tasks":{"optional_unavailable":"missing"}}"#.to_owned(),
        "pin does not match",
    );
    check_json(
        1,
        format!("{{{0},{0}}}", &pins[1..pins.len() - 1]),
        "duplicate name",
    );
    let mut optional = fields();
    optional[0] = metadata
        .replace("\"optional\":false", "\"optional\":true")
        .into_bytes();
    optional[1] = br#"{"tasks":{"optional_unavailable":"missing"}}"#.to_vec();
    let bundle = archive(&optional);
    assert!(matches!(
        Verified::verify(&bundle, &bundle_digest(&bundle))
            .unwrap()
            .pins()["tasks"],
        Pin::OptionalUnavailable(_)
    ));
}
