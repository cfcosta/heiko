//! Only the named owner's built-in tools receive these virtual paths.
//! They never enter the general host path resolver or its canonical roots.

use std::{
    io,
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock},
};

use heiko_ai::files::confined::Dir;
use serde_json::{Value, json};

use super::{Files, MAX_BYTES, parsed_frontmatter};
use crate::{Declaration, SKILLS, names};

const MEMORY: &str = "agent-memory";
const CONTEXT_LIMIT: u64 = 4096;

// Each tool invocation receives a fresh mount. Its read captures the raw
// contents so sanitizing a displayed value never weakens the comparison.
#[derive(Clone)]
enum Access {
    LoadSkills,
    SaveSkill,
    ReadContext,
    EditContext(Arc<OnceLock<String>>),
}

#[derive(Clone)]
pub(super) struct Mount {
    home: PathBuf,
    access: Access,
}

impl Files {
    /// Pages may read skills or context. Only a running agent may write.
    pub(crate) fn with_agent_home(
        mut self,
        declaration: &Declaration,
        home: PathBuf,
        run: bool,
    ) -> Self {
        let writes = |token: &str| self.writes.iter().any(|name| name == token);
        let access = match declaration.name.as_str() {
            names::SKILLS => Access::LoadSkills,
            names::AGENTS_TOOLS if run && writes(SKILLS) => Access::SaveSkill,
            names::MEMORY if run && writes(MEMORY) => {
                Access::EditContext(Arc::default())
            }
            names::MEMORY => Access::ReadContext,
            _ => return self,
        };
        let mount = Mount { home, access };
        if self.declared.iter().any(|key| key == mount.root().0) {
            self.private = Some(mount);
        }
        self
    }
}

fn read_context(dir: &Dir) -> io::Result<String> {
    match dir.read("context.md", CONTEXT_LIMIT) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            Ok(String::new())
        }
        result => result,
    }
}

impl Mount {
    pub(super) fn root(&self) -> (&'static str, &'static str) {
        match self.access {
            Access::LoadSkills | Access::SaveSkill => {
                (SKILLS, "/home/agent/skills")
            }
            Access::ReadContext | Access::EditContext(_) => {
                (MEMORY, "/home/agent/memory")
            }
        }
    }

    pub(super) fn relative<'a>(&self, input: &'a str) -> Option<&'a str> {
        let rest = input.strip_prefix(self.root().1)?;
        if rest.is_empty() {
            Some("")
        } else {
            rest.strip_prefix('/')
        }
    }

    pub(super) async fn call(
        &self,
        op: &str,
        path: &str,
        args: &Value,
    ) -> Result<Value, String> {
        let mount = self.clone();
        let name = op.to_owned();
        let relative = path.to_owned();
        let text = args["text"].as_str().map(str::to_owned);
        tokio::task::spawn_blocking(move || {
            mount.perform(&name, &relative, text.as_deref())
        })
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| format!("Cannot perform {op} on {path}: {error}"))
    }

    fn perform(
        &self,
        op: &str,
        path: &str,
        text: Option<&str>,
    ) -> io::Result<Value> {
        let home = Dir::open(&self.home)?;
        let save = |dir: Dir, file: &str, limit: u64| {
            let text =
                text.filter(|s| s.len() as u64 <= limit).ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidInput,
                        format!("expected text up to {limit} bytes"),
                    )
                })?;
            dir.write(file, text)?;
            Ok(Value::Null)
        };
        match (&self.access, op, path) {
            (
                Access::ReadContext | Access::EditContext(_),
                "files_read",
                "context.md",
            ) => {
                let text = match home.child("memory") {
                    Ok(dir) => read_context(&dir)?,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {
                        String::new()
                    }
                    Err(error) => return Err(error),
                };
                if let Access::EditContext(snapshot) = &self.access {
                    let _ = snapshot.set(text.clone());
                }
                Ok(Value::String(text))
            }
            (Access::EditContext(snapshot), "files_write", "context.md") => {
                // Serialize only the final comparison and atomic replacement.
                // No lock is held while Luau runs or waits for a model.
                static WRITER: Mutex<()> = Mutex::new(());
                let previous = snapshot.get().ok_or_else(|| {
                    io::Error::other(
                        "Read workspace context before replacing it",
                    )
                })?;
                let _writer = WRITER.lock().expect("not poisoned");
                let dir = home.ensure_child("memory")?;
                if read_context(&dir)? != *previous {
                    return Err(io::Error::other(
                        "Workspace context changed. Read it again and reconcile your edit.",
                    ));
                }
                save(dir, path, CONTEXT_LIMIT)
            }
            (Access::SaveSkill, "files_write", _)
                if let Some(name) = path.strip_suffix("/SKILL.md") =>
            {
                save(
                    home.ensure_child(SKILLS)?.ensure_child(name)?,
                    "SKILL.md",
                    MAX_BYTES,
                )
            }
            (
                Access::LoadSkills,
                "files_list" | "files_frontmatter" | "files_read",
                _,
            ) => {
                let (folder, file) = if op == "files_list" {
                    (path, None)
                } else {
                    let (folder, file) =
                        path.rsplit_once('/').unwrap_or(("", path));
                    (folder, Some(file))
                };
                let mut dir = home.child(SKILLS)?;
                if !folder.is_empty() {
                    for part in folder.split('/') {
                        dir = dir.child(part)?;
                    }
                }
                if let Some(file) = file {
                    let text = dir.read(file, MAX_BYTES)?;
                    return Ok(if op == "files_read" {
                        Value::String(text)
                    } else {
                        parsed_frontmatter(&text, file)
                    });
                }
                Ok(Value::Array(
                    dir.entries()?
                        .into_iter()
                        .map(|(name, dir)| json!({ "name": name, "dir": dir }))
                        .collect(),
                ))
            }
            _ => Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "outside this tool's private files",
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use heiko_ui_plugin::agents::AgentId;

    use super::*;
    use crate::{SHARED_SKILLS, files::Folders};

    #[test]
    fn an_agent_reads_the_persons_skills_and_writes_only_its_own() {
        heiko_testing::block_on_io(async {
            let mut reader = Declaration::named(names::SKILLS);
            reader.uses.files.push(SKILLS.into());
            reader.uses.files.push(SHARED_SKILLS.into());
            let shared = tempfile::tempdir().unwrap();
            let shared = shared.path().canonicalize().unwrap();
            std::fs::create_dir(shared.join("review")).unwrap();
            let given = shared.join("review/SKILL.md");
            std::fs::write(&given, "Look for bugs.").unwrap();
            let folders = Folders {
                skills: Some(shared.clone()),
                ..Folders::default()
            };
            let owner = AgentId::allocate().scope();
            let files =
                Files::for_declaration(&reader, &folders, Some(owner)).unwrap();
            assert_eq!(files.named_roots(), json!({"shared-skills": shared}));
            let home = tempfile::tempdir().unwrap();
            let files =
                files.with_agent_home(&reader, home.path().to_owned(), true);
            assert_eq!(
                files.named_roots(),
                json!({
                    "skills": "/home/agent/skills",
                    "shared-skills": shared,
                })
            );
            let given = given.to_str().unwrap();
            let read = files.call("files_read", &json!({"path": given})).await;
            assert_eq!(read.unwrap().value, "Look for bugs.");
            for path in [
                "/home/agent/skills/../memory/context.md",
                "/home/agent/skills/test/SKILL.md",
                given,
            ] {
                assert!(
                    files
                        .call("files_write", &json!({"path":path,"text":"bad"}))
                        .await
                        .is_err()
                );
            }
            let mut writer = Declaration::named(names::AGENTS_TOOLS);
            writer.uses.files.push(SKILLS.into());
            writer.uses.writes.push(SKILLS.into());
            let files =
                Files::for_declaration(&writer, &folders, None).unwrap();
            assert_eq!(files.named_roots(), json!({}), "its own needs a run");
            assert_eq!(
                std::fs::read_to_string(given).unwrap(),
                "Look for bugs."
            );
        });
    }

    #[test]
    fn context_writes_preserve_competing_saves_and_local_edits() {
        heiko_testing::block_on_io(async {
            let mut memory = Declaration::named(names::MEMORY);
            memory.uses.files.push(MEMORY.into());
            memory.uses.writes.push(MEMORY.into());
            let home = tempfile::tempdir().unwrap();
            let mount = || {
                Files::new(&memory.uses.files, None, None)
                    .writing(&memory.uses.writes)
                    .with_agent_home(&memory, home.path().to_owned(), true)
            };
            let path = "/home/agent/memory/context.md";
            let first = mount();
            let second = mount();
            let a = json!({"path": path, "text": "first"});
            let b = json!({"path": path, "text": "second"});
            for run in [&first, &second] {
                assert_eq!(run.call("files_read", &a).await.unwrap().value, "");
            }
            let (one, two) = tokio::join!(
                first.call("files_write", &a),
                second.call("files_write", &b)
            );
            assert_ne!(one.is_ok(), two.is_ok());
            let next = mount();
            assert_eq!(
                next.call("files_read", &a).await.unwrap().value,
                if one.is_ok() { "first" } else { "second" }
            );
            let dir = Dir::open(home.path()).unwrap().child("memory").unwrap();
            dir.write("context.md", "local edit").unwrap();
            assert!(next.call("files_write", &a).await.is_err());
            assert_eq!(
                dir.read("context.md", CONTEXT_LIMIT).unwrap(),
                "local edit"
            );
        });
    }

    #[test]
    fn context_is_read_only_on_pages_and_bounded_in_runs() {
        heiko_testing::block_on_io(async {
            let mut memory = Declaration::named(names::MEMORY);
            memory.uses.files.push(MEMORY.into());
            memory.uses.writes.push(MEMORY.into());
            let home = tempfile::tempdir().unwrap();
            let files = |run| {
                Files::new(&memory.uses.files, None, None)
                    .writing(&memory.uses.writes)
                    .with_agent_home(&memory, home.path().to_owned(), run)
            };
            let page = files(false);
            let run = files(true);
            let args = json!({"path":"/home/agent/memory/context.md","text":"remember"});
            assert_eq!(page.call("files_read", &args).await.unwrap().value, "");
            assert!(page.call("files_write", &args).await.is_err());
            assert!(run.call("files_write", &args).await.is_err());
            run.call("files_read", &args).await.unwrap();
            let mut oversized = args.clone();
            oversized["text"] = json!("x".repeat(4097));
            assert!(run.call("files_write", &oversized).await.is_err());
            run.call("files_write", &args).await.unwrap();
            assert_eq!(
                page.call("files_read", &args).await.unwrap().value,
                "remember"
            );
            assert!(
                run.call(
                    "files_read",
                    &json!({"path":"/home/agent/memory/other.md"})
                )
                .await
                .is_err()
            );
        });
    }
}
