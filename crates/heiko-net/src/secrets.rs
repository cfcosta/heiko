//! heiko's secret store: keys an agent's HTTP requests name and never
//! see (ADR 0037). Each agent has its own file,
//! `~/.config/heiko/secrets/<agent>.json` ([`SecretStore::of_agent`]),
//! holding `{ name: value }`, owner-only, replaced whole in one rename:
//! an agent's requests reach its own keys and no other agent's. The
//! person fills it from the agent's page; [`crate::http`] puts the values in as a request leaves,
//! and [`Scrub`] takes them out of everything that comes back.

use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
    sync::LazyLock,
};

use serde_json::Value;

/// The store's file in heiko's configuration directory.
pub const SECRETS_FILE: &str = "secrets.json";

/// The directory, in heiko's configuration directory, of each agent's
/// own store.
pub const AGENTS_DIR: &str = "secrets";

/// The shortest value [`Scrub`] takes out of text: shorter ones would
/// take out ordinary words.
pub const SCRUBBED_FROM: usize = 4;

/// One read-modify-write at a time in this process.
static WRITING: LazyLock<tokio::sync::Mutex<()>> =
    LazyLock::new(|| tokio::sync::Mutex::new(()));

/// Whether `name` can name a secret: letters, digits, `_`, `-` and `.`,
/// 1 to 64 of them.
pub fn valid_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

/// Whether `name` can safely name an agent's secret file (a single
/// relative filename component with no path separators or leading dot).
pub fn valid_agent_name(name: &str) -> bool {
    (1..=128).contains(&name.len())
        && !name.starts_with('.')
        && !name.contains("..")
        && !name.contains(['/', '\\', '\0'])
}

/// The secrets file. Every call reads or writes it, so a value saved
/// from the page reaches the next request at once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretStore {
    path: PathBuf,
    invalid: Option<String>,
}

impl SecretStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            invalid: None,
        }
    }

    /// `<dir>/secrets.json`.
    pub fn in_dir(dir: &Path) -> Self {
        Self::new(dir.join(SECRETS_FILE))
    }

    /// The agent `agent`'s own store in heiko's configuration directory
    /// `dir`: `<dir>/secrets/<agent>.json`. Rejects path traversal names.
    pub fn of_agent(dir: &Path, agent: &str) -> Self {
        if !valid_agent_name(agent) {
            return Self {
                path: dir.join(AGENTS_DIR).join("invalid.json"),
                invalid: Some(format!("`{agent}` cannot name an agent")),
            };
        }
        Self::new(dir.join(AGENTS_DIR).join(format!("{agent}.json")))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn check_valid(&self) -> io::Result<()> {
        if let Some(reason) = &self.invalid {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                reason.clone(),
            ));
        }
        Ok(())
    }

    /// Every secret, by name. No file is none.
    pub async fn read(&self) -> io::Result<BTreeMap<String, String>> {
        self.check_valid()?;
        let text = match tokio::fs::read_to_string(&self.path).await {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(BTreeMap::new());
            }
            Err(error) => return Err(error),
        };
        // The parser's message could quote the file: it never leaves.
        serde_json::from_str(&text).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{} is not a secrets file", self.path.display()),
            )
        })
    }

    /// The names it holds, in order.
    pub async fn names(&self) -> io::Result<Vec<String>> {
        Ok(self.read().await?.into_keys().collect())
    }

    /// Saves `value` as `name`, in place of any before.
    pub async fn set(&self, name: &str, value: &str) -> io::Result<()> {
        self.check_valid()?;
        if !valid_name(name) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("`{name}` cannot name a secret"),
            ));
        }
        let _writing = WRITING.lock().await;
        let mut secrets = self.read().await?;
        secrets.insert(name.to_owned(), value.to_owned());
        self.write(&secrets).await
    }

    /// Forgets `name`. Whether it was there.
    pub async fn remove(&self, name: &str) -> io::Result<bool> {
        self.check_valid()?;
        let _writing = WRITING.lock().await;
        let mut secrets = self.read().await?;
        let was = secrets.remove(name).is_some();
        if was {
            self.write(&secrets).await?;
        }
        Ok(was)
    }

    async fn write(
        &self,
        secrets: &BTreeMap<String, String>,
    ) -> io::Result<()> {
        let text = serde_json::to_string_pretty(secrets)
            .expect("names and values always print");
        heiko_ai::files::write_private_async(&self.path, text.as_bytes()).await
    }
}

/// Takes every secret's value out of text, each as `[secret:<name>]`,
/// longest first so one value inside another goes whole.
#[derive(Debug, Clone, Default)]
pub struct Scrub {
    automaton: Option<aho_corasick::AhoCorasick>,
    marks: Vec<String>,
}

impl Scrub {
    /// Scrubs `secrets`' values of at least [`SCRUBBED_FROM`] bytes.
    pub fn new(secrets: &BTreeMap<String, String>) -> Self {
        let mut values: Vec<(String, String)> = secrets
            .iter()
            .filter(|(_, value)| value.len() >= SCRUBBED_FROM)
            .map(|(name, value)| (value.clone(), name.clone()))
            .collect();
        if values.is_empty() {
            return Self::default();
        }
        values.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then(a.cmp(b)));
        let patterns: Vec<&str> =
            values.iter().map(|(value, _)| value.as_str()).collect();
        let marks: Vec<String> = values
            .iter()
            .map(|(_, name)| format!("[secret:{name}]"))
            .collect();
        let automaton = aho_corasick::AhoCorasick::builder()
            .match_kind(aho_corasick::MatchKind::LeftmostLongest)
            .build(patterns)
            .expect("secret patterns compile into Aho-Corasick automaton");
        Self {
            automaton: Some(automaton),
            marks,
        }
    }

    /// `text` with no secret's value in it.
    pub fn text(&self, text: &str) -> String {
        let Some(ac) = &self.automaton else {
            return text.to_owned();
        };
        ac.replace_all(text, &self.marks)
    }

    /// `bytes` with no secret's value in them, text or not.
    pub fn bytes(&self, bytes: &[u8]) -> Vec<u8> {
        let Some(ac) = &self.automaton else {
            return bytes.to_vec();
        };
        ac.replace_all_bytes(bytes, &self.marks)
    }

    /// `value` with every string in it, keys included, scrubbed.
    pub fn value(&self, value: &Value) -> Value {
        match value {
            Value::String(text) => Value::String(self.text(text)),
            Value::Array(items) => Value::Array(
                items.iter().map(|item| self.value(item)).collect(),
            ),
            Value::Object(fields) => Value::Object(
                fields
                    .iter()
                    .map(|(key, value)| (self.text(key), self.value(value)))
                    .collect(),
            ),
            other => other.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};

    use super::*;

    #[hegel::test(test_cases = 100)]
    fn of_agent_confines_paths_to_secrets_dir_and_rejects_traversal(
        tc: TestCase,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let secrets_root = dir.path().join(AGENTS_DIR);
        let name = tc.draw(hegel::one_of!(
            gs::from_regex("[a-zA-Z0-9_-]{1,20}").fullmatch(true),
            gs::sampled_from(vec![
                "".to_owned(),
                ".".to_owned(),
                "..".to_owned(),
                "../escape".to_owned(),
                "a/b".to_owned(),
                "a\\b".to_owned(),
                ".hidden".to_owned(),
                "foo..bar".to_owned(),
                "bad\0name".to_owned(),
            ]),
        ));
        let store = SecretStore::of_agent(dir.path(), &name);
        assert_eq!(
            store.path().parent(),
            Some(secrets_root.as_path()),
            "agent store path escaped secrets root for {name:?}: {:?}",
            store.path()
        );
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        #[allow(
            clippy::disallowed_methods,
            reason = "synchronous hegel property test entry point"
        )]
        rt.block_on(async {
            if valid_agent_name(&name) {
                store.set("API_KEY", "secret-value-1234").await.unwrap();
                let loaded = store.read().await.unwrap();
                assert_eq!(
                    loaded.get("API_KEY").map(String::as_str),
                    Some("secret-value-1234")
                );
                store.remove("API_KEY").await.unwrap();
                assert!(!store.read().await.unwrap().contains_key("API_KEY"));
            } else {
                assert!(
                    store.set("API_KEY", "secret-value-1234").await.is_err(),
                    "invalid agent name {name:?} must be refused"
                );
            }
        });
    }
}
