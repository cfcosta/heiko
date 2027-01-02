//! heiko-github against a fake GitHub (ADR 0050, gaps E and H): what Luau's
//! fake HTTP cannot say, the host's requests and its secret store, the
//! token kept from GitHub's answer without the plugin seeing it.

mod fake;
mod real;
mod transport;

use std::path::PathBuf;

use heiko_luau_plugins::runtime::{Context, Files, Hook, Loaded, PLUGIN, load};
use heiko_testing::{block_on_io, files::copy_dir_all};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

/// heiko-github, its endpoints the fake GitHub at `base`, with a secret
/// store and its store of the app of its own.
pub struct Luau {
    pub loaded: Loaded,
    pub base: String,
    pub secrets: PathBuf,
    pub store: std::sync::Arc<heiko_luau_plugins::store::Kv>,
    pub now: std::cell::Cell<i64>,
    _dir: tempfile::TempDir,
}

impl Luau {
    pub fn at(base: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("heiko-github");
        copy_dir_all(
            &heiko_luau_plugins::packages::find()
                .unwrap()
                .join(heiko_luau_plugins::names::GITHUB),
            &package,
        );
        let host = base
            .trim_start_matches("http://")
            .split(':')
            .next()
            .unwrap()
            .to_owned();
        std::fs::write(
            package.join("src/endpoints.luau"),
            format!(
                "return {{ web = {base:?}, hosts = {{ {host:?} }}, \
                 client_id = \"Iv23lisaZLq1FOECQUNe\", app_slug = \"ascend-repository-cfcosta\" }}\n"
            ),
        )
        .unwrap();
        let files = Files::read(&package, PLUGIN).unwrap();
        let loaded = block_on_io(load("heiko-github", files)).unwrap();
        let store = block_on_io(async {
            std::sync::Arc::new(
                heiko_luau_plugins::store::Kv::memory(
                    heiko_luau_plugins::store::Fuse::never(),
                )
                .await
                .unwrap(),
            )
        });
        Self {
            loaded,
            base: base.to_owned(),
            secrets: dir.path().join("secrets.json"),
            store,
            now: std::cell::Cell::new(1_794_302_400),
            _dir: dir,
        }
    }

    /// The secret store's `github`, if set.
    pub fn kept(&self) -> Option<String> {
        block_on_io(
            heiko_tools::secrets::SecretStore::new(&self.secrets).read(),
        )
        .ok()?
        .get("github")
        .cloned()
    }

    /// What `hook` answers with `input`, or why it failed.
    pub fn call(&self, hook: Hook, input: Value) -> Result<Value, String> {
        struct AcceptInterface;
        #[async_trait::async_trait]
        impl heiko_luau_plugins::runtime::Reach for AcceptInterface {
            async fn call(
                &self,
                call: heiko_luau_plugins::runtime::ToolCall,
            ) -> Result<heiko_luau_plugins::runtime::ToolReply, String>
            {
                if call.name == "interface" {
                    return Ok(
                        heiko_luau_plugins::runtime::ToolReply::success(
                            Value::Null,
                        ),
                    );
                }
                Err(format!("`{}` cannot be called from this hook", call.name))
            }
        }
        let context = Context {
            now: json!({ "unix": self.now.get() }),
            settings: json!({}),
            state: json!({}),
            secrets: Some(self.secrets.clone()),
            github: Some(heiko_net::github::GithubTransport::with_base(
                self.base.clone(),
                Some(heiko_net::secrets::SecretStore::new(&self.secrets)),
            )),
            app: heiko_luau_plugins::runtime::Data {
                store: Some(self.store.clone()),
                search: None,
            },
            ..Default::default()
        };
        let outcome = block_on_io(self.loaded.call(
            &hook,
            input,
            &context,
            std::sync::Arc::new(AcceptInterface),
            CancellationToken::new(),
        ));
        outcome.map(|output| output.value)
    }
}
