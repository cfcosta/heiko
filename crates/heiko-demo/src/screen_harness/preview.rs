//! An authoring window backed by disposable project records.

use std::{cell::RefCell, sync::Arc};

use heiko_luau_plugins_host::client_fixture::{
    Fixture,
    Package,
    Scripted,
    Spec,
};
use heiko_ui_client::operation::Outcome;
use heiko_ui_kit_rune::assets::with_heiko_fonts;
use heiko_ui_rune::{
    RuneScreenRunner,
    RuneShellState,
    shell::{client_page::Mounted, root::Choice},
};
use rune::{App, AppSpec, Chrome, Tx};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::client_fixture::mount_shell;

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

pub struct Preview {
    runtime: tokio::runtime::Runtime,
    fixture: Fixture,
    mounted: Arc<Mounted>,
    connection: Connection,
    reads: usize,
    commands: usize,
    writes: usize,
}

impl Preview {
    pub fn open(
        package: &Package,
        mut spec: Spec,
        connection: Connection,
        viewport: (f32, f32),
    ) -> Result<(Self, RuneShellState), String> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| error.to_string())?;
        package.set_connection(&mut spec, connection.fixtures());
        let fixture = runtime.block_on(package.seed(spec))?;
        let source = package.source()?;
        let mounted = Mounted::new(
            source,
            fixture.origin(),
            fixture.project().to_owned(),
            1,
        )?;
        let read = runtime.block_on(fixture.read(mounted.query()))?;
        mounted.publish(&read)?;
        let root = format!(
            r#"local ui = require("heiko").ui
return ui.root {{ id = "root", render = function(_, _, body)
    return ui.stack({{ui.text("{}"), body}})
end }}"#,
            connection.label()
        );
        let state = mount_shell(
            &mounted,
            fixture.project(),
            viewport,
            "heiko-preview",
            root,
        )?;
        let preview = Self {
            runtime,
            fixture,
            mounted,
            connection,
            reads: 1,
            commands: 0,
            writes: 0,
        };
        Ok((preview, state))
    }

    fn dispatch(&mut self, state: &mut RuneShellState) -> Result<bool, String> {
        let submissions = state.take_client_submissions();
        let changed = !submissions.is_empty();
        for submission in submissions {
            let id = submission.operation.request().id;
            self.mounted.finish(id);
            if submission.initiator != self.mounted.mount()
                || submission.origin != self.fixture.origin()
                || self.connection != Connection::Online
            {
                return Err(
                    "the operation is outside the online preview fixture"
                        .to_owned(),
                );
            }
            self.commands += 1;
            let result = self
                .runtime
                .block_on(self.fixture.commit(&submission.operation, 0))?;
            self.writes += usize::from(result.changed);
            if !matches!(result.outcome, Outcome::Applied { .. }) {
                return Err(
                    "the preview fixture refused the operation".to_owned()
                );
            }
            let read = self
                .runtime
                .block_on(self.fixture.read(self.mounted.query()))?;
            self.reads += 1;
            self.mounted.publish(&read)?;
        }
        Ok(changed)
    }

    pub fn headless(
        mut self,
        state: RuneShellState,
        viewport: (f32, f32),
        click: Option<(f32, f32)>,
    ) -> Result<Value, String> {
        let mut runner = RuneScreenRunner::new(state, viewport);
        if let Some((x, y)) = click {
            runner.click_xy(x, y);
            if !self.dispatch(runner.state_mut())? {
                return Err(
                    "there is no active fixture control at the click point"
                        .to_owned(),
                );
            }
            runner.invalidate();
            runner.settle();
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
        Ok(json!({
            "root": root,
            "page": {
                "package": self.mounted.address().package.as_str(),
                "id": self.mounted.address().page.as_str(),
            },
            "connection": self.connection,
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
                heiko_ui_rune::view,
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

fn poll(state: &mut RuneShellState, _now: f64, _tx: &mut Tx) -> bool {
    SESSION.with(|slot| {
        let mut slot = slot.borrow_mut();
        let Some(session) = slot.as_mut() else {
            return false;
        };
        match session.dispatch(state) {
            Ok(changed) => changed,
            Err(error) => {
                eprintln!("heiko-plugin preview: {error}");
                true
            }
        }
    })
}
