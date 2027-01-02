//! Connecting, using and removing model providers, against a server here
//! that stands for all of them.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::{Arc, Mutex},
};

use hegel::{TestCase, generators as gs};
use heiko_ai::{llm::Settings, providers::Provider as Sold};
use heiko_keys::{Computer, KeysHost, KeysUi, LocalServer};
use heiko_testing::http::{MockReply, read_http_request, write_http_reply};
use heiko_ui_plugin::{
    PluginValue,
    Registry,
    Services,
    UnscopedHostCx,
    credentials::KeyValue,
    host::ConfigDir,
    keys::{Connect, Data, KeyWriter, Place, To},
    provider::{PROVIDER, Provider},
    registry::Hosted,
    services::names,
};
use serde_json::{Value, json};
use tokio::{net::TcpListener, runtime::Runtime};

/// Takes `good-…` keys. `/ollama` is a model server; everything else is a
/// provider.
async fn world() -> (u16, Arc<Mutex<Vec<Value>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let local = Arc::new(Mutex::new(vec![json!({ "name": "qwen" })]));
    let models = local.clone();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let request = read_http_request(&mut socket).await;
            let key = ["authorization", "x-api-key"]
                .iter()
                .find_map(|name| request.headers.get(*name))
                .map(|value| value.trim_start_matches("Bearer "));
            let reply = match request.path.as_str() {
                "/ollama/api/tags" => {
                    let models = models.lock().unwrap().clone();
                    MockReply::json(
                        200,
                        json!({ "models": models }).to_string(),
                    )
                }
                "/ollama/api/show" => MockReply::json(
                    200,
                    json!({ "capabilities": ["tools"] }).to_string(),
                ),
                _ if key.is_some_and(|key| key.starts_with("good-")) => {
                    MockReply::sse("data: {}\n\n")
                }
                _ => MockReply::json(401, r#"{"error":{"message":"no"}}"#),
            };
            write_http_reply(&mut socket, &reply).await;
        }
    });
    (port, local)
}

struct Fake {
    port: u16,
    variables: BTreeMap<String, String>,
}

impl Computer for Fake {
    fn variable(&self, name: &str) -> Option<String> {
        self.variables.get(name).cloned()
    }

    fn servers(&self) -> Vec<LocalServer> {
        vec![LocalServer {
            id: "ollama".into(),
            name: "Ollama".into(),
            address: format!("http://127.0.0.1:{}/ollama", self.port),
        }]
    }

    fn address(&self, provider: &Sold) -> String {
        let blanks: String = provider
            .fields
            .iter()
            .map(|field| format!("/${{{}}}", field.name))
            .collect();
        format!("http://127.0.0.1:{}/{}{blanks}", self.port, provider.id)
    }
}

struct World {
    runtime: Runtime,
    config: tempfile::TempDir,
    computer: Arc<dyn Computer>,
    models: Arc<Mutex<Vec<Value>>>,
    port: u16,
}

impl World {
    fn new(variables: &[(&str, &str)]) -> Self {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let (port, models) = runtime.block_on(world());
        let variables = variables
            .iter()
            .map(|(name, value)| ((*name).into(), (*value).into()))
            .collect();
        Self {
            runtime,
            config: tempfile::tempdir().unwrap(),
            computer: Arc::new(Fake { port, variables }),
            models,
            port,
        }
    }

    fn start(&self) -> Plugin<'_> {
        let store =
            self.runtime.block_on(heiko_store_sqlite::memory()).unwrap();
        let cx = UnscopedHostCx::new(
            store,
            self.runtime.handle().clone(),
            Services::default()
                .with(ConfigDir(self.config.path().into()))
                .with(self.computer.clone()),
            self.config.path().join("data"),
            Arc::new(|_| {}),
        );
        let registry = Registry::new().with_host(KeysUi, KeysHost);
        let plugin = registry.plugins().next().unwrap().clone();
        let hosted = self.runtime.block_on(plugin.host(&cx).unwrap()).unwrap();
        Plugin {
            world: self,
            cx,
            hosted,
        }
    }

    fn file(&self) -> String {
        std::fs::read_to_string(self.config.path().join("model-providers.json"))
            .unwrap_or_default()
    }
}

struct Plugin<'a> {
    world: &'a World,
    cx: UnscopedHostCx,
    hosted: Hosted,
}

impl Plugin<'_> {
    fn act(&self, act: Value) {
        self.world
            .runtime
            .block_on(self.hosted.act(act, &self.cx))
            .unwrap();
    }

    fn data(&self) -> Data {
        let settings = PluginValue::typed(());
        let (_, data) = self
            .world
            .runtime
            .block_on(self.hosted.refresh(&self.cx, &settings));
        data.get::<Data>().clone()
    }

    fn connect(&self, to: To, key: Option<&str>) -> bool {
        let services = self
            .hosted
            .provide(Services::default())
            .scoped("window", &[names::PROVIDER_KEYS.to_owned()]);
        let writer = services.get::<Arc<dyn KeyWriter>>().unwrap().clone();
        let key = key.map(|key| KeyValue::parse(key).unwrap());
        self.world
            .runtime
            .block_on(writer.connect(Connect { to, key }))
            .is_ok()
    }

    fn provider(&self) -> Arc<dyn Provider> {
        let mut fills = Registry::new().with(KeysUi).fills();
        self.hosted.fill(&mut fills);
        fills.all(&PROVIDER).remove(0).1
    }

    fn ids(&self) -> Vec<String> {
        self.data()
            .connected
            .into_iter()
            .map(|one| one.id)
            .collect()
    }

    fn error(&self) -> String {
        self.data().attempt.unwrap().error.unwrap()
    }
}

fn provider(id: &str) -> To {
    To::Provider {
        id: id.into(),
        fields: BTreeMap::new(),
    }
}

/// Connected providers, one place, whatever is done in whatever order.
#[derive(Default)]
struct Model {
    connected: Vec<String>,
}

impl Model {
    fn put(&mut self, id: &str) {
        if !self.connected.iter().any(|one| one == id) {
            self.connected.push(id.to_owned());
        }
    }
}

#[hegel::test(test_cases = 60)]
fn what_was_connected_is_what_runs_can_use(tc: TestCase) {
    let world = World::new(&[
        ("ANTHROPIC_API_KEY", "good-environment"),
        ("MISTRAL_API_KEY", "stale"),
    ]);
    let mut plugin = world.start();
    let mut model = Model::default();
    let mut looked = false;
    let ids = || {
        gs::sampled_from(vec!["groq", "anthropic", "mistral", "ollama", "box"])
    };
    for _ in 0..tc.draw(gs::integers::<usize>().max_value(8)) {
        let id = tc.draw(ids());
        match tc.draw(gs::integers::<u8>().max_value(4)) {
            0 if !matches!(id, "ollama" | "box") => {
                let good = tc.draw(gs::booleans());
                let key = if good { "good-typed" } else { "bad-typed" };
                assert_eq!(plugin.connect(provider(id), Some(key)), good);
                if good {
                    model.put(id);
                }
            }
            0 => {
                let address = format!("http://127.0.0.1:{}/ollama", world.port);
                let to = To::Server {
                    name: "Box".into(),
                    address,
                };
                assert!(plugin.connect(to, None));
                // The same server is not connected twice.
                if !model.connected.iter().any(|one| one == "ollama") {
                    model.put("box");
                }
            }
            1 => {
                plugin.act(json!({ "do": "look" }));
                looked = true;
            }
            2 => {
                plugin.act(json!({ "do": "use", "id": id }));
                match id {
                    "anthropic" => model.put(id),
                    "ollama" if looked => model.put(id),
                    _ => {}
                }
            }
            3 => {
                plugin.act(json!({ "do": "remove", "id": id }));
                model.connected.retain(|one| one != id);
            }
            _ => {
                plugin = world.start();
                looked = false;
            }
        }
        let data = plugin.data();
        assert_eq!(plugin.ids(), model.connected);
        for found in &data.found {
            assert!(!model.connected.contains(&found.id), "{found:?}");
        }
        let shown = serde_json::to_string(&data).unwrap();
        for secret in ["good-", "bad-", "stale"] {
            assert!(!shown.contains(secret), "{shown}");
        }
        assert!(!world.file().contains("bad-typed"));

        let provider = plugin.provider();
        assert_eq!(provider.llm().is_some(), !model.connected.is_empty());
        let offered: BTreeSet<String> = provider
            .models()
            .iter()
            .map(|option| option.id.split(':').next().unwrap().to_owned())
            .collect();
        assert_eq!(offered, model.connected.iter().cloned().collect());
        for option in provider.models() {
            assert!(provider.owns_model(&option.id));
        }
    }
}

#[test]
fn a_refused_key_is_not_kept_and_says_why() {
    let world = World::new(&[]);
    let plugin = world.start();
    assert!(!plugin.connect(provider("groq"), Some("wrong")));
    assert_eq!(plugin.error(), "Groq did not accept this key.");
    assert_eq!(plugin.data().attempt.unwrap().id.as_deref(), Some("groq"));
    assert_eq!(world.file(), "");
    plugin.act(json!({ "do": "dismiss" }));
    assert_eq!(plugin.data(), Data::default());
    // A wrong key never takes the place of one that works.
    assert!(plugin.connect(provider("groq"), Some("good-1")));
    assert!(!plugin.connect(provider("groq"), Some("wrong")));
    assert!(world.file().contains("good-1"));
    // One that works does.
    assert!(plugin.connect(provider("groq"), Some("good-2")));
    assert!(!world.file().contains("good-1"));
    assert!(world.file().contains("good-2"));
    assert_eq!(plugin.ids(), ["groq"]);
}

#[cfg(unix)]
#[test]
fn only_its_owner_can_read_the_file() {
    use std::os::unix::fs::PermissionsExt as _;
    let world = World::new(&[]);
    assert!(world.start().connect(provider("groq"), Some("good-1")));
    let file = world.config.path().join("model-providers.json");
    let mode = std::fs::metadata(file).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn what_is_found_is_named_and_used_only_when_asked() {
    let world = World::new(&[
        ("GROQ_API_KEY", "good-1"),
        // Azure needs the name of the resource too.
        ("AZURE_API_KEY", "good-2"),
    ]);
    let plugin = world.start();
    assert_eq!(plugin.data(), Data::default(), "nothing is looked for yet");
    plugin.act(json!({ "do": "look" }));
    let found: Vec<(String, Place)> = plugin
        .data()
        .found
        .into_iter()
        .map(|found| (found.id, found.place))
        .collect();
    assert_eq!(
        found,
        [
            (
                "groq".into(),
                Place::Variable {
                    variable: "GROQ_API_KEY".into()
                }
            ),
            ("ollama".into(), Place::Running { models: 1 }),
        ]
    );
    assert!(plugin.ids().is_empty());
}

#[test]
fn an_address_with_a_blank_needs_it_filled() {
    let world = World::new(&[]);
    let plugin = world.start();
    let azure = |value: &str| To::Provider {
        id: "azure".into(),
        fields: BTreeMap::from([("AZURE_RESOURCE_NAME".into(), value.into())]),
    };
    for wrong in ["", "evil.example.com/", "a b"] {
        assert!(!plugin.connect(azure(wrong), Some("good-1")), "{wrong}");
        assert!(plugin.error().starts_with("Check the "));
    }
    assert!(plugin.connect(azure("mine"), Some("good-1")));
    assert!(world.file().contains("mine"));
}

#[test]
fn a_server_gets_its_new_models_when_heiko_looks_again() {
    let world = World::new(&[]);
    let plugin = world.start();
    plugin.act(json!({ "do": "look" }));
    plugin.act(json!({ "do": "use", "id": "ollama" }));
    let sync = || {
        let provider = plugin.provider();
        world.runtime.block_on(provider.sync_models(&[])).unwrap()
    };
    assert!(!sync(), "nothing new");
    world
        .models
        .lock()
        .unwrap()
        .push(json!({ "name": "gemma" }));
    assert!(sync());
    let ids = |plugin: &Plugin<'_>| -> Vec<String> {
        let models = plugin.provider().models();
        models.into_iter().map(|option| option.id).collect()
    };
    assert_eq!(ids(&plugin), ["ollama:qwen", "ollama:gemma"]);
    assert_eq!(plugin.data().connected[0].models, 2);
    assert_eq!(ids(&world.start()), ["ollama:qwen", "ollama:gemma"]);
    // Off for now: its models stay.
    world.models.lock().unwrap().clear();
    assert!(!sync());
    assert_eq!(ids(&plugin).len(), 2);
}

#[test]
fn a_model_nobody_connected_sells_is_refused_by_name() {
    let world = World::new(&[]);
    let plugin = world.start();
    plugin.connect(provider("groq"), Some("good-1"));
    let llm = plugin.provider().llm().unwrap();
    let opened = world.runtime.block_on(llm.open(Settings {
        model: "anthropic:claude-opus-5-6".into(),
        ..Settings::default()
    }));
    let Err(error) = opened else { panic!("opened") };
    assert!(error.message.contains("anthropic:claude-opus-5-6"));
}

#[test]
fn a_damaged_file_is_put_aside_not_written_over() {
    let world = World::new(&[]);
    let file = world.config.path().join("model-providers.json");
    std::fs::write(&file, "[{\"kind\":").unwrap();
    let plugin = world.start();
    assert!(plugin.ids().is_empty());
    assert!(plugin.connect(provider("groq"), Some("good-1")));
    assert!(Path::new(&format!("{}.corrupt", file.display())).exists());
}
