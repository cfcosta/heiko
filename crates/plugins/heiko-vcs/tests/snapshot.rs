//! The snapshot's size limit at jj's default (`docs/reference/vcs.md`,
//! "Scoping rules"): with no config, a new file over 1 MiB stays out of
//! `@`, and `vcs_status` names it with its size. Every other file is
//! tracked. `snapshot_config_model.rs` checks the configured rules.

use heiko_vcs::MAX_NEW_FILE_SIZE;
use serde_json::json;

use crate::common::TempVcsRepo;

/// A new file is left out exactly when it is over the limit, and then
/// named with its size, in the details and in the text; a file already
/// tracked stays tracked however large it grows. Every size from two
/// bytes under the limit to two over, new or tracked first: the rule
/// changes between the limit and one byte past it.
#[test]
fn only_new_files_over_the_limit_are_left_out() {
    for offset in -2i64..=2 {
        for tracked_first in [false, true] {
            check_left_out(offset, tracked_first);
        }
    }
}

fn check_left_out(offset: i64, tracked_first: bool) {
    let size = (MAX_NEW_FILE_SIZE as i64 + offset) as usize;
    let repo = TempVcsRepo::new();
    let file = repo.path().join("big.bin");
    if tracked_first {
        std::fs::write(&file, b"small").unwrap();
        repo.ok("vcs_status", json!({}));
    }
    std::fs::write(&file, vec![b'x'; size]).unwrap();
    let (text, details) = repo.ok("vcs_status", json!({}));
    let left_out = !tracked_first && size as u64 > MAX_NEW_FILE_SIZE;
    let too_large = details["too_large"].as_array().unwrap();
    let changes = details["changes"].as_array().unwrap();
    let case = format!("offset {offset}, tracked first: {tracked_first}");
    if left_out {
        assert_eq!(
            too_large,
            &vec![json!({
                "path": "big.bin",
                "size": size,
                "max_size": MAX_NEW_FILE_SIZE,
            })],
            "{case}"
        );
        assert!(changes.is_empty(), "{case}: {changes:?}");
        assert!(
            text.contains(
                "Left out of @ (new files over 1.0MiB are not snapshotted):\n\
                 big.bin (1.0MiB)"
            ),
            "{case}: {text}"
        );
    } else {
        assert!(too_large.is_empty(), "{case}: {too_large:?}");
        assert!(!text.contains("Left out of @"), "{case}: {text}");
        assert_eq!(changes.len(), 1, "{case}: {changes:?}");
        assert_eq!(changes[0]["path"], json!("big.bin"), "{case}");
    }
}
