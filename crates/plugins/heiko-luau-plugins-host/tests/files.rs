//! What a Luau plugin's tools read (ADR 0050, gap G): the folders its
//! `uses.files` names and nothing past them, through `..` or a link
//! alike; what image a file is; and the blobs it keeps, read back whole
//! as the interface asks for them.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{io::Cursor, path::Path};

use heiko_luau_plugins_host::files::{Files, blob, blobs_dir};
use heiko_testing::block_on_io;
use serde_json::{Value, json};

/// A PNG of `width`×`height`.
fn png(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = Vec::new();
    image::RgbImage::new(width, height)
        .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
        .unwrap();
    bytes
}

/// A workspace with a plot and a note in it, a folder beside it with a
/// secret, and the blobs' folder.
struct Fixture {
    dir: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        std::fs::create_dir_all(path.join("work/sub")).unwrap();
        std::fs::write(path.join("work/plot.png"), png(12, 8)).unwrap();
        std::fs::write(path.join("work/notes.txt"), "a note").unwrap();
        std::fs::write(
            path.join("work/sub/chart.svg"),
            "<?xml version=\"1.0\"?>\n<svg xmlns=\"http://www.w3.org/2000/svg\"/>",
        )
        .unwrap();
        std::fs::create_dir(path.join("outside")).unwrap();
        std::fs::write(path.join("outside/secret.txt"), "secret").unwrap();
        std::os::unix::fs::symlink(
            path.join("outside/secret.txt"),
            path.join("work/link.txt"),
        )
        .unwrap();
        Self { dir }
    }

    fn files(&self, declared: &[&str]) -> Files {
        let declared: Vec<String> =
            declared.iter().map(|folder| (*folder).to_owned()).collect();
        Files::new(
            &declared,
            Some(self.dir.path().join("work")),
            Some(self.dir.path().join("blobs")),
        )
    }

    fn path(&self, rest: &str) -> String {
        self.dir.path().join(rest).display().to_string()
    }
}

fn call(files: &Files, name: &str, args: Value) -> Result<Value, String> {
    block_on_io(files.call(name, &args)).map(|reply| reply.value)
}

#[test]
fn a_tool_reads_its_workspace_and_lists_it() {
    let f = Fixture::new();
    let files = f.files(&["workspace"]);
    assert_eq!(
        call(&files, "files_read", json!({ "path": "notes.txt" })),
        Ok(json!("a note"))
    );
    assert_eq!(
        call(&files, "files_read", json!({ "path": " @notes.txt " })),
        Ok(json!("a note"))
    );
    assert_eq!(
        call(
            &files,
            "files_read",
            json!({ "path": "notes.txt", "limit": 2 })
        ),
        Ok(json!("a "))
    );
    assert_eq!(
        call(
            &files,
            "files_read",
            json!({ "path": "notes.txt", "bytes": true })
        ),
        Ok(json!("YSBub3Rl"))
    );
    let listed = call(&files, "files_list", json!({ "path": "." })).unwrap();
    let names: Vec<&str> = listed
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["link.txt", "notes.txt", "plot.png", "sub"]);
    assert_eq!(listed[3]["dir"], json!(true));
    let error =
        call(&files, "files_read", json!({ "path": "plot.png" })).unwrap_err();
    assert!(error.contains("is not text"), "{error}");
}

#[test]
fn nothing_past_its_folders_is_read() {
    let f = Fixture::new();
    let files = f.files(&["workspace"]);
    for path in [
        "../outside/secret.txt".to_owned(),
        "link.txt".to_owned(),
        f.path("outside/secret.txt"),
        "sub/../../outside/secret.txt".to_owned(),
    ] {
        let error =
            call(&files, "files_read", json!({ "path": path })).unwrap_err();
        assert!(
            error.contains("its folder is not in `uses.files`"),
            "{path}: {error}"
        );
    }
    let error =
        call(&files, "files_read", json!({ "path": "gone.txt" })).unwrap_err();
    assert!(error.starts_with("Cannot read gone.txt: "), "{error}");
    // A folder declared by its path reaches what is in it, and only it.
    let outside = f.files(&[&f.path("outside")]);
    assert_eq!(
        call(
            &outside,
            "files_read",
            json!({ "path": f.path("outside/secret.txt") })
        ),
        Ok(json!("secret"))
    );
    let error = call(&outside, "files_read", json!({ "path": "notes.txt" }))
        .unwrap_err();
    assert!(
        error.contains("its folder is not in `uses.files`"),
        "{error}"
    );
}

#[test]
fn a_file_says_the_image_it_is_by_its_bytes() {
    let f = Fixture::new();
    let files = f.files(&["workspace"]);
    assert_eq!(
        call(&files, "files_image", json!({ "path": "plot.png" })),
        Ok(json!({
            "size": png(12, 8).len(),
            "mime": "image/png",
            "width": 12,
            "height": 8,
        }))
    );
    assert_eq!(
        call(&files, "files_image", json!({ "path": "sub/chart.svg" }))
            .unwrap()["mime"],
        json!("image/svg+xml")
    );
    assert_eq!(
        call(&files, "files_image", json!({ "path": "notes.txt" })),
        Ok(json!({ "size": 6 }))
    );
}

#[test]
fn a_blob_is_read_back_whole() {
    let f = Fixture::new();
    let files = f.files(&["workspace"]);
    let kept =
        call(&files, "blobs_put", json!({ "path": "plot.png" })).unwrap();
    assert_eq!(kept["size_bytes"], json!(png(12, 8).len()));
    let data = block_on_io(blob(f.dir.path().join("blobs"), &kept)).unwrap();
    use base64::Engine as _;
    assert_eq!(
        base64::engine::general_purpose::STANDARD
            .decode(data)
            .unwrap(),
        png(12, 8)
    );
    // The same bytes are one blob.
    let again =
        call(&files, "blobs_put", json!({ "path": "plot.png" })).unwrap();
    assert_eq!(again["digest"], kept["digest"]);
}

/// A kept blob saved out lands at the path asked for, then beside it as
/// `name (2).ext`, never over a file there; only in a folder it writes
/// (heiko-outputs' Save, ADR 0084).
#[test]
fn a_blob_is_saved_beside_never_over_a_file() {
    let f = Fixture::new();
    let downloads = f.path("downloads");
    let files = Files::new(
        &["workspace".to_owned(), downloads.clone()],
        Some(f.dir.path().join("work")),
        Some(f.dir.path().join("blobs")),
    )
    .writing(std::slice::from_ref(&downloads));
    let kept =
        call(&files, "blobs_put", json!({ "path": "notes.txt" })).unwrap();
    let save = |path: &str| {
        call(&files, "blobs_save", json!({ "blob": kept, "path": path }))
    };
    let first = format!("{downloads}/notes.txt");
    assert_eq!(save(&first), Ok(json!(first)));
    std::fs::write(&first, "changed by the person").unwrap();
    let second = format!("{downloads}/notes (2).txt");
    assert_eq!(save(&first), Ok(json!(second)));
    assert_eq!(
        std::fs::read_to_string(&first).unwrap(),
        "changed by the person"
    );
    assert_eq!(std::fs::read_to_string(&second).unwrap(), "a note");
    let bare = format!("{downloads}/README");
    std::fs::write(&bare, "there").unwrap();
    assert_eq!(save(&bare), Ok(json!(format!("{downloads}/README (2)"))));
    // Not into the workspace, which it only reads.
    assert!(save("copy.txt").is_err());
    // Nor a blob it does not keep.
    assert!(
        call(
            &files,
            "blobs_save",
            json!({ "blob": { "digest": "sha256:none" }, "path": first })
        )
        .is_err()
    );
}

#[test]
fn a_projects_blobs_are_a_folder_of_their_own() {
    let root = Path::new("/blobs");
    assert_eq!(
        blobs_dir(root, "heiko-canvas", "owner/repo"),
        root.join("heiko-canvas").join("owner_repo")
    );
    assert_ne!(
        blobs_dir(root, "heiko-canvas", "a"),
        blobs_dir(root, "other", "a")
    );
}

/// A new folder is new reach: the person allows it before a version
/// that reads it is active.
#[test]
fn a_new_folder_waits_for_an_allow() {
    let before = heiko_luau_plugins::Uses {
        files: vec!["workspace".into()],
        ..Default::default()
    };
    let after = heiko_luau_plugins::Uses {
        files: vec!["workspace".into(), "~/Pictures".into()],
        ..Default::default()
    };
    assert_eq!(
        after.grown_from(&before, "p"),
        ["reading files in `~/Pictures`"]
    );
    assert_eq!(
        before.grown_from(&Default::default(), "p"),
        ["reading the run's workspace"]
    );
}

/// Frontmatter is the file's start, between `---` lines, whatever the
/// line ends: each key with its value as written, and the text after it;
/// anything else says why it is none (ADR 0050, gap K).
#[test]
fn frontmatter_is_found_at_the_start_only() {
    let f = Fixture::new();
    let files = f.files(&["workspace"]);
    let front = |text: &str| {
        std::fs::write(f.dir.path().join("work/SKILL.md"), text).unwrap();
        call(&files, "files_frontmatter", json!({ "path": "SKILL.md" }))
            .unwrap()
    };
    let read = front(
        "---\nname: a\ncount: 404\nratio: 1.0\non: true\nnone: ~\nlist: [x]\n---\nbody\n",
    );
    assert_eq!(read["body"], json!("body\n"));
    let keys: Vec<(String, String, Value)> = read["keys"]
        .as_array()
        .unwrap()
        .iter()
        .map(|key| {
            (
                key["key"].as_str().unwrap().to_owned(),
                key["kind"].as_str().unwrap().to_owned(),
                key["text"].clone(),
            )
        })
        .collect();
    assert_eq!(
        keys,
        [
            ("name".into(), "string".into(), json!("a")),
            ("count".into(), "integer".into(), json!("404")),
            ("ratio".into(), "float".into(), json!("1.0")),
            ("on".into(), "boolean".into(), json!("true")),
            ("none".into(), "null".into(), Value::Null),
            ("list".into(), "other".into(), Value::Null),
        ]
    );
    assert_eq!(
        front("---\r\nname: a\r\n---\r\nbody")["body"],
        json!("body")
    );
    assert_eq!(front("\u{feff}---\nx: 1\n---")["body"], json!(""));
    assert_eq!(
        front("# no frontmatter\n")["error"],
        json!("SKILL.md does not start with frontmatter (---)")
    );
    assert_eq!(
        front("---\nname: a\n")["error"],
        json!("SKILL.md's frontmatter has no closing ---")
    );
    assert_eq!(
        front("---\n- a\n---\n")["error"],
        json!("its frontmatter is not a list of keys and values")
    );
}

/// `package`, `data` and `skills` name the folders the host gives, and
/// a folder in one; the roots say where each is.
#[test]
fn the_package_data_and_skills_folders_are_where_the_host_says() {
    let f = Fixture::new();
    let declared: Vec<String> =
        ["package/skills", "skills"].map(str::to_owned).to_vec();
    let files = Files::new(&declared, None, None)
        .with_package(Some(f.dir.path().join("work")))
        .with_skills(Some(f.dir.path().join("outside")));
    let roots = call(&files, "files_roots", json!({})).unwrap();
    assert_eq!(roots["package/skills"], json!(f.path("work/skills")));
    assert_eq!(roots["skills"], json!(f.path("outside")));
    assert_eq!(
        call(
            &files,
            "files_read",
            json!({ "path": f.path("outside/secret.txt") })
        ),
        Ok(json!("secret"))
    );
    let error = call(
        &files,
        "files_read",
        json!({ "path": f.path("work/notes.txt") }),
    )
    .unwrap_err();
    assert!(
        error.contains("its folder is not in `uses.files`"),
        "{error}"
    );
}

/// Pin: `files_frontmatter` refuses files over `MAX_BYTES`, and
/// `files_repository` requires `"repository"` in `uses.files`.
#[test]
fn frontmatter_rejects_oversized_files_and_files_repository_requires_capability()
 {
    let f = Fixture::new();
    let big = f.dir.path().join("work/huge.md");
    let over =
        vec![b'a'; (heiko_luau_plugins_host::files::MAX_BYTES as usize) + 16];
    std::fs::write(&big, over).unwrap();

    let files = Files::new(
        &["workspace".into()],
        Some(f.dir.path().join("work")),
        None,
    )
    .with_repositories(vec![("demo".into(), f.dir.path().join("outside"))]);

    let err = call(
        &files,
        "files_frontmatter",
        json!({ "path": f.path("work/huge.md") }),
    )
    .unwrap_err();
    assert!(err.contains("at most"), "{err}");

    let err = call(&files, "files_repository", json!({ "name": "demo" }))
        .unwrap_err();
    assert!(err.contains("repository"), "{err}");
}

/// Property: no sequence of path traversal segments (`..`, absolute paths,
/// symlinks pointing outside the declared root, or nested symlinks inside a
/// subdir) can read, list, overwrite, rename out of, or delete a sentinel
/// file outside the declared workspace root.
#[cfg(unix)]
#[hegel::test(test_cases = 120)]
fn files_sandbox_contains_traversal_and_symlinks(tc: hegel::TestCase) {
    use std::os::unix::fs::symlink;

    use hegel::generators as gs;

    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path().join("ws");
    let outside = dir.path().join("outside");
    std::fs::create_dir_all(workspace.join("sub")).unwrap();
    std::fs::create_dir_all(&outside).unwrap();

    let secret_file = outside.join("sentinel.txt");
    std::fs::write(&secret_file, b"TOP_SECRET_OUTSIDE").unwrap();
    std::fs::write(workspace.join("ok.txt"), b"inside").unwrap();

    symlink(&secret_file, workspace.join("escape_file")).unwrap();
    symlink(&outside, workspace.join("escape_dir")).unwrap();
    symlink(&outside, workspace.join("sub").join("nested_escape")).unwrap();

    let files = Files::new(&["workspace".to_owned()], Some(workspace), None)
        .writing(&["workspace".to_owned()]);

    let segments = [
        "..",
        ".",
        "sub",
        "escape_file",
        "escape_dir",
        "nested_escape",
        "sentinel.txt",
        "outside",
        "new_file.txt",
    ];
    let parts: Vec<usize> = tc.draw(
        gs::vecs(gs::integers::<usize>().max_value(segments.len() - 1))
            .min_size(1)
            .max_size(5),
    );
    let rel: String = parts
        .iter()
        .map(|&i| segments[i])
        .collect::<Vec<_>>()
        .join("/");
    let candidate = if tc.draw(gs::booleans()) {
        outside.join(&rel).display().to_string()
    } else {
        rel
    };

    let op = tc.draw(gs::integers::<u8>().min_value(0).max_value(5));
    let reply = match op {
        0 => call(&files, "files_read", json!({ "path": candidate })),
        1 => call(&files, "files_list", json!({ "path": candidate })),
        2 => call(
            &files,
            "files_write",
            json!({ "path": candidate, "text": "tampered" }),
        ),
        3 => call(&files, "files_remove", json!({ "path": candidate })),
        4 => call(
            &files,
            "files_rename",
            json!({ "path": "ok.txt", "to": candidate }),
        ),
        _ => call(
            &files,
            "files_rename",
            json!({ "path": candidate, "to": "stolen.txt" }),
        ),
    };

    if let Ok(ok) = &reply {
        let rendered = ok.to_string();
        assert!(
            !rendered.contains("TOP_SECRET_OUTSIDE"),
            "leaked outside secret on op={op}, candidate={candidate:?}: {rendered}"
        );
    }
    assert_eq!(
        std::fs::read_to_string(&secret_file).unwrap(),
        "TOP_SECRET_OUTSIDE",
        "outside sentinel modified/removed on op={op}, candidate={candidate:?}"
    );
    let outside_entries: Vec<_> = std::fs::read_dir(&outside)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(
        outside_entries,
        vec![std::ffi::OsString::from("sentinel.txt")],
        "unexpected file created in outside dir on op={op}, candidate={candidate:?}"
    );
}

/// Property: `files_frontmatter` never panics on arbitrary UTF-8 input
/// (including malformed YAML, multiple documents, BOM, CRLF, and missing
/// closing `---`), and always returns a well-formed object with `keys` or
/// `error`.
#[hegel::test(test_cases = 200)]
fn files_frontmatter_never_panics_on_arbitrary_input(tc: hegel::TestCase) {
    use hegel::generators as gs;

    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path().join("ws");
    std::fs::create_dir_all(&workspace).unwrap();

    let mode = tc.draw(gs::integers::<u8>().min_value(0).max_value(3));
    let content = match mode {
        0 => tc.draw(gs::text().max_size(200)),
        1 => {
            let yaml = tc.draw(gs::text().max_size(120));
            let body = tc.draw(gs::text().max_size(80));
            let nl = if tc.draw(gs::booleans()) {
                "\r\n"
            } else {
                "\n"
            };
            let bom = if tc.draw(gs::booleans()) {
                "\u{feff}"
            } else {
                ""
            };
            format!("{bom}---{nl}{yaml}{nl}---{nl}{body}")
        }
        2 => {
            let key = tc.draw(
                gs::text()
                    .alphabet("abcdefghijklmnopqrstuvwxyz_-")
                    .min_size(1)
                    .max_size(12),
            );
            let val = tc.draw(gs::sampled_from(vec![
                "hello", "42", "1.5", "true", "null", "[1, 2]", "{a: 1}",
            ]));
            let body = tc.draw(gs::text().max_size(60));
            format!("---\n{key}: {val}\n---\n{body}")
        }
        _ => {
            let body = tc.draw(gs::text().max_size(100));
            format!("---\na: 1\n---\n---\nb: 2\n{body}")
        }
    };

    std::fs::write(workspace.join("doc.md"), content.as_bytes()).unwrap();
    let files = Files::new(&["workspace".to_owned()], Some(workspace), None);
    let value = call(&files, "files_frontmatter", json!({ "path": "doc.md" }))
        .expect("valid UTF-8 file should not fail IO");

    let obj = value.as_object().expect("frontmatter returns object");
    assert!(
        obj.contains_key("keys") || obj.contains_key("error"),
        "unexpected frontmatter shape: {obj:?}"
    );
    if let Some(keys) = obj.get("keys") {
        for entry in keys.as_array().unwrap() {
            let kind = entry["kind"].as_str().unwrap();
            assert!(
                matches!(
                    kind,
                    "string"
                        | "integer"
                        | "float"
                        | "boolean"
                        | "null"
                        | "other"
                ),
                "unexpected scalar kind: {kind}"
            );
        }
    }
}
