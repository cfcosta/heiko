//! Trusted desktop choices for verified, locally approved presentation archives.

use std::{
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
};

use heiko_ui_client::{
    bundle::Verified,
    release::{Notice, Release},
};
use heiko_ui_client_luau::bundle::Approval as ArchiveApproval;
use heiko_ui_kit_rune::{
    pieces::{self, BtnKind, BtnSize},
    theme::{Theme, sp},
};
use heiko_ui_state::{
    client_release_cache::Cache,
    client_release_selection::{
        Choice as ReleaseChoice,
        Component,
        Consent,
        Effect,
        Identity,
        Inspection,
        Install,
        Preference,
        Selection,
    },
};
use rune::{El, ScrollSpec, col, row, text};
use serde::{Deserialize, Serialize};

use crate::{RuneShellState, client_consent::Approval};

const MAX_PREFERENCE_BYTES: u64 = 64 * 1024;

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Choice {
    root: Option<Identity>,
    composer: Option<Identity>,
}

#[derive(Clone)]
pub(crate) struct DesktopLayouts {
    host: String,
    path: PathBuf,
    cache: Cache,
    notices: Vec<Notice>,
    chosen: Choice,
    open: bool,
    error: Option<String>,
}

impl DesktopLayouts {
    fn load(dir: &Path, host: String) -> io::Result<Self> {
        let path = dir.join("client-desktop-layout.json");
        let cache = Cache::at(dir);
        let notices = cache.installed_notices(&host)?;
        let loaded = Self::read_choice(&path);
        let (chosen, error) = match loaded {
            Ok(choice) => (choice, None),
            Err(_) => (
                Choice::default(),
                Some("The saved desktop layout could not be read".into()),
            ),
        };
        Ok(Self {
            host,
            path,
            cache,
            notices,
            chosen,
            open: error.is_some(),
            error,
        })
    }

    fn read_choice(path: &Path) -> io::Result<Choice> {
        let f = match File::open(path) {
            Ok(f) => f,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(Choice::default());
            }
            Err(error) => return Err(error),
        };
        let mut bytes = Vec::new();
        f.take(MAX_PREFERENCE_BYTES + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_PREFERENCE_BYTES {
            return Err(io::Error::other(
                "the desktop layout preference is too large",
            ));
        }
        serde_json::from_slice(&bytes).map_err(io::Error::other)
    }

    fn store(&self, choice: &Choice) -> io::Result<()> {
        let bytes = serde_json::to_vec(choice).map_err(io::Error::other)?;
        if bytes.len() as u64 > MAX_PREFERENCE_BYTES {
            return Err(io::Error::other(
                "the desktop layout preference is too large",
            ));
        }
        heiko_ai::files::write_private(&self.path, &bytes)
    }

    fn archive(
        &self,
        state: &RuneShellState,
        identity: &Identity,
    ) -> Result<(Notice, Verified), String> {
        let notice = self
            .notices
            .iter()
            .find(|notice| {
                Identity::from_notice(notice).as_ref() == Some(identity)
            })
            .ok_or_else(|| {
                format!(
                    "{} is no longer installed on this computer",
                    identity.package.as_str()
                )
            })?;
        if !state.with_workspace(|workspace| {
            workspace.client_release_history().permits(notice)
        }) {
            return Err(format!(
                "{} has been withdrawn or belongs to another host",
                identity.package.as_str()
            ));
        }
        let policy = match state.client_release_approval_for(notice) {
            Approval::AllowedOnce | Approval::AllowedFollow => {
                Consent::Approved
            }
            Approval::NeedsDecision => Consent::Needed,
            Approval::Denied | Approval::Withdrawn => Consent::Denied,
        };
        let enabled = state
            .plugins
            .iter()
            .find(|item| item.name == identity.package.as_str())
            .is_none_or(|item| item.enabled);
        let service_available = match &notice.release {
            Release::Published { services, .. } => {
                services.values().all(|pin| {
                    state
                        .plugins
                        .iter()
                        .find(|item| item.name == pin.provider.as_str())
                        .is_none_or(|item| item.enabled)
                })
            }
            Release::Withdrawn => false,
        };
        let mut selection = Selection::new(Preference::default());
        selection.choose(ReleaseChoice::Pinned {
            release: identity.clone(),
        });
        let decision =
            selection.decide(Some(&self.host), false, None, |_| Inspection {
                consent: policy,
                installed: Install::Ready,
                enabled,
                supported_api: true,
                required_service_available: service_available,
                optional_services_missing: Vec::new(),
                component: Component::Unspecified,
            });
        if !matches!(decision, Effect::Stage { .. }) {
            let reason = match decision {
                Effect::RequestConsent { .. } => {
                    "its service permissions need approval"
                }
                Effect::ShowError {
                    failure:
                        heiko_ui_state::client_release_selection::Failure::Disabled,
                    ..
                } => "the package is disabled",
                Effect::ShowError { failure: heiko_ui_state::client_release_selection::Failure::RequiredService, .. } => "a required service is unavailable",
                _ => "the package is outside the approved local scope",
            };
            return Err(format!(
                "{} is unavailable because {reason}",
                identity.package.as_str()
            ));
        }
        let archive = self
            .cache
            .installed_archive(&self.host, notice)
            .map_err(|_| {
                format!(
                    "{} has an invalid installed archive",
                    identity.package.as_str()
                )
            })?
            .ok_or_else(|| {
                format!(
                    "{} is no longer installed on this computer",
                    identity.package.as_str()
                )
            })?;
        Ok((notice.clone(), archive))
    }
}

impl RuneShellState {
    /// Reads this device's layout choice into an independently staged window.
    pub fn configure_desktop_layouts(
        &mut self,
        dir: &Path,
        host: String,
    ) -> io::Result<()> {
        let preferences = DesktopLayouts::load(dir, host)?;
        let choice = preferences.chosen.clone();
        self.desktop_layouts = Some(preferences);
        if choice != Choice::default() {
            self.apply_desktop_layout(choice, false, false);
        }
        Ok(())
    }

    fn apply_desktop_layout(
        &mut self,
        choice: Choice,
        persist: bool,
        revert_root: bool,
    ) {
        let Some(layouts) = self.desktop_layouts.as_ref() else {
            return;
        };
        let result = self
            .stage_desktop_layout(layouts, choice.clone(), revert_root)
            .and_then(|candidate| {
                if persist {
                    layouts.store(&choice).map_err(|_| {
                        "The desktop layout choice could not be saved"
                            .to_owned()
                    })?;
                }
                Ok(candidate)
            });
        match result {
            Ok(candidate) => {
                self.window_root = candidate.window_root;
                self.public_children = candidate.public_children;
                self.packaged_root_recovery = candidate.packaged_root_recovery;
                let layouts =
                    self.desktop_layouts.as_mut().expect("desktop options");
                layouts.chosen = choice;
                layouts.error = None;
            }
            Err(error) => {
                let layouts =
                    self.desktop_layouts.as_mut().expect("desktop options");
                layouts.open = true;
                layouts.error = Some(error);
            }
        }
    }

    fn stage_desktop_layout(
        &self,
        layouts: &DesktopLayouts,
        choice: Choice,
        revert_root: bool,
    ) -> Result<Self, String> {
        let mut candidate = self.clone();
        let does_root_change = self.root_archive_digest()
            != choice.root.as_ref().map(|root| root.digest.as_str());
        for previous in [
            layouts.chosen.root.as_ref(),
            layouts.chosen.composer.as_ref(),
        ]
        .into_iter()
        .flatten()
        {
            if ![choice.root.as_ref(), choice.composer.as_ref()]
                .into_iter()
                .flatten()
                .any(|next| next.package == previous.package)
            {
                candidate.unmount_client_child_package(&previous.package);
            }
        }
        let composer = choice
            .composer
            .as_ref()
            .map(|identity| layouts.archive(self, identity))
            .transpose()?;
        let root = choice
            .root
            .as_ref()
            .map(|identity| layouts.archive(self, identity))
            .transpose()?;
        if let (Some((root, _)), Some((composer, _))) = (&root, &composer)
            && root.package == composer.package
            && root.release != composer.release
        {
            return Err(
                "Choose one installed version of a package per window".into()
            );
        }

        for (notice, archive) in root.iter().chain(composer.iter()) {
            let Release::Published {
                digest, services, ..
            } = &notice.release
            else {
                return Err("The installed layout has been withdrawn".into());
            };
            candidate.mount_client_child_package(
                archive,
                &ArchiveApproval {
                    package: &notice.package,
                    digest,
                    pins: services,
                },
            )?;
        }
        if let Some((notice, _)) = &composer {
            candidate.stage_client_composer_override(&notice.package)?;
        } else {
            candidate.set_client_composer_override(None)?;
        }
        match &root {
            Some((notice, archive)) => {
                let staged = candidate.stage_release_root(archive, notice)?;
                if does_root_change {
                    candidate.publish_staged_root(staged);
                }
            }
            None if revert_root || layouts.chosen.root.is_some() => {
                candidate.recover_client_release(false)
            }
            None => {}
        }
        Ok(candidate)
    }

    pub(crate) fn revalidate_desktop_layouts(&mut self) -> bool {
        let Some(layouts) = &self.desktop_layouts else {
            return false;
        };
        let losing_authority = |choice: &Identity| {
            layouts
                .notices
                .iter()
                .find(|notice| {
                    Identity::from_notice(notice).as_ref() == Some(choice)
                })
                .is_none_or(|notice| unavailable_reason(self, notice).is_some())
        };
        let root = layouts
            .chosen
            .root
            .as_ref()
            .filter(|choice| losing_authority(choice))
            .cloned();
        let composer = layouts
            .chosen
            .composer
            .as_ref()
            .filter(|choice| {
                self.has_client_composer_override(&choice.package)
                    && losing_authority(choice)
            })
            .cloned();
        if root.is_none() && composer.is_none() {
            return false;
        }
        if let Some(root) = &root {
            if self.root_archive_digest() == Some(root.digest.as_str()) {
                self.recover_client_release(false);
            }
            self.unmount_client_child_package(&root.package);
        }
        if let Some(composer) = &composer {
            let _ = self.set_client_composer_override(None);
            self.unmount_client_child_package(&composer.package);
        }
        let layouts = self.desktop_layouts.as_mut().expect("desktop options");
        if root.is_some() {
            layouts.chosen.root = None;
        }
        if composer.is_some() {
            layouts.chosen.composer = None;
        }
        layouts.error =
            Some("An active desktop layout lost its local approval".into());
        layouts.open = true;
        true
    }

    fn select_desktop_layout(
        &mut self,
        role: Role,
        identity: Option<Identity>,
    ) {
        let Some(layouts) = &self.desktop_layouts else {
            return;
        };
        let mut choice = layouts.chosen.clone();
        let revert_root = matches!(role, Role::Root) && identity.is_none();
        match role {
            Role::Root => choice.root = identity,
            Role::Composer => choice.composer = identity,
        }
        self.apply_desktop_layout(choice, true, revert_root);
    }
}

#[derive(Clone, Copy)]
enum Role {
    Root,
    Composer,
}

fn unavailable_reason(
    state: &RuneShellState,
    notice: &Notice,
) -> Option<&'static str> {
    if !state.with_workspace(|workspace| {
        workspace.client_release_history().permits(notice)
    }) {
        return Some("Withdrawn");
    }
    if state
        .plugins
        .iter()
        .any(|item| item.name == notice.package.as_str() && !item.enabled)
    {
        return Some("Disabled");
    }
    match state.client_release_approval_for(notice) {
        Approval::AllowedOnce | Approval::AllowedFollow => None,
        Approval::NeedsDecision => Some("Approval required"),
        Approval::Denied | Approval::Withdrawn => Some("Unavailable"),
    }
}

pub(super) fn controls(state: &RuneShellState, theme: &Theme) -> Option<El> {
    let layouts = state.desktop_layouts.as_ref()?;
    if layouts.notices.is_empty()
        && layouts.error.is_none()
        && layouts.chosen == Choice::default()
    {
        return None;
    }
    let bar = pieces::btn(
        if layouts.open {
            "Close layouts"
        } else {
            "Desktop layouts"
        },
        BtnKind::Secondary,
        BtnSize::Medium,
        theme,
    )
    .key("desktop-layout-settings")
    .on_press(|state: &mut RuneShellState| {
        if let Some(layouts) = &mut state.desktop_layouts {
            layouts.open = !layouts.open;
        }
    });
    let mut pane = col()
        .w_full()
        .gap(sp(2.0))
        .px(sp(3.0))
        .py(sp(2.0))
        .child(bar);
    if !layouts.open {
        return Some(pane);
    }
    let mut choices =
        col().w_full().gap(sp(1.5)).max_h(220.0).scroll(ScrollSpec {
            stick_bottom: false,
        });
    for notice in &layouts.notices {
        let Some(identity) = Identity::from_notice(notice) else {
            continue;
        };
        let key =
            format!("{}-{}", identity.package.as_str(), &identity.digest[..12]);
        let unavailable = unavailable_reason(state, notice);
        let selector = |name, role, selected, suffix| {
            let title = if selected { "Selected" } else { name };
            let select = if unavailable.is_none() && !selected {
                let identity = identity.clone();
                pieces::btn(title, BtnKind::Secondary, BtnSize::Small, theme)
                    .on_press(move |state: &mut RuneShellState| {
                        state
                            .select_desktop_layout(role, Some(identity.clone()))
                    })
            } else {
                pieces::btn_disabled(
                    title,
                    BtnKind::Secondary,
                    BtnSize::Small,
                    theme,
                )
            };
            select.key(format!("desktop-layout-{suffix}-{key}"))
        };
        let mut release = row()
            .w_full()
            .gap(sp(1.5))
            .flex_wrap()
            .child(text(format!(
                "{} · release {}",
                identity.package.as_str(),
                identity.generation
            )))
            .child(selector(
                "Use root",
                Role::Root,
                layouts.chosen.root.as_ref() == Some(&identity),
                "root",
            ))
            .child(selector(
                "Use composer",
                Role::Composer,
                layouts.chosen.composer.as_ref() == Some(&identity),
                "composer",
            ));
        if let Some(reason) = unavailable {
            release = release.child(text(reason));
        }
        choices = choices.child(release);
    }
    let native = |label, role, key: &str| {
        pieces::btn(label, BtnKind::Secondary, BtnSize::Small, theme)
            .key(key.to_owned())
            .on_press(move |state: &mut RuneShellState| {
                state.select_desktop_layout(role, None)
            })
    };
    pane = pane.child(choices).child(
        row()
            .gap(sp(1.5))
            .flex_wrap()
            .child(native(
                "Use native root",
                Role::Root,
                "desktop-layout-revert-root",
            ))
            .child(native(
                "Use default composer",
                Role::Composer,
                "desktop-layout-revert-composer",
            )),
    );
    if let Some(error) = &layouts.error {
        pane = pane
            .child(text(error.clone()).color(theme.red).wrap())
            .child(
                pieces::btn(
                    "Reset desktop layouts",
                    BtnKind::Secondary,
                    BtnSize::Small,
                    theme,
                )
                .key("desktop-layout-reset")
                .on_press(|state: &mut RuneShellState| {
                    state.apply_desktop_layout(Choice::default(), true, true)
                }),
            );
    }
    Some(pane)
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeMap, num::NonZeroU64, sync::Arc};

    use heiko_agent::tool::RunId;
    use heiko_crdt::dot::ReplicaId;
    use heiko_ui_client::{
        ApiVersion,
        PackageId,
        bundle::{HEADER, Metadata, bundle_digest},
        contract::ServiceContract,
        imports::ServiceImport,
        release::{
            FORMAT,
            chunks::{Chunk, ChunkAnswer, ChunkReply},
            required_grants,
        },
        resolve::{PublishedService, Resolution, Resolutions, resolve},
    };
    use heiko_ui_state::{
        catalog::{Catalog, Project},
        route::Route,
        update::HostUpdate,
        view::RunView,
    };
    use rune::Ime;

    use super::*;
    use crate::{
        PluginEntry,
        RuneScreenRunner,
        client_consent::{Choice as ConsentChoice, DiskStore, Store},
        shell::root,
    };

    const HOST: ReplicaId = ReplicaId([7; 16]);
    const ROOT: &str = r#"
local ui = require("heiko").ui
return ui.contributions({
    ui.root { id = "window", render = function(window, _, body, children)
        return ui.stack({
            ui.text("Approved " .. window.navigation.route.route),
            children.composer or body,
        })
    end },
    ui.replace.composer { id = "default-composer", render = function(_, native)
        return ui.stack({ui.text("From root package"), native})
    end },
})
"#;

    const OVERRIDE: &str = r#"
local ui = require("heiko").ui
return ui.replace.composer { id = "alternate", render = function(_, native)
    return ui.stack({ui.text("From override package"), native})
end }
"#;

    fn archive(
        package: &str,
        generation: u64,
        source: &str,
        imports: BTreeMap<String, ServiceImport>,
        pins: &Resolutions,
    ) -> (Notice, Vec<u8>) {
        let metadata = Metadata {
            package: PackageId::new(package),
            api: ApiVersion::V1,
            version: "0.1.0".into(),
            entry: "src/client.luau".into(),
            imports,
        };
        let digest = bundle_digest(source.as_bytes());
        let digest = (0..digest.len())
            .step_by(2)
            .map(|index| {
                u8::from_str_radix(&digest[index..index + 2], 16).unwrap()
            })
            .collect::<Vec<_>>();
        let mut bytes = HEADER.to_vec();
        for field in [
            serde_json::to_vec(&metadata).unwrap().as_slice(),
            serde_json::to_vec(pins).unwrap().as_slice(),
            &1u64.to_be_bytes(),
            metadata.entry.as_bytes(),
            &digest,
            source.as_bytes(),
        ] {
            bytes.extend((field.len() as u64).to_be_bytes());
            bytes.extend(field);
        }
        let services = pins
            .iter()
            .filter_map(|(alias, pin)| match pin {
                Resolution::Available(pin) => {
                    Some((alias.clone(), pin.public.clone()))
                }
                Resolution::OptionalUnavailable(_) => None,
            })
            .collect();
        let notice = Notice {
            format: FORMAT,
            host: HOST.to_string(),
            publisher: "local-author".into(),
            generation: NonZeroU64::new(generation).unwrap(),
            package: metadata.package,
            release: Release::Published {
                digest: bundle_digest(&bytes),
                bytes: bytes.len() as u64,
                api: ApiVersion::V1,
                grants: required_grants(&services),
                services,
            },
        };
        (notice, bytes)
    }

    async fn install(
        dir: &Path,
        archive: (Notice, Vec<u8>),
        consent: Option<ConsentChoice>,
    ) -> Identity {
        let (notice, bytes) = archive;
        let identity = Identity::from_notice(&notice).unwrap();
        let cache = Cache::at(dir);
        let key = cache.begin(HOST.to_string(), notice.clone()).await.unwrap();
        for request in cache.pending(key.clone()).await.unwrap() {
            let range = request.checked_range(bytes.len() as u64).unwrap();
            let offset = request.offset;
            cache
                .accept(
                    key.clone(),
                    HOST.to_string(),
                    ChunkReply {
                        request,
                        answer: ChunkAnswer::Ready {
                            chunk: Chunk {
                                total: bytes.len() as u64,
                                offset,
                                bytes: bytes[range].to_vec(),
                            },
                        },
                    },
                )
                .await
                .unwrap();
        }
        assert!(cache.ready(key).await.unwrap().is_some());
        if let Some(consent) = consent {
            let decisions = DiskStore::at(dir);
            let mut before = decisions.load().unwrap();
            assert!(before.record(&notice, consent));
            decisions.persist(&before).unwrap();
        }
        identity
    }

    async fn plain(
        dir: &Path,
        package: &str,
        generation: u64,
        source: &str,
        consent: Option<ConsentChoice>,
    ) -> Identity {
        install(
            dir,
            archive(
                package,
                generation,
                source,
                BTreeMap::new(),
                &Resolutions::new(),
            ),
            consent,
        )
        .await
    }

    fn workspace(dir: &Path, route: Route) -> RuneShellState {
        let mut state = RuneShellState::new_workspace(1280.0);
        state.apply_host_update(
            &HostUpdate::catalog(Catalog {
                projects: vec![Project::new("work", "Work", [])],
                ..Default::default()
            }),
            0,
        );
        state.apply_host_update(
            &HostUpdate::Run(Box::new(
                RunView::new(
                    RunId("active".into()),
                    "Active",
                    "coder",
                    "model",
                )
                .in_project("work", "work"),
            )),
            1,
        );
        state.select_workspace_project(&"work".into());
        state.navigate_workspace(route);
        state.update_workspace(|workspace| {
            workspace.bind_client_release_host(Some(HOST));
            ((), Vec::new())
        });
        state
            .configure_client_consent(Arc::new(DiskStore::at(dir)))
            .unwrap();
        state
            .configure_desktop_layouts(dir, HOST.to_string())
            .unwrap();
        state.take_workspace_events();
        state
    }

    fn see(runner: &RuneScreenRunner, value: &str) -> bool {
        runner.elements().iter().any(|el| {
            !el.exiting
                && el.text.as_deref().is_some_and(|text| text.contains(value))
        })
    }

    fn pick(runner: &mut RuneScreenRunner, kind: &str, identity: &Identity) {
        runner
            .click(&format!(
                "desktop-layout-{kind}-{}-{}",
                identity.package.as_str(),
                &identity.digest[..12]
            ))
            .unwrap();
    }

    #[tokio::test]
    async fn client_desktop_selection_restores_independent_windows_and_preserves_composer_on_override()
     {
        let path = tempfile::tempdir().unwrap();
        let dir = path.path();
        let root =
            plain(dir, "local-root", 1, ROOT, Some(ConsentChoice::Once)).await;
        let overlay = plain(
            dir,
            "local-composer",
            2,
            OVERRIDE,
            Some(ConsentChoice::Once),
        )
        .await;
        let run = Route::Run(RunId("active".into()));
        let mut first =
            RuneScreenRunner::new(workspace(dir, run.clone()), (1280.0, 900.0));
        let second = RuneScreenRunner::new(
            workspace(dir, Route::NewRun),
            (950.0, 890.0),
        );
        assert!(!dir.join("client-desktop-layout.json").exists());
        assert_eq!(second.root(), root::Choice::Bundled);

        first.click("desktop-layout-settings").unwrap();
        pick(&mut first, "root", &root);
        assert!(see(&first, "Approved run"));
        assert!(see(&first, "From root package"));
        assert!(first.state_mut().take_workspace_events().is_empty());
        first.click("composer-input").unwrap();
        first.ime(Ime::Commit("Keep this draft".into()));
        first.state_mut().take_workspace_events();

        pick(&mut first, "composer", &overlay);
        assert!(see(&first, "From override package"));
        assert!(!see(&first, "From root package"));
        assert_eq!(first.state().composer_text(), "Keep this draft");
        assert!(first.state_mut().take_workspace_events().is_empty());
        assert_eq!(first.state().with_workspace(|ws| ws.route().clone()), run);
        assert_eq!(second.root(), root::Choice::Bundled);
        assert_eq!(
            second.state().with_workspace(|ws| ws.route().clone()),
            Route::NewRun
        );

        let mut reopened = RuneScreenRunner::new(
            workspace(dir, Route::NewRun),
            (950.0, 890.0),
        );
        assert!(see(&reopened, "Approved new_run"));
        assert!(see(&reopened, "From override package"));
        assert!(reopened.state().composer_text().is_empty());
        assert!(reopened.state_mut().take_workspace_events().is_empty());
        reopened.click("desktop-layout-settings").unwrap();
        reopened.click("desktop-layout-revert-composer").unwrap();
        assert!(see(&reopened, "From root package"));
        assert!(see(&first, "From override package"));
        pick(&mut reopened, "composer", &overlay);
        reopened.click("desktop-layout-revert-root").unwrap();
        assert_eq!(reopened.root(), root::Choice::Bundled);
        assert!(see(&reopened, "From override package"));
        assert!(reopened.state_mut().take_workspace_events().is_empty());
        let native_override = RuneScreenRunner::new(
            workspace(dir, Route::NewRun),
            (950.0, 890.0),
        );
        assert_eq!(native_override.root(), root::Choice::Bundled);
        assert!(see(&native_override, "From override package"));

        let saved =
            std::fs::read(dir.join("client-desktop-layout.json")).unwrap();
        let mut catalog = Catalog {
            projects: vec![Project::new("work", "Work", [])],
            ..Default::default()
        };
        catalog.set_client_release(
            &HOST.to_string(),
            Some(Notice {
                format: FORMAT,
                host: HOST.to_string(),
                publisher: "local-author".into(),
                generation: NonZeroU64::new(3).unwrap(),
                package: root.package,
                release: Release::Withdrawn,
            }),
        );
        first
            .state_mut()
            .apply_host_update(&HostUpdate::catalog(catalog), 2);
        first.invalidate();
        first.settle();
        assert_eq!(first.root(), root::Choice::Bundled);
        assert!(see(&first, "lost its local approval"));
        assert!(see(&first, "From override package"));
        assert_eq!(
            std::fs::read(dir.join("client-desktop-layout.json")).unwrap(),
            saved
        );
    }

    #[tokio::test]
    async fn client_desktop_selection_rejects_broken_disabled_and_wider_releases_without_persisting()
     {
        let path = tempfile::tempdir().unwrap();
        let dir = path.path();
        let empty = RuneScreenRunner::new(
            workspace(dir, Route::NewRun),
            (1280.0, 900.0),
        );
        assert_eq!(empty.root(), root::Choice::Bundled);
        assert!(
            empty
                .elements()
                .iter()
                .all(|el| el.key.as_deref() != Some("desktop-layout-settings"))
        );
        let root =
            plain(dir, "local-root", 1, ROOT, Some(ConsentChoice::Follow))
                .await;
        let bad_source = r#"
local ui = require("heiko").ui
return ui.replace.composer {id="broken", render=function()
    error("private package runtime message")
end}
"#;
        let broken = plain(
            dir,
            "bad-composer",
            2,
            bad_source,
            Some(ConsentChoice::Once),
        )
        .await;
        let disabled = plain(
            dir,
            "disabled-composer",
            3,
            OVERRIDE,
            Some(ConsentChoice::Once),
        )
        .await;

        let service = ServiceContract::parse_json(
            r#"{"tasks":{"version":1,"scope":"project","row":{"title":"string"},
            "queries":{"list":{"returns":"rows","limit":10}}}}"#,
        )
        .unwrap();
        let imports = BTreeMap::from([(
            "tasks".into(),
            ServiceImport {
                service: "tracker.tasks".into(),
                version: 1.try_into().unwrap(),
                queries: ["list".into()].into(),
                commands: Default::default(),
                optional: false,
            },
        )]);
        let pins = resolve(
            &root.package,
            &[],
            &[PublishedService {
                provider: PackageId::new("tracker"),
                name: "tracker.tasks".into(),
                schema: service.0["tasks"].clone(),
            }],
            &BTreeMap::new(),
            imports.clone(),
            &Resolutions::new(),
        )
        .unwrap();
        let wider =
            install(dir, archive("local-root", 4, ROOT, imports, &pins), None)
                .await;

        let mut runner = RuneScreenRunner::new(
            workspace(dir, Route::NewRun),
            (1280.0, 900.0),
        );
        runner.state_mut().plugins.push(PluginEntry {
            name: disabled.package.as_str().into(),
            summary: String::new(),
            enabled: false,
            accent: None,
            is_luau: true,
            status_note: None,
        });
        runner.click("desktop-layout-settings").unwrap();
        pick(&mut runner, "root", &root);
        let saved =
            std::fs::read(dir.join("client-desktop-layout.json")).unwrap();
        let selected = runner.root();
        pick(&mut runner, "composer", &broken);
        assert!(see(&runner, "bad-composer src/client.luau"));
        assert!(!see(&runner, "private package runtime message"));
        assert!(see(&runner, "From root package"));
        for (role, candidate, reason) in [
            (Role::Composer, disabled, "the package is disabled"),
            (Role::Root, wider, "service permissions need approval"),
        ] {
            runner
                .state_mut()
                .select_desktop_layout(role, Some(candidate));
            runner.invalidate();
            runner.settle();
            assert!(see(&runner, reason));
            assert_eq!(runner.root(), selected);
            assert_eq!(
                std::fs::read(dir.join("client-desktop-layout.json")).unwrap(),
                saved
            );
        }
        assert!(runner.state_mut().take_workspace_events().is_empty());
        runner.click("desktop-layout-reset").unwrap();
        assert_eq!(runner.root(), root::Choice::Bundled);
        assert_eq!(
            DesktopLayouts::read_choice(
                &dir.join("client-desktop-layout.json")
            )
            .unwrap(),
            Choice::default()
        );
    }
}
