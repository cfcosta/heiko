//! Exercise the offline workspace command with both published skill examples.
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

use heiko_luau_plugins::packages;
use heiko_testing::files::copy_dir_all;
use tempfile::{TempDir, tempdir};

fn workspace() -> TempDir {
    let skills = packages::find().unwrap().join("heiko-skills/skills");
    let root = tempdir().unwrap();
    copy_dir_all(
        &skills.join("heiko-agents/examples/due-follow-ups"),
        root.path(),
    );
    copy_dir_all(
        &skills.join("heiko-apps/examples/customers"),
        &root.path().join("apps/customers"),
    );
    root
}

fn run(path: &Path) -> Output {
    let home = tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_heiko"))
        .arg("test")
        .arg(path)
        .current_dir(home.path())
        .env_clear()
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path().join("config"))
        .env("XDG_DATA_HOME", home.path().join("data"))
        .env("XDG_STATE_HOME", home.path().join("state"))
        .env("XDG_CACHE_HOME", home.path().join("cache"))
        .output()
        .unwrap();
    assert!(
        fs::read_dir(home.path()).unwrap().next().is_none(),
        "heiko test wrote to the user's home: {output:?}"
    );
    output
}

#[test]
fn checks_the_whole_workspace_or_just_one_app() {
    let root = workspace();
    fs::write(root.path().join("programs/notes.md"), "Draft").unwrap();
    fs::create_dir(root.path().join("apps/customers/assets")).unwrap();
    let all = run(root.path());
    assert!(all.status.success(), "{all:?}");
    let report = String::from_utf8(all.stdout).unwrap();
    assert!(report.contains("agent.luau"), "{report}");
    assert!(report.contains("apps/customers/app.luau"), "{report}");

    let app = run(&root.path().join("apps/customers"));
    assert!(app.status.success(), "{app:?}");
    let report = String::from_utf8(app.stdout).unwrap();
    assert!(report.contains("app.luau"), "{report}");
    assert!(!report.contains("agent.luau"), "{report}");
}

#[test]
fn reports_nested_sources_instead_of_skipping_them() {
    for (folder, path) in [
        ("", "tests/billing"),
        ("", "programs/tasks"),
        ("apps/customers", "tests/deals"),
    ] {
        let root = workspace();
        let nested = root.path().join(folder).join(path);
        fs::create_dir(&nested).unwrap();
        fs::write(nested.join("missing.luau"), "error('must run')").unwrap();
        expect_failure(root.path(), path);
    }
}

#[cfg(unix)]
#[test]
fn refuses_symbolic_and_hard_links_in_test_suites() {
    let outside = tempdir().unwrap();
    let source = outside.path().join("case.luau");
    fs::write(
        &source,
        r#"require("heiko").test.case("passes", function() end)"#,
    )
    .unwrap();
    let root = workspace();
    std::os::unix::fs::symlink(&source, root.path().join("tests/linked.luau"))
        .unwrap();
    expect_failure(root.path(), "tests/linked.luau");

    let app = root.path().join("apps/customers");
    fs::hard_link(&source, app.join("tests/shared.luau")).unwrap();
    expect_failure(&app, "tests/shared.luau");
}

fn expect_failure(path: &Path, detail: &str) -> String {
    let output = run(path);
    assert!(!output.status.success(), "{output:?}");
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.contains(detail), "{error}");
    error
}

#[test]
fn reports_the_failing_sdk_case_at_either_level() {
    for tests in ["tests", "apps/customers/tests"] {
        let root = workspace();
        fs::write(
            root.path().join(tests).join("broken.luau"),
            r#"local t = require("heiko").test
t.case("a deliberately broken total", function() t.equal(1, 2) end)"#,
        )
        .unwrap();
        expect_failure(root.path(), "a deliberately broken total");
    }
}

#[test]
fn rejects_a_poll_whose_app_is_missing_from_the_workspace() {
    let root = workspace();
    fs::remove_dir_all(root.path().join("apps/customers")).unwrap();
    expect_failure(root.path(), "customers");
}

#[test]
fn ambiguous_entry_points_fail_at_both_levels() {
    let root = workspace();
    let app = root.path().join("apps/customers");
    fs::write(app.join("agent.luau"), "return {}").unwrap();
    for dir in [root.path(), &app] {
        expect_failure(dir, "Keep app.luau inside apps/");
    }
}

#[test]
fn refuses_an_invalid_first_view() {
    let root = tempdir().unwrap();
    fs::write(
        root.path().join("app.luau"),
        r#"
return {
    init = function() return {} end,
    update = function(data) return data end,
    view = function() return {title = "Empty", pages = array({})} end,
}
"#,
    )
    .unwrap();
    expect_failure(root.path(), "An app needs 1 to 12 pages");
}

#[test]
fn never_silently_drops_a_linked_app() {
    let root = workspace();
    let apps = root.path().join("apps");
    std::os::unix::fs::symlink("customers", apps.join("linked")).unwrap();
    expect_failure(root.path(), "apps/linked");
}

#[test]
fn an_app_and_its_reminder_must_agree_on_the_record_shape() {
    let root = workspace();
    let customer = root.path().join("apps/customers");
    fs::remove_dir_all(&customer).unwrap();
    fs::create_dir(&customer).unwrap();
    fs::write(customer.join("app.luau"), r#"
return {
    init = function() return {contacts = array({})} end,
    update = function(data) return data end,
    view = function()
        return {title="Customers",pages={{title="Contacts",body={piece="text",text="Empty"}}}}
    end,
}
"#).unwrap();
    let app = run(&customer);
    assert!(app.status.success(), "{app:?}");
    // The app and the program's fixture tests both work independently.
    // The program expects data.records and this app exports data.contacts.
    let error = expect_failure(
        root.path(),
        "Trigger 'followup' could not read app 'customers'",
    );
    assert!(
        error.contains("programs/follow-up-reminder.luau:"),
        "{error}"
    );
    assert!(!error.contains("codemode:1:"), "{error}");
}
