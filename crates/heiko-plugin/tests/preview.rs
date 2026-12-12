use std::{
    fs,
    path::{Path, PathBuf},
};

use serde_json::{Value, json};

use super::ui_starter::{command, report, run};

fn starter(root: &Path) -> PathBuf {
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins");
    let generated =
        run(root, &sdk, &["new", "garden", "--ui", "--in", "packages"]);
    assert!(generated.status.success(), "{}", report(&generated));
    root.join("packages/garden")
}

fn preview(root: &Path, package: &Path, args: &[&str]) -> Value {
    let mut options = vec!["preview", package.to_str().unwrap(), "--headless"];
    options.extend_from_slice(args);
    let output = command(root, &options);
    assert!(output.status.success(), "{}", report(&output));
    serde_json::from_slice(&output.stdout).unwrap()
}

fn visible<'a>(frame: &'a Value, text: &str) -> Option<&'a Value> {
    frame["elements"]
        .as_array()?
        .iter()
        .find(|element| element["text"] == text)
}

fn center(button: &Value) -> String {
    let rect = button["rect"].as_array().unwrap();
    let [x, y, w, h] = rect.as_slice() else {
        panic!("expected four coordinates")
    };
    let coord = |coordinate: &Value| coordinate.as_f64().unwrap();
    format!(
        "{},{}",
        coord(x) + coord(w) / 2.0,
        coord(y) + coord(h) / 2.0
    )
}

fn private_bytes(root: &Path) -> [(PathBuf, &'static [u8]); 3] {
    let files = [
        (
            root.join("data/heiko/plugins/registry-bytes"),
            b"registry" as &[u8],
        ),
        (root.join("config/heiko/preferences.json"), b"preferences"),
        (root.join("state/heiko/outbox.cbor"), b"outbox"),
    ];
    for (path, bytes) in &files {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    files
}

#[test]
fn client_preview_session_hits_controls_at_phone_and_desktop_widths() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let package = starter(root);
    let private = private_bytes(root);
    fs::copy(
        package.join("preview/default.json"),
        package.join("preview/alternate.json"),
    )
    .unwrap();
    for (viewport, size) in
        [("390x844", [390.0, 844.0]), ("1440x900", [1440.0, 900.0])]
    {
        let base = ["--fixture", "alternate", "--viewport", viewport];
        let opened = preview(root, &package, &base);
        assert_eq!(opened["viewport"], json!(size));
        assert_eq!(opened["root"]["package"], "heiko-preview");
        assert_eq!(opened["root"]["contribution"], "root");
        assert_eq!(
            opened["page"],
            json!({ "package": "garden", "id": "tasks" })
        );
        assert_eq!(opened["connection"], "online");
        assert_eq!(
            opened["fixture"],
            json!({ "reads": 1, "commands": 0, "writes": 0 })
        );
        let button = visible(&opened, "Finish Invoice")
            .unwrap_or_else(|| panic!("{opened}"));
        assert_eq!(button["inert"], false);
        let click = center(button);
        let mut args = base.to_vec();
        args.extend(["--click", &click]);
        let after = preview(root, &package, &args);
        assert!(visible(&after, "Completed Invoice").is_some(), "{after}");
        assert!(visible(&after, "Finish Mail").is_some(), "{after}");
        assert_eq!(
            after["fixture"],
            json!({ "reads": 2, "commands": 1, "writes": 1 })
        );
        let fresh = preview(root, &package, &base);
        for field in ["root", "page", "connection", "viewport", "fixture"] {
            assert_eq!(
                fresh[field], opened[field],
                "fresh preview changed {field}"
            );
        }
        assert!(visible(&fresh, "Finish Invoice").is_some(), "{fresh}");
        assert!(visible(&fresh, "Completed Invoice").is_none(), "{fresh}");

        for (mode, label) in [
            ("stale", "Preview · stale fixture"),
            ("disconnected", "Preview · disconnected fixture"),
        ] {
            let frame = preview(
                root,
                &package,
                &["--viewport", viewport, "--connection", mode],
            );
            assert_eq!(frame["connection"], mode);
            assert_eq!(frame["root"], opened["root"]);
            assert!(visible(&frame, label).is_some(), "{frame}");
            assert_eq!(frame["fixture"]["commands"], 0);
            let denied = command(
                root,
                &[
                    "preview",
                    package.to_str().unwrap(),
                    "--headless",
                    "--viewport",
                    viewport,
                    "--connection",
                    mode,
                    "--click",
                    &click,
                ],
            );
            assert_eq!(denied.status.code(), Some(1), "{}", report(&denied));
        }
    }
    for (path, before) in private {
        assert_eq!(fs::read(path).unwrap(), before);
    }
}

#[test]
fn client_preview_session_rejects_live_effects_and_invalid_fixture_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let package = starter(root);
    let path = package.to_str().unwrap();
    let private = private_bytes(root);
    let rejected = command(
        root,
        &["preview", path, "--headless", "--fixture", "missing"],
    );
    assert_eq!(rejected.status.code(), Some(1));
    assert!(
        report(&rejected).contains("preview/missing.json"),
        "{}",
        report(&rejected)
    );

    let fixture = package.join("preview/default.json");
    let good = fs::read_to_string(&fixture).unwrap();
    for effect in ["write", "grant", "install", "network"] {
        let mut bad: Value = serde_json::from_str(&good).unwrap();
        bad[effect] = json!({ "target": "live" });
        fs::write(&fixture, bad.to_string()).unwrap();
        let rejected = command(root, &["preview", path, "--headless"]);
        assert_eq!(rejected.status.code(), Some(1));
        let error = report(&rejected);
        assert!(
            error.contains("preview/default.json") && error.contains(effect),
            "{error}"
        );
    }
    fs::write(&fixture, good).unwrap();

    let manifest = package.join("heiko.toml");
    let text = fs::read_to_string(&manifest).unwrap();
    fs::write(&manifest, text.replace("api = 1", "api = 255")).unwrap();
    let rejected = command(root, &["preview", path, "--headless"]);
    assert_eq!(rejected.status.code(), Some(1));
    assert!(report(&rejected).contains(path), "{}", report(&rejected));

    for (path, before) in private {
        assert_eq!(fs::read(path).unwrap(), before);
    }
}

#[test]
fn client_preview_inspector_replays_a_shrunk_conflict_without_private_values() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let package = starter(root);
    let path = package.to_str().unwrap();
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins");
    let canaries = [
        "secret-draft-9bdc",
        "private-provider-row-7481",
        "auth-token-canary-73ee",
    ];
    let token_file = root.join("state/heiko/remote.cbor");
    fs::create_dir_all(token_file.parent().unwrap()).unwrap();
    fs::write(&token_file, canaries[2]).unwrap();
    let spec = package.join("preview/default.json");
    let mut data: Value =
        serde_json::from_slice(&fs::read(&spec).unwrap()).unwrap();
    data["records"]["tasks"][0]["title"] = json!(canaries[0]);
    data["records"]["tasks"][1]["title"] = json!(canaries[1]);
    fs::write(&spec, data.to_string()).unwrap();
    let missed = preview(root, &package, &["--inspect", "--click", "0,0"]);
    assert_eq!(missed["refusal"], "no_active_control");
    assert_eq!(missed["query_state"], "ready");
    assert_eq!(missed["provider"], "fixture-tasks");
    assert!(missed["elements"].is_null());
    let frame = preview(root, &package, &[]);
    let point =
        center(visible(&frame, &format!("Finish {}", canaries[0])).unwrap());
    let hit = preview(root, &package, &["--inspect", "--click", &point]);
    assert_eq!(
        hit["target"]["record"],
        json!({"id": "mail", "revision": "r1"})
    );
    assert!(hit["refusal"].is_null());
    for canary in canaries {
        assert!(!missed.to_string().contains(canary));
        assert!(!hit.to_string().contains(canary));
    }

    fs::write(package.join("tests/stale.luau"), r#"
local t = require("heiko").test
local g = t.gen
local tasks = t.service("tasks")
t.screen_property("stale revision should mistakenly save", function(draw, app)
    app:resize(draw(g.sampled_from({ 390, 720, 1440 })), 844)
    local time = draw(g.integers({ min = 1, max = 70 }))
    local mail = {id = "mail", title = "private-provider-row-7481", done = false, revision = "r-before"}
    local draft = {id = "draft", title = "secret-draft-9bdc", done = false, revision = "r-draft"}
    local page = t.mount(app, {
        project = "garden",
        records = {[tasks] = {mail, draft}},
        commands = {[tasks] = {finish = {done = true}}},
    })
    local request = page:press(tasks.finish, "mail")
    local updated = table.clone(mail)
    updated.revision = "r-later"
    page:replace_record(tasks, updated)
    page:advance(time)
    local answer = page:deliver(request)
    t.equal(answer.status, "ok", "a stale revision failed to save")
end)
"#).unwrap();

    let failed = run(
        root,
        &sdk,
        &[
            "test",
            path,
            "--json",
            "--filter",
            "stale revision should",
            "--seed",
            "39",
            "--cases",
            "40",
        ],
    );
    assert_eq!(failed.status.code(), Some(1), "{}", report(&failed));
    let result: Value = serde_json::from_slice(&failed.stdout).unwrap();
    let property = &result[0]["tests"][0];
    assert!(
        property["shrinks"]
            .as_u64()
            .is_some_and(|shrinks| shrinks > 0),
        "{}",
        report(&failed)
    );
    let trace = &property["preview"];
    let captured = &trace["inspection"];
    assert_eq!(captured["package"], "garden", "{property}");
    assert_eq!(captured["role"], "client");
    assert_eq!(captured["query_state"], "ready");
    assert_eq!(captured["event"], "deliver");
    assert_eq!(captured["refusal"], "stale_revision");
    assert_eq!(captured["pending"], "conflict");
    assert_eq!(captured["clock_ms"], 1);
    assert_eq!(captured["viewport"], json!([390.0, 844.0]));
    assert_eq!(captured["target"]["provider"], "fixture-tasks");
    assert_eq!(
        captured["target"]["record"],
        json!({"id": "mail", "revision": "r-before"})
    );
    assert_eq!(captured["target"]["source"]["file"], "src/client.luau");
    let expected_line = fs::read_to_string(package.join("src/client.luau"))
        .unwrap()
        .lines()
        .position(|line| line.contains("return ui.button"))
        .unwrap()
        + 1;
    assert_eq!(captured["target"]["source"]["line"], expected_line);
    assert!(
        captured["visible_keys"]
            .as_array()
            .unwrap()
            .contains(&json!("mail:finish"))
    );
    assert!(
        captured["visible_keys"]
            .as_array()
            .unwrap()
            .contains(&json!("draft:finish"))
    );

    let serialized = trace["replay"].to_string();
    let replay = run(
        root,
        &sdk,
        &[
            "preview",
            path,
            "--headless",
            "--reproduce",
            &serialized,
            "--json",
        ],
    );
    assert!(replay.status.success(), "{}", report(&replay));
    let inspection: Value = serde_json::from_slice(&replay.stdout).unwrap();
    assert_eq!(&inspection, captured);
    let rendered =
        run(root, &sdk, &["preview", path, "--reproduce", &serialized]);
    assert!(rendered.status.success(), "{}", report(&rendered));
    let text = String::from_utf8(rendered.stdout).unwrap();
    for label in [
        "garden",
        "fixture-tasks",
        "r-before",
        "stale_revision",
        "deliver",
        "mail:finish",
        "src/client.luau",
    ] {
        assert!(text.contains(label), "{text}");
    }
    for canary in canaries {
        assert!(!text.contains(canary));
        assert!(!serialized.contains(canary));
        assert!(!trace.to_string().contains(canary));
    }

    let mut wrong = trace["replay"].clone();
    wrong["fixture_digest"] = json!("deliberately-wrong");
    for (token, error) in [
        (wrong.to_string(), "fixture digest differs"),
        ("malformed".to_owned(), "invalid preview reproduction token"),
    ] {
        let invalid = run(
            root,
            &sdk,
            &[
                "preview",
                path,
                "--headless",
                "--reproduce",
                &token,
                "--json",
            ],
        );
        assert_eq!(invalid.status.code(), Some(1));
        assert!(invalid.stdout.is_empty());
        assert!(report(&invalid).contains(error), "{}", report(&invalid));
    }
    assert_eq!(fs::read_to_string(token_file).unwrap(), canaries[2]);
}
