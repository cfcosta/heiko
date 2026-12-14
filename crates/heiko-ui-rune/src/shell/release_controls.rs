//! Reviews the exact installed bytes before an explicit desktop publication.

use std::collections::BTreeMap;

use heiko_ui_client::{
    PackageId,
    release::{Notice, Release},
};
use heiko_ui_kit_rune::{
    pieces::{self, BtnKind, BtnSize},
    theme::{Theme, sp},
};
use heiko_ui_plugin::client_services::{Error, PreviewedRelease, ReleaseBuild};
use rune::{El, col, row, text};
use uuid::Uuid;

use crate::{RuneShellState, ShellRoute};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PublishId(Uuid);

#[derive(Clone)]
pub struct PublishRelease {
    pub id: PublishId,
    pub build: ReleaseBuild,
}

#[derive(Clone, Default)]
pub(crate) struct Controls {
    builds: BTreeMap<PackageId, ReleaseBuild>,
    previewed: Option<PreviewedRelease>,
    review: Option<PublishRelease>,
    dispatch: Option<PublishRelease>,
    waiting: Option<PublishId>,
    receipt: Option<Notice>,
    feedback: Option<String>,
}

impl RuneShellState {
    pub fn update_release_builds(&mut self, active: Vec<ReleaseBuild>) -> bool {
        let builds = active
            .into_iter()
            .map(|build| (build.package.clone(), build))
            .collect();
        if self.desktop_releases.builds == builds {
            return false;
        }
        self.desktop_releases.builds = builds;
        true
    }

    pub fn update_last_release_preview(
        &mut self,
        preview: Option<PreviewedRelease>,
    ) -> bool {
        if self.desktop_releases.previewed == preview {
            return false;
        }
        self.desktop_releases.previewed = preview;
        true
    }

    pub fn take_release_publication(&mut self) -> Option<PublishRelease> {
        self.desktop_releases.dispatch.take()
    }

    pub fn resolve_release_publication(
        &mut self,
        id: PublishId,
        result: Result<Notice, Error>,
    ) -> bool {
        let controls = &mut self.desktop_releases;
        if controls.waiting != Some(id) {
            return false;
        }
        controls.waiting = None;
        controls.feedback = Some(match result {
            Ok(notice) => {
                let message = format!("Published release {}", notice.generation);
                controls.receipt = Some(notice);
                message
            }
            Err(Error::ChangedPayload) => "The active build changed. Review the new build before publishing.".into(),
            Err(Error::Denied) => "Publishing requires an active package and its approved providers.".into(),
            Err(Error::Invalid) => "A phone release requires one valid window root.".into(),
            Err(Error::Unavailable) => "The publishing service is unavailable.".into(),
            Err(_) => "The host could not commit the release.".into(),
        });
        true
    }

    fn review_release(&mut self, build: &ReleaseBuild) {
        let controls = &mut self.desktop_releases;
        if self.route != ShellRoute::Plugins
            || controls.waiting.is_some()
            || controls.builds.get(&build.package) != Some(build)
        {
            return;
        }
        controls.feedback = None;
        controls.review = Some(PublishRelease {
            id: PublishId(Uuid::new_v4()),
            build: build.clone(),
        });
    }

    fn confirm_release(&mut self, id: PublishId) {
        let controls = &mut self.desktop_releases;
        if self.route != ShellRoute::Plugins
            || controls.waiting.is_some()
            || !controls
                .review
                .as_ref()
                .is_some_and(|review| review.id == id)
        {
            return;
        }
        let review = controls.review.take().expect("matching review");
        if controls.builds.get(&review.build.package) != Some(&review.build) {
            controls.feedback = Some(match controls.builds.get(&review.build.package) {
                Some(replacement) => format!(
                    "Active build changed to {} {} ({}). Review it before publishing.",
                    replacement.package.as_str(), replacement.version, replacement.digest,
                ),
                None => "The reviewed package is no longer eligible for publication.".into(),
            });
            return;
        }
        controls.waiting = Some(id);
        controls.dispatch = Some(review);
        controls.feedback = Some("Publishing the reviewed build…".into());
    }

    pub(crate) fn close_release_review(&mut self) {
        self.desktop_releases.review = None;
    }
}

pub(crate) fn panel(state: &RuneShellState, theme: &Theme) -> Option<El> {
    if state.desktop_layouts.is_none() || state.layout.is_phone() {
        return None;
    }
    let controls = &state.desktop_releases;
    let publication =
        state.with_workspace(|workspace| workspace.client_release().cloned());
    let published = match (publication.as_ref(), controls.receipt.as_ref()) {
        (Some(current), Some(receipt))
            if current.generation < receipt.generation =>
        {
            Some(receipt)
        }
        (current, receipt) => current.or(receipt),
    };
    let mut panel = col()
        .w_full()
        .gap(sp(2.0))
        .child(pieces::sub_heading("Client releases", theme));
    if let Some(preview) = &controls.previewed {
        panel = panel.child(
            text(format!(
                "Last preview · {} {} · {}",
                preview.package.as_str(),
                preview.version,
                preview.source_digest
            ))
            .wrap_anywhere(),
        );
    }
    let published =
        published.map_or("No published release".to_owned(), |current| {
            match &current.release {
                Release::Published { digest, .. } => format!(
                    "Published · {} · release {} · {digest}",
                    current.package.as_str(),
                    current.generation,
                ),
                Release::Withdrawn => format!(
                    "Withdrawn · {} · release {}",
                    current.package.as_str(),
                    current.generation
                ),
            }
        });
    panel = panel.child(text(published).wrap_anywhere());
    if controls.builds.is_empty() {
        panel = panel.child(text(
            "Install and approve a layout to make it eligible for publication.",
        ));
    }
    for build in controls.builds.values() {
        let reviewed = build.clone();
        let button = pieces::btn_with(
            None,
            "Review publication",
            None,
            BtnKind::Secondary,
            BtnSize::Small,
            controls.waiting.is_some(),
            theme,
        )
        .key(format!("client-release-review-{}", build.package.as_str()))
        .on_press(move |state: &mut RuneShellState| {
            state.review_release(&reviewed)
        });
        panel = panel.child(
            col()
                .gap(sp(1.0))
                .child(
                    text(format!(
                        "Active · {} {} · {}",
                        build.package.as_str(),
                        build.version,
                        build.digest
                    ))
                    .wrap_anywhere(),
                )
                .child(button),
        );
    }
    if let Some(confirmation) = &controls.review {
        let id = confirmation.id;
        let build = &confirmation.build;
        panel = panel.child(
            col()
                .gap(sp(1.0))
                .key("client-release-publication-review")
                .child(text(format!(
                    "Publish {} {} to paired devices?",
                    build.package.as_str(),
                    build.version
                )))
                .child(
                    text(format!("SHA-256 {}", build.digest)).wrap_anywhere(),
                )
                .child(
                    row()
                        .gap(sp(1.0))
                        .child(
                            pieces::btn(
                                "Publish",
                                BtnKind::Primary,
                                BtnSize::Base,
                                theme,
                            )
                            .key("client-release-publish")
                            .on_press(
                                move |state: &mut RuneShellState| {
                                    state.confirm_release(id)
                                },
                            ),
                        )
                        .child(
                            pieces::btn(
                                "Cancel",
                                BtnKind::Secondary,
                                BtnSize::Base,
                                theme,
                            )
                            .key("client-release-cancel-publication")
                            .on_press(
                                move |state: &mut RuneShellState| {
                                    if state
                                        .desktop_releases
                                        .review
                                        .as_ref()
                                        .is_some_and(|review| review.id == id)
                                    {
                                        state.close_release_review();
                                    }
                                },
                            ),
                        ),
                ),
        );
    }
    if let Some(message) = &controls.feedback {
        panel = panel.child(
            text(message)
                .wrap_anywhere()
                .key("client-release-publication-feedback"),
        );
    }
    Some(panel.into())
}

#[cfg(test)]
mod tests {
    use heiko_ui_state::route::Route;

    use super::*;
    use crate::{RuneScreenRunner, ShellAction};

    fn build(digest: char, version: &str) -> ReleaseBuild {
        ReleaseBuild {
            package: PackageId::new("layout"),
            version: version.to_owned(),
            digest: digest.to_string().repeat(64),
            bytes: 1200,
        }
    }

    fn sees(runner: &RuneScreenRunner, value: &str) -> bool {
        runner.elements().iter().any(|element| {
            !element.exiting
                && element
                    .text
                    .as_deref()
                    .is_some_and(|text| text.contains(value))
        })
    }

    fn install_default_root(state: &mut RuneShellState) {
        let source = r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(_, _, _, children)
    return children["native/client-releases"] or ui.stack({})
end }
"#;
        let root = heiko_ui_client_luau::root::Root::load(
            heiko_ui_client_luau::Program::v1(
                PackageId::new("heiko-default-root"),
                [("client".into(), source.into())].into(),
            ),
            "client".into(),
        )
        .unwrap();
        state.install_local_root(root).unwrap();
    }

    #[test]
    fn client_release_controls_expires_reviews_across_inventory_and_route_changes()
     {
        let path = tempfile::tempdir().unwrap();
        let prior = build('a', "1.0.0");
        let next = build('b', "2.0.0");
        let mut state = RuneShellState::new_workspace(1360.0);
        install_default_root(&mut state);
        state
            .configure_desktop_layouts(path.path(), "host".to_owned())
            .unwrap();
        state.apply(ShellAction::Navigate(ShellRoute::Plugins));
        state
            .desktop_releases
            .builds
            .insert(prior.package.clone(), prior.clone());
        let mut runner = RuneScreenRunner::new(state, (1360.0, 940.0));
        assert!(sees(&runner, &prior.digest));
        runner.click("client-release-review-layout").unwrap();
        assert!(runner.state_mut().take_release_publication().is_none());
        runner
            .state_mut()
            .desktop_releases
            .builds
            .insert(next.package.clone(), next.clone());
        runner.state_mut().update_last_release_preview(Some(
            PreviewedRelease {
                package: next.package.clone(),
                version: "development".into(),
                source_digest: "c".repeat(64),
            },
        ));
        runner.invalidate();
        runner.settle();
        runner.click("client-release-publish").unwrap();
        assert!(sees(&runner, "Active build changed to layout 2.0.0"));
        assert!(runner.state_mut().take_release_publication().is_none());

        runner.click("client-release-review-layout").unwrap();
        runner.state_mut().navigate_workspace(Route::inbox());
        runner
            .state_mut()
            .apply(ShellAction::Navigate(ShellRoute::Plugins));
        runner.invalidate();
        runner.settle();
        assert!(runner.click("client-release-publish").is_err());
        assert!(runner.state_mut().take_release_publication().is_none());

        runner.click("client-release-review-layout").unwrap();
        runner.click("client-release-cancel-publication").unwrap();
        assert!(runner.state_mut().take_release_publication().is_none());
        runner.click("client-release-review-layout").unwrap();
        runner.click("client-release-publish").unwrap();
        let request = runner.state_mut().take_release_publication().unwrap();
        assert_eq!(request.build, next);
        assert!(runner.state_mut().take_release_publication().is_none());
        assert!(
            runner.state_mut().resolve_release_publication(
                request.id,
                Err(Error::Unavailable)
            )
        );
        assert!(
            !runner.state_mut().resolve_release_publication(
                request.id,
                Err(Error::Unavailable)
            )
        );
        runner.invalidate();
        runner.settle();
        assert!(sees(&runner, "publishing service is unavailable"));
    }
}
