//! heiko-memory's imports in Luau (ADR 0044; ADR 0050, gap L), on real
//! folders: what Luau's fake files cannot say, a remote read from a real
//! Git config.

use std::{path::Path, sync::OnceLock};

use heiko_luau_plugins_host::{
    files::Files,
    runtime::{self, Context, Hook, Loaded, NoReach, WithFiles, load},
};
use heiko_testing::block_on_io;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

/// A package of heiko-memory's modules and an entry of the test's own: one
/// tool, `remote`, that reads a folder's remote as the import does,
/// reading anywhere.
const ENTRY: &str = r#"
local heiko = require("heiko")
local read = require("import_read")
local host = require("host")

return heiko.plugin({
	uses = { files = { { "/", write = true } } },
	tools = {
		remote = {
			description = "the remote of a folder's repository, as the import reads it",
			call = function(args, model, env)
				return { url = read.remote(host.files, args.folder) }
			end,
		},
		scan = {
			description = "scans home through the real mailbox and host.files",
			call = function(args, model, env)
				local found = read.scan(host.files, args.home)
				local walked = 0
				for _, item in ipairs(found.items) do
					if item.place and item.place.remote == "https://example.com/parent.git" then
						walked += 1
					end
				end
				return { items = #found.items, failed = #found.failed, walked = walked }
			end,
		},
	},
})
"#;

/// The package, loaded once.
fn loaded() -> &'static Loaded {
    static LOADED: OnceLock<Loaded> = OnceLock::new();
    LOADED.get_or_init(|| {
        let src = heiko_luau_plugins::packages::find()
            .unwrap()
            .join("heiko-memory/src");
        let mut files = runtime::Files::named("heiko-memory-remote");
        files.source = ENTRY.to_owned();
        for entry in std::fs::read_dir(src).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if let Some(stem) = name.strip_suffix(".luau")
                && stem != "plugin"
            {
                files.libs.insert(
                    stem.to_owned(),
                    std::fs::read_to_string(&path).unwrap(),
                );
            }
        }
        block_on_io(load("heiko-memory-remote", files)).unwrap()
    })
}

/// What `tool` answers `args` with.
fn call_tool(tool: &str, args: Value) -> Value {
    let loaded = loaded();
    let declared = loaded.declaration.uses.files.clone();
    let files = Files::new(&declared, None, None).writing(&declared);
    let reach = std::sync::Arc::new(WithFiles {
        reach: std::sync::Arc::new(NoReach),
        files: std::sync::Arc::new(files),
    });
    let context = Context {
        run: json!({ "kind": "main", "call": "c1" }),
        project: Value::Null,
        now: json!({}),
        settings: json!({}),
        state: json!({}),
        secrets: None,
        store: None,
        app_store: None,
        search: None,
        app_search: None,
        job: None,
    };
    let started = std::time::Instant::now();
    let outcome = block_on_io(loaded.call(
        &Hook::Tool(tool.into()),
        args,
        &context,
        reach,
        CancellationToken::new(),
    ));
    assert_eq!(
        outcome.error,
        None,
        "after {:?}: {:?}",
        started.elapsed(),
        outcome.logs
    );
    outcome.value
}

/// What the `remote` tool answers `args` with.
fn call(args: Value) -> Value {
    call_tool("remote", args)
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// The remote of the repository `folder` is in, as the Luau reads it.
fn remote_of(folder: &Path) -> Value {
    call(json!({ "folder": folder.display().to_string() }))["url"].clone()
}

/// A remote comes from the config of the repository a folder is in: a
/// checkout's, a worktree's shared one, or a jj repository's Git store;
/// `origin` when there is one, else the first; none without a remote.
#[test]
fn a_folder_remote_comes_from_its_repository_config() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path().canonicalize().unwrap();
    let plain = dir.join("plain");
    write(
        &plain.join(".git/config"),
        "[core]\n\tbare = false\n[remote \"upstream\"]\n\turl = https://example.com/other.git\n[remote \"origin\"]\n\turl = git@example.com:a/plain.git\n",
    );
    std::fs::create_dir_all(plain.join("deep/er")).unwrap();
    assert_eq!(
        remote_of(&plain.join("deep/er")),
        json!("git@example.com:a/plain.git")
    );
    // A folder that is gone reads as the one above it that is there.
    assert_eq!(
        remote_of(&plain.join("gone/too")),
        json!("git@example.com:a/plain.git")
    );
    // A worktree's `.git` names its directory, which names the shared one.
    let tree = dir.join("tree");
    write(
        &tree.join(".git"),
        &format!("gitdir: {}\n", plain.join(".git/worktrees/tree").display()),
    );
    write(&plain.join(".git/worktrees/tree/commondir"), "../..\n");
    assert_eq!(remote_of(&tree), json!("git@example.com:a/plain.git"));
    // A jj repository: its Git store holds the remote.
    let jj = dir.join("jj");
    write(&jj.join(".jj/repo/store/git_target"), "git");
    write(
        &jj.join(".jj/repo/store/git/config"),
        "[remote \"fork\"]\n\turl = https://e.com/f\n",
    );
    assert_eq!(remote_of(&jj), json!("https://e.com/f"));
    let none = dir.join("none");
    write(&none.join(".git/config"), "[core]\n\tbare = false\n");
    assert_eq!(remote_of(&none), Value::Null);
}

/// Scanning a realistic home directory with 60+ Claude projects, large (>64 KiB)
/// chats, deleted worktree folders, and memory-only projects stays well within
/// the mailbox's 256-step hook limit.
#[test]
fn scan_with_many_projects_and_large_chats_stays_within_step_limit() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().canonicalize().unwrap();
    let claude = home.join(".claude/projects");
    let big_pad = "x".repeat(70 * 1024);

    // 40 projects with large (>64 KiB, <64 lines) chats, half pointing to
    // deleted folders that must walk up to find a remote.
    let parent_repo = home.join("repos");
    write(
        &parent_repo.join(".git/config"),
        "[remote \"origin\"]\n\turl = https://example.com/parent.git\n",
    );
    for i in 0..40 {
        let slug = format!("proj-{i:02}");
        let folder = if i < 20 {
            let repo = parent_repo.join(&slug);
            write(
                &repo.join(".git/config"),
                &format!(
                    "[remote \"origin\"]\n\turl = https://example.com/{slug}.git\n"
                ),
            );
            repo
        } else {
            parent_repo.join("deleted/deep/worktree").join(&slug)
        };
        let line1 = serde_json::to_string(&json!({
            "cwd": folder.display().to_string(),
            "timestamp": "2026-04-10T12:00:00Z",
        }))
        .unwrap();
        let line2 = serde_json::to_string(&json!({
            "type": "user",
            "message": { "content": big_pad },
        }))
        .unwrap();
        write(
            &claude.join(format!("-tmp-{slug}/chat-1.jsonl")),
            &format!("{line1}\n{line2}\n"),
        );
    }

    // 25 memory-only projects (no chats) forcing `decode_many` across real dirs.
    for i in 0..25 {
        let name = format!("mem{i:02}");
        let target = home.join("notes").join(&name);
        std::fs::create_dir_all(&target).unwrap();
        let encoded: String = target
            .display()
            .to_string()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        write(
            &claude.join(encoded).join("memory/tip.md"),
            &format!("---\nname: Tip {name}\ntype: project\n---\nBody.\n"),
        );
    }

    let result =
        call_tool("scan", json!({ "home": home.display().to_string() }));
    assert_eq!(result["items"], json!(65));
    assert_eq!(result["failed"], json!(0));
    assert_eq!(result["walked"], json!(20));
}

/// Scanning a realistic Antigravity home directory with 120+ brain directories
/// (user conversations with artifacts + large transcripts, subagent
/// conversations, and deleted worktree folders) stays well within the
/// mailbox's 256-step hook limit.
#[test]
fn scan_with_many_antigravity_brain_dirs_stays_within_step_limit() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().canonicalize().unwrap();
    let ag = home.join(".gemini/antigravity-cli");
    let big_pad = "x".repeat(70 * 1024);

    let parent_repo = home.join("repos");
    write(
        &parent_repo.join(".git/config"),
        "[remote \"origin\"]\n\turl = https://example.com/parent.git\n",
    );

    let mut history_lines = Vec::new();
    // 20 user conversations (10 live repos, 10 deleted worktrees walking up to parent_repo),
    // each with 1 markdown artifact and 1 large transcript.
    for i in 0..20 {
        let id = format!("user-{i:03}");
        let folder = if i < 10 {
            let repo = parent_repo.join(format!("ag-{i:02}"));
            write(
                &repo.join(".git/config"),
                &format!(
                    "[remote \"origin\"]\n\turl = https://example.com/ag-{i:02}.git\n"
                ),
            );
            repo
        } else {
            parent_repo
                .join("deleted/deep/worktree")
                .join(format!("ag-{i:02}"))
        };
        history_lines.push(
            serde_json::to_string(&json!({
                "conversationId": id,
                "workspace": folder.display().to_string(),
                "timestamp": 1_764_500_000_000_u64 + i,
            }))
            .unwrap(),
        );
        let conv = ag.join("brain").join(&id);
        write(
            &conv.join("walkthrough.md"),
            &format!("# Walkthrough {i}\n"),
        );
        let line1 = serde_json::to_string(&json!({
            "type": "USER_INPUT",
            "content": format!("Work on {id}"),
            "created_at": "2026-12-01T10:00:00Z",
        }))
        .unwrap();
        let line2 = serde_json::to_string(&json!({
            "type": "PLANNER_RESPONSE",
            "content": big_pad,
            "created_at": "2026-12-01T10:00:05Z",
        }))
        .unwrap();
        write(
            &conv.join(".system_generated/logs/transcript.jsonl"),
            &format!("{line1}\n{line2}\n"),
        );
    }
    write(
        &ag.join("history.jsonl"),
        &(history_lines.join("\n") + "\n"),
    );

    // 100 subagent conversations (not in history.jsonl) that must be skipped cheaply.
    for i in 0..100 {
        let id = format!("sub-{i:03}");
        let line1 = serde_json::to_string(&json!({
            "type": "SYSTEM_MESSAGE",
            "content": format!("[Message] timestamp=2026-12-01T10:00:00Z sender=user-000 content=Sub {i}"),
            "created_at": "2026-12-01T10:00:00Z",
        }))
        .unwrap();
        let line2 = serde_json::to_string(&json!({
            "type": "PLANNER_RESPONSE",
            "content": big_pad,
            "created_at": "2026-12-01T10:00:05Z",
        }))
        .unwrap();
        write(
            &ag.join("brain")
                .join(&id)
                .join(".system_generated/logs/transcript.jsonl"),
            &format!("{line1}\n{line2}\n"),
        );
    }

    let result =
        call_tool("scan", json!({ "home": home.display().to_string() }));
    // 20 user conversations * (1 artifact + 1 transcript) = 40 items; 10 deleted * 2 = 20 walked.
    assert_eq!(result["items"], json!(40));
    assert_eq!(result["failed"], json!(0));
    assert_eq!(result["walked"], json!(20));
}
