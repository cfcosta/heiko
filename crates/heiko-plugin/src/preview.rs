//! Loads a named fixture for an authoring window without using active plugins.

use std::{
    collections::BTreeSet,
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
};

use heiko_demo::screen_harness::preview::{Approval, Preview, Reload, Watch};
use heiko_luau_plugins_host::{
    client_fixture::{PIN_FILE, Package, Spec},
    client_import_graph,
    packages,
    runtime::{Files, MANIFEST, Manifest},
};
use heiko_ui_client::diagnostic::{Inspection, Replay};

use super::PreviewOptions;

pub fn open(
    folder: &Path,
    options: PreviewOptions,
    watch: bool,
) -> Result<(), String> {
    let fixture = options.fixture.as_deref().unwrap_or("default");
    let viewport = options.viewport.unwrap_or((1440.0, 900.0));
    let fixture = folder.join("preview").join(format!("{fixture}.json"));
    let (spec, files) = (read_fixture(&fixture)?, packages::read(folder)?);
    let package = prepare(folder, &files)?;
    let (mut preview, state) = Preview::open_selected(
        &package,
        spec,
        options.connection.unwrap_or_default(),
        viewport,
        options.contribution.as_deref(),
    )
    .map_err(|error| format!("{}: {error}", fixture.display()))?;
    if watch {
        preview = preview.with_watch(
            FolderWatch::new(folder.to_owned(), fixture, &files).watch(),
        );
    }
    if options.headless {
        println!(
            "{}",
            preview.with_inspector(options.inspect).headless(
                state,
                viewport,
                options.click
            )?
        );
        Ok(())
    } else {
        let data = packages::data_dir();
        preview
            .with_release_observer(&package, move |identity| {
                if let Err(error) = identity.store(&data) {
                    eprintln!("heiko-plugin: could not record the previewed release: {error}");
                }
            })
            .window(state, viewport)
    }
}

pub fn replay(folder: &Path, token: &str, json: bool) -> Result<(), String> {
    use heiko_luau_plugins_host::runtime::{Progress, TestOptions};

    let invalid = || "invalid preview reproduction token".to_owned();
    if token.len() > 128 * 1024 {
        return Err(invalid());
    }
    let request: Replay = serde_json::from_str(token).map_err(|_| invalid())?;
    if request.version != 1
        || request.hegel.is_empty()
        || request.file.is_empty()
        || request.test.is_empty()
    {
        return Err(invalid());
    }
    let files = packages::read(folder)?;
    if files.manifest.name != request.package.as_str()
        || files.digest() != request.package_digest
    {
        return Err("preview reproduction package digest differs".to_owned());
    }
    let options = TestOptions {
        exact: Some((request.file.clone(), request.test.clone())),
        reproduce: Some(request.hegel.clone()),
        screen_runner: Some(heiko_demo::screen_harness::screen_runner()),
        ..TestOptions::default()
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|error| error.to_string())?;
    let cases = runtime
        .block_on(packages::test_with(
            files,
            folder,
            packages::Fixtures::Check,
            tokio_util::sync::CancellationToken::new(),
            &Progress::default(),
            &options,
        ))
        .map_err(|_| {
            "preview reproduction could not load the recorded test".to_owned()
        })?;
    let [case] = cases.as_slice() else {
        return Err(invalid());
    };
    let Some(trace) = &case.preview else {
        return Err(invalid());
    };
    if trace.inspection.fixture_digest != request.fixture_digest {
        return Err("preview reproduction fixture digest differs".to_owned());
    }
    if trace.replay != request {
        return Err("preview reproduction did not reach the recorded failure"
            .to_owned());
    }
    if json {
        println!(
            "{}",
            serde_json::to_string(&trace.inspection)
                .expect("preview inspection")
        );
    } else {
        print_inspection(&trace.inspection);
    }
    Ok(())
}

fn print_inspection(inspection: &Inspection) {
    println!(
        "{} ({}) · {} at step {} · {} ms · {}×{}",
        inspection.package.as_str(),
        inspection.role,
        inspection.event,
        inspection.step,
        inspection.clock_ms,
        inspection.viewport[0],
        inspection.viewport[1]
    );
    println!("Query {}", inspection.query_state);
    if let Some(target) = &inspection.target {
        println!(
            "{} · {} · {} · revision {} · {}:{}",
            target.provider.as_str(),
            target.key,
            target.project,
            target.record.revision.as_str(),
            target.source.file,
            target.source.line
        );
    }
    if let Some(refusal) = &inspection.refusal {
        println!("Refusal {refusal}");
    }
    if let Some(pending) = &inspection.pending {
        println!("Pending {pending}");
    }
    println!("Visible keys {}", inspection.visible_keys.join(", "));
}

fn read_fixture(fixture: &Path) -> Result<Spec, String> {
    let source = fs::read_to_string(fixture)
        .map_err(|error| format!("{}: {error}", fixture.display()))?;
    serde_json::from_str(&source)
        .map_err(|error| format!("{}: {error}", fixture.display()))
}

fn prepare(folder: &Path, files: &Files) -> Result<Package, String> {
    if files.client.is_none() {
        return Err(format!(
            "{}: no client presentation",
            folder.join(MANIFEST).display()
        ));
    }
    let diagnostics = heiko_plugin::client_check::check(folder, files);
    if !diagnostics.is_empty() {
        return Err(diagnostics
            .into_iter()
            .map(|diagnostic| format!("{}: {diagnostic}", folder.display()))
            .collect::<Vec<_>>()
            .join("\n"));
    }
    Package::preview(files, folder)
        .map_err(|error| format!("{}: {error}", folder.display()))
}

struct FolderWatch {
    folder: PathBuf,
    fixture: PathBuf,
    paths: Option<BTreeSet<PathBuf>>,
    previous: u64,
}

impl FolderWatch {
    fn new(folder: PathBuf, fixture: PathBuf, files: &Files) -> Self {
        let mut watched = Self {
            paths: graph_paths(&folder, files),
            folder,
            fixture,
            previous: 0,
        };
        watched.previous = watched.fingerprint(watched.paths.as_ref());
        watched
    }

    fn watch(mut self) -> Watch {
        Box::new(move |approved| self.change(approved))
    }

    fn change(&mut self, approved: &Approval) -> Option<Reload> {
        if self.previous == self.fingerprint(self.paths.as_ref()) {
            return None;
        }
        let before = self.fingerprint(None);
        let files = packages::read(&self.folder);
        let fixture = read_fixture(&self.fixture);
        let still_approved = self.still_approved(
            approved,
            files.as_ref().ok(),
            fixture.as_ref().ok(),
        );
        let paths = files
            .as_ref()
            .ok()
            .and_then(|files| graph_paths(&self.folder, files));
        let candidate = files
            .and_then(|files| Ok((prepare(&self.folder, &files)?, fixture?)));
        let next = self.fingerprint(paths.as_ref());
        if self.fingerprint(None) != before {
            return None;
        }
        self.paths = paths;
        self.previous = next;
        Some(Reload {
            still_approved,
            candidate,
        })
    }

    fn still_approved(
        &self,
        approval: &Approval,
        files: Option<&Files>,
        fixture: Option<&Spec>,
    ) -> bool {
        if fixture.is_some_and(|fixture| fixture.project != approval.project) {
            return false;
        }
        let manifest_path = self.folder.join(MANIFEST);
        match fs::read_to_string(manifest_path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return false;
            }
            Ok(source) => {
                if let Ok(manifest) = Manifest::parse(&source) {
                    let Some(client) = manifest.client else {
                        return false;
                    };
                    if manifest.name != approval.package.as_str()
                        || approval.pins.iter().any(|(alias, pin)| {
                            !client.imports.get(alias).is_some_and(|import| {
                                pin.matches_import(import)
                            })
                        })
                    {
                        return false;
                    }
                }
            }
            Err(_) => {}
        }
        if !self.folder.join(PIN_FILE).is_file()
            && approval
                .pins
                .values()
                .any(|pin| pin.provider != approval.package)
        {
            return false;
        }
        files
            .and_then(|files| Package::declared_pins(files, &self.folder).ok())
            .is_none_or(|new| {
                approval
                    .pins
                    .iter()
                    .all(|(alias, pin)| new.get(alias) == Some(pin))
            })
    }

    fn fingerprint(&self, graph: Option<&BTreeSet<PathBuf>>) -> u64 {
        let mut paths = graph.cloned().unwrap_or_else(|| {
            fs::read_dir(self.folder.join("src"))
                .into_iter()
                .flatten()
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| {
                    path.extension().is_some_and(|ext| ext == "luau")
                })
                .collect()
        });
        paths.extend([
            self.folder.join(MANIFEST),
            self.folder.join(PIN_FILE),
            self.fixture.clone(),
        ]);
        let mut hash = DefaultHasher::new();
        for path in paths {
            path.hash(&mut hash);
            match fs::read(path) {
                Ok(bytes) => bytes.hash(&mut hash),
                Err(error) => error.kind().hash(&mut hash),
            }
        }
        hash.finish()
    }
}

fn graph_paths(folder: &Path, files: &Files) -> Option<BTreeSet<PathBuf>> {
    let graph = client_import_graph::resolve(files).ok()?;
    let mut paths: BTreeSet<_> = graph
        .client
        .sources
        .into_iter()
        .map(|path| folder.join(path))
        .collect();
    paths.extend(files.manifest.contract.iter().map(|path| folder.join(path)));
    Some(paths)
}

#[cfg(test)]
mod tests {
    use heiko_demo::screen_harness::preview::Connection;
    use heiko_ui_client::RecordId;
    use heiko_ui_rune::RuneShellState;
    use rune::{
        Cx,
        El,
        Env,
        Ime,
        Runtime,
        ScrollSpec,
        col,
        edit_access,
        el,
        text_input,
    };

    use super::*;

    const VIEWPORT: (f32, f32) = (390.0, 950.0);

    fn view(state: &RuneShellState, cx: &mut Cx<RuneShellState>) -> El {
        col()
            .w_full()
            .h_full()
            .child(
                text_input(
                    &state.pair_address.edit,
                    rune::TextStyle::new(14.0, 400.0),
                )
                .on_edit(edit_access(|state: &mut RuneShellState| {
                    &mut state.pair_address.edit
                }))
                .key("preview-test-draft")
                .w_full()
                .h(40.0),
            )
            .child(
                col()
                    .key("preview-test-scroller")
                    .w_full()
                    .h(760.0)
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    })
                    .child(el().h(820.0).child(heiko_ui_rune::view(state, cx)))
                    .child(el().key("preview-test-scroll-anchor").h(280.0)),
            )
    }

    fn frame(runtime: &mut Runtime<RuneShellState>) {
        runtime.invalidate();
        runtime.frame(0.0);
        runtime.settle_all();
        runtime.frame(1.0 / 60.0);
    }

    fn contains(runtime: &Runtime<RuneShellState>, value: &str) -> bool {
        runtime.elements().iter().any(|element| {
            !element.exiting && element.text.as_deref() == Some(value)
        })
    }

    fn scroll_anchor(runtime: &Runtime<RuneShellState>) -> f32 {
        runtime
            .elements()
            .into_iter()
            .find(|element| {
                element.key.as_deref() == Some("preview-test-scroll-anchor")
            })
            .unwrap()
            .rect[1]
    }

    #[test]
    fn client_preview_reload_stages_helper_edits_preserves_input_and_expels_old_callbacks()
     {
        let directory = tempfile::tempdir().unwrap();
        let folder = crate::ui_starter::write(
            directory.path(),
            "reload-checklist",
            crate::ui_starter::Template::Checklist,
        )
        .unwrap();
        let entry = folder.join("src/client.luau");
        let helper = folder.join("src/captions.luau");
        let source = fs::read_to_string(&entry).unwrap().replace(
            "local tasks = heiko.services.tasks",
            "local captions = require(\"captions\")\nlocal tasks = heiko.services.tasks",
        ).replace("\"Finish \" .. task.title", "captions.verb .. task.title");
        fs::write(&entry, source).unwrap();
        fs::write(&helper, "return { verb = \"Finish \" }").unwrap();
        let files = packages::read(&folder).unwrap();
        let package = prepare(&folder, &files).unwrap();
        let fixture_path = folder.join("preview/default.json");
        let spec = read_fixture(&fixture_path).unwrap();
        let approval = Approval {
            package: package.origin().package,
            project: spec.project.clone(),
            pins: package.pins().clone(),
        };
        let mut watch = FolderWatch::new(folder.clone(), fixture_path, &files);
        let (mut preview, state) =
            Preview::open(&package, spec, Connection::Online, VIEWPORT)
                .unwrap();
        let mut runtime =
            Runtime::new(state, view, VIEWPORT, Env::new(true, 1.0));
        frame(&mut runtime);
        assert!(contains(&runtime, "Finish Mail"));
        assert!(contains(&runtime, "Finish Invoice"));
        let first = preview.mounted().clone();
        let mail = RecordId::new("mail");
        let invoice = RecordId::new("invoice");
        let deferred_old_press = first.capture_press(&mail, "finish").unwrap();
        let mail_control = first.control(&mail, "finish").unwrap();
        assert!(runtime.accessibility_action(
            &mail_control,
            rune::accesskit::Action::Focus,
            None
        ));
        frame(&mut runtime);

        fs::write(folder.join("README.md"), "Only documentation").unwrap();
        fs::create_dir(folder.join(".heiko")).unwrap();
        fs::write(folder.join(".heiko/heiko.luau"), "generated output")
            .unwrap();
        assert!(watch.change(&approval).is_none());
        assert_eq!(preview.mounted().mount(), first.mount());

        fs::write(&helper, "return { verb = \"Review \" }").unwrap();
        let reload = watch.change(&approval).expect("imported helper changed");
        assert!(reload.still_approved);
        assert!(preview.reload(&mut runtime.state, reload).is_empty());
        frame(&mut runtime);
        assert!(contains(&runtime, "Review Mail"));
        assert_eq!(
            preview.mounted().control(&mail, "finish"),
            Some(mail_control.clone())
        );
        assert_ne!(preview.mounted().mount(), first.mount());
        assert!(
            runtime
                .elements()
                .iter()
                .any(|element| element.key.as_deref() == Some(&mail_control)
                    && element.focused)
        );
        deferred_old_press(&mut runtime.state);
        assert!(runtime.state.pending_client_submissions().is_empty());

        let top = scroll_anchor(&runtime);
        runtime.wheel(25.0, 405.0, -30.0);
        frame(&mut runtime);
        let scrolled = scroll_anchor(&runtime);
        assert_ne!(top, scrolled, "test scrolled the preview viewport");
        runtime.try_click("preview-test-draft").unwrap();
        frame(&mut runtime);
        runtime.ime(Ime::Preedit("にほ".into(), Some((6, 6)), Vec::new()));
        frame(&mut runtime);
        assert!(runtime.state.pair_address.edit.is_composing());

        fs::write(&helper, "return { verb = (").unwrap();
        let previous = preview.mounted().clone();
        let broken = watch.change(&approval).unwrap();
        assert!(broken.still_approved && broken.candidate.is_err());
        assert!(preview.reload(&mut runtime.state, broken).is_empty());
        frame(&mut runtime);
        assert!(preview.diagnostic().is_some());
        assert_eq!(preview.mounted().mount(), previous.mount());
        assert!(contains(&runtime, "Review Invoice"));
        assert!(runtime.state.pair_address.edit.is_composing());
        assert_eq!(scroll_anchor(&runtime), scrolled);

        fs::write(
            &helper,
            r#"local private = "hidden customer content 9456"
if #private > 0 then error(private) end
return { verb = "Redacted " }"#,
        )
        .unwrap();
        let throwing = watch.change(&approval).unwrap();
        assert!(throwing.still_approved);
        assert!(preview.reload(&mut runtime.state, throwing).is_empty());
        let diagnostic = preview.diagnostic().unwrap();
        assert!(
            diagnostic.contains("reload-checklist src/captions.luau (Load)"),
            "{diagnostic}"
        );
        assert!(
            !diagnostic.contains("hidden customer content"),
            "{diagnostic}"
        );
        assert_eq!(preview.mounted().mount(), previous.mount());

        let pending = previous.capture_press(&invoice, "finish").unwrap();
        pending(&mut runtime.state);
        let captured = runtime.state.pending_client_submissions()[0]
            .operation
            .bytes()
            .to_vec();
        let delayed = previous.capture_press(&mail, "finish").unwrap();
        fs::write(&helper, "return { verb = \"Confirm \" }").unwrap();
        let repaired = watch.change(&approval).unwrap();
        let accepted = preview.reload(&mut runtime.state, repaired);
        assert_eq!(accepted.len(), 1);
        assert_eq!(accepted[0].bytes(), captured);
        frame(&mut runtime);
        assert!(preview.diagnostic().is_none());
        assert!(contains(&runtime, "Confirm Mail"));
        assert!(contains(&runtime, "Completed Invoice"));
        assert!(runtime.state.pair_address.edit.is_composing());
        assert_eq!(scroll_anchor(&runtime), scrolled);
        delayed(&mut runtime.state);
        assert!(runtime.state.pending_client_submissions().is_empty());
        runtime.ime(Ime::Commit("日本".into()));
        frame(&mut runtime);
        assert_eq!(runtime.state.pair_address.text(), "日本");

        let allowed = preview.mounted().clone();
        let old_press = allowed.capture_press(&mail, "finish").unwrap();
        fs::remove_file(folder.join(PIN_FILE)).unwrap();
        fs::write(&helper, "return { verb = (").unwrap();
        let revoked = watch.change(&approval).unwrap();
        assert!(!revoked.still_approved && revoked.candidate.is_err());
        assert!(preview.reload(&mut runtime.state, revoked).is_empty());
        frame(&mut runtime);
        assert!(contains(&runtime, "Confirm Mail"));
        assert_eq!(preview.mounted().mount(), allowed.mount());
        assert!(preview.diagnostic().is_some());
        old_press(&mut runtime.state);
        assert!(runtime.state.pending_client_submissions().is_empty());
    }
}

#[cfg(test)]
mod release_preview_tests {
    use heiko_demo::screen_harness::preview::Connection;
    use heiko_luau_plugins_host::client_fixture::PreviewedRelease;

    use super::*;

    #[test]
    fn client_release_controls_records_only_successfully_rendered_preview_revisions()
     {
        let directory = tempfile::tempdir().unwrap();
        let folder = crate::ui_starter::write(
            directory.path(),
            "release-preview",
            crate::ui_starter::Template::Checklist,
        )
        .unwrap();
        let store = directory.path().join("preview-state");
        let fixture = folder.join("preview/default.json");
        let entry = folder.join("src/client.luau");
        let helper = folder.join("src/marker.luau");
        fs::write(&entry, "local ui = require('heiko').ui; local marker = require('marker'); return ui.root { id = 'window', render = function() return ui.text(marker) end }").unwrap();
        fs::write(&helper, "return 'First preview'").unwrap();
        let files = packages::read(&folder).unwrap();
        let package = prepare(&folder, &files).unwrap();
        let spec = read_fixture(&fixture).unwrap();
        let approval = Approval {
            package: package.origin().package,
            project: spec.project.clone(),
            pins: package.pins().clone(),
        };
        let mut watch = FolderWatch::new(folder.clone(), fixture, &files);
        let (preview, mut state) =
            Preview::open(&package, spec, Connection::Online, (390.0, 820.0))
                .unwrap();
        let output = store.clone();
        let mut preview = preview
            .with_release_observer(&package, move |identity| {
                identity.store(&output).unwrap()
            });
        let read = || PreviewedRelease::load(&store).unwrap().unwrap();
        assert_eq!(read().source_digest, files.digest());

        fs::write(&helper, "return 'Second preview'").unwrap();
        preview.reload(&mut state, watch.change(&approval).unwrap());
        let current = read();
        assert_ne!(current.source_digest, files.digest());
        assert_eq!(
            current.source_digest,
            packages::read(&folder).unwrap().digest()
        );
        assert!(preview.diagnostic().is_none());

        fs::write(&helper, "return (").unwrap();
        preview.reload(&mut state, watch.change(&approval).unwrap());
        assert_eq!(read(), current);
        assert!(preview.diagnostic().is_some());
    }
}
