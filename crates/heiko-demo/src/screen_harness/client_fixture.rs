use std::sync::Arc;

use heiko_luau_plugins_host::{
    client_fixture::{Fixture, Package, Spec},
    runtime::{ScreenRunner, ScreenSession},
};
use heiko_ui_client::{
    ApiVersion,
    ClientContribution,
    ContributionId,
    PackageId,
    RecordId,
};
use heiko_ui_rune::{
    RuneScreenRunner,
    RuneShellState,
    shell::{
        client_page::Mounted,
        root::{Catalog as Roots, Choice},
    },
};
use heiko_ui_state::{
    catalog::{Catalog, Project},
    route::Route,
    update::HostUpdate,
};
use serde_json::{Value, json};

use super::{DEFAULT_HEIGHT, DEFAULT_WIDTH, start_worker};

const FIXTURE_ROOT: &str = r#"
local ui = require("heiko").ui
return ui.root { id = "root", render = function(_, _, body) return ui.stack({body}) end }
"#;

pub(super) struct ClientScreen {
    pub(super) package: Arc<Package>,
}

impl ScreenRunner for ClientScreen {
    fn start(&self) -> Result<Box<dyn ScreenSession>, String> {
        let package = self.package.clone();
        start_worker(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|error| error.to_string())?;
            let mut session = Session {
                package,
                runtime,
                view: None,
                viewport: (DEFAULT_WIDTH, DEFAULT_HEIGHT),
                issued: 0,
            };
            Ok(move |request| session.handle(request))
        })
    }
}

struct Session {
    package: Arc<Package>,
    runtime: tokio::runtime::Runtime,
    view: Option<View>,
    viewport: (f32, f32),
    issued: u64,
}

struct View {
    fixture: Fixture,
    runner: RuneScreenRunner,
    instance: u64,
}

impl Session {
    fn mount(&mut self, spec: Value) -> Result<Value, String> {
        let spec: Spec = serde_json::from_value(spec)
            .map_err(|error| format!("fixture fields: {error}"))?;
        let source = self.package.source()?;
        let origin = self.package.origin();
        let next = self.issued.checked_add(1).ok_or("test mount limit")?;
        let fixture = self.runtime.block_on(self.package.seed(spec))?;
        let project = fixture.project().to_owned();
        let mounted = Mounted::new(source, origin, project.clone(), next)?;
        let read = self.runtime.block_on(fixture.read(mounted.query()))?;
        mounted.publish(&read)?;
        let address = mounted.address();
        let mut state = RuneShellState::new_workspace(self.viewport.0);
        state.apply_host_update(
            &HostUpdate::Catalog(Box::new(Catalog {
                projects: vec![Project::new(
                    project.as_str(),
                    project.as_str(),
                    [],
                )],
                ..Default::default()
            })),
            0,
        );
        state.select_workspace_project(&project.into());
        state.mount_client_page(mounted)?;
        state.navigate_workspace(Route::Plugin {
            plugin: address.package.as_str().to_owned(),
            page: address.page.as_str().to_owned(),
            params: address.params,
        });
        state.take_workspace_events();
        let id = ClientContribution {
            api: ApiVersion::V1,
            package: PackageId::new("test-frame"),
            contribution: ContributionId::new("root"),
        };
        let mut roots = Roots::default();
        roots
            .register_luau(
                id.clone(),
                1,
                [("root".to_owned(), FIXTURE_ROOT.to_owned())].into(),
                "root".to_owned(),
            )
            .map_err(|error| format!("{error:?}"))?;
        let runner = RuneScreenRunner::with_root(
            state,
            self.viewport,
            &roots,
            &Choice::Installed(id),
        )
        .map_err(|error| format!("{error:?}"))?;
        self.view = Some(View {
            fixture,
            runner,
            instance: next,
        });
        self.issued = next;
        Ok(json!({"mount": next}))
    }

    fn handle(&mut self, mut request: Value) -> Result<Value, String> {
        let operation = request["op"].as_str().unwrap_or_default();
        match operation {
            "client_mount" => {
                return self.mount(std::mem::take(&mut request["fixture"]));
            }
            "reset" | "fresh" => {
                self.view = None;
                return Ok(Value::Null);
            }
            "resize" => {
                let width = dimension(&request, "width")?;
                let height = dimension(&request, "height")?;
                self.viewport = (width, height);
                if let Some(view) = &mut self.view {
                    view.runner.resize(width, height);
                }
                return Ok(Value::Null);
            }
            "__failure_context" => return Ok(Value::Null),
            _ => {}
        }
        let view = self
            .view
            .as_mut()
            .ok_or("mount a client page with t.mount first")?;
        match operation {
            "client_record" => {
                if request["mount"].as_u64() != Some(view.instance) {
                    return Err("the client fixture mount expired".to_owned());
                }
                let service = request["service"]
                    .as_str()
                    .ok_or("an exact fixture service is required")?;
                let record = RecordId::new(
                    request["record"]
                        .as_str()
                        .ok_or("an exact record ID is required")?,
                );
                self.runtime
                    .block_on(view.fixture.record(service, &record))
                    .map(|record| record.unwrap_or(Value::Null))
            }
            "assert_text" => {
                let needle = request["text"]
                    .as_str()
                    .ok_or("assert_text needs text")?;
                if view.runner.elements().iter().any(|element| {
                    !element.exiting
                        && element
                            .text
                            .as_deref()
                            .is_some_and(|text| text.contains(needle))
                }) {
                    Ok(Value::Null)
                } else {
                    Err(format!(
                        "visible client text does not contain {needle:?}"
                    ))
                }
            }
            "assert_layout_clean" => {
                let overflow = view.runner.overflow_boxes();
                if overflow.is_empty() {
                    Ok(Value::Null)
                } else {
                    Err(format!("client fixture overflows: {overflow:?}"))
                }
            }
            _ => {
                Err(format!("client fixture does not implement {operation:?}"))
            }
        }
    }
}

fn dimension(request: &Value, field: &str) -> Result<f32, String> {
    request[field]
        .as_f64()
        .filter(|value| (1.0..=8192.0).contains(value))
        .map(|value| value as f32)
        .ok_or_else(|| format!("{field}: expected a viewport dimension"))
}
