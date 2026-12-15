//! `heiko-plugin check` and `heiko-plugin test` (ADR 0053), as the installed
//! package's check runs them: their exit says how it went, and what they
//! print what they found.

use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

use crate::common::{
    HEIKO_PLUGIN,
    combined_output as text,
    plugins_dir as source,
};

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
        dir.join("heiko-memory/src/plugin.luau"),
        "return heiko.plugin {",
    )
    .unwrap();
    let output = check(&dir);
    assert_eq!(output.status.code(), Some(1), "{}", text(&output));
    assert!(text(&output).contains("heiko-memory"), "{}", text(&output));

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

fn pack_command(dir: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(HEIKO_PLUGIN);
    command
        .args(args)
        .current_dir(dir)
        .env("HEIKO_PLUGINS_DIR", source())
        .env("XDG_DATA_HOME", dir.join("unused-data"));
    command
}

fn run_pack_cli(dir: &Path, args: &[&str]) -> Output {
    pack_command(dir, args).output().unwrap()
}

fn assert_ok(output: &Output) {
    assert!(output.status.success(), "{}", text(output));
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
        run_pack_cli(
            &folder,
            &["pack-client", ".", "--out", path.to_str().unwrap()],
        )
    };
    let boot = || {
        pack_command(&folder, &["check-root"])
            .env("HEIKO_CLIENT_BUNDLE", &out)
            .output()
            .unwrap()
    };
    let entry = folder.join("src/client.luau");
    let helper = folder.join("src/layout.luau");
    let source = fs::read(&entry).unwrap();
    let body = fs::read(&helper).unwrap();

    assert_ok(&pack(&out));
    assert_ok(&boot());
    let working = fs::read(&out).unwrap();
    let digest = fs::read(out.with_extension("sha256")).unwrap();

    for invalid in [
        "return {placeholder = true}",
        "return require('heiko').ui.contributions({})",
        "return { id = 'bad', point = 'root', render = 42 }",
        "local ui = require('heiko').ui; local r = ui.root { id='same', render=function() return ui.text('valid body') end }; return ui.contributions({r, r})",
    ] {
        fs::write(&entry, invalid).unwrap();
        for destination in [&out, &fresh] {
            let rejected = pack(destination);
            let report = text(&rejected);
            assert!(!rejected.status.success(), "{report}");
            assert!(report.contains("src/client.luau"), "{report}");
        }
        assert!(!fresh.exists());
        assert!(!fresh.with_extension("sha256").exists());
        assert_eq!(fs::read(&out).unwrap(), working);
        assert_eq!(fs::read(out.with_extension("sha256")).unwrap(), digest);
        assert_ok(&boot());
    }

    fs::write(&entry, source).unwrap();
    fs::write(&helper, "return { render = 1 }").unwrap();
    let refused = pack(&out);
    assert!(!refused.status.success(), "{}", text(&refused));
    assert!(text(&refused).contains("src/client.luau"));
    assert_eq!(fs::read(&out).unwrap(), working);
    assert_ok(&boot());

    fs::write(&helper, body).unwrap();
    assert_ok(&pack(&out));
    assert_eq!(fs::read(&out).unwrap(), working);
    assert_eq!(fs::read(out.with_extension("sha256")).unwrap(), digest);

    let status = "local ui = require('heiko').ui; return ui.run_status { id='line', render=function() return ui.status_line('Available offline') end }";
    fs::write(&entry, status).unwrap();
    assert_ok(&run_pack_cli(&folder, &["check", "."]));
    assert_ok(&pack(&fresh));
    let first = fs::read(&fresh).unwrap();
    let first_digest = fs::read(fresh.with_extension("sha256")).unwrap();
    assert_ok(&pack(&fresh));
    assert_eq!(fs::read(&fresh).unwrap(), first);
    assert_eq!(
        fs::read(fresh.with_extension("sha256")).unwrap(),
        first_digest
    );
    assert_eq!(fs::read(&out).unwrap(), working);
    assert_ok(&boot());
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
        run_pack_cli(
            &folder,
            &["pack-client", ".", "--out", output.to_str().unwrap()],
        )
    };
    let boot = || {
        pack_command(&folder, &["check-root"])
            .env("HEIKO_CLIENT_BUNDLE", &output)
            .output()
            .unwrap()
    };
    assert_ok(&pack());
    assert_ok(&boot());
    let first = fs::read(&output).unwrap();
    let first_digest = fs::read(&digest).unwrap();
    let entry = folder.join("src/client.luau");
    let mut source = fs::read(&entry).unwrap();
    source.extend_from_slice(b"\n-- A newer valid client layout\n");
    fs::write(entry, source).unwrap();
    assert_ok(&run_pack_cli(&folder, &["check", "."]));

    fs::set_permissions(&digest, fs::Permissions::from_mode(0o444)).unwrap();
    let replacement = pack();
    if replacement.status.success() {
        assert_ne!(fs::read(&output).unwrap(), first);
        assert_ne!(fs::read(&digest).unwrap(), first_digest);
    } else {
        assert_eq!(fs::read(&output).unwrap(), first, "{}", text(&replacement));
        assert_eq!(fs::read(&digest).unwrap(), first_digest);
    }
    assert_ok(&boot());

    fs::set_permissions(&digest, fs::Permissions::from_mode(0o644)).unwrap();
    assert_ok(&pack());
    assert_ne!(fs::read(&output).unwrap(), first);
    assert_ok(&boot());
}
