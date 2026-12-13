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

#[test]
fn client_preview_executes_validated_scripted_command_arguments() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path();
    let layout = starter(root);
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins");
    let path = layout.to_str().unwrap();
    let provider = root.join("fixture-tasks");
    fs::create_dir_all(provider.join("src")).unwrap();
    let sample = |name: &str| {
        let output = command(root, &["examples", name]);
        assert!(output.status.success(), "{}", report(&output));
        String::from_utf8(output.stdout).unwrap()
    };
    fs::write(provider.join("heiko.toml"), sample("provider-manifest"))
        .unwrap();
    fs::write(
        provider.join("src/contract.luau"),
        sample("row-editor-contract").replace(
            "arguments = { note = \"string\" }",
            "arguments = { note = \"string\", checked = \"boolean\" }",
        ),
    )
    .unwrap();
    fs::write(
        provider.join("src/plugin.luau"),
        sample("row-editor-provider"),
    )
    .unwrap();
    fs::rename(
        layout.join("heiko.client.lock.json"),
        root.join("original-untyped-starter.lock"),
    )
    .unwrap();
    let pin = command(
        root,
        &["pin-client", path, "--provider", provider.to_str().unwrap()],
    );
    assert!(pin.status.success(), "{}", report(&pin));

    let entry = layout.join("src/client.luau");
    let source = fs::read_to_string(&entry).unwrap();
    let typed = source.replace(
        "tasks.finish(task)",
        "tasks.finish(task, { note = task.note, checked = not task.done })",
    );
    assert_ne!(source, typed);
    fs::write(entry, typed).unwrap();
    fs::write(
        layout.join("tests/checklist.luau"),
        r#"--!strict
local t = require("heiko").test
local tasks = t.service("tasks")

t.screen("typed direct fixture delivery", function(app)
    for _, reversed in ipairs({false, true}) do
        local first = if reversed then "invoice" else "mail"
        local second = if reversed then "mail" else "invoice"
        local page = t.mount(app, {
            project = "sample",
            records = { [tasks] = {
                { id = first, title = "Shared title", done = false, note = first .. "-private", revision = first .. "-r1" },
                { id = second, title = "Shared title", done = false, note = second .. "-private", revision = second .. "-r1" },
            } },
            commands = { [tasks] = { finish = { done = true } } },
        })
        local request = page:press(tasks.finish, "mail")
        t.equal(request.record, "mail")
        t.equal(page:deliver(request).status, "ok")
        local mail = assert(page:record(tasks, "mail"))
        t.equal(mail.done, true)
        t.equal(mail.note, "mail-private")
        local invoice = assert(page:record(tasks, "invoice"))
        t.equal(invoice.done, false)
        t.equal(invoice.note, "invoice-private")
        t.equal(invoice.revision, "invoice-r1")
        t.equal(page:deliver(request).status, "ok")
        t.equal(page:stats().writes, 1)
        t.equal(assert(page:record(tasks, "mail")).revision, mail.revision)
    end
end)
"#,
    )
    .unwrap();
    for args in [
        vec!["check", path],
        vec![
            "test",
            path,
            "--jobs",
            "1",
            "--seed",
            "20261212",
            "--verbose",
        ],
    ] {
        let output = run(root, &sdk, &args);
        assert!(output.status.success(), "{}", report(&output));
        if args[0] == "test" {
            assert!(report(&output).contains("typed direct fixture delivery"));
        }
    }

    let fixture_path = layout.join("preview/default.json");
    let mut fixture: Value =
        serde_json::from_slice(&fs::read(&fixture_path).unwrap()).unwrap();
    for row in fixture["records"]["tasks"].as_array_mut().unwrap() {
        row["note"] = json!("preview-private-argument");
    }
    for reversed in [false, true] {
        fixture["reverse"] = json!(reversed);
        if reversed {
            fixture["records"]["tasks"]
                .as_array_mut()
                .unwrap()
                .reverse();
        }
        fs::write(&fixture_path, serde_json::to_vec(&fixture).unwrap())
            .unwrap();
        for viewport in ["390x844", "1440x900"] {
            let opened = preview(root, &layout, &["--viewport", viewport]);
            let mail = visible(&opened, "Finish Mail").unwrap();
            let invoice = visible(&opened, "Finish Invoice").unwrap();
            assert_eq!(
                mail["rect"][1].as_f64().unwrap()
                    < invoice["rect"][1].as_f64().unwrap(),
                reversed
            );
            let point = center(mail);
            let after = preview(
                root,
                &layout,
                &["--viewport", viewport, "--click", &point],
            );
            assert!(visible(&after, "Completed Mail").is_some());
            assert!(visible(&after, "Finish Invoice").is_some());
            assert!(visible(&after, "Completed Invoice").is_none());
            assert_eq!(
                after["fixture"],
                json!({"reads": 2, "commands": 1, "writes": 1})
            );
            assert!(!after.to_string().contains("preview-private-argument"));
        }
    }
}

#[test]
fn client_preview_handles_editor_open_without_a_service_command() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path();
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins");
    let generated = run(root, &sdk, &["new", "garden", "--ui", "--row-editor"]);
    assert!(generated.status.success(), "{}", report(&generated));
    let package = root.join("garden");
    let path = package.to_str().unwrap();
    let fixture_path = package.join("preview/default.json");
    let mut fixture: Value =
        serde_json::from_slice(&fs::read(&fixture_path).unwrap()).unwrap();
    let counts = json!({"reads": 1, "commands": 0, "writes": 0});
    for case in 0..4 {
        let reversed = case % 2 == 1;
        fixture["reverse"] = json!(reversed);
        let rows = fixture["records"]["tasks"].as_array_mut().unwrap();
        for row in rows.iter_mut() {
            row["title"] = json!(if case < 2 {
                if row["id"] == "mail" {
                    "Mail"
                } else {
                    "Invoice"
                }
            } else {
                "Same title"
            });
            row["note"] = json!("preview-editor-private-input");
        }
        let selected = usize::from(!reversed);
        fs::write(&fixture_path, serde_json::to_vec(&fixture).unwrap())
            .unwrap();
        let expected_review = if case < 2 {
            "Review Mail"
        } else {
            "Review Same title"
        };
        for viewport in ["390x844", "1440x900"] {
            let opened = preview(root, &package, &["--viewport", viewport]);
            let mut edits: Vec<_> = opened["elements"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|element| {
                    element["text"] == "Edit" && element["inert"] == false
                })
                .collect();
            edits.sort_by(|left, right| {
                left["rect"][1]
                    .as_f64()
                    .unwrap()
                    .total_cmp(&right["rect"][1].as_f64().unwrap())
            });
            assert_eq!(edits.len(), 2, "{opened}");
            let click = center(edits[selected]);
            let args = ["--viewport", viewport, "--click", &click];
            let changed = preview(root, &package, &args);
            assert_eq!(changed["fixture"], counts);
            assert!(visible(&changed, expected_review).is_some(), "{changed}");
            assert!(visible(&changed, "Review Invoice").is_none(), "{changed}");

            let inspected = preview(
                root,
                &package,
                &["--inspect", "--viewport", viewport, "--click", &click],
            );
            assert_eq!(inspected["refusal"], Value::Null, "{inspected}");
            assert_eq!(inspected["target"]["editor"], "finish", "{inspected}");
            assert_eq!(inspected["target"]["record"], "mail", "{inspected}");
            assert_eq!(inspected["target"]["action"], "open", "{inspected}");
            assert!(
                inspected["controls"].as_array().unwrap().iter().any(
                    |control| {
                        control["editor"] == "finish"
                            && control["record"] == "mail"
                            && control["action"] == "event"
                    }
                ),
                "{inspected}"
            );
            assert!(
                !inspected
                    .to_string()
                    .contains("preview-editor-private-input")
            );

            let miss = command(
                root,
                &[
                    "preview",
                    path,
                    "--headless",
                    "--viewport",
                    viewport,
                    "--click",
                    "0,0",
                ],
            );
            assert!(!miss.status.success(), "{}", report(&miss));
            assert!(report(&miss).contains("no active fixture control"));
            let inspected_miss = preview(
                root,
                &package,
                &["--inspect", "--viewport", viewport, "--click", "0,0"],
            );
            assert_eq!(inspected_miss["target"], Value::Null);
            assert_eq!(inspected_miss["refusal"], "no_active_control");
        }
    }
}
