//! The immutable archive shared by the host packer and the device cache.

use std::{collections::BTreeMap, ops::Range, sync::Arc};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    ApiVersion,
    PackageId,
    contract::{Service, ServiceContract, unique_names},
    imports::{ServiceImport, valid_alias},
    resolve::{PublicPin, Unavailable},
};

pub const HEADER: &[u8] = b"heiko-client-bundle\0v1";
pub const MAX_BUNDLE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Metadata {
    pub package: PackageId,
    pub version: String,
    pub api: ApiVersion,
    pub entry: String,
    #[serde(deserialize_with = "unique_names")]
    pub imports: BTreeMap<String, ServiceImport>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pin {
    Available(Box<PublicPin>),
    OptionalUnavailable(Unavailable),
}

#[derive(Deserialize)]
#[serde(transparent)]
struct Pins(#[serde(deserialize_with = "unique_names")] BTreeMap<String, Pin>);

/// A digest-checked snapshot. File readers always use the bytes checked by
/// `verify` even if the file the caller obtained them from changes later.
#[derive(Debug, Clone)]
pub struct Verified {
    digest: String,
    metadata: Metadata,
    pins: BTreeMap<String, Pin>,
    bytes: Arc<[u8]>,
    files: BTreeMap<String, Range<usize>>,
}

impl Verified {
    pub fn verify(bytes: &[u8], expected: &str) -> Result<Self, String> {
        Self::verify_inner(bytes, expected, true)
    }

    /// Verifies the outer SHA-256 digest and archive structure (header,
    /// manifest, pins, paths, UTF-8 modules, and 32-byte member hash fields)
    /// without re-hashing each member's content bytes.
    pub fn verify_outer_only(
        bytes: &[u8],
        expected: &str,
    ) -> Result<Self, String> {
        Self::verify_inner(bytes, expected, false)
    }

    fn verify_inner(
        bytes: &[u8],
        expected: &str,
        verify_member_hashes: bool,
    ) -> Result<Self, String> {
        if bytes.len() > MAX_BUNDLE_BYTES {
            return Err("client bundle exceeds its size limit".into());
        }
        if bundle_digest(bytes) != expected {
            return Err("client bundle digest does not match".into());
        }
        let body = bytes
            .strip_prefix(HEADER)
            .ok_or("unsupported client bundle header")?;
        let mut reader = Reader {
            total: bytes.len(),
            rest: body,
        };
        let metadata: Metadata = serde_json::from_slice(reader.field()?)
            .map_err(|error| format!("client bundle manifest: {error}"))?;
        if !valid_package(metadata.package.as_str())
            || !valid_version(&metadata.version)
        {
            return Err("invalid client bundle package or version".into());
        }
        if module_name(&metadata.entry)
            .is_none_or(|name| matches!(name, "heiko-client" | "heiko_client"))
        {
            return Err("invalid client bundle entry path".into());
        }
        let Pins(pins) = serde_json::from_slice(reader.field()?)
            .map_err(|error| format!("client bundle pins: {error}"))?;
        check_pins(&metadata.imports, &pins)?;
        let count = Reader::integer(reader.field()?)?;
        // Every member has three length prefixes, a SHA-256 and a nonempty path.
        if count == 0 || count > reader.rest.len() / (3 * 8 + 32 + 1) {
            return Err(
                "client bundle file count exceeds available data".into()
            );
        }
        let mut files = BTreeMap::new();
        for _ in 0..count {
            let path = std::str::from_utf8(reader.field()?)
                .map_err(|_| "invalid UTF-8 in client bundle path")?;
            if !normalized_path(path)
                || !(path.starts_with("assets/") || module_name(path).is_some())
            {
                return Err(format!("invalid client bundle path {path:?}"));
            }
            if files.contains_key(path) {
                return Err(format!("duplicate client bundle path {path:?}"));
            }
            let hash = reader.field()?;
            let content = reader.field()?;
            if verify_member_hashes {
                if hash != &Sha256::digest(content)[..] {
                    return Err(format!(
                        "client bundle file hash does not match for {path:?}"
                    ));
                }
            } else if hash.len() != 32 {
                return Err(format!(
                    "invalid client bundle file hash length for {path:?}"
                ));
            }
            if path.starts_with("src/") && std::str::from_utf8(content).is_err()
            {
                return Err(format!(
                    "invalid UTF-8 in client bundle module {path:?}"
                ));
            }
            let end = reader.total - reader.rest.len();
            files.insert(path.to_owned(), (end - content.len())..end);
        }
        if !reader.rest.is_empty() {
            return Err("trailing bytes in client bundle".into());
        }
        if !files.contains_key(&metadata.entry) {
            return Err("client bundle is missing the entry module".into());
        }
        Ok(Self {
            digest: expected.to_owned(),
            metadata,
            pins,
            files,
            bytes: Arc::from(bytes),
        })
    }

    pub fn digest(&self) -> &str {
        &self.digest
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn metadata(&self) -> &Metadata {
        &self.metadata
    }

    pub fn pins(&self) -> &BTreeMap<String, Pin> {
        &self.pins
    }

    pub fn file(&self, path: &str) -> Option<&[u8]> {
        self.files.get(path).map(|range| &self.bytes[range.clone()])
    }

    pub fn files(&self) -> impl Iterator<Item = (&str, &[u8])> {
        self.files
            .iter()
            .map(|(path, range)| (path.as_str(), &self.bytes[range.clone()]))
    }
}

pub fn bundle_digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub fn normalized_path(path: &str) -> bool {
    !path.contains(['\\', ':', '\0'])
        && path.split('/').all(|part| !matches!(part, "" | "." | ".."))
}

fn valid_package(name: &str) -> bool {
    normalized_path(name) && !name.contains('/') && !name.starts_with('.')
}

fn valid_version(version: &str) -> bool {
    let mut parts = version.split('.');
    parts
        .by_ref()
        .take(3)
        .filter(|part| {
            !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit())
        })
        .count()
        == 3
        && parts.next().is_none()
}

pub fn module_name(path: &str) -> Option<&str> {
    if !normalized_path(path) {
        return None;
    }
    path.strip_prefix("src/")?
        .strip_suffix(".luau")
        .filter(|stem| {
            !stem.is_empty()
                && *stem != "heiko"
                && !stem.contains('/')
                && !stem.contains("..")
        })
}

fn check_pins(
    imports: &BTreeMap<String, ServiceImport>,
    pins: &BTreeMap<String, Pin>,
) -> Result<(), String> {
    if !pins.keys().eq(imports.keys()) {
        return Err("client bundle must have exactly one pin per import".into());
    }
    for (alias, request) in imports {
        if !valid_alias(alias) || !request.valid_service_name() {
            return Err(format!("invalid client bundle import {alias:?}"));
        }
        match &pins[alias] {
            Pin::OptionalUnavailable(_) if request.optional => {}
            Pin::Available(pin)
                if pin.matches_import(request)
                    && pin.fingerprints_match()
                    && valid_package(pin.provider.as_str()) =>
            {
                let local = request
                    .service
                    .split_once('.')
                    .expect("validated service name")
                    .1;
                ServiceContract(BTreeMap::from([(
                    local.to_owned(),
                    Service {
                        version: pin.version,
                        scope: pin.scope,
                        row: pin.row.clone(),
                        queries: pin.queries.clone(),
                        commands: pin.commands.clone(),
                    },
                )]))
                .validate_pin()
                .map_err(|error| format!("{alias}: {error}"))?;
            }
            _ => {
                return Err(format!(
                    "client bundle pin does not match import {alias:?}"
                ));
            }
        }
    }
    Ok(())
}

struct Reader<'a> {
    total: usize,
    rest: &'a [u8],
}

impl<'a> Reader<'a> {
    fn integer(bytes: &[u8]) -> Result<usize, &'static str> {
        let encoded = bytes
            .try_into()
            .map_err(|_| "invalid integer in client bundle")?;
        usize::try_from(u64::from_be_bytes(encoded))
            .map_err(|_| "integer exceeds client bundle platform limit")
    }

    fn field(&mut self) -> Result<&'a [u8], &'static str> {
        let (length, rest) = self
            .rest
            .split_at_checked(8)
            .ok_or("truncated client bundle length")?;
        let length = Self::integer(length)?;
        let (value, rest) = rest
            .split_at_checked(length)
            .ok_or("truncated client bundle field")?;
        self.rest = rest;
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_bundle(files: &[(&str, &[u8], &[u8])]) -> Vec<u8> {
        let mut out = HEADER.to_vec();
        let push_field = |buf: &mut Vec<u8>, data: &[u8]| {
            buf.extend((data.len() as u64).to_be_bytes());
            buf.extend(data);
        };
        let metadata = br#"{"package":"demo","version":"0.1.0","api":1,"entry":"src/client.luau","imports":{}}"#;
        push_field(&mut out, metadata);
        push_field(&mut out, b"{}");
        push_field(&mut out, &(files.len() as u64).to_be_bytes());
        for (path, hash, content) in files {
            push_field(&mut out, path.as_bytes());
            push_field(&mut out, hash);
            push_field(&mut out, content);
        }
        out
    }

    #[test]
    fn verify_outer_only_accepts_valid_bundle_and_matches_verify() {
        let content = b"return {}";
        let hash = Sha256::digest(content);
        let bytes = build_bundle(&[("src/client.luau", &hash[..], content)]);
        let digest = bundle_digest(&bytes);

        let strict = Verified::verify(&bytes, &digest).unwrap();
        let outer = Verified::verify_outer_only(&bytes, &digest).unwrap();

        assert_eq!(outer.digest(), strict.digest());
        assert_eq!(outer.metadata(), strict.metadata());
        assert_eq!(outer.pins(), strict.pins());
        assert_eq!(
            outer.files().collect::<Vec<_>>(),
            strict.files().collect::<Vec<_>>()
        );
    }

    #[test]
    fn verify_outer_only_skips_member_rehash_when_outer_digest_matches() {
        let content = b"return {}";
        let wrong_hash = [0u8; 32];
        let bytes =
            build_bundle(&[("src/client.luau", &wrong_hash[..], content)]);
        let digest = bundle_digest(&bytes);

        let strict_err = Verified::verify(&bytes, &digest).unwrap_err();
        assert!(strict_err.contains("file hash does not match"));

        let outer = Verified::verify_outer_only(&bytes, &digest).unwrap();
        assert_eq!(outer.file("src/client.luau"), Some(&content[..]));
    }

    #[test]
    fn verify_outer_only_rejects_wrong_outer_digest_and_bad_hash_length() {
        let content = b"return {}";
        let hash = Sha256::digest(content);
        let valid = build_bundle(&[("src/client.luau", &hash[..], content)]);
        let err =
            Verified::verify_outer_only(&valid, &"0".repeat(64)).unwrap_err();
        assert!(err.contains("digest does not match"));

        for bad_len in [0usize, 31, 33] {
            let bad_hash = vec![0u8; bad_len];
            let bytes =
                build_bundle(&[("src/client.luau", &bad_hash[..], content)]);
            let digest = bundle_digest(&bytes);
            let err = Verified::verify_outer_only(&bytes, &digest).unwrap_err();
            assert!(
                err.contains("file hash length")
                    || err.contains("file count exceeds available data"),
                "unexpected error for len {bad_len}: {err}"
            );
        }

        let bad_utf8 =
            build_bundle(&[("src/client.luau", &[0u8; 32], &[0xff])]);
        let bad_utf8_digest = bundle_digest(&bad_utf8);
        let err = Verified::verify_outer_only(&bad_utf8, &bad_utf8_digest)
            .unwrap_err();
        assert!(err.contains("invalid UTF-8"));
    }
}
