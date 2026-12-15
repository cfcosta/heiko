//! Where heiko finds its packages (ADR 0051), in order: what names the folder,
//! the folder beside the executable, then the source tree.

use std::{fs, path::Path};

use heiko_luau_plugins::packages::{
    EXAMPLES,
    example_from,
    find,
    find_from,
    fixture,
};

fn same(found: &Path, place: &Path) -> bool {
    found.canonicalize().unwrap() == place.canonicalize().unwrap()
}

/// An empty override is no override, as unset.
#[test]
fn an_empty_override_is_none() {
    let source = tempfile::tempdir().unwrap();
    let found = find_from(Some("".into()), None, source.path()).unwrap();
    assert!(same(&found, source.path()));
}

/// This tree's tests find this tree's folder, and fixtures in it.
#[test]
fn tests_read_the_source_tree() {
    let found = find().unwrap();
    assert!(found.join("built-in.toml").is_file(), "{found:?}");
    let error = fixture("heiko-memory", "no-such-fixture").unwrap_err();
    assert!(error.contains("no-such-fixture.json"), "{error}");
    assert!(fixture("heiko-memory", "demo").unwrap().starts_with('{'));
}

#[test]
fn an_example_is_its_folders_files_with_the_manifest_first() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join(EXAMPLES).join("one");
    fs::create_dir_all(folder.join("src")).unwrap();
    fs::write(folder.join("heiko.toml"), "manifest").unwrap();
    fs::write(folder.join("src/plugin.luau"), "entry").unwrap();
    fs::write(folder.join("README.md"), "readme").unwrap();

    let example = example_from(dir.path(), "one").unwrap();
    assert_eq!(example.name, "one");
    assert_eq!(
        example.files,
        [
            ("heiko.toml".to_owned(), "manifest".to_owned()),
            ("README.md".to_owned(), "readme".to_owned()),
            ("src/plugin.luau".to_owned(), "entry".to_owned()),
        ]
    );
    let missing = example_from(dir.path(), "two").unwrap_err();
    assert!(missing.contains("two"), "{missing}");
}
