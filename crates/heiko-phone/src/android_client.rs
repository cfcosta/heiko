//! Bounded loading of the APK's optional Luau root.

use heiko_ui_client::bundle::MAX_BUNDLE_BYTES;

pub(crate) fn load(
    mut read: impl FnMut(&str, usize) -> Result<Vec<u8>, String>,
) -> Result<(Vec<u8>, String), String> {
    let digest = read("client/default.sha256", 65)?;
    if digest.len() > 65 {
        return Err("invalid Android client digest".into());
    }
    let digest = std::str::from_utf8(&digest)
        .map_err(|_| "invalid Android client digest")?
        .trim_end_matches('\n');
    if digest.len() != 64
        || !digest
            .as_bytes()
            .iter()
            .all(|byte| byte.is_ascii_hexdigit())
    {
        return Err("invalid Android client digest".into());
    }
    let bytes = read("client/default.bundle", MAX_BUNDLE_BYTES)?;
    if bytes.is_empty() || bytes.len() > MAX_BUNDLE_BYTES {
        return Err("invalid Android client archive size".into());
    }
    Ok((bytes, digest.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_android_bundle_asset_reader_fails_closed_on_missing_or_unreadable_bytes()
     {
        let result = load(|path, limit| {
            assert_eq!(path, "client/default.sha256");
            assert_eq!(limit, 65);
            Err(format!("missing {path}"))
        });
        assert!(
            result
                .unwrap_err()
                .contains("missing client/default.sha256")
        );

        let digest = format!("{}\n", "a".repeat(64));
        let result = load(|path, limit| match path {
            "client/default.sha256" => Ok(digest.as_bytes().to_vec()),
            "client/default.bundle" => {
                assert_eq!(limit, MAX_BUNDLE_BYTES);
                Err("APK asset is unreadable".into())
            }
            unexpected => panic!("unexpected asset {unexpected}"),
        });
        assert_eq!(result.unwrap_err(), "APK asset is unreadable");

        for archive in [Vec::new(), vec![1; MAX_BUNDLE_BYTES + 1]] {
            let failed = load(|path, _| match path {
                "client/default.sha256" => Ok(digest.as_bytes().to_vec()),
                "client/default.bundle" => Ok(archive.clone()),
                _ => unreachable!(),
            });
            assert!(failed.unwrap_err().contains("archive size"));
        }

        let bundle = b"APK archive";
        let (bytes, actual) = load(|path, _| match path {
            "client/default.sha256" => Ok(digest.as_bytes().to_vec()),
            "client/default.bundle" => Ok(bundle.to_vec()),
            _ => unreachable!(),
        })
        .unwrap();
        assert_eq!(bytes, bundle);
        assert_eq!(actual, digest.trim());
    }
}
