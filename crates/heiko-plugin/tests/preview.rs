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
