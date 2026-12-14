use std::{collections::BTreeMap, sync::Arc};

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
    diagnostic::{Control, Inspection},
    operation::OperationId,
};
use heiko_ui_rune::{
    RuneScreenRunner,
    RuneShellState,
    ShellAction,
    shell::{
        client_page::{ControlError, EditorAction, Mounted, Submission},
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

mod delivery;
use delivery::Delivery;

const FIXTURE_ROOT: &str = r#"
local ui = require("heiko").ui
return ui.root {
    id = "root",
    render = function(window, _, body)
        local content = ui.stack({ body })
        if window.search then
            return ui.window(content, {}, {
                header = ui.text("Search"),
                results = ui.stack({}),
            })
        end
        return content
    end,
}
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

pub(super) fn project_shell(
    project: &str,
    viewport: (f32, f32),
) -> RuneShellState {
    let mut state = RuneShellState::new_workspace(viewport.0);
    state.apply_host_update(
        &HostUpdate::catalog(Catalog {
            projects: vec![Project::new(project, project, [])],
            ..Default::default()
        }),
        0,
    );
    state.select_workspace_project(&project.into());
    state.window_size = viewport;
    state
}

pub(super) fn mount_shell(
    mounted: &Arc<Mounted>,
    project: &str,
    viewport: (f32, f32),
    root_package: &str,
    root_source: String,
) -> Result<RuneShellState, String> {
    let address = mounted.address();
    let mut state = project_shell(project, viewport);
    state.mount_client_page(mounted.clone())?;
    state.navigate_workspace(Route::Plugin {
        plugin: address.package.as_str().to_owned(),
        page: address.page.as_str().to_owned(),
        params: address.params,
    });
    state.take_workspace_events();
    let id = ClientContribution {
        api: ApiVersion::V1,
        package: PackageId::new(root_package),
        contribution: ContributionId::new("root"),
    };
    let mut roots = Roots::default();
    roots
        .register_luau(
            id.clone(),
            1,
            [("root".to_owned(), root_source)].into(),
            "root".to_owned(),
        )
        .map_err(|error| format!("{error:?}"))?;
    state
        .choose_root(&roots, &Choice::Installed(id))
        .map_err(|error| format!("{error:?}"))?;
    Ok(state)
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
    mounted: Arc<Mounted>,
    requests: BTreeMap<OperationId, Submission>,
    delivery: Delivery,
    fixture_digest: String,
    step: u64,
    target: Option<Control>,
    captures: BTreeMap<OperationId, Control>,
    last_refusal: Option<Inspection>,
}

impl Session {
    fn mount(&mut self, spec: Value) -> Result<Value, String> {
        let fixture_digest =
            heiko_luau_plugins_host::runtime::preview_digest(&spec);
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
        let state = mount_shell(
            &mounted,
            &project,
            self.viewport,
            "test-frame",
            FIXTURE_ROOT.to_owned(),
        )?;
        let runner = RuneScreenRunner::new(state, self.viewport);
        self.view = Some(View {
            fixture,
            runner,
            instance: next,
            mounted,
            requests: BTreeMap::new(),
            delivery: Delivery::default(),
            fixture_digest,
            step: 0,
            target: None,
            captures: BTreeMap::new(),
            last_refusal: None,
        });
        self.issued = next;
        Ok(json!({"mount": next}))
    }

    fn handle(&mut self, mut request: Value) -> Result<Value, String> {
        let operation = request["op"].as_str().unwrap_or_default();
        if operation == "__preview_checkpoint" {
            return Ok(self
                .view
                .as_ref()
                .and_then(|view| view.last_refusal.as_ref())
                .map_or(Value::Null, |report| {
                    serde_json::to_value(report).expect("diagnostic projection")
                }));
        }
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
        view.step = view.step.saturating_add(1);
        match operation {
            "client_press" => {
                view.target = None;
                let result = view.press(&request);
                if result.is_err() {
                    view.checkpoint("press", "control_refused", None);
                }
                result
            }
            "client_editor_open" | "client_editor_press" => {
                view.target = None;
                let result = view
                    .press_editor(&request, operation == "client_editor_open");
                if result.is_err() {
                    view.checkpoint("editor", "control_refused", None);
                }
                result
            }
            "client_deliver"
            | "client_advance"
            | "client_release"
            | "client_stats"
            | "client_state"
            | "client_replace_record"
            | "client_detach" => {
                let result =
                    view.delivery_command(&self.runtime, operation, &request);
                if operation == "client_deliver" {
                    let refusal = match &result {
                        Ok(value) => match value["status"].as_str() {
                            Some("conflict") => Some("stale_revision"),
                            Some("denied") => Some("denied"),
                            Some("invalid") => Some("invalid"),
                            Some("unsupported") => Some("unsupported"),
                            Some("needs_review") => Some("needs_review"),
                            _ => None,
                        },
                        Err(_) => Some("delivery_refused"),
                    };
                    if let Some(reason) = refusal {
                        let operation =
                            delivery::request_id(&request, view).ok();
                        view.target = operation
                            .and_then(|id| view.captures.get(&id).cloned());
                        let pending = operation
                            .and_then(|id| view.delivery.operations.get(id))
                            .map(|operation| {
                                delivery::state_name(operation.state())
                                    .to_owned()
                            });
                        view.checkpoint("deliver", reason, pending);
                    }
                }
                result
            }
            "key" => {
                match request["keystrokes"].as_str() {
                    Some("ctrl+k" | "cmd+k") => {
                        view.runner
                            .state_mut()
                            .apply(ShellAction::ToggleSearch);
                        view.runner.invalidate();
                        view.runner.settle();
                    }
                    Some("escape" | "esc") => {
                        view.runner.send_key(rune::KeyEvent {
                            key: rune::Key::Escape,
                            mods: rune::Mods::default(),
                        })
                    }
                    _ => return Err("unsupported fixture keystroke".to_owned()),
                }
                Ok(Value::Null)
            }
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
                let needle =
                    request["text"].as_str().ok_or("assert_text needs text")?;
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

impl View {
    fn checkpoint(
        &mut self,
        event: &str,
        refusal: &str,
        pending: Option<String>,
    ) {
        let viewport = self.runner.viewport();
        let dimension = |value: f32| {
            serde_json::Number::from_f64(f64::from(value))
                .expect("valid fixture dimension")
        };
        let by_key: BTreeMap<_, _> =
            self.mounted.inspected_controls().into_iter().collect();
        let visible_keys = self
            .runner
            .elements()
            .iter()
            .filter_map(|element| {
                let control = by_key.get(element.key.as_ref()?)?;
                (!element.exiting
                    && element.rect[2] > 0.0
                    && element.rect[3] > 0.0
                    && element.rect[0] < viewport.0
                    && element.rect[1] < viewport.1
                    && element.rect[0] + element.rect[2] > 0.0
                    && element.rect[1] + element.rect[3] > 0.0)
                    .then(|| control.key.clone())
            })
            .collect();
        self.last_refusal = Some(Inspection {
            package: self.mounted.address().package,
            role: "client".to_owned(),
            query_state: self.mounted.query_state().to_owned(),
            viewport: [dimension(viewport.0), dimension(viewport.1)],
            fixture_digest: self.fixture_digest.clone(),
            clock_ms: self.delivery.time,
            step: self.step,
            event: event.to_owned(),
            target: self.target.clone(),
            pending,
            refusal: Some(refusal.to_owned()),
            visible_keys,
        });
    }

    fn press(&mut self, request: &Value) -> Result<Value, String> {
        if request["mount"].as_u64() != Some(self.instance) {
            return Err("the client fixture mount expired".to_owned());
        }
        let service = request["service"]
            .as_str()
            .ok_or("press needs a resolved fixture service")?;
        let method = request["method"]
            .as_str()
            .ok_or("press needs a resolved operation")?;
        let id = RecordId::new(
            request["record"]
                .as_str()
                .ok_or("press needs an exact record ID")?,
        );
        let instance = request["instance"].as_str();
        let pin = self.fixture.command(service, method)?;
        let control = self
            .mounted
            .resolve_control(pin, method, &id, instance)
            .map_err(|reason| match reason {
                ControlError::Missing => {
                    "no live control for this operation and record"
                }
                ControlError::Ambiguous => {
                    "multiple matching controls; pass the stable instance key"
                }
                ControlError::Disabled => {
                    "the operation is disabled while a request is pending"
                }
                ControlError::Expired => {
                    "this control expired before the click"
                }
            })?;
        self.target = Some(control.diagnostic);
        let (x, y) = self.hit_control(&control.key)?;
        self.runner.click_xy(x, y);
        let submissions = self.runner.state_mut().take_client_submissions();
        let [submission] = submissions.as_slice() else {
            return Err("the click did not produce exactly one native command; the control may have expired".to_owned());
        };
        let operation = submission.operation.request();
        if submission.initiator != self.mounted.mount()
            || &operation.pin != pin
            || operation.method != method
            || operation.project != self.fixture.project()
            || operation.target != control.record
        {
            return Err("the click produced a command for a different record or fixture".to_owned());
        }
        self.capture_submission(submission.clone())
    }

    fn press_editor(
        &mut self,
        request: &Value,
        open: bool,
    ) -> Result<Value, String> {
        if request["mount"].as_u64() != Some(self.instance) {
            return Err("the client fixture mount expired".to_owned());
        }
        let id = RecordId::new(
            request["record"]
                .as_str()
                .ok_or("editor interaction needs an exact record ID")?,
        );
        let editor = request["editor"]
            .as_str()
            .ok_or("editor interaction needs a declared editor ID")?;
        let local = if open {
            None
        } else {
            Some(
                request["control"]
                    .as_str()
                    .ok_or("editor press needs a stable control key")?,
            )
        };
        let control = self
            .mounted
            .editor_control(&id, editor, local)
            .ok_or("no live control for this editor and record")?;
        let (x, y) = self.hit_control(&control)?;
        let action = self
            .mounted
            .observe_editor_click(|| self.runner.click_xy(x, y));
        let submissions = self.runner.state_mut().take_client_submissions();
        let action = action
            .filter(|action| {
                action.editor == editor
                    && action.record == id
                    && action.control == control
            })
            .ok_or("the editor control expired before accepting the click")?;
        match (open, action.action, submissions.as_slice()) {
            (true, EditorAction::Open, []) => Ok(Value::Null),
            (false, EditorAction::Event, []) => Ok(json!({"local_action": true})),
            (false, EditorAction::Submit, [submission])
                if submission.initiator == self.mounted.mount()
                    && submission.origin == self.fixture.origin()
                    && submission.operation.request().project == self.fixture.project()
                    && submission.operation.request().target.id == id =>
            {
                self.capture_submission(submission.clone())
            }
            _ => Err("the click produced an action for a different record or fixture".to_owned()),
        }
    }

    fn hit_control(&self, key: &str) -> Result<(f32, f32), String> {
        let element = self
            .runner
            .elements()
            .into_iter()
            .find(|element| {
                !element.exiting && element.key.as_deref() == Some(key)
            })
            .ok_or("the control is absent from the presented window")?;
        let [x, y, width, height] = element.rect;
        let (x, y) = (x + width / 2.0, y + height / 2.0);
        let (view_width, view_height) = self.runner.viewport();
        if !(width > 0.0
            && height > 0.0
            && x >= 0.0
            && y >= 0.0
            && x < view_width
            && y < view_height)
        {
            return Err("the control is outside the visible fixture".to_owned());
        }
        if element.inert
            || !self.runner.hit_path(x, y).as_ref().is_some_and(|hit| {
                hit == &element.path
                    || hit
                        .strip_prefix(&element.path)
                        .is_some_and(|tail| tail.starts_with('/'))
            })
        {
            return Err(
                "another element covers the control at its click point"
                    .to_owned(),
            );
        }
        Ok((x, y))
    }

    fn capture_submission(
        &mut self,
        submission: Submission,
    ) -> Result<Value, String> {
        if !self.delivery.operations.submit(
            submission.origin.clone(),
            &submission.operation,
            Some(submission.initiator),
        ) {
            return Err("the click repeated a native operation ID".to_owned());
        }
        let operation = submission.operation.request();
        let id = operation.id;
        let captured = json!({
            "id": operation.id,
            "package": submission.origin.package,
            "host": submission.origin.host,
            "provider": operation.pin.provider,
            "service": operation.pin.name,
            "project": operation.project,
            "command": operation.method,
            "record": operation.target.id,
            "expected": operation.target.revision,
        });
        self.requests.insert(id, submission);
        if let Some(target) = &self.target {
            self.captures.insert(id, target.clone());
        }
        Ok(captured)
    }
}

fn dimension(request: &Value, field: &str) -> Result<f32, String> {
    request[field]
        .as_f64()
        .filter(|value| (1.0..=8192.0).contains(value))
        .map(|value| value as f32)
        .ok_or_else(|| format!("{field}: expected a viewport dimension"))
}
