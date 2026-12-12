use std::{fs, path::Path};

use serde_json::Value;

use crate::ui_starter::{report, run};

const GUIDE: &str =
    include_str!("../../../docs/research/luau-plugin-authoring.md");

fn example(section: &str) -> &str {
    GUIDE
        .split_once(section)
        .unwrap()
        .1
        .split_once("```luau\n")
        .unwrap()
        .1
        .split_once("```")
        .unwrap()
        .0
}

fn prepare(root: &Path, name: &str, source: &str) {
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("heiko.toml"), format!("name = {name:?}\nversion = \"1.0.0\"\ndescription = \"Public point example\"\n\n[client]\napi = 1\n")).unwrap();
    fs::write(root.join("src/client.luau"), source).unwrap();
}

fn sdk() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins")
}

fn checked(root: &Path, package: &Path, source: &str) -> Vec<Value> {
    fs::write(package.join("src/client.luau"), source).unwrap();
    let output = run(
        root,
        &sdk(),
        &["check", package.to_str().unwrap(), "--json"],
    );
    assert!(
        !output.status.success(),
        "erroneous example passed strict checking: {source}"
    );
    let json: Value = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|_| panic!("{}", report(&output)));
    assert_eq!(json[0]["error"], "strict client check failed");
    json[0]["diagnostics"].as_array().unwrap().clone()
}

#[test]
fn client_status_types_check_the_literal_guide_example_and_reject_other_shapes()
{
    use heiko_ui_client::points::{Output, Point, Props};

    let point = Point::RunStatus.descriptor();
    assert_eq!(
        (point.props, point.output),
        (Props::RunStatus, Output::Status)
    );
    assert!(point.parent_events.is_empty());

    let root = tempfile::tempdir().unwrap();
    let name = "status-example";
    let package = root.path().join(name);
    let source = example("## Add a status line");
    prepare(&package, name, source);
    let arg = package.to_str().unwrap();
    for args in [vec!["types", arg], vec!["check", arg, "--json"]] {
        let output = run(root.path(), &sdk(), &args);
        assert!(output.status.success(), "{}", report(&output));
    }
    let types =
        fs::read_to_string(package.join(".heiko/heiko-client.luau")).unwrap();
    assert!(types.contains("read run_status:"));
    assert!(types.contains("read status_line:"));
    assert!(!types.contains("read store:"));
    let forbidden = source.replace(
        "if run.issue then",
        "local transcript = run.transcript\n        if run.issue then",
    );
    let wrong = source.replace(
        "ui.status_line(\"Issue\", run.issue)",
        "ui.button(\"Issue\", { __heiko_action = \"native\" :: \"native\" })",
    );
    for (body, token) in [(forbidden, "transcript"), (wrong, "ui.button")] {
        let diagnostics = checked(root.path(), &package, &body);
        let offending_line =
            body.lines().position(|line| line.contains(token)).unwrap() + 1;
        assert!(
            diagnostics.iter().any(|d| {
                d["code"] == "client_type_error"
                    && d["span"]["file"] == "src/client.luau"
                    && d["span"]["line"] == offending_line
                    && d["span"]["column"]
                        .as_u64()
                        .is_some_and(|column| column > 1)
            }),
            "{token}: {diagnostics:#?}"
        );
    }
}

#[test]
fn client_composer_types_check_the_literal_wrapper_and_keep_the_base_sealed() {
    use heiko_ui_client::points::{Output, Point, Props};

    let point = Point::Composer.descriptor();
    assert_eq!(
        (point.props, point.output),
        (Props::Composer, Output::PlanWithBaseMount)
    );
    let root = tempfile::tempdir().unwrap();
    let name = "composer-example";
    let package = root.path().join(name);
    let source = example("## Wrap a component");
    prepare(&package, name, source);
    let arg = package.to_str().unwrap();
    for args in [vec!["types", arg], vec!["check", arg, "--json"]] {
        let output = run(root.path(), &sdk(), &args);
        assert!(output.status.success(), "{}", report(&output));
    }
    let types =
        fs::read_to_string(package.join(".heiko/heiko-client.luau")).unwrap();
    assert!(types.contains("read compact: boolean"));
    assert!(types.contains("read composer:"));
    assert!(types.contains("ComposerBase"));
    assert!(!types.contains("read store:"));
    let editor_map: Value = serde_json::from_slice(
        &fs::read(package.join(".heiko/resolution.json")).unwrap(),
    )
    .unwrap();
    let file = &editor_map["sources"]["src/client.luau"];
    assert_eq!(file["sdk"], "heiko-client.luau");
    assert_eq!(file["imports"][0]["name"], "heiko");
    for (from, to, token) in [
        ("props.compact", "props.copmact", "copmact"),
        ("return base", "return ui.text(base.draft)", "base.draft"),
        (
            "return base",
            "return ui.button(\"Send\", base)",
            "ui.button",
        ),
    ] {
        let body = source.replacen(from, to, 1);
        assert_ne!(body, source);
        let diagnostics = checked(root.path(), &package, &body);
        let offending_line =
            body.lines().position(|line| line.contains(token)).unwrap() + 1;
        assert!(
            diagnostics.iter().any(|d| {
                d["code"] == "client_type_error"
                    && d["span"]["file"] == "src/client.luau"
                    && d["span"]["line"] == offending_line
                    && d["span"]["column"]
                        .as_u64()
                        .is_some_and(|column| column > 1)
            }),
            "{token}: {diagnostics:#?}"
        );
    }
}

#[test]
fn client_route_types_require_fields_and_exact_tags_at_the_authored_call_site()
{
    const SPECIMENS: &str = include_str!(
        "../../heiko-ui-client-luau/tests/fixtures/route-types.luau"
    );
    let root = tempfile::tempdir().unwrap();
    let name = "route-layout";
    let package = root.path().join(name);
    prepare(&package, name, SPECIMENS);
    let arg = package.to_str().unwrap();
    for args in [vec!["types", arg], vec!["check", arg, "--json"]] {
        let output = run(root.path(), &sdk(), &args);
        assert!(output.status.success(), "{}", report(&output));
    }

    let bundled =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../client/default");
    let bundled = run(
        root.path(),
        &sdk(),
        &["check", bundled.to_str().unwrap(), "--json"],
    );
    assert!(bundled.status.success(), "{}", report(&bundled));

    for (marker, correct, wrong) in [
        ("Compare", ", fork = \"B\"", ""),
        ("History", "route = \"history\"", "route = \"invented\""),
        (
            "Run",
            "run = \"9007199254740993\"",
            "run = 9007199254740993",
        ),
        ("Setup repos", "kind = \"repos\"", "kind = \"inventory\""),
        (
            "Plugin page",
            ", address = {package = \"calendar\", page = \"agenda\", params = {day = \"Monday\"}}",
            "",
        ),
    ] {
        let offending_line = SPECIMENS
            .lines()
            .position(|line| line.contains(&format!("ui.button({marker:?}")))
            .unwrap()
            + 1;
        let source = SPECIMENS.replacen(correct, wrong, 1);
        assert_ne!(source, SPECIMENS);
        let diagnostics = checked(root.path(), &package, &source);
        assert!(
            diagnostics.iter().any(|d| {
                d["code"] == "client_type_error"
                    && d["span"]["file"] == "src/client.luau"
                    && d["span"]["line"] == offending_line
                    && d["span"]["column"]
                        .as_u64()
                        .is_some_and(|column| column > 1)
            }),
            "{marker}: {diagnostics:#?}"
        );
    }
}
