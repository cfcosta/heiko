//! An authoring window backed by disposable project records.

use std::{cell::RefCell, collections::BTreeMap, sync::Arc, time::Duration};

use heiko_luau_plugins_host::client_fixture::{
    Fixture,
    Package,
    Scripted,
    Spec,
};
use heiko_ui_client::{
    ApiVersion,
    ClientContribution,
    ContributionId,
    PackageId,
    diagnostic::Control as InspectedControl,
    operation::{Frozen, Outcome},
    points::Point,
    resolve::PublicPin,
};
use heiko_ui_client_luau::{
    contributions::Collection,
    list_page::ListPage,
    root::Root,
};
use heiko_ui_kit_rune::{
    assets::with_heiko_fonts,
    theme::{Theme, Type, sp, text_style},
};
use heiko_ui_rune::{
    RuneScreenRunner,
    RuneShellState,
    shell::{
        client_page::{CommandReport, InspectedEditorControl, Mounted},
        root::{Catalog as Roots, Choice},
    },
};
use heiko_ui_state::{
    catalog::{Catalog, Project},
    route::Route,
    update::HostUpdate,
};
use rune::{App, AppSpec, Chrome, Cx, El, Tx, el, text};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

fn project_shell(project: &str, viewport: (f32, f32)) -> RuneShellState {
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

fn mount_shell(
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

pub const WATCH_INTERVAL: Duration = Duration::from_millis(200);

pub struct Approval {
    pub package: PackageId,
    pub project: String,
    pub pins: BTreeMap<String, PublicPin>,
}

pub struct Reload {
    pub still_approved: bool,
    pub candidate: Result<(Package, Spec), String>,
}

pub type Watch = Box<dyn FnMut(&Approval) -> Option<Reload>>;

impl Approval {
    fn of(package: &Package, spec: &Spec) -> Self {
        Self {
            package: package.origin().package,
            project: spec.project.clone(),
            pins: package.pins().clone(),
        }
    }
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Connection {
    #[default]
    Online,
    Stale,
    Disconnected,
}

impl Connection {
    fn fixtures(self) -> Scripted {
        match self {
            Self::Online => Scripted::Ready,
            Self::Stale => Scripted::Stale,
            Self::Disconnected => Scripted::Unavailable,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Online => "Preview · online fixture",
            Self::Stale => "Preview · stale fixture",
            Self::Disconnected => "Preview · disconnected fixture",
        }
    }
}

type ReleaseObserver =
    Box<dyn Fn(&heiko_ui_plugin::client_services::PreviewedRelease) + Send>;

pub struct Preview {
    content: Content,
    selection: Selection,
    approval: Approval,
    spec: Spec,
    diagnostic: Option<String>,
    approved: bool,
    generation: u64,
    window_key: u64,
    release_observer: Option<ReleaseObserver>,
    watch: Option<Watch>,
    checked: Option<f64>,
    inspector: bool,
    inspected: Option<InspectedTarget>,
    click_refusal: Option<&'static str>,
    connection: Connection,
    reads: usize,
    commands: usize,
    writes: usize,
}

#[derive(Serialize)]
#[serde(untagged)]
enum InspectedTarget {
    Command(InspectedControl),
    Editor(InspectedEditorControl),
}

enum Content {
    Page {
        runtime: tokio::runtime::Runtime,
        fixture: Box<Fixture>,
        mounted: Arc<Mounted>,
    },
    Root,
}

#[derive(Clone, PartialEq, Eq)]
struct Selection {
    point: Point,
    id: ClientContribution,
}

impl Selection {
    fn key(&self) -> String {
        format!(
            "{}/{}",
            point_name(self.point),
            self.id.contribution.as_str()
        )
    }
}

fn point_name(point: Point) -> &'static str {
    match point {
        Point::Root => "root",
        Point::ProjectPage => "project_page",
        Point::Composer => "composer",
        Point::RunStatus => "run_status",
    }
}

fn select(
    package: &Package,
    requested: Option<&str>,
) -> Result<(Selection, Collection), String> {
    let collection = package.contributions()?;
    let declared = collection
        .contributions()
        .iter()
        .map(|entry| Selection {
            point: entry.point,
            id: entry.id.clone(),
        })
        .collect::<Vec<_>>();
    let eligible = declared
        .iter()
        .filter(|entry| matches!(entry.point, Point::Root | Point::ProjectPage))
        .collect::<Vec<_>>();
    let names = eligible
        .iter()
        .map(|entry| entry.key())
        .collect::<Vec<_>>()
        .join(", ");
    let selection = if let Some(requested) = requested {
        let matches = |entry: &Selection| {
            entry.key() == requested
                || entry.id.contribution.as_str() == requested
        };
        let mut matching =
            eligible.iter().copied().filter(|entry| matches(entry));
        match (matching.next(), matching.next()) {
            (Some(entry), None) => entry,
            (None, _) if declared.iter().any(matches) => {
                return Err(format!(
                    "contribution {requested:?} needs a preview host for its placement; eligible contributions: {names}"
                ));
            }
            (None, _) => {
                return Err(format!(
                    "unknown preview contribution {requested:?}; eligible contributions: {names}"
                ));
            }
            _ => {
                return Err(format!(
                    "ambiguous preview contribution {requested:?}; select one of {names}"
                ));
            }
        }
    } else {
        match eligible.as_slice() {
            [only] => *only,
            [] => return Err("this package only declares placements that need a preview host".into()),
            _ => return Err(format!("select a preview contribution with --contribution; eligible contributions: {names}")),
        }
    };
    Ok((selection.clone(), collection))
}

fn root_shell(
    collection: Collection,
    id: &ClientContribution,
    project: &str,
    viewport: (f32, f32),
) -> Result<RuneShellState, String> {
    let root =
        Root::from_collection(collection, Some(id.contribution.as_str()))
            .map_err(|error| error.safe_summary())?;
    let mut state = project_shell(project, viewport);
    state.take_workspace_events();
    state.install_local_root(root)?;
    Ok(state)
}

fn shell(
    mounted: &Arc<Mounted>,
    project: &str,
    viewport: (f32, f32),
    connection: Connection,
) -> Result<RuneShellState, String> {
    let root = format!(
        r#"local ui = require("heiko").ui
return ui.root {{ id = "root", render = function(_, _, body)
    return ui.stack({{ui.text("{}"), body}})
end }}"#,
        connection.label()
    );
    mount_shell(mounted, project, viewport, "heiko-preview", root)
}

fn seed_fixture(
    runtime: &tokio::runtime::Runtime,
    package: &Package,
    spec: &Spec,
    connection: Connection,
) -> Result<Fixture, String> {
    let mut scripted = spec.clone();
    package.set_connection(&mut scripted, connection.fixtures());
    runtime.block_on(package.seed(scripted))
}

fn mount_page(
    runtime: &tokio::runtime::Runtime,
    fixture: &Fixture,
    source: ListPage,
    window_key: u64,
    viewport: (f32, f32),
    connection: Connection,
) -> Result<(Arc<Mounted>, RuneShellState), String> {
    let mounted = Mounted::new(
        source,
        fixture.origin(),
        fixture.project().to_owned(),
        window_key,
    )?;
    let read = runtime.block_on(fixture.read(mounted.query()))?;
    mounted.publish(&read)?;
    let state = shell(&mounted, fixture.project(), viewport, connection)?;
    Ok((mounted, state))
}

impl Preview {
    pub fn open(
        package: &Package,
        spec: Spec,
        connection: Connection,
        viewport: (f32, f32),
    ) -> Result<(Self, RuneShellState), String> {
        Self::open_selected(package, spec, connection, viewport, None)
    }

    pub fn open_selected(
        package: &Package,
        spec: Spec,
        connection: Connection,
        viewport: (f32, f32),
        requested: Option<&str>,
    ) -> Result<(Self, RuneShellState), String> {
        let (selection, collection) = select(package, requested)?;
        let (content, state, reads) = match selection.point {
            Point::ProjectPage => {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|error| error.to_string())?;
                let fixture =
                    seed_fixture(&runtime, package, &spec, connection)?;
                let source = ListPage::from_collection(
                    collection,
                    Some(selection.id.contribution.as_str()),
                )
                .map_err(|error| error.safe_summary())?;
                let (mounted, state) = mount_page(
                    &runtime, &fixture, source, 1, viewport, connection,
                )?;
                (
                    Content::Page {
                        runtime,
                        fixture: Box::new(fixture),
                        mounted,
                    },
                    state,
                    1,
                )
            }
            Point::Root => {
                let state = root_shell(
                    collection,
                    &selection.id,
                    &spec.project,
                    viewport,
                )?;
                (Content::Root, state, 0)
            }
            _ => unreachable!("selection admits supported points"),
        };
        let preview = Self {
            content,
            selection,
            approval: Approval::of(package, &spec),
            spec,
            diagnostic: None,
            approved: true,
            generation: 1,
            window_key: 1,
            release_observer: None,
            watch: None,
            checked: None,
            inspector: false,
            inspected: None,
            click_refusal: None,
            connection,
            reads,
            commands: 0,
            writes: 0,
        };
        Ok((preview, state))
    }

    pub fn mounted(&self) -> &Arc<Mounted> {
        let Content::Page { mounted, .. } = &self.content else {
            panic!("root previews have no list fixture")
        };
        mounted
    }

    pub fn diagnostic(&self) -> Option<&str> {
        self.diagnostic.as_deref()
    }

    pub fn with_watch(mut self, watch: Watch) -> Self {
        self.watch = Some(watch);
        self
    }

    pub fn with_release_observer(
        mut self,
        initial: &Package,
        observe: impl Fn(&heiko_ui_plugin::client_services::PreviewedRelease)
        + Send
        + 'static,
    ) -> Self {
        observe(initial.previewed_release());
        self.release_observer = Some(Box::new(observe));
        self
    }

    fn note_previewed_release(&self, package: &Package) {
        if let Some(observe) = &self.release_observer {
            observe(package.previewed_release());
        }
    }

    pub fn with_inspector(mut self, enabled: bool) -> Self {
        self.inspector = enabled;
        self
    }

    /// Runs before the next frame commits. A bad edit leaves the previous
    /// view intact, with its actions disabled if the old approval was withdrawn.
    pub fn reload(
        &mut self,
        state: &mut RuneShellState,
        reload: Reload,
    ) -> Vec<Frozen> {
        if !reload.still_approved {
            self.approved = false;
            if let Content::Page { mounted, .. } = &self.content {
                mounted.disarm();
            }
        }
        let (accepted, dispatch_error) = match self.dispatch(state) {
            Ok(accepted) => (accepted, None),
            Err(error) => (Vec::new(), Some(error)),
        };
        self.diagnostic = reload
            .candidate
            .and_then(|(package, spec)| self.replace(state, &package, spec))
            .err()
            .or(dispatch_error);
        accepted
    }

    fn finish_replace(&mut self, next: u64, package: &Package, spec: Spec) {
        self.generation = next;
        self.approval = Approval::of(package, &spec);
        self.spec = spec;
        self.approved = true;
        self.note_previewed_release(package);
    }

    fn replace(
        &mut self,
        state: &mut RuneShellState,
        package: &Package,
        spec: Spec,
    ) -> Result<(), String> {
        let next = self
            .generation
            .checked_add(1)
            .ok_or("preview generation exhausted")?;
        let (selection, collection) =
            select(package, Some(&self.selection.key()))?;
        if selection != self.selection {
            return Err(
                "the selected preview contribution changed identity".into()
            );
        }
        let Content::Page {
            runtime,
            fixture: current_fixture,
            mounted: current,
        } = &mut self.content
        else {
            *state = root_shell(
                collection,
                &selection.id,
                &spec.project,
                state.window_size,
            )?;
            self.window_key = next;
            self.finish_replace(next, package, spec);
            return Ok(());
        };
        let source = ListPage::from_collection(
            collection,
            Some(selection.id.contribution.as_str()),
        )
        .map_err(|error| error.safe_summary())?;
        let compatible = self.approved
            && self.spec == spec
            && self.approval.package == package.origin().package
            && self.approval.pins == *package.pins()
            && current.address() == source.page().address();
        let fixture = if compatible {
            None
        } else {
            Some(seed_fixture(runtime, package, &spec, self.connection)?)
        };
        let active_fixture =
            fixture.as_ref().unwrap_or(current_fixture.as_ref());
        let viewport = state.window_size;
        let window_key = if compatible { self.window_key } else { next };
        let (mounted, replacement) = mount_page(
            runtime,
            active_fixture,
            source,
            window_key,
            viewport,
            self.connection,
        )?;
        let candidate = RuneScreenRunner::new(replacement, viewport);
        if !candidate
            .elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("client-project-page"))
        {
            return Err(
                "the updated project page did not render in Rune".to_owned()
            );
        }
        if let Some(fixture) = fixture {
            current.disarm();
            *state = candidate.state().clone();
            **current_fixture = fixture;
            self.window_key = next;
        } else {
            state.replace_client_page(current, mounted.clone())?;
        }
        self.reads += 1;
        *current = mounted;
        self.finish_replace(next, package, spec);
        Ok(())
    }

    fn poll(&mut self, state: &mut RuneShellState, now: f64) -> bool {
        if let Some(watch) = self.watch.as_mut()
            && self
                .checked
                .is_none_or(|last| now - last >= WATCH_INTERVAL.as_secs_f64())
        {
            self.checked = Some(now);
            if let Some(reload) = watch(&self.approval) {
                self.reload(state, reload);
                return true;
            }
        }
        match self.dispatch(state) {
            Ok(accepted) => !accepted.is_empty(),
            Err(error) => {
                self.diagnostic = Some(error);
                true
            }
        }
    }

    fn dispatch(
        &mut self,
        state: &mut RuneShellState,
    ) -> Result<Vec<Frozen>, String> {
        let Content::Page {
            runtime,
            fixture,
            mounted,
        } = &self.content
        else {
            state.take_workspace_events();
            state.take_client_submissions();
            return Ok(Vec::new());
        };
        let submissions = state.take_client_submissions();
        if !self.approved && !submissions.is_empty() {
            return Err(
                "the previous fixture approval was withdrawn".to_owned()
            );
        }
        let mut accepted = Vec::with_capacity(submissions.len());
        let mut failure = None;
        for submission in submissions {
            let key = submission.key();
            if key.initiator != mounted.mount()
                || key.origin != fixture.origin()
            {
                failure.get_or_insert(
                    "the operation is outside the online preview fixture",
                );
                continue;
            }
            if self.connection != Connection::Online {
                state.report_client_command(
                    &key,
                    CommandReport::Outcome(Outcome::Denied),
                );
                failure.get_or_insert(
                    "the operation is outside the online preview fixture",
                );
                continue;
            }

            state.report_client_command(&key, CommandReport::Admitted);
            self.commands += 1;
            let committed =
                runtime.block_on(fixture.commit(&submission.operation, 0));
            let Ok(result) = committed else {
                state.report_client_command(&key, CommandReport::Unknown);
                failure.get_or_insert(
                    "the preview fixture could not confirm the operation",
                );
                continue;
            };
            self.writes += usize::from(result.changed);
            let applied = matches!(result.outcome, Outcome::Applied { .. });
            state.report_client_command(
                &key,
                CommandReport::Outcome(result.outcome),
            );
            if !applied {
                failure
                    .get_or_insert("the preview fixture refused the operation");
                continue;
            }

            accepted.push(submission.operation);
            if let Ok(read) = runtime.block_on(fixture.read(mounted.query())) {
                self.reads += 1;
                if mounted.publish(&read).is_err() {
                    failure.get_or_insert(
                        "the preview fixture could not refresh the page",
                    );
                }
            } else {
                failure.get_or_insert(
                    "the preview fixture could not refresh the page",
                );
            }
        }
        match failure {
            Some(reason) => Err(reason.to_owned()),
            None => Ok(accepted),
        }
    }

    pub fn headless(
        mut self,
        state: RuneShellState,
        viewport: (f32, f32),
        click: Option<(f32, f32)>,
    ) -> Result<Value, String> {
        let (runner, initial) = self.headless_frame(state, viewport, click)?;
        if self.watch.is_some() {
            return self.headless_watch(runner, viewport, initial);
        }
        Ok(initial)
    }

    fn headless_frame(
        &mut self,
        state: RuneShellState,
        viewport: (f32, f32),
        click: Option<(f32, f32)>,
    ) -> Result<(RuneScreenRunner, Value), String> {
        let mut runner = RuneScreenRunner::new(state, viewport);
        if let Some((x, y)) = click {
            if let Content::Page { mounted, .. } = &self.content {
                let direct = self
                    .inspector
                    .then(|| {
                        let hit = runner.hit_path(x, y)?;
                        mounted.inspected_controls().into_iter().find_map(
                            |(key, report)| {
                                hit.split('/')
                                    .any(|part| part == key)
                                    .then_some(report)
                            },
                        )
                    })
                    .flatten();
                let editor =
                    mounted.observe_editor_click(|| runner.click_xy(x, y));
                let sent = !self.dispatch(runner.state_mut())?.is_empty();
                self.inspected =
                    editor.map(InspectedTarget::Editor).or_else(|| {
                        direct.filter(|_| sent).map(InspectedTarget::Command)
                    });
                if !sent && self.inspected.is_none() {
                    if !self.inspector {
                        return Err("there is no active fixture control at the click point".to_owned());
                    }
                    self.click_refusal = Some("no_active_control");
                }
            } else {
                runner.click_xy(x, y);
                self.dispatch(runner.state_mut())?;
            }
            runner.invalidate();
            runner.settle();
        }
        let report = self.report(&runner, viewport)?;
        Ok((runner, report))
    }

    fn headless_watch(
        &mut self,
        mut runner: RuneScreenRunner,
        viewport: (f32, f32),
        initial: Value,
    ) -> Result<Value, String> {
        use std::io::Write as _;
        let clock = std::time::Instant::now();
        let mut out = std::io::stdout().lock();
        writeln!(out, "{initial}")
            .and_then(|_| out.flush())
            .map_err(|error| error.to_string())?;
        loop {
            std::thread::sleep(WATCH_INTERVAL);
            if self.poll(runner.state_mut(), clock.elapsed().as_secs_f64()) {
                runner.invalidate();
                runner.settle();
                let report = self.report(&runner, viewport)?;
                writeln!(out, "{report}")
                    .and_then(|_| out.flush())
                    .map_err(|error| error.to_string())?;
            }
        }
    }

    fn report(
        &self,
        runner: &RuneScreenRunner,
        viewport: (f32, f32),
    ) -> Result<Value, String> {
        if let Content::Page { mounted, .. } = &self.content
            && self.inspector
        {
            let scope = &mounted.query().scope;
            return Ok(json!({
                "package": mounted.address().package,
                "role": "client",
                "provider": scope.provider,
                "service": scope.service,
                "project": scope.project,
                "query_state": mounted.query_state(),
                "viewport": [viewport.0, viewport.1],
                "target": self.inspected,
                "pending": null,
                "refusal": self.click_refusal,
                "controls": mounted.inspected_controls().into_iter()
                    .map(|(_, control)| InspectedTarget::Command(control))
                    .chain(mounted.inspected_editor_controls().into_iter().map(InspectedTarget::Editor))
                    .collect::<Vec<_>>(),
            }));
        }
        let Choice::Installed(root) = runner.root() else {
            return Err("a preview must use its local root".to_owned());
        };
        let elements: Vec<_> = runner
            .elements()
            .into_iter()
            .filter(|element| !element.exiting)
            .map(|element| {
                json!({
                    "key": element.key,
                    "text": element.text,
                    "rect": element.rect,
                    "inert": element.inert,
                })
            })
            .collect();
        let page = match &self.content {
            Content::Page { mounted, .. } => {
                let address = mounted.address();
                json!({ "package": address.package, "id": address.page })
            }
            Content::Root => Value::Null,
        };
        Ok(json!({
            "root": root,
            "page": page,
            "contribution": self.selection.key(),
            "connection": self.connection,
            "generation": self.generation,
            "diagnostic": self.diagnostic,
            "viewport": [viewport.0, viewport.1],
            "fixture": { "reads": self.reads, "commands": self.commands, "writes": self.writes },
            "elements": elements,
        }))
    }

    pub fn window(
        self,
        state: RuneShellState,
        viewport: (f32, f32),
    ) -> Result<(), String> {
        SESSION.with(|slot| slot.replace(Some(self)));
        let spec = with_heiko_fonts(AppSpec {
            poll: Some(poll),
            min_size: Some((320.0, 400.0)),
            ..AppSpec::new(
                "Heiko layout preview",
                viewport,
                || unreachable!("preview is supplied by the CLI"),
                view,
            )
        });
        let result = App::new(spec)
            .init(move || state)
            .chrome(Chrome {
                full_size_content: false,
                ..Chrome::DEFAULT
            })
            .args([])
            .try_run();
        SESSION.with(|slot| slot.take());
        result
    }
}

thread_local! {
    static SESSION: RefCell<Option<Preview>> = const { RefCell::new(None) };
}

fn view(state: &RuneShellState, cx: &mut Cx<RuneShellState>) -> El {
    let viewport = cx.window_size();
    let body = heiko_ui_rune::view(state, cx);
    SESSION.with(|slot| {
        let slot = slot.borrow();
        let Some(session) = slot.as_ref() else {
            return body;
        };
        let mut frame = el()
            .key(format!("preview-window-{}", session.window_key))
            .w_full()
            .h_full()
            .child(body);
        if let Some(diagnostic) = session.diagnostic() {
            let theme = Theme::heiko();
            frame = frame.child(
                el().key("preview-diagnostic")
                    .absolute(sp(3.0), sp(3.0))
                    .max_w(viewport.0 - sp(6.0))
                    .padding(sp(3.0))
                    .fill(theme.card)
                    .border(1.0, theme.red_border)
                    .inert()
                    .child(
                        text(diagnostic)
                            .font(text_style(Type::BODY))
                            .color(theme.text)
                            .wrap_anywhere(),
                    ),
            );
        }
        frame
    })
}

fn poll(state: &mut RuneShellState, now: f64, tx: &mut Tx) -> bool {
    SESSION.with(|slot| {
        let mut slot = slot.borrow_mut();
        let Some(session) = slot.as_mut() else {
            return false;
        };
        if session.watch.is_some() {
            tx.wake_after(WATCH_INTERVAL);
        }
        session.poll(state, now)
    })
}

#[cfg(test)]
mod tests {
    use heiko_luau_plugins_host::packages;
    use heiko_ui_client::{RecordId, Revision};

    use super::*;

    const MANIFEST: &str = r#"
name = "preview-task-editor"
version = "0.1.0"
description = "Disposable preview regression"
contract = "src/contract.luau"

[client]
api = 1

[client.imports.tasks]
service = "preview-task-editor.tasks"
version = 1
queries = ["list"]
commands = ["finish"]
"#;
    const SDK_ENTRY: &str = include_str!(
        "../../../heiko-plugin/examples/client-sdk/project-row-editor.luau"
    );
    const SDK_HELPER: &str = include_str!(
        "../../../heiko-plugin/examples/client-sdk/stateful-edit.luau"
    );
    const SDK_CONTRACT: &str = include_str!(
        "../../../heiko-plugin/examples/client-sdk/row-editor-contract.luau"
    );
    const SDK_FIXTURE: &str = include_str!(
        "../../../heiko-plugin/examples/client-sdk/row-editor-preview.json"
    );

    fn package(directory: &std::path::Path) -> Package {
        std::fs::create_dir(directory.join("src")).unwrap();
        for (path, source) in [
            ("heiko.toml", MANIFEST),
            ("src/client.luau", SDK_ENTRY),
            ("src/stateful-edit.luau", SDK_HELPER),
            ("src/contract.luau", SDK_CONTRACT),
            (
                "src/plugin.luau",
                "error('preview must not evaluate the provider')",
            ),
        ] {
            std::fs::write(directory.join(path), source).unwrap();
        }
        let files = packages::read(directory).unwrap();
        Package::preview(&files, directory).unwrap()
    }

    fn click(runner: &mut RuneScreenRunner, label: &str, index: usize) {
        let mut buttons = runner
            .elements()
            .into_iter()
            .filter(|element| {
                !element.exiting
                    && !element.inert
                    && element.role == "button"
                    && element.label.as_deref() == Some(label)
            })
            .collect::<Vec<_>>();
        buttons.sort_by(|a, b| a.rect[1].total_cmp(&b.rect[1]));
        let [x, y, w, h] = buttons
            .get(index)
            .unwrap_or_else(|| panic!("missing {label} at index {index}"))
            .rect;
        runner.click_xy(x + w / 2., y + h / 2.);
    }

    fn sees(runner: &RuneScreenRunner, label: &str) -> bool {
        runner
            .elements()
            .iter()
            .any(|el| !el.exiting && el.text.as_deref() == Some(label))
    }

    fn paint(runner: &mut RuneScreenRunner) {
        runner.invalidate();
        runner.settle();
    }

    #[test]
    fn client_preview_delivers_each_result_to_the_initiating_editor() {
        let directory = tempfile::tempdir().unwrap();
        let package = package(directory.path());
        let mail = RecordId::new("mail");
        let invoice = RecordId::new("invoice");
        for viewport in [(390., 844.), (1440., 900.)] {
            for reverse in [false, true] {
                for (conflicts, reopen) in
                    [(false, false), (true, false), (false, true), (true, true)]
                {
                    let mut spec: Spec =
                        serde_json::from_str(SDK_FIXTURE).unwrap();
                    spec.reverse = reverse;
                    let (mut preview, state) = Preview::open(
                        &package,
                        spec.clone(),
                        Connection::Online,
                        viewport,
                    )
                    .unwrap();
                    let mut runner = RuneScreenRunner::new(state, viewport);
                    click(&mut runner, "Edit", usize::from(!reverse));
                    assert!(sees(&runner, "Review Mail"));
                    assert!(!preview.poll(runner.state_mut(), 0.));
                    click(&mut runner, "Review Mail", 0);
                    assert!(sees(&runner, "Finish Mail"));
                    assert!(!preview.poll(runner.state_mut(), 1.));
                    assert_eq!(
                        (preview.reads, preview.commands, preview.writes),
                        (1, 0, 0)
                    );
                    let row = spec
                        .records
                        .get_mut("tasks")
                        .unwrap()
                        .iter_mut()
                        .find(|row| row.id == mail)
                        .unwrap();
                    if conflicts {
                        row.revision = Revision::new("changed");
                        let Content::Page {
                            fixture, runtime, ..
                        } = &preview.content
                        else {
                            unreachable!();
                        };
                        runtime
                            .block_on(
                                fixture.replace_record("tasks", row.clone()),
                            )
                            .unwrap();
                    }
                    click(&mut runner, "Finish Mail", 0);
                    assert!(sees(&runner, "waiting"));
                    let [submission] =
                        runner.state().pending_client_submissions()
                    else {
                        panic!("one exact submission");
                    };
                    let key = submission.key();
                    assert_eq!(submission.operation.request().target.id, mail);
                    assert_eq!(
                        submission.operation.request().target.revision.as_str(),
                        "r1"
                    );
                    assert_eq!(
                        submission.operation.request().arguments["note"],
                        "Bring a stamp"
                    );
                    let mut foreign = key.clone();
                    foreign.origin.principal =
                        "different-preview-principal".into();
                    assert!(!runner.state().report_client_command(
                        &foreign,
                        CommandReport::Outcome(Outcome::Denied),
                    ));
                    assert!(
                        runner.state().report_client_command(
                            &key,
                            CommandReport::Unknown
                        )
                    );
                    paint(&mut runner);
                    assert!(sees(&runner, "waiting"));
                    if reopen {
                        click(&mut runner, "Close editor", 0);
                        click(&mut runner, "Edit", usize::from(!reverse));
                        assert!(sees(&runner, "Review Mail"));
                    }
                    assert!(preview.poll(runner.state_mut(), 2.));
                    paint(&mut runner);

                    let Content::Page {
                        fixture, runtime, ..
                    } = &preview.content
                    else {
                        unreachable!();
                    };
                    let lookup = |id| {
                        runtime
                            .block_on(fixture.record("tasks", id))
                            .unwrap()
                            .unwrap()
                    };
                    assert_eq!(lookup(&mail)["done"], !conflicts);
                    assert_eq!(lookup(&invoice)["done"], false);
                    assert_eq!(lookup(&invoice)["revision"], "r2");
                    let result = if conflicts { "conflict" } else { "applied" };
                    let text = if reopen { "Review Mail" } else { result };
                    assert!(sees(&runner, text), "editor should show {text}");
                    if reopen {
                        assert!(!sees(&runner, result));
                    }
                    assert!(!sees(&runner, "waiting"));
                    assert_eq!(preview.diagnostic().is_some(), conflicts);
                    for tick in 3..35 {
                        assert!(
                            !preview.poll(runner.state_mut(), f64::from(tick))
                        );
                        paint(&mut runner);
                        assert!(sees(&runner, text));
                    }
                    assert_eq!(preview.commands, 1);
                    assert_eq!(preview.reads, if conflicts { 1 } else { 2 });
                    assert_eq!(preview.writes, usize::from(!conflicts));
                    assert!(
                        runner.state().pending_client_submissions().is_empty()
                    );
                    assert!(!runner.state().report_client_command(
                        &key,
                        CommandReport::Outcome(Outcome::Denied)
                    ));
                    paint(&mut runner);
                    assert!(sees(&runner, text));
                }
            }
        }
    }
}
