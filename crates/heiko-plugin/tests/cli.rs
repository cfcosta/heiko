//! `heiko-plugin check` and `heiko-plugin test` (ADR 0053), as the installed
//! package's check runs them: their exit says how it went, and what they
//! print what they found.

use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

const HEIKO_PLUGIN: &str = env!("CARGO_BIN_EXE_heiko-plugin");

/// Copies `from` into `to`, and all under it.
fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        if path.is_dir() {
            copy(&path, &to.join(entry.file_name()));
        } else {
            fs::copy(&path, to.join(entry.file_name())).unwrap();
        }
    }
}

fn source() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins")
}

/// `heiko-plugin` with `args`, run where no package is, so with no folder
/// it takes heiko's own.
fn heiko_plugin(args: &[&str], plugins: &Path) -> Output {
    let elsewhere = tempfile::tempdir().unwrap();
    Command::new(HEIKO_PLUGIN)
        .args(args)
        .current_dir(elsewhere.path())
        .env("HEIKO_PLUGINS_DIR", plugins)
        .output()
        .unwrap()
}

fn check(dir: &Path) -> Output {
    heiko_plugin(&["check"], dir)
}

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[test]
fn check_passes_on_the_source_tree_and_says_what_each_reaches() {
    let output = check(&source());
    assert!(output.status.success(), "{}", text(&output));
    assert!(
        text(&output).contains("heiko-compaction"),
        "{}",
        text(&output)
    );
    // A folder named: what it declares and reaches, in the Allow's words.
    let example = source().join("examples/word-count");
    let output = heiko_plugin(&["check", example.to_str().unwrap()], &source());
    assert!(output.status.success(), "{}", text(&output));
    let said = text(&output);
    assert!(said.contains("tools: word_count"), "{said}");
    assert!(said.contains("reaches: the `read` tool"), "{said}");
    let output = heiko_plugin(
        &["check", "--json", example.to_str().unwrap()],
        &source(),
    );
    let found: serde_json::Value =
        serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(found[0]["name"], "word-count");
    assert_eq!(found[0]["declaration"]["uses"]["tools"][0], "read");
}

#[test]
fn check_fails_loudly_on_a_broken_folder() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path().join("plugins");
    copy(&source(), &dir);

    // A listed plugin is missing.
    fs::remove_dir_all(dir.join("heiko-compaction")).unwrap();
    let output = check(&dir);
    assert_eq!(output.status.code(), Some(1), "{}", text(&output));
    assert!(
        text(&output).contains("lists heiko-compaction"),
        "{}",
        text(&output)
    );

    // A package the file does not list is there.
    copy(
        &source().join("heiko-compaction"),
        &dir.join("heiko-compaction"),
    );
    copy(&source().join("heiko-titles"), &dir.join("not-listed"));
    let output = check(&dir);
    assert_eq!(output.status.code(), Some(1), "{}", text(&output));
    assert!(
        text(&output).contains("holds not-listed"),
        "{}",
        text(&output)
    );
    fs::remove_dir_all(dir.join("not-listed")).unwrap();

    // A built-in does not load.
    fs::write(
        dir.join("heiko-goal/src/plugin.luau"),
        "return heiko.plugin {",
    )
    .unwrap();
    let output = check(&dir);
    assert_eq!(output.status.code(), Some(1), "{}", text(&output));
    assert!(text(&output).contains("heiko-goal"), "{}", text(&output));

    // A folder that is not there, named over everything else.
    let output = check(&home.path().join("nowhere"));
    assert_eq!(output.status.code(), Some(1), "{}", text(&output));
    assert!(
        text(&output).contains("HEIKO_PLUGINS_DIR"),
        "{}",
        text(&output)
    );
}

#[test]
fn test_says_how_a_folder_s_tests_went() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path().join("greet");
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::create_dir_all(dir.join("tests")).unwrap();
    fs::write(
        dir.join("heiko.toml"),
        "name = \"greet\"\nversion = \"0.1.0\"\ndescription = \"Greets.\"\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/plugin.luau"),
        "return require(\"heiko\").plugin { tools = { hello = { description = \
         \"Hello.\", call = function() return \"hi\" end } } }\n",
    )
    .unwrap();
    let case = |expected: &str| {
        format!(
            "local t = require(\"heiko\").test\n\
             t.case(\"says\", function() t.equal(t.run{{}}:tool(\"hello\"), \
             \"{expected}\") end)\n"
        )
    };
    let run = || heiko_plugin(&["test", dir.to_str().unwrap()], &source());

    fs::write(dir.join("tests/says.luau"), case("hi")).unwrap();
    let output = run();
    assert!(output.status.success(), "{}", text(&output));
    assert!(text(&output).contains("1/1"), "{}", text(&output));

    fs::write(dir.join("tests/says.luau"), case("bye")).unwrap();
    let output = run();
    assert_eq!(output.status.code(), Some(1), "{}", text(&output));
    assert!(text(&output).contains("0/1"), "{}", text(&output));

    // A folder with neither `heiko.toml` nor a standalone `tests/` suite
    // is rejected.
    let empty = tempfile::tempdir().unwrap();
    let output =
        heiko_plugin(&["test", empty.path().to_str().unwrap()], &source());
    assert_eq!(output.status.code(), Some(1), "{}", text(&output));
    assert!(text(&output).contains("heiko.toml"), "{}", text(&output));

    // Run in the package's folder, it takes that one.
    let here = Command::new(HEIKO_PLUGIN)
        .args(["test", "--verbose"])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert_eq!(here.status.code(), Some(1), "{}", text(&here));
    assert!(
        text(&here).contains("FAIL  greet › says › says"),
        "{}",
        text(&here)
    );
    // A filter matching no tests fails with a distinct no-match diagnostic
    // unless `--allow-no-tests` is passed explicitly.
    let none = heiko_plugin(
        &["test", "--filter", "nothing", dir.to_str().unwrap()],
        &source(),
    );
    assert_eq!(none.status.code(), Some(1), "{}", text(&none));
    assert!(text(&none).contains("greet  no tests"), "{}", text(&none));
    assert!(
        text(&none).contains("no tests matched --filter \"nothing\""),
        "{}",
        text(&none)
    );
    assert!(text(&none).contains("0 matched (0)"), "{}", text(&none));

    let allowed = heiko_plugin(
        &[
            "test",
            "--filter",
            "nothing",
            "--allow-no-tests",
            dir.to_str().unwrap(),
        ],
        &source(),
    );
    assert!(allowed.status.success(), "{}", text(&allowed));
    assert!(
        text(&allowed).contains("0 matched (0 · allowed)"),
        "{}",
        text(&allowed)
    );

    for wrong in [
        &[][..],
        &["frob"],
        &["test", "--frob"],
        &["test", "--filter"],
    ] {
        let output = heiko_plugin(wrong, &source());
        assert_eq!(
            output.status.code(),
            Some(2),
            "{wrong:?}: {}",
            text(&output)
        );
    }
}

/// `new` writes a package that passes its tests, and `install` commits it
/// to the plugins repository under the data directory it is given.
#[test]
fn a_new_package_passes_and_installs() {
    let home = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        Command::new(HEIKO_PLUGIN)
            .args(args)
            .current_dir(home.path())
            .env("XDG_DATA_HOME", home.path().join("data"))
            .env("HEIKO_PLUGINS_DIR", source())
            .output()
            .unwrap()
    };
    let made = run(&["new", "greeter"]);
    assert!(made.status.success(), "{}", text(&made));
    assert!(text(&made).contains("greeter  2/2"), "{}", text(&made));
    let again = run(&["new", "greeter"]);
    assert_eq!(again.status.code(), Some(1), "{}", text(&again));
    let wrong = run(&["new", "Greeter"]);
    assert_eq!(wrong.status.code(), Some(2), "{}", text(&wrong));

    let installed = run(&["install", "greeter", "--json"]);
    assert!(installed.status.success(), "{}", text(&installed));
    let said: serde_json::Value =
        serde_json::from_slice(&installed.stdout).unwrap();
    assert_eq!(said["name"], "greeter");
    assert_eq!(
        std::path::PathBuf::from(said["repository"].as_str().unwrap()),
        home.path().join("data/heiko/luau-plugins")
    );
    let theirs =
        run(&["install", source().join("heiko-titles").to_str().unwrap()]);
    assert_eq!(theirs.status.code(), Some(1), "{}", text(&theirs));
    assert!(
        text(&theirs).contains("one of heiko's own"),
        "{}",
        text(&theirs)
    );
}

#[test]
fn types_prints_and_writes_heiko_d_luau() {
    let dir = tempfile::tempdir().unwrap();
    let stdout = heiko_plugin(&["types"], &source());
    assert!(stdout.status.success(), "{}", text(&stdout));
    let printed = String::from_utf8(stdout.stdout).unwrap();
    assert_eq!(printed, heiko_luau_plugins::HEIKO_TYPES);

    let out_path = dir.path().join("types/heiko.d.luau");
    let written = heiko_plugin(
        &["types", "--out", out_path.to_str().unwrap()],
        &source(),
    );
    assert!(written.status.success(), "{}", text(&written));
    assert_eq!(
        fs::read_to_string(&out_path).unwrap(),
        heiko_luau_plugins::HEIKO_TYPES
    );
}

#[test]
fn help_and_version_work_on_subcommands() {
    for args in [
        &["--help"][..],
        &["-h"][..],
        &["help"][..],
        &["test", "--help"][..],
        &["check", "-h"][..],
    ] {
        let output = heiko_plugin(args, &source());
        assert!(output.status.success(), "{args:?}: {}", text(&output));
        assert!(
            text(&output).contains("usage: heiko-plugin"),
            "{args:?}: {}",
            text(&output)
        );
    }
    let version = heiko_plugin(&["test", "--version"], &source());
    assert!(version.status.success(), "{}", text(&version));
    assert!(
        text(&version).contains("heiko-plugin "),
        "{}",
        text(&version)
    );
}

fn write_plugin_pkg(dir: &Path, name: &str, test_luau: Option<&str>) {
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::create_dir_all(dir.join("tests")).unwrap();
    fs::write(
        dir.join("heiko.toml"),
        format!(
            "name = \"{name}\"\nversion = \"0.1.0\"\ndescription = \"Test.\"\n"
        ),
    )
    .unwrap();
    fs::write(
        dir.join("src/plugin.luau"),
        "return require(\"heiko\").plugin {}\n",
    )
    .unwrap();
    if let Some(body) = test_luau {
        fs::write(dir.join("tests/suite.luau"), body).unwrap();
    }
}

#[test]
fn targeted_zero_match_fails_while_mixed_and_unfiltered_behave_deliberately() {
    let home = tempfile::tempdir().unwrap();
    let pkg_a = home.path().join("pkg-a");
    let pkg_b = home.path().join("pkg-b");
    let pkg_empty = home.path().join("pkg-empty");

    write_plugin_pkg(
        &pkg_a,
        "pkg-a",
        Some(
            "local t = require(\"heiko\").test\n\
             t.case(\"alpha_pass\", function() t.equal(1, 1) end)\n\
             t.case(\"beta_fail\", function() t.equal(1, 2) end)\n",
        ),
    );
    write_plugin_pkg(
        &pkg_b,
        "pkg-b",
        Some(
            "local t = require(\"heiko\").test\n\
             t.case(\"gamma_pass\", function() t.equal(2, 2) end)\n",
        ),
    );
    write_plugin_pkg(&pkg_empty, "pkg-empty", None);

    // 1. Typo filter in text and JSON modes: fails with exit 1 and diagnostic.
    let typo = heiko_plugin(
        &["test", pkg_a.to_str().unwrap(), "--filter", "typo_sentinel"],
        &source(),
    );
    assert_eq!(typo.status.code(), Some(1), "{}", text(&typo));
    let typo_out = String::from_utf8_lossy(&typo.stdout);
    assert!(
        typo_out.contains("no tests matched --filter \"typo_sentinel\""),
        "{typo_out}"
    );
    assert!(typo_out.contains("0 matched (0)"), "{typo_out}");

    let typo_json = heiko_plugin(
        &[
            "test",
            "--json",
            pkg_a.to_str().unwrap(),
            "--filter",
            "typo_sentinel",
        ],
        &source(),
    );
    assert_eq!(typo_json.status.code(), Some(1), "{}", text(&typo_json));
    let parsed: serde_json::Value =
        serde_json::from_slice(&typo_json.stdout).expect("valid JSON");
    assert_eq!(parsed[0]["name"], "pkg-a");
    assert_eq!(parsed[0]["tests"].as_array().unwrap().len(), 0);
    assert!(
        String::from_utf8_lossy(&typo_json.stderr)
            .contains("no tests matched --filter \"typo_sentinel\""),
        "{}",
        text(&typo_json)
    );

    // 2. Passing match in text and JSON modes.
    let pass = heiko_plugin(
        &[
            "test",
            "--json",
            pkg_a.to_str().unwrap(),
            "--filter",
            "alpha_pass",
        ],
        &source(),
    );
    assert!(pass.status.success(), "{}", text(&pass));
    let pass_json: serde_json::Value =
        serde_json::from_slice(&pass.stdout).expect("valid JSON");
    assert_eq!(pass_json[0]["tests"].as_array().unwrap().len(), 1);
    assert_eq!(pass_json[0]["tests"][0]["passed"], true);

    // 3. Failing match in text and JSON modes.
    let fail = heiko_plugin(
        &[
            "test",
            "--json",
            pkg_a.to_str().unwrap(),
            "--filter",
            "beta_fail",
        ],
        &source(),
    );
    assert_eq!(fail.status.code(), Some(1), "{}", text(&fail));
    let fail_json: serde_json::Value =
        serde_json::from_slice(&fail.stdout).expect("valid JSON");
    assert_eq!(fail_json[0]["tests"].as_array().unwrap().len(), 1);
    assert_eq!(fail_json[0]["tests"][0]["passed"], false);

    // 4. Mixed package selection: pkg-b has 0 matches, pkg-a has 1 passing
    //    match -> aggregate selection is nonempty and passes.
    let mixed = heiko_plugin(
        &[
            "test",
            pkg_a.to_str().unwrap(),
            pkg_b.to_str().unwrap(),
            "--filter",
            "alpha_pass",
        ],
        &source(),
    );
    assert!(mixed.status.success(), "{}", text(&mixed));
    assert!(text(&mixed).contains("1 passed (1)"), "{}", text(&mixed));

    // 5. Unfiltered empty package: succeeds and distinguishes output.
    let unfiltered =
        heiko_plugin(&["test", pkg_empty.to_str().unwrap()], &source());
    assert!(unfiltered.status.success(), "{}", text(&unfiltered));
    assert!(
        text(&unfiltered).contains("0 ran (no tests found)"),
        "{}",
        text(&unfiltered)
    );

    // 6. Replay (`--reproduce`) matching zero tests fails.
    let replay = heiko_plugin(
        &[
            "test",
            pkg_empty.to_str().unwrap(),
            "--reproduce",
            "DEAD_BLOB",
        ],
        &source(),
    );
    assert_eq!(replay.status.code(), Some(1), "{}", text(&replay));
    assert!(
        text(&replay).contains("no tests matched --reproduce"),
        "{}",
        text(&replay)
    );

    // 7. Discovery regression: removing tests from pkg-a makes the formerly
    //    passing targeted command fail instead of silently passing.
    fs::remove_file(pkg_a.join("tests/suite.luau")).unwrap();
    let regressed = heiko_plugin(
        &["test", pkg_a.to_str().unwrap(), "--filter", "alpha_pass"],
        &source(),
    );
    assert_eq!(regressed.status.code(), Some(1), "{}", text(&regressed));
    assert!(
        text(&regressed).contains("no tests matched --filter \"alpha_pass\""),
        "{}",
        text(&regressed)
    );
}

#[test]
fn plain_suite_discovers_nested_regressions_once_with_relative_filters() {
    let dir = tempfile::tempdir().unwrap();
    let suite = dir.path().join("suite");
    let folders = ["", "regressions", "regressions/deeper", "sibling"];
    let mut expected = Vec::new();
    for (index, folder) in folders.iter().enumerate() {
        let path = suite.join(folder);
        fs::create_dir_all(&path).unwrap();
        let body = if index == 1 {
            "error('nested negative control')"
        } else {
            "assert(true)"
        };
        fs::write(
            path.join("same.luau"),
            format!("require('heiko').test.case('case {index}', function() {body} end)"),
        ).unwrap();
        let file = suite.join(folder).join("same");
        expected.push(
            file.strip_prefix(dir.path())
                .unwrap()
                .to_string_lossy()
                .into_owned(),
        );
    }
    expected.sort();

    let path = suite.to_str().unwrap();
    let output = heiko_plugin(&["test", "--json", path], &source());
    assert_eq!(output.status.code(), Some(1), "{}", text(&output));
    let suites: Vec<serde_json::Value> =
        serde_json::from_slice(&output.stdout).unwrap();
    let tests: Vec<_> = suites
        .iter()
        .flat_map(|suite| suite["tests"].as_array().unwrap())
        .collect();
    let mut files: Vec<_> = tests
        .iter()
        .map(|test| test["file"].as_str().unwrap())
        .collect();
    files.sort();
    assert_eq!(files, expected);
    assert_eq!(
        tests.iter().filter(|test| test["passed"] == false).count(),
        1
    );

    let sibling = heiko_plugin(
        &["test", path, "--filter", "suite/sibling/same"],
        &source(),
    );
    assert!(sibling.status.success(), "{}", text(&sibling));
    assert!(text(&sibling).contains("1 passed (1)"));

    let nested = heiko_plugin(
        &["test", path, "--filter", "suite/regressions/same"],
        &source(),
    );
    assert_eq!(nested.status.code(), Some(1), "{}", text(&nested));
    assert!(text(&nested).contains("nested negative control"));
}

#[test]
fn explicit_plain_suite_matches_generated_directory_manifests() {
    let paths = ["a/same", "b/same", "a/group/deeper", "b/group/deeper"];
    for mask in 0..1 << paths.len() {
        let dir = tempfile::tempdir().unwrap();
        let suite = dir.path().join("suite");
        let mut expected = vec!["suite/top".to_owned()];
        fs::create_dir(&suite).unwrap();
        let test =
            "require('heiko').test.case('passes', function() assert(true) end)";
        fs::write(suite.join("top.luau"), test).unwrap();
        for (index, relative) in paths.iter().enumerate() {
            if mask & (1 << index) != 0 {
                let path = suite.join(relative).with_extension("luau");
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, test).unwrap();
                expected.push(format!("suite/{relative}"));
            }
        }
        // Fixture helpers are intentionally outside the suite inventory.
        let fixtures = suite.join("unused/fixtures");
        fs::create_dir_all(&fixtures).unwrap();
        fs::write(fixtures.join("helper.luau"), "error('fixture executed')")
            .unwrap();
        expected.sort();

        let output = heiko_plugin(
            &["test", "--json", suite.to_str().unwrap()],
            &source(),
        );
        assert!(output.status.success(), "{}", text(&output));
        let suites: Vec<serde_json::Value> =
            serde_json::from_slice(&output.stdout).unwrap();
        let mut actual: Vec<_> = suites
            .iter()
            .flat_map(|suite| suite["tests"].as_array().unwrap())
            .map(|test| test["file"].as_str().unwrap())
            .collect();
        actual.sort();
        assert_eq!(actual, expected, "directory manifest mask {mask}");
    }
}

#[test]
fn custom_entry_discovery_matches_explicit_package_selection() {
    let home = tempfile::tempdir().unwrap();
    let parent = home.path().to_str().unwrap();
    for name in ["ordinary", "custom"] {
        let output = heiko_plugin(&["new", name, "--in", parent], &source());
        assert!(output.status.success(), "{}", text(&output));
    }
    let agent = home.path().join("agent");
    fs::create_dir_all(agent.join("src")).unwrap();
    fs::write(
        agent.join("heiko.toml"),
        "name = \"agent\"\nversion = \"0.1.0\"\ndescription = \"fixture\"\n",
    )
    .unwrap();
    fs::write(agent.join("src/agent.luau"), "error('agent ran')").unwrap();
    let custom = home.path().join("custom");
    fs::rename(
        custom.join("src/plugin.luau"),
        custom.join("src/entry.luau"),
    )
    .unwrap();
    let manifest = custom.join("heiko.toml");
    let original = fs::read_to_string(&manifest).unwrap();
    fs::write(
        &manifest,
        format!("{original}\nentry = \"src/entry.luau\"\n"),
    )
    .unwrap();

    let report = |command: &str, folder: &Path| {
        let output = heiko_plugin(
            &[command, folder.to_str().unwrap(), "--json"],
            &source(),
        );
        assert!(output.status.success(), "{}", text(&output));
        serde_json::from_slice::<Vec<serde_json::Value>>(&output.stdout)
            .unwrap()
    };
    let checked = report("check", home.path());
    let tested = report("test", home.path());
    assert_eq!(
        checked
            .iter()
            .map(|item| item["name"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["custom", "ordinary"]
    );
    assert_eq!(tested.len(), 2);
    for (index, name) in ["custom", "ordinary"].iter().enumerate() {
        let direct = report("check", &home.path().join(name));
        assert_eq!(checked[index]["name"], direct[0]["name"]);
        assert_eq!(checked[index]["digest"], direct[0]["digest"]);
        let direct = report("test", &home.path().join(name));
        let names = |suite: &serde_json::Value| {
            suite["tests"]
                .as_array()
                .unwrap()
                .iter()
                .map(|case| case["name"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(&tested[index]), names(&direct[0]));
    }
    fs::write(custom.join("tests/negative.luau"), "require('heiko').test.case('custom entry negative control', function() error('failed intentionally') end)").unwrap();
    let output = heiko_plugin(&["test", parent], &source());
    assert_eq!(output.status.code(), Some(1), "{}", text(&output));
    assert!(
        text(&output).contains("custom entry negative control"),
        "{}",
        text(&output)
    );
}

#[test]
fn starter_reset_button_dispatches_its_rendered_action_at_both_widths() {
    let temp = tempfile::tempdir().unwrap();
    let made = heiko_plugin(
        &["new", "dx-notes", "--in", temp.path().to_str().unwrap()],
        &source(),
    );
    assert!(made.status.success(), "{}", text(&made));
    let folder = temp.path().join("dx-notes");
    let path = folder.to_str().unwrap();
    let entry = folder.join("src/plugin.luau");
    let original = fs::read_to_string(&entry).unwrap();
    let binding = "ui.button(\"Start again\", \"reset\")";
    assert!(original.contains(binding));
    fs::write(
        &entry,
        original.replace(binding, "ui.button(\"Start again\", \"resett\")"),
    )
    .unwrap();
    let broken = heiko_plugin(&["test", path, "--json"], &source());
    assert_eq!(broken.status.code(), Some(1), "{}", text(&broken));
    let report: Vec<serde_json::Value> =
        serde_json::from_slice(&broken.stdout).unwrap();
    assert!(
        report[0]["tests"].as_array().unwrap().iter().any(|case| {
            case["name"] == "it greets by name, builds a step, and resets"
                && case["passed"] == false
        }),
        "{}",
        text(&broken)
    );
    fs::write(&entry, original).unwrap();

    fs::write(folder.join("tests/reset_button.luau"), r#"
local t = require("heiko").test
for _, width in ipairs({390, 1440}) do
    t.screen("starter_reset_button real click at " .. width, function(app)
        local run = t.run({})
        run:tool("dx_notes_greet", {name = "Ada"})
        t.equal(run.state.greeted, 1)
        app:resize(width, 900)
        app:render_tree(run:view().inspector)
        app:assert_hittable("Start again")
        app:take_tree_actions()
        app:click("Start again")
        local actions = app:take_tree_actions()
        t.equal(#actions, 1)
        local prefix = "luau/plugin/"
        t.equal(string.sub(actions[1].action, 1, #prefix), prefix)
        run:action(string.sub(actions[1].action, #prefix + 1), actions[1].args or {})
        t.equal(run.state.greeted, 0)
        t.equal(run:view(), {})
    end)
end
"#).unwrap();
    let clicked = heiko_plugin(
        &["test", path, "--filter", "starter_reset_button", "--json"],
        &source(),
    );
    assert!(clicked.status.success(), "{}", text(&clicked));
    let report: Vec<serde_json::Value> =
        serde_json::from_slice(&clicked.stdout).unwrap();
    let cases = report[0]["tests"].as_array().unwrap();
    assert_eq!(cases.len(), 2, "{}", text(&clicked));
    assert!(cases.iter().all(|case| case["passed"] == true));
}

#[test]
fn client_editor_resolver_types_command_preserves_legacy_output() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("garden");
    let out = dir.path().join(".heiko");
    fs::create_dir_all(package.join("src")).unwrap();
    fs::write(
        package.join("heiko.toml"),
        "name = \"garden\"\nversion = \"1.0.0\"\ndescription = \"Local layout\"\n[client]\napi = 1\n",
    ).unwrap();
    fs::write(
        package.join("src/client.luau"),
        "local h = require(\"heiko\")\nreturn h.ui.root { id = \"main\", render = function(_, _, body) return body end }\n",
    ).unwrap();
    let run = heiko_plugin(
        &[
            "types",
            package.to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
        ],
        &source(),
    );
    assert!(run.status.success(), "{}", text(&run));
    let map: serde_json::Value =
        serde_json::from_slice(&fs::read(out.join("resolution.json")).unwrap())
            .unwrap();
    assert_eq!(map["package"], "garden");
    assert_eq!(
        map["sources"]["src/client.luau"]["imports"][0]["target"],
        "heiko-client.luau"
    );
    assert!(out.join("heiko-provider.luau").is_file());
    let legacy = heiko_plugin(&["types"], &source());
    assert!(legacy.status.success(), "{}", text(&legacy));
    assert_eq!(legacy.stdout, heiko_luau_plugins::HEIKO_TYPES.as_bytes());
}

const CHECK_CLIENT_MANIFEST: &str = r#"
name = "garden"
version = "1.0.0"
description = "Strict fixture"
contract = "src/contract.luau"
[client]
api = 1
[client.imports.tasks]
service = "garden.tasks"
version = 1
queries = ["list"]
commands = ["finish"]
"#;

const CHECK_CLIENT_SCHEMA: &str = r#"
return {
    tasks = {
        version = 1, scope = "project",
        row = { title = "string", done = "boolean" },
        queries = { list = { returns = "rows", limit = 50 } },
        commands = { finish = { target = "row", returns = "row" } },
    },
}
"#;

const CHECK_CLIENT_SRC: &str = r#"
local h = require("heiko")
local tasks = h.services.tasks
return h.ui.project_page {
    id = "items", title = "Items",
    body = tasks.list():each(function(task)
        return h.ui.button(task.title, tasks.finish(task))
    end),
}
"#;

const CHECK_HOST_SRC: &str = r#"
local h = require("heiko")
return h.plugin {
    uses = {store = true},
    services = {tasks = {
        records = {prefix = "item/"},
        queries = {list = h.records.list},
        commands = {finish = function(task)
            local done: boolean = task.done
            return {done = not done}
        end},
    }},
}
"#;

fn strict_client_fixture(package: &Path) {
    fs::create_dir_all(package.join("src")).unwrap();
    for (file, source) in [
        ("heiko.toml", CHECK_CLIENT_MANIFEST),
        ("src/contract.luau", CHECK_CLIENT_SCHEMA),
        ("src/client.luau", CHECK_CLIENT_SRC),
        ("src/plugin.luau", CHECK_HOST_SRC),
    ] {
        fs::write(package.join(file), source).unwrap();
    }
}

fn strict_check(package: &Path, json: bool) -> Output {
    let mut args = vec!["check", package.to_str().unwrap()];
    if json {
        args.push("--json");
    }
    heiko_plugin(&args, &source())
}

fn diagnostics(output: &Output) -> Vec<serde_json::Value> {
    assert_eq!(output.status.code(), Some(1), "{}", text(output));
    assert!(output.stderr.is_empty(), "{}", text(output));
    let data: serde_json::Value =
        serde_json::from_slice(&output.stdout).unwrap();
    data[0]["diagnostics"]
        .as_array()
        .expect("structured diagnostics")
        .clone()
}

#[test]
fn client_check_diagnostics_names_the_original_line_and_the_declared_command() {
    let dir = tempfile::tempdir().unwrap();
    strict_client_fixture(dir.path());
    let valid = strict_check(dir.path(), false);
    assert!(valid.status.success(), "{}", text(&valid));
    assert!(text(&valid).contains("garden 1.0.0"));
    let valid = strict_check(dir.path(), true);
    assert!(valid.status.success(), "{}", text(&valid));
    let report: serde_json::Value =
        serde_json::from_slice(&valid.stdout).unwrap();
    assert_eq!(report[0]["name"], "garden");

    let edited = CHECK_CLIENT_SRC.replace("tasks.finish", "tasks.finsh");
    fs::write(dir.path().join("src/client.luau"), edited).unwrap();
    let text_result = strict_check(dir.path(), false);
    assert_eq!(text_result.status.code(), Some(1));
    assert!(text(&text_result).contains("src/client.luau:7:"));
    assert!(text(&text_result).contains("Use tasks.finish"));
    assert!(text(&text_result).contains("src/contract.luau:7:"));
    let result = strict_check(dir.path(), true);
    let errors = diagnostics(&result);
    let error = &errors[0];
    assert_eq!(errors.len(), 1, "{}", text(&result));
    assert_eq!(error["code"], "client_unknown_member");
    assert_eq!(error["package"], "garden");
    assert_eq!(error["role"], "client");
    assert_eq!(error["span"]["file"], "src/client.luau");
    assert_eq!(error["span"]["line"], 7);
    assert_eq!(
        error["expected_type"],
        "a declared service field or operation"
    );
    assert_eq!(error["related"]["file"], "src/contract.luau");
    assert!(
        error["span"]["end_column"].as_u64().unwrap()
            > error["span"]["column"].as_u64().unwrap()
    );
    assert!(!text(&result).contains(dir.path().to_str().unwrap()));
}

#[test]
fn client_check_diagnostics_checks_schema_graph_and_analyzer_before_startup() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path();
    strict_client_fixture(package);
    let invalid_host =
        CHECK_HOST_SRC.replace("finish = function", "missed = function");
    fs::write(package.join("src/plugin.luau"), invalid_host).unwrap();
    let output = strict_check(package, true);
    let mismatch = diagnostics(&output);
    assert!(
        mismatch.iter().any(|error| {
            error["code"] == "client_handler_mismatch"
                && error["role"] == "provider"
                && error["related"]["file"] == "src/contract.luau"
        }),
        "{}",
        text(&output)
    );

    strict_client_fixture(package);
    fs::write(
        package.join("heiko.toml"),
        CHECK_CLIENT_MANIFEST.replace("garden.tasks", "missing.tasks"),
    )
    .unwrap();
    assert_eq!(
        diagnostics(&strict_check(package, true))[0]["code"],
        "client_import_pin"
    );

    strict_client_fixture(package);
    fs::write(
        package.join("src/client.luau"),
        format!("local _ = require(\"helper\")\n{CHECK_CLIENT_SRC}"),
    )
    .unwrap();
    fs::write(
        package.join("src/helper.luau"),
        "return require(\"plugin\")",
    )
    .unwrap();
    let forbidden = diagnostics(&strict_check(package, true));
    assert_eq!(forbidden[0]["code"], "client_import");
    assert_eq!(forbidden[0]["span"]["file"], "src/helper.luau");
    assert_eq!(forbidden[0]["span"]["line"], 1);

    strict_client_fixture(package);
    fs::write(
        package.join("src/plugin.luau"),
        "error(\"PRIVATE_FIXTURE_STARTUP_MARKER\")\n",
    )
    .unwrap();
    fs::write(
        package.join("src/contract.luau"),
        "return { tasks = make_contract() }\n",
    )
    .unwrap();
    let refused = strict_check(package, true);
    assert_eq!(diagnostics(&refused)[0]["code"], "client_contract");
    assert!(!text(&refused).contains("PRIVATE_FIXTURE_STARTUP_MARKER"));
    assert!(!text(&refused).contains(package.to_str().unwrap()));

    strict_client_fixture(package);
    let missing = Command::new(HEIKO_PLUGIN)
        .args(["check", "--json", package.to_str().unwrap()])
        .env(
            "HEIKO_LUAU_ANALYZE",
            dir.path().join("not-installed-analyzer"),
        )
        .output()
        .unwrap();
    assert_eq!(
        diagnostics(&missing)[0]["code"],
        "client_analyzer_unavailable"
    );
    assert!(!text(&missing).contains("not-installed-analyzer"));

    fs::write(
        package.join("src/client.luau"),
        format!("--!nocheck\n{CHECK_CLIENT_SRC}"),
    )
    .unwrap();
    assert_eq!(
        diagnostics(&strict_check(package, true))[0]["code"],
        "client_strict_mode"
    );
}

const CLIENT_FIXTURE_TESTS: &str = r#"
local t = require("heiko").test
local tasks = t.service("tasks")
local function expect_error(run, field)
    local ok, message = pcall(run)
    assert(not ok, "bad fixture was accepted")
    assert(string.find(tostring(message), field, 1, true) ~= nil, tostring(message))
end

t.screen("mounted checklist", function(app)
    app:phone()
    local invoice = {id = "9007199254740993", revision = "r7", title = "Invoice", done = false}
    local page = t.mount(app, {project = "garden", records = {[tasks] = {invoice}}})
    app:assert_text("Finish Invoice")
    t.equal(page:record(tasks, "9007199254740993"), invoice)
    app:desktop()
    app:assert_text("Finish Invoice")
    t.equal(page:record(tasks, "9007199254740993"), invoice)
    app:assert_layout_clean()
end)

t.screen("isolated fixture guards", function(app)
    local invoice = {id = "9007199254740993", revision = "r7", title = "Invoice", done = false}
    local bad = table.clone(invoice)
    bad.done = "no"
    expect_error(function()
        t.mount(app, {project = "garden", records = {[tasks] = {bad}}})
    end, "fixture.records.tasks[1].done")
    expect_error(function()
        t.mount(app, {project = "garden", records = {[tasks] = {invoice, invoice}}})
    end, "fixture.records.tasks[2].id")
    expect_error(function()
        local unknown = t.service("undeclared")
        t.mount(app, {project = "garden", records = {[unknown] = {invoice}}})
    end, "fixture.services.undeclared")
    expect_error(function()
        t.mount(app, {project = "garden", records = {[{}] = {invoice}}})
    end, "test.service reference")
    local page = t.mount(app, {project = "garden"})
    app:assert_text("No records")
    t.equal(page:record(tasks, invoice.id), json.null)
    t.mount(app, {project = "garden", reads = {[tasks] = "denied"}})
    app:assert_text("Access to records was denied")
    expect_error(function() page:record(tasks, invoice.id) end, "mount expired")
end)
"#;

fn checklist_source() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../heiko-demo/tests/fixtures/client-checklist")
}

fn checklist_tests(package: &Path) {
    fs::create_dir_all(package.join("tests")).unwrap();
    fs::write(package.join("tests/checklist.luau"), CLIENT_FIXTURE_TESTS)
        .unwrap();
}

fn checklist_pin(provider: &Path, consumer: &Path) {
    use std::collections::BTreeMap;

    use heiko_luau_plugins_host::{
        client_fixture::PIN_FILE,
        client_pins::SchemaPins,
        packages,
    };
    use heiko_ui_client::{
        PackageId,
        resolve::{PublishedService, Resolutions, resolve},
    };

    let schema = packages::read(provider)
        .unwrap()
        .public_contract()
        .unwrap()
        .unwrap()
        .schema;
    let inventory = [PublishedService {
        provider: PackageId::new("garden-records"),
        name: "garden-records.tasks".to_owned(),
        schema: schema.0["tasks"].clone(),
    }];
    let layout = packages::read(consumer).unwrap();
    let manifest = layout.manifest.client.unwrap();
    let pins = resolve(
        &PackageId::new(layout.manifest.name),
        &[],
        &inventory,
        &BTreeMap::new(),
        manifest.imports.clone(),
        &Resolutions::new(),
    )
    .unwrap();
    SchemaPins::from_resolutions(&pins)
        .save(&consumer.join(PIN_FILE), &manifest.imports)
        .unwrap();
}

#[test]
fn client_fixture_mount_uses_real_provider_and_validates_isolated_cases() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("provider");
    copy(&checklist_source().join("provider"), &package);
    checklist_tests(&package);
    let path = package.to_str().unwrap();
    for prefix in ["test-record/", "another-private-prefix/"] {
        let original = fs::read_to_string(
            checklist_source().join("provider/src/plugin.luau"),
        )
        .unwrap();
        fs::write(
            package.join("src/plugin.luau"),
            original.replace("test-record/", prefix),
        )
        .unwrap();
        let chosen = heiko_plugin(
            &[
                "test",
                path,
                "--filter",
                "mounted checklist",
                "--jobs",
                "2",
                "--verbose",
            ],
            &source(),
        );
        assert!(chosen.status.success(), "{}", text(&chosen));
        assert!(text(&chosen).contains("mounted checklist"));
        assert!(!text(&chosen).contains("isolated fixture guards"));
    }
    let all =
        heiko_plugin(&["test", path, "--jobs", "2", "--verbose"], &source());
    assert!(all.status.success(), "{}", text(&all));
    assert!(text(&all).contains("mounted checklist"));
    assert!(text(&all).contains("isolated fixture guards"));
}

#[test]
fn client_fixture_mount_loads_a_pinned_layout_without_its_provider() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("layout");
    copy(&checklist_source().join("layout"), &package);
    checklist_pin(&checklist_source().join("provider"), &package);
    checklist_tests(&package);
    let result = heiko_plugin(
        &[
            "test",
            package.to_str().unwrap(),
            "--jobs",
            "2",
            "--verbose",
        ],
        &source(),
    );
    assert!(result.status.success(), "{}", text(&result));
    assert!(text(&result).contains("mounted checklist"));
    assert!(text(&result).contains("isolated fixture guards"));
}

const PRESS_VIEW: &str = r#"
local h = require("heiko")
local ui = h.ui
local tasks = h.services.tasks
return ui.project_page {
    id = "tasks", title = "Semantic controls",
    body = tasks.list():each(function(task)
        local button = ui.button("Finish", tasks.finish(task))
        if task.id == "b" then
            return ui.stack({ui.text("Wrapped"), button})
        end
        return button
    end),
}
"#;

const PRESS_SPEC: &str = r#"
local t = require("heiko").test
local tasks = t.service("tasks")
local A = {id = "a", revision = "r4", title = "Same label", done = false}
local B = {id = "b", revision = "r7", title = "Same label", done = false}

local function fails(run, message)
    local ok, why = pcall(run)
    assert(not ok, "an inaccessible control produced a request")
    assert(string.find(tostring(why), message, 1, true) ~= nil, tostring(why))
end

local function fixture(app, reverse)
    return t.mount(app, {project = "garden", records = {[tasks] = {A, B}}, reverse = reverse})
end

t.screen("semantic press finds the exact row without delivering", function(app)
    app:phone()
    for _, reverse in ipairs({true, false}) do
        local page = fixture(app, reverse)
        local request = page:press(tasks.finish, "b")
        assert(#request.id == 36)
        t.equal(request.provider, "garden-records")
        t.equal(request.service, "garden-records.tasks")
        t.equal(request.host, "test-host")
        t.equal(request.project, "garden")
        t.equal(request.command, "finish")
        t.equal(request.record, "b")
        t.equal(request.expected, "r7")
        t.equal(page:record(tasks, "a"), A)
        t.equal(page:record(tasks, "b"), B)
        fails(function() page:press(tasks.finish, "b") end, "disabled")
        fails(function() page:press(tasks.finish, "missing") end, "no live control")
        fails(function() page:press(tasks.finsh, "b") end, "not imported")
    end
end)

t.screen("semantic press refuses covered and expired controls", function(app)
    app:phone()
    local page = fixture(app, false)
    app:key("ctrl+k")
    fails(function() page:press(tasks.finish, "b") end, "covers the control")
    app:key("escape")
    t.equal(page:press(tasks.finish, "b").expected, "r7")
    local second = fixture(app, true)
    fails(function() page:press(tasks.finish, "a") end, "mount expired")
    t.equal(second:press(tasks.finish, "a").expected, "r4")
end)
"#;

#[test]
fn client_semantic_press_uses_native_bindings_across_labels_and_layouts() {
    let dir = tempfile::tempdir().unwrap();
    let fixture = checklist_source();
    for name in ["provider", "layout"] {
        let package = dir.path().join(name);
        copy(&fixture.join(name), &package);
        if name == "layout" {
            checklist_pin(&fixture.join("provider"), &package);
        }
        let view = if name == "layout" {
            PRESS_VIEW
                .replace("\"Finish\"", "\"Archive\"")
                .replace("ui.stack", "ui.row")
        } else {
            PRESS_VIEW.to_owned()
        };
        fs::write(package.join("src/client.luau"), view).unwrap();
        fs::create_dir_all(package.join("tests")).unwrap();
        fs::write(package.join("tests/press.luau"), PRESS_SPEC).unwrap();
        let result = heiko_plugin(
            &["test", package.to_str().unwrap(), "--verbose"],
            &source(),
        );
        assert!(result.status.success(), "{}", text(&result));
        assert!(text(&result).contains("semantic press finds the exact row"));
        assert!(
            text(&result).contains(
                "semantic press refuses covered and expired controls"
            )
        );
    }
}

#[test]
fn client_semantic_press_rejects_ambiguous_controls_and_retargeted_rows() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("provider");
    copy(&checklist_source().join("provider"), &package);
    let two = PRESS_VIEW.replace(
        r#"local button = ui.button("Finish", tasks.finish(task))"#,
        r#"local button = ui.row({
            ui.button("Finish", tasks.finish(task), "first"),
            ui.button("Finish", tasks.finish(task), "second"),
        })"#,
    );
    fs::write(package.join("src/client.luau"), &two).unwrap();
    fs::create_dir_all(package.join("tests")).unwrap();
    fs::write(package.join("tests/press.luau"), r#"
local t = require("heiko").test
local tasks = t.service("tasks")
t.screen("disambiguate a native control", function(app)
    local page = t.mount(app, {project = "garden", records = {[tasks] = {
        {id = "a", revision = "r4", title = "Same", done = false},
        {id = "b", revision = "r7", title = "Same", done = false},
    }}})
    local ok, why = pcall(function() page:press(tasks.finish, "b") end)
    assert(not ok and string.find(tostring(why), "multiple matching controls", 1, true), tostring(why))
    t.equal(page:press(tasks.finish, "b", {instance = "second"}).expected, "r7")
end)
"#).unwrap();
    let selected = package.to_str().unwrap();
    let good = heiko_plugin(&["test", selected, "--verbose"], &source());
    assert!(good.status.success(), "{}", text(&good));

    let negative = two
        .replace(
            "return ui.project_page",
            "local first = nil\nreturn ui.project_page",
        )
        .replace(
            "local button = ui.row({",
            "first = first or task\nlocal button = ui.row({",
        )
        .replace("tasks.finish(task)", "tasks.finish(first)");
    fs::write(package.join("src/client.luau"), negative).unwrap();
    let bad = heiko_plugin(&["test", selected, "--verbose"], &source());
    assert_eq!(bad.status.code(), Some(1), "{}", text(&bad));
    assert!(
        text(&bad).contains("row control uses a different row"),
        "{}",
        text(&bad)
    );
}

const FIXTURE_DELIVERY: &str = r#"
local t = require("heiko").test
local tasks = t.service("tasks")
local A = {id = "a", revision = "r4", title = "Mail", done = false}
local B = {id = "b", revision = "r7", title = "Invoice", done = false}
local visible = "__DONE_LABEL__"

local function mount(app)
    return t.mount(app, {
        project = "garden",
        records = {[tasks] = {A, B}},
        commands = {[tasks] = {finish = {done = true}}},
    })
end

local function proof(page, expected_writes)
    t.equal(page:record(tasks, "a"), A)
    local stored = page:record(tasks, "b")
    t.equal(stored.done, true)
    assert(stored.revision ~= B.revision)
    t.equal(page:stats().writes, expected_writes)
end

t.screen("delivery converges in both orders", function(app)
    for _, order in ipairs({"answer_first", "data_first"}) do
        local page = mount(app)
        local request = page:press(tasks.finish, "b")
        t.equal(request.expected, "r7")
        t.equal(page:stats().operations, 1)
        t.equal(page:stats().writes, 0)
        t.equal(page:state(request), "queued")
        if order == "answer_first" then
            t.equal(page:deliver(request, {hold_refresh = true}).status, "ok")
            proof(page, 1)
            t.equal(page:state(request), "applied_awaiting_refresh")
            app:assert_text("Finish Invoice")
            page:release(request, "refresh")
        else
            local pending = page:deliver(request, {order = order, hold_answer = true})
            t.equal(pending.status, "waiting")
            proof(page, 1)
            app:assert_text(visible)
            t.equal(page:state(request), "waiting")
            page:release(request, "answer")
        end
        t.equal(page:state(request), "complete")
        t.equal(page:stats().notifications, 1)
        app:assert_text(visible)
        t.equal(page:deliver(request).status, "ok")
        t.equal(page:stats().notifications, 1)
        proof(page, 1)
    end
end)

t.screen("delivery isolates delays, drop, conflict and detachment", function(app)
    local page = mount(app)
    local original = page:press(tasks.finish, "b")
    local attempt = page:deliver(original, {drop_answer = true, delay_ms = 15})
    t.equal(attempt.status, "waiting")
    t.equal(page:state(original), "waiting")
    proof(page, 1)
    app:assert_text("Finish Invoice")
    t.equal(page:advance(14).time, 14)
    app:assert_text("Finish Invoice")
    page:advance(1)
    app:assert_text(visible)
    t.equal(page:state(original), "waiting")
    t.equal(page:deliver(original).id, original.id)
    t.equal(page:state(original), "complete")
    proof(page, 1)

    page = mount(app)
    local stale = page:press(tasks.finish, "b")
    local newer = table.clone(B)
    newer.revision = "opaque-newer"
    page:replace_record(tasks, newer)
    t.equal(page:deliver(stale).status, "conflict")
    t.equal(page:state(stale), "conflict")
    t.equal(page:record(tasks, "b"), newer)
    t.equal(page:stats().writes, 0)
    local other = page:press(tasks.finish, "a")
    t.equal(page:deliver(other, {reject = true}).status, "denied")
    t.equal(page:deliver(other).status, "denied")
    t.equal(page:record(tasks, "a"), A)
    t.equal(page:stats().writes, 0)

    page = mount(app)
    local foreign = pcall(function() page:deliver(stale) end)
    assert(not foreign, "foreign request accepted")
    local current = page:press(tasks.finish, "b")
    local imitation = pcall(function() page:deliver(table.clone(current)) end)
    assert(not imitation, "copied request accepted")
    page:detach()
    t.equal(page:deliver(current).status, "ok")
    t.equal(page:state(current), "complete")
    t.equal(page:stats().notifications, 0)
    proof(page, 1)
end)
"#;

#[test]
fn client_scripted_delivery_exercises_the_real_and_layout_only_fixture() {
    let dir = tempfile::tempdir().unwrap();
    let fixture = checklist_source();
    for (name, label) in [
        ("provider", "Completed Invoice"),
        ("layout", "Done Invoice"),
    ] {
        let package = dir.path().join(name);
        copy(&fixture.join(name), &package);
        if name == "layout" {
            checklist_pin(&fixture.join("provider"), &package);
        }
        fs::create_dir_all(package.join("tests")).unwrap();
        fs::write(
            package.join("tests/delivery.luau"),
            FIXTURE_DELIVERY.replace("__DONE_LABEL__", label),
        )
        .unwrap();
        let result = heiko_plugin(
            &["test", package.to_str().unwrap(), "--verbose"],
            &source(),
        );
        assert!(result.status.success(), "{}", text(&result));
        assert!(text(&result).contains("delivery converges in both orders"));
        assert!(text(&result).contains(
            "delivery isolates delays, drop, conflict and detachment"
        ));
    }
    let package = dir.path().join("provider");
    let path = package.join("src/plugin.luau");
    let implementation = fs::read_to_string(&path).unwrap();
    let false_success =
        implementation.replace("return { done = true }", "return {}");
    assert_ne!(implementation, false_success);
    fs::write(path, false_success).unwrap();
    let negative = heiko_plugin(
        &[
            "test",
            package.to_str().unwrap(),
            "--filter",
            "delivery converges in both orders",
            "--verbose",
        ],
        &source(),
    );
    assert_eq!(negative.status.code(), Some(1), "{}", text(&negative));
    let failure = text(&negative);
    assert!(
        failure.contains("delivery converges in both orders")
            && failure.contains("true"),
        "{failure}"
    );
}

const CHECKLIST_PROPERTY: &str =
    "checklist workflow agrees with authoritative rows and a pending map";

fn checklist_workflow(root: &Path, name: &str) -> std::path::PathBuf {
    let fixture = checklist_source();
    let package = root.join(name);
    copy(&fixture.join(name), &package);
    if name == "layout" {
        checklist_pin(&fixture.join("provider"), &package);
    }
    fs::create_dir_all(package.join("tests")).unwrap();
    fs::copy(
        fixture.join("workflow/checklist.luau"),
        package.join("tests/checklist.luau"),
    )
    .unwrap();
    package
}

fn run_checklist_workflow(
    package: &Path,
    additional: &[&str],
) -> (Output, Vec<serde_json::Value>) {
    let mut args =
        vec!["test", package.to_str().unwrap(), "--jobs", "1", "--json"];
    args.extend_from_slice(additional);
    let result = heiko_plugin(&args, &source());
    let report: Vec<serde_json::Value> = serde_json::from_slice(&result.stdout)
        .unwrap_or_else(|error| panic!("{error}: {}", text(&result)));
    assert_eq!(report.len(), 1, "{}", text(&result));
    let tests = report[0]["tests"]
        .as_array()
        .unwrap_or_else(|| panic!("{}", text(&result)))
        .clone();
    assert!(!tests.is_empty(), "{}", text(&result));
    (result, tests)
}

#[test]
fn client_screen_property_covers_both_layouts() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["provider", "layout"] {
        let package = checklist_workflow(dir.path(), name);
        let (result, tests) = run_checklist_workflow(
            &package,
            &["--seed", "20261212", "--cases", "80"],
        );
        assert!(result.status.success(), "{}", text(&result));
        assert_eq!(tests.len(), 3, "{}", text(&result));
        let property = tests
            .iter()
            .find(|case| case["name"] == CHECKLIST_PROPERTY)
            .unwrap();
        assert_eq!(property["cases"], 80, "{}", text(&result));
        assert!(tests.iter().any(|case| case["name"]
            == "checklist uses the same records at all seven breakpoints"));
        assert!(tests.iter().any(|case| case["name"]
            == "same-index revision change retains the submitted base"));
    }
}

#[test]
fn client_screen_property_rejects_mutations_and_replays_the_shrink() {
    let dir = tempfile::tempdir().unwrap();
    let package = checklist_workflow(dir.path(), "provider");
    let client = package.join("src/client.luau");
    let original = fs::read_to_string(&client).unwrap();
    let retargeted = original
        .replace(
            "return ui.project_page",
            "local first\nreturn ui.project_page",
        )
        .replace(
            "if task.done then",
            "first = first or task\n\t\tif task.done then",
        )
        .replace("tasks.finish(task)", "tasks.finish(first)");
    assert_ne!(original, retargeted);
    fs::write(&client, retargeted).unwrap();
    let (result, tests) = run_checklist_workflow(
        &package,
        &["--filter", "same-index revision change"],
    );
    assert_eq!(result.status.code(), Some(1), "{}", text(&result));
    assert_eq!(tests[0]["passed"], false, "{}", text(&result));
    assert!(
        text(&result).contains("row control uses a different row"),
        "{}",
        text(&result)
    );
    fs::write(&client, original).unwrap();

    let host = package.join("src/plugin.luau");
    let original = fs::read_to_string(&host).unwrap();
    let false_success = original.replace("return { done = true }", "return {}");
    assert_ne!(original, false_success);
    fs::write(&host, false_success).unwrap();
    let (result, tests) = run_checklist_workflow(
        &package,
        &[
            "--filter",
            CHECKLIST_PROPERTY,
            "--seed",
            "20261212",
            "--cases",
            "80",
        ],
    );
    assert_eq!(result.status.code(), Some(1), "{}", text(&result));
    assert_eq!(tests.len(), 1);
    assert_eq!(tests[0]["name"], CHECKLIST_PROPERTY);
    assert!(
        tests[0]["shrinks"].as_u64().is_some_and(|count| count > 0),
        "{}",
        text(&result)
    );
    let failure = tests[0]["error"].as_str().unwrap();
    assert!(failure.contains("authoritative state"), "{failure}");
    let replay = failure
        .lines()
        .find_map(|line| {
            line.strip_prefix("reproduce: { reproduce = \"")?
                .strip_suffix("\" }")
        })
        .unwrap_or_else(|| panic!("{failure}"));
    let (result, tests) = run_checklist_workflow(
        &package,
        &["--filter", CHECKLIST_PROPERTY, "--reproduce", replay],
    );
    assert_eq!(result.status.code(), Some(1), "{}", text(&result));
    assert_eq!(tests.len(), 1);
    assert_eq!(tests[0]["name"], CHECKLIST_PROPERTY);
    assert!(
        tests[0]["error"]
            .as_str()
            .unwrap()
            .contains("authoritative state")
    );
    fs::write(&host, original).unwrap();

    let workflow = package.join("tests/checklist.luau");
    let original = fs::read_to_string(&workflow).unwrap();
    let seam = "\treturn page\nend";
    assert_eq!(original.matches(seam).count(), 1);
    for (adapter, expectation, name) in [
        (
            r#"
    local faulty = table.clone(page)
    function faulty:deliver(request, options)
        local row = page:record(tasks, request.record)
        if row.revision ~= request.expected then
            row.revision = request.expected
            page:replace_record(tasks, row)
        end
        return page:deliver(request, options)
    end
    return faulty
end"#,
            "stale revision must conflict",
            "same-index revision change",
        ),
        (
            r#"
    local faulty = table.clone(page)
    function faulty:deliver(request, options)
        local ok, result = pcall(function() return page:deliver(request, options) end)
        if not ok and string.find(tostring(result), "has expired", 1, true) then
            return { status = "ok", id = request.id }
        end
        assert(ok, tostring(result))
        return result
    end
    return faulty
end"#,
            "previous mount's request escaped",
            "same-index revision change",
        ),
    ] {
        fs::write(&workflow, original.replace(seam, adapter)).unwrap();
        let (result, tests) =
            run_checklist_workflow(&package, &["--filter", name]);
        assert_eq!(result.status.code(), Some(1), "{}", text(&result));
        assert_eq!(tests.len(), 1);
        assert_eq!(tests[0]["passed"], false);
        assert!(
            tests[0]["error"].as_str().unwrap().contains(expectation),
            "{}",
            text(&result)
        );
    }
}

#[test]
fn client_harness_root_uses_verified_archives_and_reports_the_actual_owner() {
    use heiko_demo::screen_harness::{
        ScreenPlatform,
        ScreenProfile,
        ScreenRoot,
        screen_runner_with,
    };
    use heiko_ui_client::ContributionId;

    let dir = tempfile::tempdir().unwrap();
    let files = dir.path().join("tests");
    fs::create_dir(&files).unwrap();

    let archive = |name: &str, body: bool| {
        let folder = dir.path().join(name);
        fs::create_dir_all(folder.join("src")).unwrap();
        fs::write(folder.join("heiko.toml"), format!("name = {name:?}\nversion = \"0.1.0\"\ndescription = \"Test root\"\n\n[client]\napi = 1\n")).unwrap();
        let child = if body { ", body" } else { "" };
        fs::write(
            folder.join("src/client.luau"),
            format!(
                r#"
local ui = require("heiko").ui
return ui.root {{
    id = "window",
    render = function(_, _, body)
        return ui.stack({{ {{ piece = "text", text = {name:?} }}{child} }})
    end,
}}
"#
            ),
        )
        .unwrap();
        let target = dir.path().join(format!("{name}.bundle"));
        let pack = heiko_plugin(
            &[
                "pack-client",
                folder.to_str().unwrap(),
                "--out",
                target.to_str().unwrap(),
            ],
            &source(),
        );
        assert!(pack.status.success(), "{}", text(&pack));
        target
    };
    let red = archive("root-red", true);
    let blue = archive("root-blue", false);
    let open = |path: &Path| {
        let verified =
            heiko_ui_rune::shell::packaged_root::read_archive(path).unwrap();
        let expected = verified.metadata().package.as_str().to_owned();
        let digest = verified.digest().to_owned();
        let runner = screen_runner_with(ScreenProfile {
            root: ScreenRoot::Archive {
                verified,
                contribution: ContributionId::new("window"),
            },
            platform: ScreenPlatform::Desktop,
        });
        (runner.start().unwrap(), expected, digest)
    };
    let (mut r, red_owner, red_digest) = open(&red);
    let (mut b, blue_owner, blue_digest) = open(&blue);
    for op in [
        serde_json::json!({"op":"open","screen":"inbox"}),
        serde_json::json!({"op":"resize","width":760,"height":600}),
        serde_json::json!({"op":"reset"}),
    ] {
        r.call(op.clone()).unwrap();
        b.call(op).unwrap();
        for (session, owner, digest, body) in [
            (&mut r, &red_owner, &red_digest, true),
            (&mut b, &blue_owner, &blue_digest, false),
        ] {
            let root = session.call(serde_json::json!({"op":"root"})).unwrap();
            assert_eq!(root["kind"], "luau");
            assert_eq!(root["owner"]["package"], *owner);
            assert_eq!(root["owner"]["contribution"], "window");
            assert_eq!(root["digest"], *digest);
            assert_eq!(root["body_adapter"], body);
            assert_eq!(root["platform"], "desktop");
        }
    }
    let native = screen_runner_with(ScreenProfile::default())
        .start()
        .unwrap()
        .call(serde_json::json!({"op":"root"}))
        .unwrap();
    assert_eq!(native["kind"], "native");
    assert!(native["owner"].is_null());
    assert!(!native["body_adapter"].as_bool().unwrap());

    let invalid_phone = screen_runner_with(ScreenProfile {
        root: ScreenRoot::Native,
        platform: ScreenPlatform::Phone,
    })
    .start();
    assert!(
        matches!(invalid_phone, Err(error) if error.contains("found desktop plugins"))
    );

    let test = files.join("expected.luau");
    fs::write(&test, format!(r#"
local t = require("heiko").test
t.screen("client_harness_root cold phone", function(app)
    app:open("inbox")
    local function check()
        local root = app:root()
        assert(root.kind == "luau" and root.platform == "phone", "a registry-free phone must mount its selected root")
        assert(root.owner.package == {red_owner:?} and root.owner.contribution == "window", "the screen mounted the wrong owner")
        assert(root.digest == {red_digest:?} and root.body_adapter, "the selected digest or native body was missing")
    end
    check()
    app:reset()
    check()
    app:fresh()
    assert(app:root().kind == "native" and app:root().selected_owner.package == {red_owner:?})
    app:open("inbox")
    check()
end)
"#)).unwrap();
    let testing = |bundle: &Path, filter: &str, extra: &[&str]| {
        let mut args = vec![
            "test",
            files.to_str().unwrap(),
            "--filter",
            filter,
            "--screen-platform",
            "phone",
            "--screen-root",
            bundle.to_str().unwrap(),
        ];
        args.extend_from_slice(extra);
        heiko_plugin(&args, &source())
    };
    let positive = testing(&red, "client_harness_root", &[]);
    assert!(positive.status.success(), "{}", text(&positive));
    assert!(text(&positive).contains("1 passed"), "{}", text(&positive));
    let wrong_root = testing(&blue, "client_harness_root", &[]);
    assert_eq!(wrong_root.status.code(), Some(1), "{}", text(&wrong_root));
    assert!(
        text(&wrong_root).contains("wrong owner"),
        "{}",
        text(&wrong_root)
    );
    let missing = testing(
        &red,
        "client_harness_root",
        &["--screen-contribution", "missing"],
    );
    assert_eq!(missing.status.code(), Some(1), "{}", text(&missing));
    assert!(
        text(&missing).contains(
            "root-red was asked for missing, but mounted root-red/window"
        ),
        "{}",
        text(&missing)
    );
    let zero = testing(&red, "test_that_isnt_registered", &[]);
    assert_eq!(zero.status.code(), Some(1), "{}", text(&zero));

    let packaged = dir.path().join("packaged.bundle");
    let bundled_source =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../client/default");
    let result = heiko_plugin(
        &[
            "pack-client",
            bundled_source.to_str().unwrap(),
            "--out",
            packaged.to_str().unwrap(),
        ],
        &source(),
    );
    assert!(result.status.success(), "{}", text(&result));
    let expected_digest =
        fs::read_to_string(packaged.with_extension("sha256")).unwrap();
    fs::write(
        &test,
        format!(
            r#"
local t = require("heiko").test
t.screen("client_harness_root selects the bundled package", function(app)
    app:open("inbox")
    local root = app:root()
    assert(root.kind == "luau")
    assert(root.owner.package == "heiko-default-root")
    assert(root.digest == {:?} and root.body_adapter)
end)
"#,
            expected_digest.trim()
        ),
    )
    .unwrap();
    let packaged_session = Command::new(HEIKO_PLUGIN)
        .args([
            "test",
            files.to_str().unwrap(),
            "--screen-root",
            "packaged",
            "--filter",
            "client_harness_root",
        ])
        .env("HEIKO_CLIENT_BUNDLE", &packaged)
        .env("HEIKO_PLUGINS_DIR", source())
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert!(
        packaged_session.status.success(),
        "{}",
        text(&packaged_session)
    );
    assert!(
        text(&packaged_session).contains("1 passed"),
        "{}",
        text(&packaged_session)
    );

    let mut corrupted = fs::read(&red).unwrap();
    corrupted.push(0);
    fs::write(&red, corrupted).unwrap();
    let invalid = testing(&red, "client_harness_root", &[]);
    assert_eq!(invalid.status.code(), Some(1), "{}", text(&invalid));
    assert!(
        text(&invalid).contains("could not verify screen bundle")
            && text(&invalid).contains("digest"),
        "{}",
        text(&invalid)
    );
}

#[test]
fn client_export_editor_uses_the_same_local_pin_and_definition_with_or_without_a_lock()
 {
    use std::collections::BTreeMap;

    use heiko_luau_plugins_host::{client_pins::SchemaPins, packages};
    use heiko_ui_client::{
        PackageId,
        imports::ServiceImport,
        resolve::{PublishedService, resolve},
    };
    use serde_json::Value;

    let root = tempfile::tempdir().unwrap();
    let source_package = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../heiko-demo/tests/fixtures/client-checklist/provider");
    let implicit = root.path().join("implicit/garden-records");
    let explicit = root.path().join("explicit/garden-records");
    let pinned = root.path().join("pinned/garden-records");
    for package in [&implicit, &explicit, &pinned] {
        copy(&source_package, package);
    }
    let original =
        fs::read_to_string(source_package.join("heiko.toml")).unwrap();
    let without_import =
        original.split("[client.imports.tasks]").next().unwrap();
    fs::write(implicit.join("heiko.toml"), without_import).unwrap();
    let external = r#"
[client.imports.external]
service = "outside.tasks"
version = 1
queries = ["list"]
"#;
    fs::write(
        pinned.join("heiko.toml"),
        format!("{without_import}{external}"),
    )
    .unwrap();

    let provider = PackageId::new("garden-records");
    let outside = PackageId::new("outside");
    let files = packages::read(&pinned).unwrap();
    let local_schema =
        files.public_contract().unwrap().unwrap().schema.0["tasks"].clone();
    let external_inventory = PublishedService {
        provider: outside.clone(),
        name: "outside.tasks".into(),
        schema: local_schema.clone(),
    };
    let locked = |imports: &BTreeMap<String, ServiceImport>,
                  extras: Vec<PublishedService>| {
        let resolved = resolve(
            &provider,
            &[],
            &extras,
            &BTreeMap::new(),
            imports.clone(),
            &BTreeMap::new(),
        )
        .unwrap();
        SchemaPins::from_resolutions(&resolved)
    };
    let lock = pinned.join(heiko_plugin::client_editor::PIN_FILE);
    let manifest = files.manifest.client.unwrap().imports;
    locked(&manifest, vec![external_inventory.clone()])
        .save(&lock, &manifest)
        .unwrap();

    let run = |verb: &str, package: &Path| {
        let path = package.to_str().unwrap();
        let args = if verb == "check" {
            vec![verb, "--json", path]
        } else {
            vec![verb, path]
        };
        heiko_plugin(&args, &source())
    };
    let mut generated = Vec::new();
    let mut definition = None;
    for package in [&implicit, &explicit, &pinned] {
        for verb in ["types", "check"] {
            let output = run(verb, package);
            assert!(output.status.success(), "{}", text(&output));
        }
        let module =
            fs::read_to_string(package.join(".heiko/heiko-client.luau"))
                .unwrap();
        assert!(module.contains("read tasks:"));
        assert!(module.contains("read finish:"));
        assert!(!module.contains("read store:"));
        if *package == pinned {
            assert!(module.contains("read external:"));
        }
        let map: Value = serde_json::from_slice(
            &fs::read(package.join(".heiko/resolution.json")).unwrap(),
        )
        .unwrap();
        let actual = &map["definitions"]["services.tasks.commands.finish"];
        assert_eq!(actual["file"], "src/contract.luau");
        if let Some(other) = &definition {
            assert_eq!(other, actual);
        } else {
            definition = Some(actual.clone());
        }
        generated.push(module);
    }
    assert_eq!(generated[0], generated[1]);

    let client_path = implicit.join("src/client.luau");
    let client = fs::read_to_string(&client_path).unwrap();
    let typo = client.replace("tasks.finish", "tasks.finsh");
    assert_ne!(typo, client);
    fs::write(client_path, typo).unwrap();
    let failed = run("check", &implicit);
    assert!(!failed.status.success());
    let diagnostics: Value = serde_json::from_slice(&failed.stdout).unwrap();
    let failure = &diagnostics[0]["diagnostics"][0];
    assert_eq!(failure["span"]["file"], "src/client.luau");
    assert_eq!(failure["suggestion"], "Use tasks.finish");
    assert_eq!(failure["related"], definition.unwrap());

    fs::write(
        explicit.join("heiko.toml"),
        original.replace("commands = [\"finish\"]", "commands = []"),
    )
    .unwrap();
    let narrowed = run("check", &explicit);
    assert!(!narrowed.status.success());
    let diagnostics: Value = serde_json::from_slice(&narrowed.stdout).unwrap();
    assert_eq!(
        diagnostics[0]["diagnostics"][0]["span"]["file"],
        "src/client.luau"
    );

    fs::write(pinned.join("heiko.toml"), format!("{original}{external}"))
        .unwrap();
    let requests = packages::read(&pinned)
        .unwrap()
        .manifest
        .client
        .unwrap()
        .imports;
    fs::remove_file(&lock).unwrap();
    locked(
        &requests,
        vec![
            external_inventory,
            PublishedService {
                provider: outside,
                name: "garden-records.tasks".into(),
                schema: local_schema,
            },
        ],
    )
    .save(&lock, &requests)
    .unwrap();
    let mismatched = run("check", &pinned);
    assert!(!mismatched.status.success(), "{}", text(&mismatched));
    let diagnostics: Value =
        serde_json::from_slice(&mismatched.stdout).unwrap();
    assert_eq!(
        diagnostics[0]["diagnostics"][0]["code"],
        "client_import_pin"
    );
    assert_eq!(
        diagnostics[0]["diagnostics"][0]["span"]["file"],
        "heiko.toml"
    );
}

#[cfg(unix)]
#[test]
fn client_pin_command_creates_and_explicitly_updates_deterministic_offline_pins()
 {
    use std::os::unix::fs::PermissionsExt;

    use serde_json::Value;

    let root = tempfile::tempdir().unwrap();
    let first = root.path().join("first/pin-layout");
    let second = root.path().join("second/pin-layout");
    let first_provider = root.path().join("providers/checklist");
    let alternate = root.path().join("alternates/checklist");
    let original = r#"name = "pin-layout"
version = "1.0.0"
description = "Pinned checklist"
[client]
api = 1
[client.imports.tasks]
service = "checklist.tasks"
version = 1
queries = ["list"]
[client.imports.optional]
service = "elsewhere.list"
version = 1
queries = ["list"]
optional = true
"#;
    for package in [&first, &second] {
        fs::create_dir_all(package.join("src")).unwrap();
        fs::write(package.join("heiko.toml"), original).unwrap();
        fs::write(package.join("src/client.luau"), r#"
local h = require("heiko")
return h.ui.project_page {
    id = "checklist", title = "Checklist",
    body = h.services.tasks.list():each(function(task) return h.ui.text(task.title) end),
}
"#).unwrap();
    }
    let provider = |folder: &Path, version: u32, field: &str| {
        fs::create_dir_all(folder.join("src")).unwrap();
        fs::write(
            folder.join("heiko.toml"),
            r#"name = "checklist"
version = "1.0.0"
description = "PRIVATE-PROVIDER-METADATA"
contract = "src/contract.luau"
"#,
        )
        .unwrap();
        fs::write(
            folder.join("src/plugin.luau"),
            "error('PRIVATE-PROVIDER-EVALUATED')",
        )
        .unwrap();
        fs::write(folder.join("src/contract.luau"), format!(r#"
return {{ tasks = {{ version = {version}, scope = "project", row = {{title = "{field}"}},
    queries = {{list = {{returns = "rows", limit = 20}}}},
    commands = {{finish = {{target = "row", returns = "row"}}}},
}} }}
"#)).unwrap();
    };
    provider(&first_provider, 1, "string");
    provider(&alternate, 1, "string");
    let cli = |command: &str, package: &Path, flags: &[&str]| {
        let mut args = vec![command, package.to_str().unwrap()];
        args.extend_from_slice(flags);
        heiko_plugin(&args, &source())
    };
    let requested = first_provider.to_str().unwrap();
    let alternate_path = alternate.to_str().unwrap();
    let pin_file =
        |folder: &Path| folder.join(heiko_plugin::client_editor::PIN_FILE);
    let lock = pin_file(&first);
    let redundant = pin_file(&second);
    let missing = cli("check", &first, &["--json"]);
    assert!(!missing.status.success());
    assert!(
        text(&missing)
            .contains("heiko-plugin pin-client . --provider <provider-folder>")
    );
    assert!(!lock.exists());

    let ambiguous = cli(
        "pin-client",
        &first,
        &["--provider", requested, "--provider", alternate_path],
    );
    assert!(!ambiguous.status.success());
    assert!(
        text(&ambiguous).to_lowercase().contains("ambiguous"),
        "{}",
        text(&ambiguous)
    );
    assert!(!lock.exists());

    let same = ["--provider", requested, "--json"];
    for package in [&first, &second] {
        let created = cli("pin-client", package, &same);
        assert!(created.status.success(), "{}", text(&created));
        assert!(!text(&created).contains("PRIVATE-PROVIDER"));
        let report: Value = serde_json::from_slice(&created.stdout).unwrap();
        assert_eq!(
            report["imports"]["tasks"],
            serde_json::json!({
                "status": "available",
                "provider": "checklist",
                "service": "checklist.tasks",
                "version": 1,
                "queries": ["list"],
                "commands": [],
            })
        );
        assert_eq!(
            report["imports"]["optional"],
            serde_json::json!({
                "status": "optional_unavailable",
                "reason": "missing",
            })
        );
        assert_eq!(report["changes"].as_array().unwrap().len(), 2);
    }
    let original_pin = fs::read(&lock).unwrap();
    assert_eq!(fs::read(&redundant).unwrap(), original_pin);
    let created_at = fs::metadata(&lock).unwrap().modified().unwrap();
    let held = root.path().join("offline-provider");
    fs::rename(&first_provider, &held).unwrap();
    for (command, opts) in [("types", &[][..]), ("check", &["--json"][..])] {
        let offline = cli(command, &first, opts);
        assert!(offline.status.success(), "{}", text(&offline));
    }
    let generated =
        fs::read_to_string(first.join(".heiko/heiko-client.luau")).unwrap();
    assert!(generated.contains("read list:"));
    assert!(!generated.contains("read finish:"));
    assert_eq!(fs::metadata(&lock).unwrap().modified().unwrap(), created_at);
    assert_eq!(fs::read(&lock).unwrap(), original_pin);
    fs::rename(held, &first_provider).unwrap();

    let missing_update_flag = cli("pin-client", &first, &same);
    assert!(!missing_update_flag.status.success());
    assert!(
        text(&missing_update_flag).contains("--update"),
        "{}",
        text(&missing_update_flag)
    );
    let update = ["--provider", requested, "--update"];
    provider(&first_provider, 1, "boolean");
    let incompatible = cli("pin-client", &first, &update);
    assert!(!incompatible.status.success());
    assert!(
        text(&incompatible).contains("changed at the same version"),
        "{}",
        text(&incompatible)
    );
    assert_eq!(fs::read(&lock).unwrap(), original_pin);
    provider(&first_provider, 1, "string");
    let widened = original.replace(
        "queries = [\"list\"]",
        "queries = [\"list\"]\ncommands = [\"delete\"]",
    );
    fs::write(first.join("heiko.toml"), widened).unwrap();
    let refused = cli("pin-client", &first, &update);
    assert!(!refused.status.success());
    assert_eq!(fs::read(&lock).unwrap(), original_pin);

    provider(&first_provider, 2, "string");
    let v2 = original.replace("version = 1\nqueries", "version = 2\nqueries");
    for package in [&first, &second] {
        fs::write(package.join("heiko.toml"), &v2).unwrap();
    }
    let mode = fs::metadata(&first).unwrap().permissions();
    fs::set_permissions(&first, fs::Permissions::from_mode(0o500)).unwrap();
    let readonly = cli("pin-client", &first, &update);
    fs::set_permissions(&first, mode).unwrap();
    assert!(!readonly.status.success(), "{}", text(&readonly));
    assert!(
        text(&readonly).contains("Permission denied"),
        "{}",
        text(&readonly)
    );
    assert_eq!(fs::read(&lock).unwrap(), original_pin);

    let human = cli("pin-client", &first, &update);
    assert!(human.status.success(), "{}", text(&human));
    assert!(text(&human).contains("tasks changes from checklist.tasks v1"));
    assert!(text(&human).contains("to checklist.tasks v2"));
    let json = cli(
        "pin-client",
        &second,
        &["--provider", requested, "--update", "--json"],
    );
    assert!(json.status.success(), "{}", text(&json));
    let changed: Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(changed["changes"].as_array().unwrap().len(), 1);
    assert_eq!(changed["changes"][0]["alias"], "tasks");
    assert_eq!(changed["changes"][0]["before"]["version"], 1);
    assert_eq!(changed["changes"][0]["after"]["version"], 2);
    assert_eq!(fs::read(&lock).unwrap(), fs::read(&redundant).unwrap());
    assert_ne!(fs::read(&lock).unwrap(), original_pin);
}

#[test]
fn client_export_execution_reuses_one_checklist_page_in_tests_preview_and_editor()
 {
    use serde_json::{Value, json};

    let root = tempfile::tempdir().unwrap();
    let fixture = checklist_source();
    let provider = root.path().join("garden-records");
    let layout = root.path().join("garden-layout");
    copy(&fixture.join("provider"), &provider);
    copy(&fixture.join("layout"), &layout);
    let provider_manifest = provider.join("heiko.toml");
    let original = fs::read_to_string(&provider_manifest).unwrap();
    fs::write(
        &provider_manifest,
        original.split("[client.imports.tasks]").next().unwrap(),
    )
    .unwrap();
    let source_path = provider.join("src/client.luau");
    let page = fs::read(&source_path).unwrap();
    fs::write(layout.join("src/client.luau"), &page).unwrap();
    assert!(!layout.join("src/plugin.luau").exists());
    checklist_pin(&provider, &layout);
    let case = "one checklist control writes B at r7";
    let workflow = r#"--!strict
local t = require("heiko").test
local tasks = t.service("tasks")
t.screen("one checklist control writes B at r7", function(app)
    local page = t.mount(app, {
        project = "garden",
        records = {[tasks] = {
            {id = "a", revision = "r4", title = "Mail", done = false},
            {id = "b", revision = "r7", title = "Invoice", done = false},
        }},
        commands = {[tasks] = {finish = {done = true}}},
    })
    local request = page:press(tasks.finish, "b")
    t.equal(request.provider, "garden-records")
    t.equal(request.project, "garden")
    t.equal(request.command, "finish")
    t.equal(request.expected, "r7")
    t.equal(page:stats().writes, 0)
    t.equal(page:deliver(request).status, "ok")
    t.equal(page:stats().writes, 1)
    t.equal(page:stats().operations, 1)
    local a = assert(page:record(tasks, "a"))
    local b = assert(page:record(tasks, "b"))
    assert(a.done == false and b.done == true)
    app:assert_text("Completed Invoice")
end)
"#;
    let plugin = |verb: &str, package: &Path, flags: &[&str]| {
        let mut args = vec![verb, package.to_str().unwrap()];
        args.extend_from_slice(flags);
        heiko_plugin(&args, &source())
    };
    for package in [&provider, &layout] {
        fs::create_dir_all(package.join("tests")).unwrap();
        fs::write(package.join("tests/checklist.luau"), workflow).unwrap();
        for (verb, flags) in [("types", &[][..]), ("check", &["--json"][..])] {
            let output = plugin(verb, package, flags);
            assert!(output.status.success(), "{}", text(&output));
        }
        let tested = plugin(
            "test",
            package,
            &["--filter", case, "--jobs", "1", "--json"],
        );
        assert!(tested.status.success(), "{}", text(&tested));
        let tested: Value = serde_json::from_slice(&tested.stdout).unwrap();
        let [check] = tested[0]["tests"].as_array().unwrap().as_slice() else {
            panic!("one selected native checklist case");
        };
        assert_eq!(check["name"], case);
        assert_eq!(check["passed"], true);

        fs::create_dir_all(package.join("preview")).unwrap();
        let preview = json!({
            "project": "garden",
            "records": {"tasks": [
                {"id":"a","title":"Mail","done":false,"revision":"r4"},
                {"id":"b","title":"Invoice","done":false,"revision":"r7"},
            ]},
            "commands": {"tasks": {"finish": {"done": true}}}
        });
        fs::write(
            package.join("preview/default.json"),
            serde_json::to_vec(&preview).unwrap(),
        )
        .unwrap();
        let preview = plugin("preview", package, &["--headless"]);
        assert!(preview.status.success(), "{}", text(&preview));
        let frame: Value = serde_json::from_slice(&preview.stdout).unwrap();
        assert!(
            frame["elements"]
                .as_array()
                .unwrap()
                .iter()
                .any(|element| element["text"] == "Finish Invoice")
        );
        assert_eq!(frame["fixture"]["reads"], 1);
        assert_eq!(frame["fixture"]["writes"], 0);
    }

    let lock = layout.join(heiko_plugin::client_editor::PIN_FILE);
    let layout_manifest = layout.join("heiko.toml");
    let original = fs::read_to_string(&layout_manifest).unwrap();
    fs::remove_file(&lock).unwrap();
    fs::write(
        &layout_manifest,
        original.split("[client.imports.tasks]").next().unwrap(),
    )
    .unwrap();
    let absent = plugin("check", &layout, &["--json"]);
    assert!(!absent.status.success(), "{}", text(&absent));
    let diagnostics: Value = serde_json::from_slice(&absent.stdout).unwrap();
    assert_eq!(
        diagnostics[0]["diagnostics"][0]["span"]["file"],
        "src/client.luau"
    );

    fs::write(
        &layout_manifest,
        original.replace("commands = [\"finish\"]", "commands = []"),
    )
    .unwrap();
    let made = plugin(
        "pin-client",
        &layout,
        &["--provider", provider.to_str().unwrap()],
    );
    assert!(made.status.success(), "{}", text(&made));
    let narrowed = plugin("check", &layout, &["--json"]);
    assert!(!narrowed.status.success(), "{}", text(&narrowed));
    let diagnostics: Value = serde_json::from_slice(&narrowed.stdout).unwrap();
    assert_eq!(
        diagnostics[0]["diagnostics"][0]["span"]["file"],
        "src/client.luau"
    );
    let tested = plugin(
        "test",
        &layout,
        &["--filter", case, "--jobs", "1", "--json"],
    );
    assert!(!tested.status.success(), "{}", text(&tested));
    let diagnostics: Value = serde_json::from_slice(&tested.stdout).unwrap();
    assert_eq!(diagnostics[0]["tests"][0]["name"], case);
    assert_eq!(diagnostics[0]["tests"][0]["passed"], false);

    fs::write(&layout_manifest, original).unwrap();
    fs::remove_file(&lock).unwrap();
    checklist_pin(&provider, &layout);
    fs::write(
        layout.join("src/client.luau"),
        [
            b"local host = require(\"plugin\")\n".as_slice(),
            page.as_slice(),
        ]
        .concat(),
    )
    .unwrap();
    let escaped = plugin("check", &layout, &["--json"]);
    assert!(!escaped.status.success(), "{}", text(&escaped));
    let diagnostics: Value = serde_json::from_slice(&escaped.stdout).unwrap();
    assert_eq!(diagnostics[0]["diagnostics"][0]["code"], "client_import");
}

const CLIENT_EXAMPLES: &str =
    concat!(env!("CARGO_MANIFEST_DIR"), "/examples/client-sdk");

fn example(name: &str) -> String {
    fs::read_to_string(Path::new(CLIENT_EXAMPLES).join(name)).unwrap()
}

fn example_command(dir: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(HEIKO_PLUGIN);
    command
        .args(args)
        .current_dir(dir)
        .env("HEIKO_PLUGINS_DIR", source())
        .env("XDG_DATA_HOME", dir.join("unused-data"));
    command
}

fn run_example_cli(dir: &Path, args: &[&str]) -> Output {
    example_command(dir, args).output().unwrap()
}
fn assert_example_ok(output: &Output) {
    assert!(output.status.success(), "{}", text(output));
}

fn create_example_starter(dir: &Path) -> std::path::PathBuf {
    let output = run_example_cli(dir, &["new", "example-checklist", "--ui"]);
    assert_example_ok(&output);
    dir.join("example-checklist")
}

fn create_example_provider(dir: &Path) -> std::path::PathBuf {
    let folder = dir.join("fixture-tasks");
    fs::create_dir_all(folder.join("src")).unwrap();
    for (id, path) in [
        ("provider-manifest", "heiko.toml"),
        ("contract", "src/contract.luau"),
        ("provider", "src/plugin.luau"),
    ] {
        let output = run_example_cli(dir, &["examples", id]);
        assert_example_ok(&output);
        fs::write(folder.join(path), output.stdout).unwrap();
    }
    folder
}

#[test]
fn client_sdk_examples_install_commits_an_offline_layout_without_approving_a_provider()
 {
    use heiko_vcs::{Checkout, Identity};
    use serde_json::{Value, json};

    for (template, has_pin) in [
        ("checklist", true),
        ("checklist", false),
        ("row-editor", true),
        ("row-editor", false),
    ] {
        let profile = tempfile::tempdir().unwrap();
        let home = profile.path();
        let mut args = vec!["new", "example-checklist", "--ui"];
        if template == "row-editor" {
            args.push("--row-editor");
        }
        assert_example_ok(&run_example_cli(home, &args));
        let layout = home.join("example-checklist");
        let readme = fs::read_to_string(layout.join("README.md")).unwrap();
        for phrase in [
            "for offline validation",
            "install <provider-folder>",
            "enable and approve",
            "when it loads the installed packages",
            "open Checklist",
        ] {
            assert!(readme.contains(phrase), "{template}: {readme}");
        }
        if !has_pin {
            fs::rename(
                layout.join("heiko.client.lock.json"),
                home.join("offline-pin.json"),
            )
            .unwrap();
        }
        let data = home.join("data");
        let runtime_data = data.join("heiko");
        let repository = runtime_data.join("luau-plugins");
        let receipts = runtime_data.join("tested-client-packages");
        let approval = runtime_data.join("allowed.json");
        let install = |args: &[&str]| {
            example_command(&layout, args)
                .env("HOME", home)
                .env("XDG_DATA_HOME", &data)
                .env("XDG_CONFIG_HOME", home.join("config"))
                .env("XDG_STATE_HOME", home.join("state"))
                .env("XDG_CACHE_HOME", home.join("cache"))
                .output()
                .unwrap()
        };
        let report = install(&["install", ".", "--json"]);
        assert_eq!(
            report.status.success(),
            has_pin,
            "{template}, pin={has_pin}: {}",
            text(&report),
        );
        assert!(!approval.exists());
        if !has_pin {
            let failure: Value =
                serde_json::from_slice(&report.stdout).unwrap();
            assert_eq!(failure["diagnostics"][0]["code"], "client_import_pin");
            assert!(
                !data.exists(),
                "{template}: install changed the data directory"
            );
            continue;
        }
        let installed: Value = serde_json::from_slice(&report.stdout).unwrap();
        assert_eq!(installed["name"], "example-checklist");
        assert_eq!(installed["repository"], json!(repository));
        assert_eq!(fs::read_dir(&receipts).unwrap().count(), 1);
        let checkout = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(Checkout::open(repository, Identity::default()))
            .unwrap();
        let trunk = checkout.blocking().trunk().unwrap();
        assert_eq!(installed["commit"], trunk);
        let files = checkout.blocking().files_under(&trunk, "").unwrap();
        assert!(
            files
                .iter()
                .any(|(path, _)| path == "example-checklist/README.md")
        );
        assert!(
            !files
                .iter()
                .any(|(path, _)| path.starts_with("fixture-tasks/"))
        );
        let human = install(&["install", "."]);
        assert_example_ok(&human);
        let human = text(&human);
        assert!(human.contains("after package checks"), "{human}");
        assert!(
            human.contains("when the running registry loads the package"),
            "{human}"
        );
        assert!(
            human.contains("enable and approve each matching provider"),
            "{human}"
        );
        assert!(!approval.exists());
    }
}

#[test]
fn client_layout_check_prepares_the_declared_entry_without_installing() {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("descriptor-test");
    fs::create_dir_all(folder.join("src")).unwrap();
    fs::create_dir_all(folder.join("tests")).unwrap();
    fs::write(
        folder.join("heiko.toml"),
        "name = \"descriptor-test\"\nversion = \"0.1.0\"\ndescription = \"Descriptor fixture\"\n[client]\napi = 1\n",
    )
    .unwrap();
    fs::write(
        folder.join("tests/smoke.luau"),
        "local t = require('heiko').test; t.case('smoke', function() t.equal(1, 1) end)",
    )
    .unwrap();
    fs::write(
        folder.join("src/helper.luau"),
        "return { title = 'Helper' }",
    )
    .unwrap();
    let entry = folder.join("src/client.luau");
    let valid_root = "ui.root { id = 'window', render = function() return ui.text(helper.title) end }";
    let valid_status = "ui.run_status { id = 'flag', render = function() return ui.status_line(helper.title) end }";
    let bad = "{ point = 'unknown', id = 'extra' }";

    for (body, allowed) in [
        ("{ placeholder = true }".to_owned(), false),
        ("ui.contributions({})".to_owned(), false),
        (format!("{{ {valid_root}, {bad} }}"), false),
        (format!("{{ {valid_root}, {valid_root} }}"), false),
        (
            format!("ui.contributions({{ {valid_status}, {valid_root} }})"),
            true,
        ),
        (
            format!("ui.contributions({{ {valid_root}, {valid_status} }})"),
            true,
        ),
    ] {
        fs::write(
            &entry,
            format!("local ui = require('heiko').ui; local helper = require('helper'); return {body}"),
        )
        .unwrap();
        let report = run_example_cli(&folder, &["check", ".", "--json"]);
        let output = text(&report);
        assert_eq!(report.status.success(), allowed, "{output}");
        let result: serde_json::Value =
            serde_json::from_slice(&report.stdout).unwrap();
        if !allowed {
            let diagnostic = &result[0]["diagnostics"][0];
            assert_eq!(diagnostic["code"], "client_descriptor", "{output}");
            assert_eq!(diagnostic["span"]["file"], "src/client.luau");
            assert!(
                diagnostic["suggestion"]
                    .as_str()
                    .unwrap()
                    .contains("contribution")
            );
        }
        assert!(!folder.join("unused-data").exists());
        if !allowed {
            let result = run_example_cli(&folder, &["install", "."]);
            assert!(!result.status.success(), "{}", text(&result));
            assert!(
                text(&result).contains("src/client.luau"),
                "{}",
                text(&result)
            );
            assert!(!folder.join("unused-data").exists());
        }
    }

    fs::write(&entry, "return { placeholder = true }").unwrap();
    assert_example_ok(&run_example_cli(&folder, &["test", ".", "--jobs", "1"]));
    let invalid = run_example_cli(&folder, &["check", "."]);
    assert!(!invalid.status.success());
    assert!(text(&invalid).contains("src/client.luau:1:1 [client_descriptor]"));

    for role in ["root", "status", "composer"] {
        fs::write(&entry, example(&format!("{role}.luau"))).unwrap();
        assert_example_ok(&run_example_cli(&folder, &["check", "."]));
    }
    assert_example_ok(&run_example_cli(&folder, &["install", "."]));

    let starter = create_example_starter(root.path());
    assert_example_ok(&run_example_cli(&starter, &["check", "."]));
    let provider = create_example_provider(root.path());
    let manifest = provider.join("heiko.toml");
    let source = fs::read_to_string(&manifest).unwrap();
    fs::write(manifest, format!("{source}\n[client]\napi = 1\n")).unwrap();
    fs::write(provider.join("src/client.luau"), example("root.luau")).unwrap();
    assert_example_ok(&run_example_cli(&provider, &["check", "."]));
}

#[test]
fn client_install_check_rejects_bad_arguments_before_any_repository_mutation() {
    use heiko_vcs::{Checkout, Identity};

    let root = tempfile::tempdir().unwrap();
    let starter = create_example_starter(root.path());
    let provider = create_example_provider(root.path());
    let contract = provider.join("src/contract.luau");
    fs::write(
        &contract,
        example("contract.luau").replace(
            "returns = \"row\" }",
            "returns = \"row\", arguments = { note = \"string\" } }",
        ),
    )
    .unwrap();
    let lock = starter.join("heiko.client.lock.json");
    fs::remove_file(&lock).unwrap();
    assert_example_ok(&run_example_cli(
        &starter,
        &["pin-client", ".", "--provider", provider.to_str().unwrap()],
    ));
    let approved = fs::read(&lock).unwrap();
    fs::write(
        starter.join("tests/checklist.luau"),
        "local t = require('heiko').test; t.case('separate smoke', function() t.equal(4, 2+2) end)",
    )
    .unwrap();

    let entry = starter.join("src/client.luau");
    let original = example("external-layout.luau");
    let home = starter.join("unused-data");
    let install = || run_example_cli(&starter, &["install", ".", "--json"]);
    let check = || run_example_cli(&starter, &["check", ".", "--json"]);
    let report_contains_invalid_argument = |output: &Output, install: bool| {
        let message = text(output);
        assert!(!output.status.success(), "{message}");
        let result: serde_json::Value =
            serde_json::from_slice(&output.stdout).unwrap();
        let package = if install { &result } else { &result[0] };
        let diagnostic = &package["diagnostics"][0];
        assert_eq!(diagnostic["code"], "client_type_error", "{message}");
        assert_eq!(diagnostic["span"]["file"], "src/client.luau");
        assert_eq!(diagnostic["span"]["line"], 13);
    };

    assert_example_ok(&run_example_cli(
        &starter,
        &["test", ".", "--jobs", "1"],
    ));
    for arguments in [
        "",
        ", {}",
        ", {note = false}",
        ", {unknown = 'wrong'}",
        ", {note = 'kept', unknown = true}",
    ] {
        fs::write(
            &entry,
            original
                .replace("finish(task)", &format!("finish(task{arguments})")),
        )
        .unwrap();
        report_contains_invalid_argument(&check(), false);
        report_contains_invalid_argument(&install(), true);
        let preview =
            run_example_cli(&starter, &["preview", ".", "--headless"]);
        assert!(!preview.status.success());
        assert!(text(&preview).contains("src/client.luau:13:"));
        assert!(!home.exists());
        assert_eq!(fs::read(&lock).unwrap(), approved);
    }

    let corrected =
        original.replace("finish(task)", "finish(task, {note = 'done'})");
    fs::write(&entry, &corrected).unwrap();
    assert_example_ok(&check());
    assert_example_ok(&run_example_cli(
        &starter,
        &["preview", ".", "--headless"],
    ));
    let result = install();
    assert_example_ok(&result);
    let package: serde_json::Value =
        serde_json::from_slice(&result.stdout).unwrap();
    let repo =
        std::path::PathBuf::from(package["repository"].as_str().unwrap());
    let checkout = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(Checkout::open(repo, Identity::default()))
        .unwrap();
    let commit = checkout.blocking().trunk().unwrap();
    assert_eq!(package["commit"], commit);
    let receipts = home.join("heiko/tested-client-packages");
    let prior_receipts = fs::read_dir(&receipts).unwrap().count();

    fs::write(&entry, &original).unwrap();
    report_contains_invalid_argument(&install(), true);
    assert_eq!(checkout.blocking().trunk().unwrap(), commit);
    assert_eq!(fs::read_dir(receipts).unwrap().count(), prior_receipts);
    assert_eq!(fs::read(lock).unwrap(), approved);
    assert_eq!(
        checkout
            .blocking()
            .files_under(&commit, "")
            .unwrap()
            .into_iter()
            .find(|(path, _)| path == "example-checklist/src/client.luau")
            .unwrap()
            .1,
        corrected.as_bytes()
    );
    let no_arguments = tempfile::tempdir().unwrap();
    let starter = create_example_starter(no_arguments.path());
    let entry = starter.join("src/client.luau");
    let invalid =
        original.replace("finish(task)", "finish(task, {unknown = 'extra'})");
    fs::write(&entry, invalid).unwrap();
    report_contains_invalid_argument(
        &run_example_cli(&starter, &["install", ".", "--json"]),
        true,
    );
    assert!(!starter.join("unused-data").exists());
    fs::write(entry, original).unwrap();
    assert_example_ok(&run_example_cli(&starter, &["install", "."]));
}

#[test]
fn client_sdk_examples_explain_standalone_pack_boundaries() {
    let root = tempfile::tempdir().unwrap();
    let starter = create_example_starter(root.path());
    let manifest_path = starter.join("heiko.toml");
    let manifest = fs::read_to_string(&manifest_path).unwrap();
    let lock = starter.join("heiko.client.lock.json");
    let original_lock = fs::read(&lock).unwrap();
    let pack = || {
        run_example_cli(
            &starter,
            &["pack-client", ".", "--out", "example.bundle"],
        )
    };
    let expect_rejection = |expected: &[&str]| {
        let output = pack();
        let message = text(&output);
        assert!(!output.status.success(), "{message}");
        for phrase in expected {
            assert!(message.contains(phrase), "{message}");
        }
        assert!(!starter.join("example.bundle").exists());
        assert!(!starter.join("example.sha256").exists());
    };

    for args in [
        &["check", "."][..],
        &["types", "."][..],
        &["test", ".", "--jobs", "1"][..],
        &["preview", ".", "--headless"][..],
    ] {
        assert_example_ok(&run_example_cli(&starter, args));
    }
    expect_rejection(&[
        "tasks (fixture-tasks.tasks)",
        "offline schema information",
        "heiko-plugin install .",
    ]);

    fs::remove_file(&lock).unwrap();
    expect_rejection(&[
        "Missing heiko.client.lock.json",
        "heiko-plugin pin-client . --provider <provider-folder>",
    ]);

    fs::write(&lock, &original_lock).unwrap();
    fs::write(
        &manifest_path,
        manifest.replace("version = 1", "version = 2"),
    )
    .unwrap();
    expect_rejection(&[
        "invalid or stale",
        "heiko-plugin pin-client . --provider <provider-folder> --update",
    ]);
    let provider = create_example_provider(root.path());
    let pin = run_example_cli(
        &starter,
        &[
            "pin-client",
            ".",
            "--provider",
            provider.to_str().unwrap(),
            "--update",
        ],
    );
    assert!(!pin.status.success(), "{}", text(&pin));
    assert!(text(&pin).contains("Incompatible"), "{}", text(&pin));
    assert_eq!(fs::read(&lock).unwrap(), original_lock);

    fs::remove_file(&lock).unwrap();
    fs::write(&manifest_path, format!("{manifest}\noptional = true\n"))
        .unwrap();
    expect_rejection(&["[client_descriptor]", "src/client.luau:1:1"]);
    fs::write(
        starter.join("src/client.luau"),
        "local ui = require('heiko').ui; return ui.run_status { id='offline', render=function() return ui.status_line('Offline fixture') end }",
    ).unwrap();
    let output = pack();
    assert_example_ok(&output);
    let bytes = fs::read(starter.join("example.bundle")).unwrap();
    let digest = fs::read_to_string(starter.join("example.sha256")).unwrap();
    let archive =
        heiko_ui_client::bundle::Verified::verify(&bytes, digest.trim())
            .unwrap();
    assert!(matches!(
        archive.pins().get("tasks"),
        Some(heiko_ui_client::bundle::Pin::OptionalUnavailable(_))
    ));
}

#[test]
fn client_sdk_examples_runs_the_packaged_starter_and_refuses_broken_examples() {
    use serde_json::Value;

    let root = tempfile::tempdir().unwrap();
    let starter = create_example_starter(root.path());
    let provider = create_example_provider(root.path());
    let guide = include_str!("../../../docs/research/luau-plugin-authoring.md");
    let sync = include_str!("../../../docs/research/luau-ui-sync.md");
    let skill =
        include_str!("../../plugins/heiko-luau-plugins-host/skill/SKILL.md");

    for (name, filename) in [
        ("contract", "contract.luau"),
        ("provider", "provider.luau"),
        ("external-layout", "external-layout.luau"),
        ("checklist-test", "checklist-test.luau"),
        ("status", "status.luau"),
        ("composer", "composer.luau"),
        ("root", "root.luau"),
        ("stateful-edit", "stateful-edit.luau"),
        ("commands", "commands.txt"),
        ("contributions", "contributions.luau"),
    ] {
        let output = run_example_cli(root.path(), &["examples", name]);
        assert_example_ok(&output);
        let canonical = example(filename);
        assert_eq!(output.stdout, canonical.as_bytes());
        let docs = if name == "stateful-edit" { sync } else { guide };
        assert!(docs.contains(canonical.trim()), "published sample {name}");
    }
    assert!(skill.contains("heiko-plugin examples commands"));
    assert!(
        text(&run_example_cli(root.path(), &["--help"])).contains("examples")
    );

    let page = starter.join("src/client.luau");
    assert_eq!(
        fs::read_to_string(&page).unwrap(),
        example("external-layout.luau")
    );
    assert_eq!(
        fs::read_to_string(starter.join("tests/checklist.luau")).unwrap(),
        example("checklist-test.luau")
    );
    assert_eq!(
        fs::read_to_string(starter.join("preview/default.json")).unwrap(),
        example("preview.json")
    );
    assert!(!starter.join("src/plugin.luau").exists());

    let provider_path = provider.to_str().unwrap();
    let refresh = run_example_cli(
        &starter,
        &["pin-client", ".", "--provider", provider_path, "--update"],
    );
    assert_example_ok(&refresh);
    for (dir, args) in [
        (&provider, &["check", "."][..]),
        (&starter, &["check", "."][..]),
        (&starter, &["types", "."][..]),
    ] {
        assert_example_ok(&run_example_cli(dir, args));
    }
    let project = heiko_plugin::client_editor::Project::read(&starter).unwrap();
    assert!(project.map.sources.contains_key("src/client.luau"));

    let preview = run_example_cli(&starter, &["preview", ".", "--headless"]);
    assert_example_ok(&preview);
    let frame: Value = serde_json::from_slice(&preview.stdout).unwrap();
    assert_eq!(frame["fixture"]["reads"], 1);
    assert_eq!(frame["fixture"]["writes"], 0);
    assert!(
        frame["elements"]
            .as_array()
            .unwrap()
            .iter()
            .any(|element| element["text"] == "Finish Invoice")
    );

    let case = "finish one checklist record";
    let test = || {
        run_example_cli(
            &starter,
            &["test", ".", "--filter", case, "--jobs", "1", "--json"],
        )
    };
    let good = test();
    assert_example_ok(&good);
    let results: Value = serde_json::from_slice(&good.stdout).unwrap();
    let [hit] = results[0]["tests"].as_array().unwrap().as_slice() else {
        panic!("{}", text(&good));
    };
    assert_eq!(hit["name"], case);
    assert_eq!(hit["passed"], true);

    let source = example("external-layout.luau");
    for (before, after) in
        [("tasks.finish", "tasks.finsh"), ("ui.button", "ui.buton")]
    {
        fs::write(&page, source.replace(before, after)).unwrap();
        let result = run_example_cli(&starter, &["check", ".", "--json"]);
        let found = diagnostics(&result);
        assert_eq!(found.len(), 1, "{}", text(&result));
        assert_eq!(found[0]["role"], "client");
        assert_eq!(found[0]["span"]["file"], "src/client.luau");
        assert!(
            found[0]["suggestion"].as_str().unwrap().contains(before),
            "{}",
            text(&result)
        );
    }
    fs::write(&page, source).unwrap();

    let test_entry = starter.join("tests/checklist.luau");
    let spec = example("checklist-test.luau");
    fs::write(
        &test_entry,
        spec.replace(
            "local request = page:press(tasks.finish, \"invoice\")",
            "local request = { record = \"invoice\", expected = \"r2\" }",
        ),
    )
    .unwrap();
    let no_click = test();
    assert_eq!(no_click.status.code(), Some(1), "{}", text(&no_click));
    let results: Value = serde_json::from_slice(&no_click.stdout).unwrap();
    assert_eq!(results[0]["tests"].as_array().unwrap().len(), 1);
    assert_eq!(results[0]["tests"][0]["passed"], false);
    fs::write(&test_entry, "-- no fixture cases").unwrap();
    let absent = test();
    assert_eq!(absent.status.code(), Some(1), "{}", text(&absent));
    assert!(
        text(&absent).contains("no tests matched"),
        "{}",
        text(&absent)
    );
}

#[test]
fn client_sdk_examples_replays_the_same_click_in_test_and_preview() {
    use serde_json::{Value, json};

    let root = tempfile::tempdir().unwrap();
    let starter = create_example_starter(root.path());
    let spec = example("checklist-test.luau")
        .replace("t.screen(", "t.screen_property(")
        .replace("function(app)", "function(draw, app)\n    app:resize(draw(t.gen.sampled_from({ 390, 720, 1440 })), 844)")
        .replace(
            "t.equal(page:deliver(request).status, \"ok\")",
            "page:replace_record(tasks, { id = \"invoice\", title = \"Invoice\", done = false, revision = \"r3\" })\n    t.equal(page:deliver(request).status, \"ok\", \"replay the stale write\")",
        );
    fs::write(starter.join("tests/checklist.luau"), spec).unwrap();

    let failed = run_example_cli(
        &starter,
        &["test", ".", "--json", "--seed", "39", "--cases", "40"],
    );
    assert_eq!(failed.status.code(), Some(1), "{}", text(&failed));
    let results: Value = serde_json::from_slice(&failed.stdout).unwrap();
    let [property] = results[0]["tests"].as_array().unwrap().as_slice() else {
        panic!("{}", text(&failed));
    };
    assert_eq!(property["name"], "finish one checklist record");
    assert_eq!(property["cases"], 1);
    let inspection = &property["preview"]["inspection"];
    assert_eq!(
        inspection["target"]["record"],
        json!({"id": "invoice", "revision": "r2"}),
        "{property}"
    );
    assert_eq!(inspection["target"]["source"]["file"], "src/client.luau");
    let replay = &property["preview"]["replay"];
    let reproduced = run_example_cli(
        &starter,
        &["preview", ".", "--reproduce", &replay.to_string(), "--json"],
    );
    assert_example_ok(&reproduced);
    assert_eq!(
        serde_json::from_slice::<Value>(&reproduced.stdout).unwrap(),
        *inspection
    );

    let reproduced = run_example_cli(
        &starter,
        &[
            "test",
            ".",
            "--reproduce",
            replay["hegel"].as_str().unwrap(),
            "--json",
        ],
    );
    assert_eq!(reproduced.status.code(), Some(1), "{}", text(&reproduced));
    let results: Value = serde_json::from_slice(&reproduced.stdout).unwrap();
    let [same] = results[0]["tests"].as_array().unwrap().as_slice() else {
        panic!("{}", text(&reproduced));
    };
    assert_eq!(same["name"], property["name"]);
    assert_eq!(same["passed"], false);
    assert!(
        same["error"]
            .as_str()
            .unwrap()
            .contains("replay the stale write")
    );
}

#[test]
fn client_sdk_examples_pack_and_evaluate_the_public_status_composer_and_root() {
    use std::collections::BTreeMap;

    use heiko_ui_client::{
        ContributionId,
        PackageId,
        binding::{LocalControl, MountId, Owner},
        bundle::Verified,
        plan::{Node, NodeKey},
    };
    use heiko_ui_client_luau::{
        Cancellation,
        bundle::{
            Approval,
            stage_composer,
            stage_root_with_children,
            stage_status,
        },
        composer::{Base, Props},
        status::RunStatus,
    };
    use serde_json::json;

    let dir = tempfile::tempdir().unwrap();
    let pack = |name: &str| {
        let folder = dir.path().join(name);
        fs::create_dir_all(folder.join("src")).unwrap();
        fs::write(
            folder.join("heiko.toml"),
            format!(
                r#"
name = "{name}"
version = "0.1.0"
description = "Published SDK example"
[client]
api = 1
"#
            ),
        )
        .unwrap();
        let published = run_example_cli(&folder, &["examples", name]);
        assert_example_ok(&published);
        fs::write(folder.join("src/client.luau"), published.stdout).unwrap();
        assert_example_ok(&run_example_cli(&folder, &["check", "."]));
        assert_example_ok(&run_example_cli(
            &folder,
            &["pack-client", ".", "--out", "example.bundle"],
        ));
        let bytes = fs::read(folder.join("example.bundle")).unwrap();
        let digest = fs::read_to_string(folder.join("example.sha256")).unwrap();
        Verified::verify(&bytes, digest.trim()).unwrap()
    };

    let status = pack("status");
    let pins = BTreeMap::new();
    let approval = Approval {
        package: &status.metadata().package,
        digest: status.digest(),
        pins: &pins,
    };
    let (_, emitted) = stage_status(
        &status,
        &approval,
        &RunStatus {
            issue: Some("42".into()),
        },
        &Cancellation::default(),
    )
    .unwrap();
    assert_eq!(emitted.len(), 1);
    let line = emitted[0].as_ref().unwrap();
    assert_eq!(line.text, "Issue");
    assert_eq!(line.detail.as_deref(), Some("42"));

    let composer = pack("composer");
    let approval = Approval {
        package: &composer.metadata().package,
        digest: composer.digest(),
        pins: &pins,
    };
    let base = Base {
        owner: Owner {
            window: 1,
            surface: "composer".into(),
            package: PackageId::new("native"),
            contribution: ContributionId::new("composer"),
            project: Some("work".into()),
        },
        control: LocalControl {
            entity: None,
            key: NodeKey("input".into()),
        },
    };
    let (_, expanded) = stage_composer(
        &composer,
        &approval,
        Props { compact: false },
        &base,
        &[],
        &Cancellation::default(),
    )
    .unwrap();
    assert!(
        matches!(expanded.plan.root(), Node::Stack { children, .. } if children.len() == 2)
    );
    assert!(std::ptr::eq(expanded.mounted.unwrap().1, &base));
    let (_, short) = stage_composer(
        &composer,
        &approval,
        Props { compact: true },
        &base,
        &[],
        &Cancellation::default(),
    )
    .unwrap();
    assert!(matches!(short.plan.root(), Node::Mount { .. }));

    let root = pack("root");
    let approval = Approval {
        package: &root.metadata().package,
        digest: root.digest(),
        pins: &pins,
    };
    let mounts = BTreeMap::from([
        (
            "status/pilot/issue".to_owned(),
            MountId::allocate().unwrap(),
        ),
        ("composer".to_owned(), MountId::allocate().unwrap()),
    ]);
    let (_, frame) = stage_root_with_children(&root, &approval, &json!({
        "slots": [{"name": "status/pilot/issue", "point": "run_status"}, {"name": "composer", "point": "composer"}]
    }), &mounts).unwrap();
    assert_eq!(frame.children.len(), 2);
    let Node::Stack { children, .. } = frame.plan.root() else {
        panic!("expected window stack");
    };
    assert!(
        matches!(children.as_slice(), [Node::Button { .. }, Node::Mount { token: status, .. }, Node::Mount { token: composer, .. }]
        if frame.children[status] == mounts["status/pilot/issue"] && frame.children[composer] == mounts["composer"])
    );
    assert!(frame.body.is_none());
}

struct ExampleProcess(std::process::Child);

impl Drop for ExampleProcess {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn client_sdk_examples_client_editor_imports_resolve_original_source_and_contract()
 {
    use std::{io::BufReader, process::Stdio, sync::mpsc, time::Duration};

    use heiko_plugin::client_editor::lsp::{read_message, write_message};
    use serde_json::{Value, json};
    use url::Url;

    let dir = tempfile::tempdir().unwrap();
    let starter = create_example_starter(dir.path());
    let provider = create_example_provider(dir.path());
    let authored = fs::read_to_string(starter.join("src/client.luau")).unwrap();
    assert_eq!(authored, example("external-layout.luau"));
    fs::write(provider.join("src/client.luau"), &authored).unwrap();
    let manifest = provider.join("heiko.toml");
    let stage = fs::read_to_string(&manifest).unwrap();
    fs::write(&manifest, format!("{stage}\n[client]\napi = 1\n")).unwrap();

    let call = |root: &Path, token: &str, method: &str| {
        let mut process = ExampleProcess(
            example_command(root, &["editor", "."])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
        let mut input = process.0.stdin.take().unwrap();
        let output = process.0.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut output = BufReader::new(output);
            while let Ok(Some(message)) = read_message(&mut output) {
                if tx.send(message).is_err() {
                    break;
                }
            }
        });
        let uri = |path: &Path| {
            Url::from_file_path(path.canonicalize().unwrap())
                .unwrap()
                .to_string()
        };
        let root_uri = uri(root);
        let source_uri = uri(&root.join("src/client.luau"));
        let wait =
            |id| -> Value {
                let until = std::time::Instant::now() + Duration::from_secs(10);
                loop {
                    let message = rx
                        .recv_timeout(until.saturating_duration_since(
                            std::time::Instant::now(),
                        ))
                        .unwrap_or_else(|error| {
                            panic!("no response to request {id}: {error}")
                        });
                    if message["id"] == id {
                        assert!(message.get("error").is_none(), "{message}");
                        return message["result"].clone();
                    }
                }
            };
        write_message(&mut input, &json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {"rootUri": root_uri, "workspaceFolders": [{"uri": root_uri, "name": "example"}], "capabilities": {}}
        })).unwrap();
        let _ = wait(1);
        write_message(
            &mut input,
            &json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}),
        )
        .unwrap();
        write_message(&mut input, &json!({
            "jsonrpc": "2.0", "method": "textDocument/didOpen",
            "params": {"textDocument": {"uri": source_uri, "languageId": "luau", "version": 1, "text": authored}}
        })).unwrap();
        let offset =
            authored.rfind(token).unwrap() + token.find('.').unwrap() + 2;
        let head = &authored[..offset];
        let line = head.bytes().filter(|byte| *byte == b'\n').count();
        let col = head.rsplit('\n').next().unwrap().encode_utf16().count();
        write_message(&mut input, &json!({
            "jsonrpc": "2.0", "id": 2, "method": method,
            "params": {"textDocument": {"uri": source_uri}, "position": {"line": line, "character": col}}
        })).unwrap();
        let answer = wait(2);
        write_message(&mut input, &json!({"jsonrpc": "2.0", "id": 3, "method": "shutdown", "params": null})).unwrap();
        let _ = wait(3);
        write_message(&mut input, &json!({"jsonrpc": "2.0", "method": "exit"}))
            .unwrap();
        answer
    };
    let hover = call(&starter, "task.title", "textDocument/hover").to_string();
    assert!(
        hover.contains("string") && !hover.contains("*error-type*"),
        "{hover}"
    );
    let definition =
        call(&provider, "tasks.finish", "textDocument/definition").to_string();
    let contract = Url::from_file_path(
        provider.join("src/contract.luau").canonicalize().unwrap(),
    )
    .unwrap();
    assert!(definition.contains(contract.as_str()), "{definition}");
    assert_eq!(
        fs::read_to_string(starter.join("src/client.luau")).unwrap(),
        authored
    );
}

#[test]
fn client_sdk_examples_watches_a_helper_edit_without_rebuilding() {
    use std::{
        io::{BufRead, BufReader},
        process::Stdio,
        sync::mpsc,
        time::Duration,
    };

    let dir = tempfile::tempdir().unwrap();
    let starter = create_example_starter(dir.path());
    let caption = starter.join("src/caption.luau");
    fs::write(&caption, "return { verb = 'Finish ' }").unwrap();
    let client = starter.join("src/client.luau");
    let page = example("external-layout.luau")
        .replace(
            r#"local ui = heiko.ui"#,
            "local ui = heiko.ui\nlocal caption = require('caption')",
        )
        .replace(r#""Finish " .. task.title"#, "caption.verb .. task.title");
    fs::write(client, page).unwrap();

    let mut process = ExampleProcess(
        example_command(&starter, &["preview", ".", "--headless", "--watch"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let stdout = process.0.stdout.take().unwrap();
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if send.send(line).is_err() {
                break;
            }
        }
    });
    let frame = || receive.recv_timeout(Duration::from_secs(12)).unwrap();
    assert!(frame().contains("Finish Invoice"));
    fs::write(&caption, "return { verb = 'Review ' }").unwrap();
    let updated = frame();
    assert!(
        updated.contains("Review Invoice")
            && !updated.contains("Finish Invoice"),
        "{updated}"
    );
}

#[test]
fn client_preview_root_keeps_the_last_good_frame_on_a_broken_reload() {
    use std::{
        io::{BufRead, BufReader},
        process::Stdio,
        sync::mpsc,
        time::Duration,
    };

    use serde_json::Value;

    let directory = tempfile::tempdir().unwrap();
    let dir = directory.path();
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::create_dir_all(dir.join("preview")).unwrap();
    fs::write(
        dir.join("heiko.toml"),
        "name = 'root-preview'\nversion = '0.1.0'\ndescription = 'Root preview fixture'\n[client]\napi = 1\n",
    ).unwrap();
    fs::write(
        dir.join("preview/default.json"),
        r#"{"project":"sample","records":{},"commands":{}}"#,
    )
    .unwrap();
    let source = run_example_cli(dir, &["examples", "root"]);
    assert_example_ok(&source);
    let source = String::from_utf8(source.stdout).unwrap()
        .replace("local ui = heiko.ui", "local ui = heiko.ui\nlocal caption = require('caption')")
        .replace("        if children.page then", "        table.insert(items, ui.text(caption))\n        if children.page then");
    fs::write(dir.join("src/client.luau"), source).unwrap();
    let caption = dir.join("src/caption.luau");
    fs::write(&caption, "return 'Preview of this actual root'").unwrap();
    let mut child = ExampleProcess(
        example_command(dir, &["preview", ".", "--headless", "--watch"])
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap(),
    );
    let stdout = child.0.stdout.take().unwrap();
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if send.send(line).is_err() {
                break;
            }
        }
    });
    let next = || {
        let json = receive.recv_timeout(Duration::from_secs(12)).unwrap();
        serde_json::from_str::<Value>(&json).unwrap()
    };
    let marker = |frame: &Value, text: &str| {
        frame["elements"]
            .as_array()
            .unwrap()
            .iter()
            .any(|node| node["text"] == text)
    };
    let first = next();
    assert_eq!(first["root"]["package"], "root-preview");
    assert_eq!(first["contribution"], "root/window");
    assert!(marker(&first, "Preview of this actual root"));
    assert_eq!(first["fixture"]["writes"], 0);
    assert_eq!(first["generation"], 1);

    fs::write(&caption, "return 'New root caption'").unwrap();
    let second = next();
    assert_eq!(second["generation"], 2);
    assert!(marker(&second, "New root caption"));
    assert!(!marker(&second, "Preview of this actual root"));

    fs::write(&caption, "local function").unwrap();
    let bad = next();
    assert_eq!(bad["generation"], 2);
    assert!(bad["diagnostic"].is_string());
    assert!(marker(&bad, "New root caption"));
    assert_eq!(bad["fixture"]["writes"], 0);
    assert!(!dir.join("unused-data").exists());
}

#[test]
fn client_preview_selects_declared_roles_and_rejects_ambiguous_or_unsupported_ids()
 {
    use serde_json::Value;

    let directory = tempfile::tempdir().unwrap();
    let dir = create_example_starter(directory.path());
    let file = dir.join("src/client.luau");
    let page = example("external-layout.luau")
        .replace("return ui.project_page", "local page = ui.project_page");
    let declarations = r#"
local first = ui.root { id = 'first', render = function() return ui.text('First root from the package') end }
local second = ui.root { id = 'second', render = function() return ui.text('Second root from the package') end }
local status = ui.run_status { id = 'flag', render = function() return ui.status_line('Status only') end }
"#;
    let preview = |selection: Option<&str>| {
        let mut args = vec!["preview", ".", "--headless"];
        if let Some(selection) = selection {
            args.extend(["--contribution", selection]);
        }
        run_example_cli(&dir, &args)
    };
    for entries in
        ["first, page, second, status", "second, status, first, page"]
    {
        fs::write(&file, format!("{page}\n{declarations}\nreturn ui.contributions({{{entries}}})\n")).unwrap();
        let ambiguous = preview(None);
        assert!(!ambiguous.status.success(), "{}", text(&ambiguous));
        let error = text(&ambiguous);
        for id in ["root/first", "root/second", "project_page/tasks"] {
            assert!(error.contains(id), "{error}");
        }
        for (id, marker) in [
            ("root/first", "First root from the package"),
            ("second", "Second root from the package"),
            ("project_page/tasks", "Finish Invoice"),
        ] {
            let outcome = preview(Some(id));
            assert_example_ok(&outcome);
            let frame: Value = serde_json::from_slice(&outcome.stdout).unwrap();
            assert!(
                frame["elements"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|node| node["text"] == marker)
            );
            assert_eq!(frame["fixture"]["writes"], 0);
        }
        let wrong = preview(Some("run_status/flag"));
        assert!(!wrong.status.success(), "{}", text(&wrong));
        assert!(text(&wrong).contains("needs a preview host"));
        let wrong = preview(Some("root/tasks"));
        assert!(!wrong.status.success(), "{}", text(&wrong));
        assert!(text(&wrong).contains("unknown preview contribution"));
        assert!(!dir.join("unused-data").exists());
    }
}

#[test]
fn client_pack_validation_preserves_cached_root_and_validates_exact_sources() {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("project");
    copy(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../client/default"),
        &folder,
    );
    let out = root.path().join("current.bundle");
    let fresh = root.path().join("fresh.bundle");
    let pack = |path: &Path| {
        run_example_cli(
            &folder,
            &["pack-client", ".", "--out", path.to_str().unwrap()],
        )
    };
    let boot = || {
        example_command(&folder, &["check-root"])
            .env("HEIKO_CLIENT_BUNDLE", &out)
            .output()
            .unwrap()
    };
    let entry = folder.join("src/client.luau");
    let helper = folder.join("src/layout.luau");
    let source = fs::read(&entry).unwrap();
    let body = fs::read(&helper).unwrap();

    assert_example_ok(&pack(&out));
    assert_example_ok(&boot());
    let working = fs::read(&out).unwrap();
    let digest = fs::read(out.with_extension("sha256")).unwrap();

    for invalid in [
        "return {placeholder = true}",
        "return require('heiko').ui.contributions({})",
        "return { id = 'bad', point = 'root', render = 42 }",
        "local ui = require('heiko').ui; local r = ui.root { id='same', render=function() return ui.text('valid body') end }; return ui.contributions({r, r})",
    ] {
        fs::write(&entry, invalid).unwrap();
        let check = run_example_cli(&folder, &["check", "."]);
        assert!(!check.status.success(), "{}", text(&check));
        for destination in [&out, &fresh] {
            let rejected = pack(destination);
            let report = text(&rejected);
            assert!(!rejected.status.success(), "{report}");
            assert!(report.contains("[client_descriptor]"), "{report}");
            assert!(report.contains("src/client.luau:1:1"), "{report}");
        }
        assert!(!fresh.exists());
        assert!(!fresh.with_extension("sha256").exists());
        assert_eq!(fs::read(&out).unwrap(), working);
        assert_eq!(fs::read(out.with_extension("sha256")).unwrap(), digest);
        assert_example_ok(&boot());
    }

    fs::write(&entry, source).unwrap();
    fs::write(&helper, "return { render = 1 }").unwrap();
    let check = run_example_cli(&folder, &["check", "."]);
    assert!(!check.status.success(), "{}", text(&check));
    let refused = pack(&out);
    assert!(!refused.status.success(), "{}", text(&refused));
    assert!(text(&refused).contains("[client_descriptor]"));
    assert_eq!(fs::read(&out).unwrap(), working);
    assert_example_ok(&boot());

    fs::write(&helper, body).unwrap();
    assert_example_ok(&pack(&out));
    assert_eq!(fs::read(&out).unwrap(), working);
    assert_eq!(fs::read(out.with_extension("sha256")).unwrap(), digest);

    let status = "local ui = require('heiko').ui; return ui.run_status { id='line', render=function() return ui.status_line('Available offline') end }";
    fs::write(&entry, status).unwrap();
    assert_example_ok(&run_example_cli(&folder, &["check", "."]));
    assert_example_ok(&pack(&fresh));
    let first = fs::read(&fresh).unwrap();
    let first_digest = fs::read(fresh.with_extension("sha256")).unwrap();
    assert_example_ok(&pack(&fresh));
    assert_eq!(fs::read(&fresh).unwrap(), first);
    assert_eq!(
        fs::read(fresh.with_extension("sha256")).unwrap(),
        first_digest
    );
    assert_eq!(fs::read(&out).unwrap(), working);
    assert_example_ok(&boot());
    assert!(!folder.join("unused-data").exists());
}

#[cfg(unix)]
#[test]
fn client_pack_publication_keeps_a_launchable_pair_with_a_read_only_digest() {
    use std::os::unix::fs::PermissionsExt;

    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("project");
    copy(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../client/default"),
        &folder,
    );
    let output = root.path().join("current.bundle");
    let digest = output.with_extension("sha256");
    let pack = || {
        run_example_cli(
            &folder,
            &["pack-client", ".", "--out", output.to_str().unwrap()],
        )
    };
    let boot = || {
        example_command(&folder, &["check-root"])
            .env("HEIKO_CLIENT_BUNDLE", &output)
            .output()
            .unwrap()
    };
    assert_example_ok(&pack());
    assert_example_ok(&boot());
    let first = fs::read(&output).unwrap();
    let first_digest = fs::read(&digest).unwrap();
    let entry = folder.join("src/client.luau");
    let mut source = fs::read(&entry).unwrap();
    source.extend_from_slice(b"\n-- A newer valid client layout\n");
    fs::write(entry, source).unwrap();
    assert_example_ok(&run_example_cli(&folder, &["check", "."]));

    fs::set_permissions(&digest, fs::Permissions::from_mode(0o444)).unwrap();
    let replacement = pack();
    if replacement.status.success() {
        assert_ne!(fs::read(&output).unwrap(), first);
        assert_ne!(fs::read(&digest).unwrap(), first_digest);
    } else {
        assert_eq!(fs::read(&output).unwrap(), first, "{}", text(&replacement));
        assert_eq!(fs::read(&digest).unwrap(), first_digest);
    }
    assert_example_ok(&boot());

    fs::set_permissions(&digest, fs::Permissions::from_mode(0o644)).unwrap();
    assert_example_ok(&pack());
    assert_ne!(fs::read(&output).unwrap(), first);
    assert_example_ok(&boot());
}

#[test]
fn client_sdk_examples_declare_a_stateful_row_editor_in_a_project_page() {
    use heiko_luau_plugins_host::{
        client_fixture::Package,
        runtime::{Files, PLUGIN},
    };

    let directory = tempfile::tempdir().unwrap();
    let starter = create_example_starter(directory.path());
    let provider = create_example_provider(directory.path());
    let contract =
        run_example_cli(&provider, &["examples", "row-editor-contract"]);
    assert_example_ok(&contract);
    fs::write(
        provider.join("src/contract.luau"),
        String::from_utf8(contract.stdout).unwrap().replace(
            "limit = 20 } },",
            "limit = 20 }, others = { returns = \"rows\", limit = 20 } },",
        ),
    )
    .unwrap();
    let implementation =
        run_example_cli(&provider, &["examples", "row-editor-provider"]);
    assert_example_ok(&implementation);
    fs::write(
        provider.join("src/plugin.luau"),
        String::from_utf8(implementation.stdout).unwrap().replace(
            "list = heiko.records.list",
            "list = heiko.records.list, others = heiko.records.list",
        ),
    )
    .unwrap();
    let manifest = starter.join("heiko.toml");
    let old_manifest = fs::read_to_string(&manifest).unwrap();
    fs::write(
        manifest,
        old_manifest.replace(
            "queries = [\"list\"]",
            "queries = [\"list\", \"others\"]",
        ),
    )
    .unwrap();
    fs::remove_file(starter.join("heiko.client.lock.json")).unwrap();
    assert_example_ok(&run_example_cli(
        &starter,
        &["pin-client", ".", "--provider", provider.to_str().unwrap()],
    ));
    let smoke = run_example_cli(&starter, &["examples", "row-editor-test"]);
    assert_example_ok(&smoke);
    fs::write(starter.join("tests/checklist.luau"), smoke.stdout).unwrap();
    let helper = run_example_cli(&starter, &["examples", "stateful-edit"]);
    assert_example_ok(&helper);
    assert_eq!(helper.stdout, example("stateful-edit.luau").as_bytes());
    fs::write(starter.join("src/stateful-edit.luau"), helper.stdout).unwrap();
    let sample = run_example_cli(&starter, &["examples", "project-row-editor"]);
    assert_example_ok(&sample);
    let sample = String::from_utf8(sample.stdout).unwrap();
    let entry = starter.join("src/client.luau");
    let check = || run_example_cli(&starter, &["check", "."]);
    let install = || run_example_cli(&starter, &["install", ".", "--json"]);
    let reject = |source: &str, reason: &str| {
        fs::write(&entry, source).unwrap();
        for output in [check(), install()] {
            let message = text(&output);
            assert!(!output.status.success(), "{message}");
            assert!(message.contains(reason), "{message}");
        }
        assert!(!starter.join("unused-data").exists());
    };

    reject("return require('stateful-edit')", "ui.row_editor");
    reject(
        &sample.replace(
            "input_fields = { title = \"title\", note = \"note\" },",
            "",
        ),
        "input_fields",
    );
    reject(
        &sample.replace("source = query", "source = h.services.tasks.others()"),
        "must edit its owning page query",
    );
    reject(
        &sample.replace("source = query", "source = h.services.private.list()"),
        "client_undeclared_service",
    );
    reject(&sample.replace(", note = \"note\"", ""), "input_fields");
    reject(
        &sample.replace(
            "component = edit",
            "component = { init = edit.init, view = edit.view }",
        ),
        "update",
    );
    let editor = sample
        .split_once("editors = {")
        .unwrap()
        .1
        .split_once("\n    },")
        .unwrap()
        .0;
    reject(
        &sample.replace(editor, &format!("{editor}{editor}")),
        "repeats a row editor ID",
    );
    reject(
        &sample.replace("note = \"note\"", "note = \"private_missing\""),
        "must map named inputs to public query fields",
    );

    for order in ["status, page", "page, status"] {
        let declarations = sample.replace(
            "return h.ui.project_page",
            "local page = h.ui.project_page",
        );
        fs::write(&entry, format!(r#"{declarations}
local status = h.ui.run_status {{ id = "status", render = function() return h.ui.status_line("Available") end }}
return h.ui.contributions({{{order}}})
"#)).unwrap();
        assert_example_ok(&check());
    }

    fs::write(&entry, &sample).unwrap();
    assert_example_ok(&check());
    let types = run_example_cli(&starter, &["types", "."]);
    assert_example_ok(&types);
    let emitted =
        fs::read_to_string(starter.join(".heiko/heiko-client.luau")).unwrap();
    assert!(emitted.contains("read row_editor"));
    assert_example_ok(&install());

    let files = Files::read(&starter, PLUGIN).unwrap();
    let page = Package::preview(&files, &starter)
        .unwrap()
        .source()
        .unwrap();
    let [editor] = page.editors() else {
        panic!("the packaged page must declare one editor")
    };
    assert_eq!(editor.id, "finish");
    assert_eq!(editor.module, "stateful-edit");
    assert_eq!(editor.edit_key, "task");
    assert_eq!(
        editor.input_fields.get("note").map(String::as_str),
        Some("note")
    );
}

#[test]
fn client_sdk_examples_start_the_row_editor_with_the_generated_pin_and_fixture()
{
    use serde_json::{Value, json};

    let directory = tempfile::tempdir().unwrap();
    let home = directory.path();
    let ordinary = create_example_starter(home);
    let denied = run_example_cli(home, &["new", "bad-flags", "--row-editor"]);
    assert!(!denied.status.success());
    assert!(text(&denied).contains("--row-editor requires new with --ui"));
    let generated = run_example_cli(
        home,
        &["new", "editor-checklist", "--ui", "--row-editor"],
    );
    assert_example_ok(&generated);
    let layout = home.join("editor-checklist");
    let provider = create_example_provider(home);
    for (example, path) in [
        ("row-editor-contract", "src/contract.luau"),
        ("row-editor-provider", "src/plugin.luau"),
    ] {
        let output = run_example_cli(home, &["examples", example]);
        assert_example_ok(&output);
        fs::write(provider.join(path), &output.stdout).unwrap();
    }

    let lock = layout.join("heiko.client.lock.json");
    let generated_lock = fs::read(&lock).unwrap();
    let folder = provider.to_str().unwrap();
    let pinned = run_example_cli(
        &layout,
        &["pin-client", ".", "--provider", folder, "--update"],
    );
    assert_example_ok(&pinned);
    assert_eq!(fs::read(lock).unwrap(), generated_lock);

    let ordinary_lock = ordinary.join("heiko.client.lock.json");
    let original = fs::read(&ordinary_lock).unwrap();
    for update in [false, true] {
        let mut args = vec!["pin-client", ".", "--provider", folder];
        if update {
            args.push("--update");
        }
        let refused = run_example_cli(&ordinary, &args);
        assert!(!refused.status.success());
        assert!(
            text(&refused)
                .contains("public schema changed at the same version"),
            "{}",
            text(&refused)
        );
        assert_eq!(fs::read(&ordinary_lock).unwrap(), original);
    }
    let regular = run_example_cli(&ordinary, &["preview", ".", "--headless"]);
    assert_example_ok(&regular);
    assert!(text(&regular).contains("Finish Mail"));
    for args in [
        vec!["check", "."],
        vec!["types", "."],
        vec!["test", ".", "--jobs", "1"],
        vec!["install", ".", "--json"],
    ] {
        assert_example_ok(&run_example_cli(&layout, &args));
    }

    let fixture_path = layout.join("preview/default.json");
    let sample = run_example_cli(home, &["examples", "row-editor-preview"]);
    assert_example_ok(&sample);
    assert_eq!(fs::read(&fixture_path).unwrap(), sample.stdout);
    let mut fixture: Value = serde_json::from_slice(&sample.stdout).unwrap();
    for variant in 0..2 {
        if variant == 1 {
            let rows = fixture["records"]["tasks"].as_array_mut().unwrap();
            rows.reverse();
            rows[0]["id"] = json!("renamed-invoice");
            rows[1]["id"] = json!("renamed-mail");
            fixture["reverse"] = json!(true);
            fs::write(&fixture_path, serde_json::to_vec(&fixture).unwrap())
                .unwrap();
        }
        for viewport in ["390x844", "1440x900"] {
            let result = run_example_cli(
                &layout,
                &["preview", ".", "--headless", "--viewport", viewport],
            );
            assert_example_ok(&result);
            let frame: Value = serde_json::from_slice(&result.stdout).unwrap();
            assert_eq!(
                frame["fixture"],
                json!({"reads":1,"commands":0,"writes":0})
            );
            let elements = frame["elements"].as_array().unwrap();
            let y = |title: &str| {
                let matches: Vec<_> = elements
                    .iter()
                    .filter(|element| element["text"] == title)
                    .collect();
                assert_eq!(matches.len(), 1);
                matches[0]["rect"][1].as_f64().unwrap()
            };
            assert_eq!(y("Mail") < y("Invoice"), variant == 1);
            assert_eq!(
                elements
                    .iter()
                    .filter(|element| element["text"] == "Edit"
                        && element["inert"] == false)
                    .count(),
                2
            );
        }

        for (field, wrong) in [
            ("title", json!(false)),
            ("note", json!(true)),
            ("done", json!("false")),
        ] {
            for (index, value) in [(0, None), (1, Some(wrong))] {
                let mut invalid = fixture.clone();
                let row =
                    invalid["records"]["tasks"][index].as_object_mut().unwrap();
                if let Some(value) = value {
                    row.insert(field.to_owned(), value);
                } else {
                    row.remove(field).unwrap();
                }
                fs::write(&fixture_path, serde_json::to_vec(&invalid).unwrap())
                    .unwrap();
                let result =
                    run_example_cli(&layout, &["preview", ".", "--headless"]);
                assert!(!result.status.success(), "{}", text(&result));
                let path =
                    format!("fixture.records.tasks[{}].{field}", index + 1);
                assert!(text(&result).contains(&path), "{}", text(&result));
            }
        }
    }
    fs::copy(ordinary.join("preview/default.json"), &fixture_path).unwrap();
    let old = run_example_cli(&layout, &["preview", ".", "--headless"]);
    assert!(!old.status.success(), "{}", text(&old));
    assert!(text(&old).contains("fixture.records.tasks[1].note"));
}

#[test]
fn client_fixture_exercises_row_editor_interactions_and_delivers_results() {
    let directory = tempfile::tempdir().unwrap();
    let home = directory.path();
    let made = run_example_cli(
        home,
        &["new", "tested-editor", "--ui", "--row-editor"],
    );
    assert_example_ok(&made);
    let folder = home.join("tested-editor");
    let helper = folder.join("src/stateful-edit.luau");
    let original_helper = fs::read_to_string(&helper).unwrap();
    let run = |filter: &str| {
        run_example_cli(
            &folder,
            &[
                "test",
                ".",
                "--filter",
                filter,
                "--jobs",
                "1",
                "--seed",
                "20261212",
                "--verbose",
            ],
        )
    };
    let sample_name = "a checklist supplies public editor inputs";
    assert_example_ok(&run(sample_name));

    for (old, changed, reason) in [
        (
            r#"event.name == "review""#,
            r#"event.name == "ignored-review""#,
            "Finish Mail",
        ),
        ("{ ui.submit(action) }", "nil", "assertion failed"),
        (
            r#"return { confirming = false, result = event.outcome.status }, nil"#,
            "return model, nil",
            "applied",
        ),
    ] {
        let mutated = original_helper.replace(old, changed);
        assert_ne!(original_helper, mutated);
        fs::write(&helper, mutated).unwrap();
        let output = run(sample_name);
        assert!(!output.status.success(), "{}", text(&output));
        assert!(text(&output).contains(reason), "{}", text(&output));
    }
    fs::write(&helper, &original_helper).unwrap();

    let entry = folder.join("src/client.luau");
    let original_entry = fs::read_to_string(&entry).unwrap();
    let declaration = original_entry
        .split_once("    editors = {\n")
        .unwrap()
        .1
        .split_once("    },\n}")
        .unwrap()
        .0;
    let finish = declaration.replace(
        r#"id = "finish","#,
        r#"id = "finish", label = "Edit task","#,
    );
    let archive = declaration
        .replace(
            r#"id = "finish","#,
            r#"id = "archive", label = "Archive task","#,
        )
        .replace("component = edit,", "component = archive,");
    let expanded = original_entry
        .replace(
            "local query =",
            "local archive = require(\"archive-edit\")\nlocal query =",
        )
        .replace(declaration, &format!("{finish}{archive}"));
    fs::write(&entry, expanded).unwrap();
    let second = original_helper
        .replace(r#""Review ""#, r#""Archive ""#)
        .replace(r#""Finish ""#, r#""Store ""#);
    fs::write(folder.join("src/archive-edit.luau"), second).unwrap();
    fs::write(
        folder.join("tests/editor-delivery.luau"),
        include_str!("fixtures/row-editor-delivery.luau"),
    )
    .unwrap();
    assert_example_ok(&run_example_cli(&folder, &["check", "."]));
    let generated =
        run("row editor routes local input and correlated delivery");
    assert_example_ok(&generated);
    assert!(text(&generated).contains("40"), "{}", text(&generated));
}
