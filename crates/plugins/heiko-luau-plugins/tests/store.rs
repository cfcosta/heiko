//! A Luau plugin's store (ADR 0048's first seam): what a session reads
//! and lists is what a plain map holds after the same writes; a session
//! goes in whole or not at all, a crash anywhere in its commit included;
//! and hooks that read and write it take turns, so none loses another's
//! write.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{collections::BTreeMap, sync::Arc};

use hegel::{TestCase, generators as gs};
use heiko_luau_plugins::{
    runtime::{Context, Hook, NoReach, load},
    store::{Fuse, Kv, Stores},
};
use heiko_testing::block_on_io;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

/// One write of a session.
#[derive(Debug, Clone)]
enum Write {
    Put(u8, i64),
    Delete(u8),
}

/// Sessions as drawn: each its writes (put or delete, a key, a value)
/// and whether it commits.
type Sessions = Vec<(Vec<(bool, u8, i64)>, bool)>;

fn key(k: u8) -> String {
    format!("k{}/{}", k % 2, k)
}

/// Sessions of writes, each committed or dropped, read back after each:
/// the store holds what a map given the committed ones holds, and a
/// session reads its own writes before it commits.
#[hegel::test(test_cases = 100)]
fn a_store_holds_what_its_committed_sessions_wrote(tc: TestCase) {
    let sessions: Sessions = tc.draw(
        gs::vecs(hegel::tuples!(
            gs::vecs(hegel::tuples!(
                gs::booleans(),
                gs::integers::<u8>().max_value(5),
                gs::integers::<i64>().min_value(-3).max_value(3),
            ))
            .max_size(5),
            gs::booleans(),
        ))
        .max_size(6),
    );
    block_on_io(async {
        let kv = Arc::new(Kv::memory(Fuse::never()).await.unwrap());
        let mut model: BTreeMap<String, Value> = BTreeMap::new();
        for (writes, commits) in sessions {
            let mut session = kv.session().await;
            let mut seen = model.clone();
            for (put, k, n) in writes {
                let write = if put {
                    Write::Put(k, n)
                } else {
                    Write::Delete(k)
                };
                match write {
                    Write::Put(k, n) => {
                        session.put(&key(k), json!(n));
                        seen.insert(key(k), json!(n));
                    }
                    Write::Delete(k) => {
                        session.delete(&key(k));
                        seen.remove(&key(k));
                    }
                }
                for k in 0..6 {
                    assert_eq!(
                        session.get(&key(k)).await.unwrap(),
                        seen.get(&key(k)).cloned()
                    );
                }
                let listed: Vec<(String, Value)> =
                    session.list("k1/").await.unwrap();
                let want: Vec<(String, Value)> = seen
                    .iter()
                    .filter(|(k, _)| k.starts_with("k1/"))
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                assert_eq!(listed, want);
            }
            if commits {
                session.commit().await.unwrap();
                model = seen;
            }
            assert_eq!(kv.everything().await.unwrap(), model);
        }
    });
}

/// A key or prefix made of what a careless list would read as something
/// else: an accent, a character outside the basic plane, NUL, SQL's
/// wildcards `%` and `_`, the separator, and letters in both cases.
#[hegel::composite]
fn odd_key(tc: &TestCase, max: usize) -> String {
    let pieces: Vec<&str> = vec![
        "a",
        "A",
        "/",
        "%",
        "_",
        "\0",
        "\u{e9}",
        "e\u{301}",
        "\u{1d11e}",
    ];
    let pieces: Vec<&str> =
        tc.draw(gs::vecs(gs::sampled_from(pieces)).max_size(max));
    pieces.concat()
}

/// Whether it puts or deletes, its key and its value.
type Put = (bool, String, i64);

/// A session lists, for any prefix, what a map holds under it: the
/// keys that start with it, in order, the store's and the session's own
/// writes together, before and after each commit. Keys and prefixes
/// are drawn from accents, NUL, `%`, `_` and `/`, and prefixes are
/// often a key cut short, so a prefix ends inside a character as often
/// as between two.
#[hegel::test(test_cases = 200)]
fn a_session_lists_prefixes_like_a_map_for_any_key(tc: TestCase) {
    let sessions: Vec<(Vec<Put>, bool)> = tc.draw(
        gs::vecs(hegel::tuples!(
            gs::vecs(hegel::tuples!(
                gs::booleans(),
                odd_key(4),
                gs::integers::<i64>().min_value(-3).max_value(3),
            ))
            .max_size(6),
            gs::booleans(),
        ))
        .max_size(4),
    );
    let mut prefixes: Vec<String> =
        tc.draw(gs::vecs(odd_key(2)).min_size(1).max_size(4));
    for (writes, _) in &sessions {
        for (_, key, _) in writes {
            let cut = tc.draw(gs::integers::<usize>().max_value(key.len()));
            if key.is_char_boundary(cut) {
                prefixes.push(key[..cut].to_owned());
            }
        }
    }
    let under = |map: &BTreeMap<String, Value>, prefix: &str| {
        map.iter()
            .filter(|(key, _)| key.starts_with(prefix))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect::<Vec<_>>()
    };
    block_on_io(async {
        let kv = Arc::new(Kv::memory(Fuse::never()).await.unwrap());
        let mut model: BTreeMap<String, Value> = BTreeMap::new();
        for (writes, commits) in sessions {
            let mut session = kv.session().await;
            let mut seen = model.clone();
            for (put, key, n) in writes {
                if put {
                    session.put(&key, json!(n));
                    seen.insert(key, json!(n));
                } else {
                    session.delete(&key);
                    seen.remove(&key);
                }
                for prefix in &prefixes {
                    assert_eq!(
                        session.list(prefix).await.unwrap(),
                        under(&seen, prefix),
                        "under {prefix:?}"
                    );
                }
            }
            if commits {
                session.commit().await.unwrap();
                model = seen;
            } else {
                drop(session);
            }
            let session = kv.session().await;
            for prefix in &prefixes {
                assert_eq!(
                    session.list(prefix).await.unwrap(),
                    under(&model, prefix),
                    "under {prefix:?}, committed"
                );
            }
            for key in model.keys() {
                assert_eq!(
                    session.get(key).await.unwrap().as_ref(),
                    model.get(key),
                    "{key:?}"
                );
            }
        }
        assert_eq!(kv.everything().await.unwrap(), model);
    });
}

/// A key with NUL in it lists under its prefixes: SQLite reads text only
/// up to a NUL, so "\0" matched no prefix but "".
#[test]
fn a_key_with_nul_lists_under_its_prefixes() {
    block_on_io(async {
        let kv = Arc::new(Kv::memory(Fuse::never()).await.unwrap());
        let mut session = kv.session().await;
        session.put("\0", json!(0));
        session.put("a\0b", json!(1));
        session.commit().await.unwrap();
        let session = kv.session().await;
        assert_eq!(
            session.list("\0").await.unwrap(),
            [("\0".into(), json!(0))]
        );
        assert_eq!(
            session.list("a\0").await.unwrap(),
            [("a\0b".into(), json!(1))]
        );
        assert_eq!(session.get("a\0b").await.unwrap(), Some(json!(1)));
    });
}

/// heiko closes in the middle of a session's commit, after a drawn number
/// of writes: once the store opens again from its file, it holds the
/// sessions committed before, whole, and nothing of the one cut off.
#[hegel::test(test_cases = 60)]
fn a_crash_in_a_commit_leaves_the_sessions_before_it_whole(tc: TestCase) {
    let sessions: Vec<Vec<(u8, i64)>> = tc.draw(
        gs::vecs(
            gs::vecs(hegel::tuples!(
                gs::integers::<u8>().max_value(4),
                gs::integers::<i64>().max_value(9),
            ))
            .min_size(1)
            .max_size(4),
        )
        .min_size(1)
        .max_size(4),
    );
    let writes_through: i64 = tc.draw(gs::integers::<i64>().max_value(20));
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    block_on_io(async {
        let fuse = Fuse::after(writes_through);
        let kv = Arc::new(Kv::open(&path, fuse.clone()).await.unwrap());
        let mut model: BTreeMap<String, Value> = BTreeMap::new();
        for writes in &sessions {
            let mut session = kv.session().await;
            let mut next = model.clone();
            for (k, n) in writes {
                session.put(&key(*k), json!(n));
                next.insert(key(*k), json!(n));
            }
            match session.commit().await {
                Ok(()) => model = next,
                Err(_) => {
                    assert!(fuse.blown());
                    break;
                }
            }
        }
        drop(kv);
        let reopened = Kv::open(&path, Fuse::never()).await.unwrap();
        assert_eq!(reopened.everything().await.unwrap(), model);
    });
}

const COUNTER: &str = r#"
local heiko = require("heiko")
return heiko.plugin { uses = { store = true },
  actions = {
    bump = function(args, model, env)
      heiko.give(heiko.cmd.store.put("a" .. args.i, args.i))
      heiko.give(heiko.cmd.store.put("b" .. args.i, args.i))
      if args.fail then error("it fails after writing") end
      -- What the step gave is committed before the next await reads.
      local a = heiko.await(heiko.cmd.store.get("a" .. args.i))
      local b = heiko.await(heiko.cmd.store.get("b" .. args.i))
      return { a, b }
    end,
  },
}
"#;

/// Steps take turns with the store (ADR 0056): as many bumps at once as
/// there are each commit what their step gave whole, and the await after
/// it reads it back. A step that fails writes nothing of what it gave.
#[test]
fn hooks_take_turns_with_the_store_and_a_failing_one_writes_nothing() {
    block_on_io(async {
        let loaded =
            load("counter", crate::common::plugin_files("counter", COUNTER))
                .await
                .unwrap();
        assert!(loaded.declaration.uses.store);
        let kv = Arc::new(Kv::memory(Fuse::never()).await.unwrap());
        let context = Context {
            app: heiko_luau_plugins::runtime::Data {
                store: Some(kv.clone()),
                search: None,
            },
            ..Context::default()
        };
        let bumps = (0..20).map(|i| {
            let (loaded, context) = (loaded.clone(), context.clone());
            tokio::spawn(async move {
                let outcome = loaded
                    .call(
                        &Hook::Action("bump".into()),
                        json!({ "i": i }),
                        &context,
                        Arc::new(NoReach),
                        CancellationToken::new(),
                    )
                    .await;
                (i, outcome)
            })
        });
        for bump in futures_util::future::join_all(bumps).await {
            let (i, outcome) = bump.unwrap();
            assert_eq!(outcome.error, None);
            assert_eq!(outcome.value, json!([i, i]));
        }
        let everything = kv.everything().await.unwrap();
        assert_eq!(everything.len(), 40, "{everything:?}");
        let failed = loaded
            .call(
                &Hook::Action("bump".into()),
                json!({ "i": 99, "fail": true }),
                &context,
                Arc::new(NoReach),
                CancellationToken::new(),
            )
            .await;
        assert!(failed.error.is_some());
        let everything = kv.everything().await.unwrap();
        assert_eq!(everything.len(), 40, "{everything:?}");
        assert!(!everything.contains_key("a99"));
    });
}

/// A restart discovers the same owners and ignores unrelated files.
#[test]
fn disk_discovery_never_promotes_an_app_file_or_a_label_to_an_owner() {
    use heiko_luau_plugins::Scope;
    use heiko_ui_plugin::{OwnerId, agents::AgentId};
    let dir = tempfile::tempdir().unwrap();
    let me = OwnerId::Personal;
    let alpha = AgentId::allocate().scope();
    let beta = AgentId::allocate().scope();
    block_on_io(async {
        let stores = Stores::at(dir.path().to_owned());
        for scope in [Scope::App, Scope::Owner(me), Scope::Owner(alpha)] {
            stores.of("todo", scope).await.unwrap();
        }
        stores.close().await;
        for invalid in ["admin", "OWNER", "%70ersonal", "agent-invalid"] {
            std::fs::write(
                dir.path().join("todo").join(format!("{invalid}.db")),
                b"bad",
            )
            .unwrap();
        }
        std::fs::create_dir(dir.path().join("todo").join(format!("{beta}.db")))
            .unwrap();
        let again = Stores::at(dir.path().to_owned());
        assert_eq!(again.owners_of("todo").await, [me, alpha]);
        assert!(again.owners_of("other").await.is_empty());
        std::fs::remove_dir(dir.path().join("todo").join(format!("{beta}.db")))
            .unwrap();
        again.of("todo", beta).await.unwrap();
        let mut expected = [me, alpha, beta];
        expected.sort();
        assert_eq!(again.owners_of("todo").await, expected);
        assert!(dir.path().join("todo").join(format!("{beta}.db")).is_file());
    });
}

/// A plugin whose action commits `put` while `rev` is `expect`.
const COMMITS: &str = r#"
local heiko = require("heiko")
return heiko.plugin({
  uses = { store = true },
  actions = {
    commit = function(args)
      return heiko.await(heiko.cmd.store.commit({
        -- A table holds no nil: none is `json.null`.
        expect = { rev = if args.expect == nil then json.null else args.expect },
        put = { rev = args.rev, note = args.note },
        delete = { "gone" },
      }))
    end,
  },
})
"#;

/// A commit goes in whole while what it expects still holds, and else
/// writes nothing and says so (ADR 0056): a key it expects nil is one the
/// store does not have.
#[test]
fn a_commit_writes_only_while_what_it_expects_holds() {
    block_on_io(async {
        let loaded =
            load("commits", crate::common::plugin_files("commits", COMMITS))
                .await
                .unwrap();
        let kv = Arc::new(Kv::memory(Fuse::never()).await.unwrap());
        let context = Context {
            app: heiko_luau_plugins::runtime::Data {
                store: Some(kv.clone()),
                search: None,
            },
            ..Context::default()
        };
        let commit = |args: Value| {
            let (loaded, context) = (loaded.clone(), context.clone());
            async move {
                let outcome = loaded
                    .call(
                        &Hook::Action("commit".into()),
                        args,
                        &context,
                        Arc::new(NoReach),
                        CancellationToken::new(),
                    )
                    .await;
                assert_eq!(outcome.error, None);
                outcome.value
            }
        };
        let mut session = kv.session().await;
        session.put("gone", json!(true));
        session.commit().await.unwrap();
        // No `rev` yet: one that expects none goes in.
        assert_eq!(
            commit(json!({ "rev": 1, "note": "first" })).await,
            json!(true)
        );
        assert_eq!(
            json!(kv.everything().await.unwrap()),
            json!({ "rev": 1, "note": "first" })
        );
        // One that read before it, expecting none, writes nothing.
        assert_eq!(
            commit(json!({ "rev": 1, "note": "late" })).await,
            json!(false)
        );
        assert_eq!(kv.everything().await.unwrap()["note"], json!("first"));
        // One that read it goes in.
        assert_eq!(
            commit(json!({ "expect": 1, "rev": 2, "note": "second" })).await,
            json!(true)
        );
        assert_eq!(kv.everything().await.unwrap()["rev"], json!(2));
    });
}
