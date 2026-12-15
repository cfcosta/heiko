//! heiko-skills' Luau reading a skills folder through the host's YAML parser.

use std::fs;

use super::scan as read;

const SKILL_FILE: &str = "SKILL.md";

/// A missing folder holds no skills, and says nothing is wrong.
#[test]
fn a_missing_folder_holds_nothing() {
    let home = tempfile::tempdir().unwrap();
    let skills = read(&home.path().join("nowhere"));
    assert!(skills.found.is_empty() && skills.problems.is_empty());
    assert_eq!(skills.section, None);
}

/// Unquoted, YAML reads a name like `404` as a number and `true` as a
/// flag: they are their text. `null` and `~` are no name, so the folder
/// names the skill.
#[test]
fn unquoted_names_read_as_written() {
    let home = tempfile::tempdir().unwrap();
    for (folder, name) in
        [("a", "404"), ("b", "true"), ("c", "null"), ("d", "~")]
    {
        fs::create_dir_all(home.path().join(folder)).unwrap();
        fs::write(
            home.path().join(folder).join(SKILL_FILE),
            format!("---\nname: {name}\ndescription: x\n---\n"),
        )
        .unwrap();
    }
    let skills = read(home.path());
    let names: Vec<&str> = skills
        .found
        .iter()
        .map(|skill| skill.name.as_str())
        .collect();
    assert_eq!(names, ["404", "c", "d", "true"], "{:?}", skills.problems);
}
