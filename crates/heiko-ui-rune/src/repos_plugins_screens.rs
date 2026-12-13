//! Repositories and Plugins screens.

use std::collections::BTreeMap;

use heiko_ui_data::theme::Palette;
use heiko_ui_kit_rune::{
    pieces::{self, BtnKind, BtnSize},
    theme::{Theme, Type, color as kit_color, radius, size, sp, text_style},
};
use heiko_ui_plugin::{ProjectId, title::TitlePolicyChoice};
use heiko_ui_state::{
    plugins::registry,
    route::Route,
    workspace::WorkspaceEvent,
};
use rune::{Cursor, El, FileDialogOptions, col, row, text};

use crate::{
    bridge::{
        choose_luau_title_policy,
        choose_plugin_role,
        luau_title_policy,
        plugin_roles,
    },
    plugins::plugin_setup_meta,
    screens::page_shell,
    state::{
        LocalRepoAdd,
        PluginEntry,
        RuneShellState,
        ShellAction,
        ShellLayout,
    },
};

pub(crate) fn plugin_directory_route(plugin: &PluginEntry) -> Option<Route> {
    if plugin.is_luau {
        Some(Route::Plugin {
            plugin: "heiko-luau-plugins".to_owned(),
            page: "luau-plugins".to_owned(),
            params: BTreeMap::from([(
                heiko_ui_plugin::ENTRY.to_owned(),
                plugin.name.clone(),
            )]),
        })
    } else {
        registry()
            .get(&plugin.name)
            .and_then(|entry| entry.pages().first().map(|page| page.name))
            .map(|page| Route::Plugin {
                plugin: plugin.name.clone(),
                page: page.to_owned(),
                params: Default::default(),
            })
    }
}

fn plugin_card(plugin: &PluginEntry, p: &Palette, t: &Theme) -> El {
    let accent = p
        .roles
        .plugin_with(&plugin.name, plugin.accent)
        .unwrap_or(p.accent_text);
    let status_label = if plugin.enabled { "on" } else { "off" };
    let summary_text = match (plugin.summary.is_empty(), &plugin.status_note) {
        (false, Some(note)) => format!("{} · {note}", plugin.summary),
        (true, Some(note)) => note.clone(),
        (_, None) => plugin.summary.clone(),
    };

    let mut open_area = col()
        .key(format!("plugin-{}", plugin.name))
        .grow(1.0)
        .min_w(0.0)
        .gap(sp(0.5))
        .child(
            text(&plugin.name)
                .font(text_style(Type::NAME))
                .color(kit_color(accent))
                .truncate(),
        )
        .child(
            text(summary_text)
                .font(text_style(Type::CAPTION))
                .color(t.muted)
                .wrap(),
        );

    if let Some(page) = plugin_directory_route(plugin) {
        open_area = open_area
            .role("button")
            .label(plugin.name.clone())
            .focusable(true)
            .cursor(Cursor::Pointer)
            .on_press(move |state: &mut RuneShellState| {
                state.navigate_workspace(page.clone());
            });
    }

    let mut status = row()
        .center()
        .h(size::PILL)
        .min_w(sp(9.0))
        .px(sp(2.0))
        .radius(radius::TAG)
        .fill(if plugin.enabled { t.card } else { t.bg })
        .border(
            size::LINE,
            if plugin.enabled {
                t.green
            } else {
                t.border_strong
            },
        )
        .child(
            text(status_label)
                .font(text_style(Type::COUNT))
                .color(if plugin.enabled { t.green } else { t.dim }),
        );
    if plugin.is_luau {
        let name = plugin.name.clone();
        status = status
            .key(format!("plugin-toggle-{}", plugin.name))
            .role("button")
            .label(status_label)
            .focusable(true)
            .hover_fill(t.raised)
            .cursor(Cursor::Pointer)
            .on_press(move |state: &mut RuneShellState| {
                state.apply(ShellAction::TogglePlugin(name.clone()));
            });
    } else {
        status = status
            .key(format!("plugin-status-{}", plugin.name))
            .role("text")
            .label(status_label);
    }

    row()
        .w_full()
        .min_w(0.0)
        .min_h(size::SETTING_ROW)
        .px(sp(3.5))
        .py(sp(2.5))
        .center_y()
        .justify_between()
        .gap(sp(2.0))
        .radius(radius::CARD)
        .fill(t.card)
        .border(size::LINE, t.border)
        .child(open_area)
        .child(status)
}

fn role_card(title: &str, t: &Theme) -> El {
    col()
        .w_full()
        .min_w(0.0)
        .gap(sp(0.5))
        .px(sp(3.5))
        .py(sp(2.0))
        .radius(radius::CARD)
        .fill(t.card)
        .border(size::LINE, t.border)
        .child(
            text(title)
                .font(text_style(Type::CAPTION))
                .color(t.muted)
                .wrap(),
        )
}

fn role_choice(
    key: String,
    candidate: &str,
    preferred: bool,
    t: &Theme,
    on_press: impl Fn(&mut RuneShellState) + 'static,
) -> El {
    let label = if preferred {
        format!("{candidate}, preferred")
    } else {
        candidate.to_owned()
    };
    row()
        .key(key)
        .role("radio")
        .label(label)
        .checked(preferred)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .w_full()
        .min_w(0.0)
        .min_h(size::PILL)
        .center_y()
        .gap(sp(2.0))
        .child(
            text(candidate)
                .grow(1.0)
                .min_w(0.0)
                .font(text_style(Type::BODY))
                .color(t.text)
                .wrap(),
        )
        .children(preferred.then(|| {
            text("Preferred")
                .font(text_style(Type::CAPTION))
                .color(t.green)
        }))
        .on_press(on_press)
}

fn title_policy_card(s: &RuneShellState, t: &Theme) -> Option<El> {
    let policy = s.with_workspace(luau_title_policy)?;
    if policy.candidates.is_empty() && policy.preferred.is_none() {
        return None;
    }
    let mut choices = role_card("Luau title policy", t);
    if policy.effective.is_none() {
        choices = choices.child(
            text("Preferred title policy is unavailable.")
                .font(text_style(Type::BODY))
                .color(t.muted)
                .wrap(),
        );
    }
    for package in policy.candidates {
        let active = policy.effective.as_ref() == Some(&package);
        let choice = TitlePolicyChoice::Select {
            package: package.clone(),
        };
        choices = choices.child(role_choice(
            format!("title-policy:{package}"),
            &package,
            active,
            t,
            move |state| submit_title_policy(state, &choice),
        ));
    }
    if policy.preferred.is_some() {
        choices = choices.child(
            pieces::btn(
                "Reset to default",
                BtnKind::Secondary,
                BtnSize::Base,
                t,
            )
            .key("title-policy-reset")
            .on_press(|state: &mut RuneShellState| {
                submit_title_policy(state, &TitlePolicyChoice::Reset);
            }),
        );
    }
    Some(choices)
}

fn submit_title_policy(state: &mut RuneShellState, choice: &TitlePolicyChoice) {
    let event = state.with_workspace(|ws| choose_luau_title_policy(ws, choice));
    state.pending_workspace_events.extend(event);
}

pub(crate) fn plugins_screen(
    s: &RuneShellState,
    layout: ShellLayout,
    t: &Theme,
) -> El {
    let p = Palette::HEIKO;
    let mut rows = col().w_full().min_w(0.0).gap(sp(2.0));

    let roles = s.with_workspace(plugin_roles);
    let title_policy = title_policy_card(s, t);
    if !roles.is_empty() || title_policy.is_some() {
        rows = rows.child(pieces::sub_heading("Roles", t));
        for role in roles {
            let mut choices = role_card(&role.slot, t);
            for candidate in role.candidates {
                let slot = role.slot.clone();
                choices = choices.child(role_choice(
                    format!("role:{slot}:{candidate}"),
                    &candidate,
                    candidate == role.preferred,
                    t,
                    {
                        let candidate = candidate.clone();
                        move |state| {
                            let now = heiko_ui_state::class_a::now_nanos();
                            state.update_workspace(|ws| {
                                let event = choose_plugin_role(
                                    ws, &slot, &candidate, now,
                                );
                                ((), event.into_iter().collect())
                            });
                        }
                    },
                ));
            }
            rows = rows.child(choices);
        }
    }

    rows = rows.children(title_policy);

    rows = rows.children(crate::shell::release_controls::panel(s, t));

    let has_rust = s.plugins.iter().any(|plugin| !plugin.is_luau);
    let has_luau = s.plugins.iter().any(|plugin| plugin.is_luau);

    if has_rust && has_luau {
        rows = rows.child(pieces::sub_heading("Built-in", t));
        for plugin in s.plugins.iter().filter(|plugin| !plugin.is_luau) {
            rows = rows.child(plugin_card(plugin, &p, t));
        }
        rows = rows.child(
            row()
                .w_full()
                .mt(sp(2.0))
                .child(pieces::sub_heading("Luau plugins", t)),
        );
        for plugin in s.plugins.iter().filter(|plugin| plugin.is_luau) {
            rows = rows.child(plugin_card(plugin, &p, t));
        }
    } else {
        for plugin in &s.plugins {
            rows = rows.child(plugin_card(plugin, &p, t));
        }
    }

    page_shell(layout, "Plugins", rows, t)
}

fn add_local_folder(s: &RuneShellState, project: ProjectId, t: &Theme) -> El {
    let pending = matches!(
        s.local_repo_add,
        LocalRepoAdd::Choosing | LocalRepoAdd::Adding(_)
    );
    pieces::btn_with(
        None,
        "Add local folder",
        None,
        BtnKind::Secondary,
        BtnSize::Base,
        pending,
        t,
    )
    .key("add-local-folder")
    .on_press_tx(move |state: &mut RuneShellState, tx| {
        if matches!(
            state.local_repo_add,
            LocalRepoAdd::Choosing | LocalRepoAdd::Adding(_)
        ) {
            return;
        }
        state.local_repo_add = LocalRepoAdd::Choosing;
        let project = project.clone();
        tx.open_folder(
            FileDialogOptions {
                title: "Choose a Git or Jujutsu repository".to_owned(),
                ..Default::default()
            },
            move |state: &mut RuneShellState, answer, _| {
                state.local_repo_add = match answer {
                    Ok(Some(folder)) => {
                        if state.with_workspace(|ws| {
                            ws.synced.catalog.is_listed_project(&project)
                        }) {
                            let request = uuid::Uuid::new_v4().to_string();
                            state.pending_workspace_events.push(
                                WorkspaceEvent::AddLocalRepo {
                                    request: request.clone(),
                                    folder,
                                    project,
                                },
                            );
                            LocalRepoAdd::Adding(request)
                        } else {
                            LocalRepoAdd::Finished(Err(
                                "The destination project is no longer listed."
                                    .into(),
                            ))
                        }
                    }
                    Ok(None) => LocalRepoAdd::Idle,
                    Err(error) => {
                        LocalRepoAdd::Finished(Err(error.to_string()))
                    }
                };
            },
        );
    })
}

pub(crate) fn repository_add_actions(
    s: &RuneShellState,
    layout: ShellLayout,
    t: &Theme,
) -> El {
    let add_btn =
        pieces::btn("Add a repository", BtnKind::Secondary, BtnSize::Base, t)
            .key("add-repository")
            .on_press(|state: &mut RuneShellState| {
                let steps = plugin_setup_meta(state);
                state.update_workspace(|ws| ((), ws.pick_repos(&steps)));
            });
    let mut actions = row().w_full().justify_end().gap(sp(2.0));
    if s.local_repo_folders_available
        && !layout.is_phone()
        && let Some(project) = &s.selected_project
    {
        actions = actions.child(add_local_folder(
            s,
            ProjectId::from(project.as_str()),
            t,
        ));
        let (message, color) = match &s.local_repo_add {
            LocalRepoAdd::Idle | LocalRepoAdd::Choosing => (
                "Add an existing Git or Jujutsu checkout in place. A Git folder gets a colocated .jj directory.".to_owned(),
                t.muted,
            ),
            LocalRepoAdd::Adding(_) => ("Adding local repository…".to_owned(), t.muted),
            LocalRepoAdd::Finished(Ok(name)) => (format!("Added {name}"), t.green),
            LocalRepoAdd::Finished(Err(error)) => (format!("Could not add local folder: {error}"), t.red),
        };
        col()
            .w_full()
            .min_w(0.0)
            .gap(sp(2.0))
            .child(actions.child(add_btn))
            .child(
                text(message)
                    .key("local-repo-status")
                    .font(text_style(Type::CAPTION))
                    .color(color)
                    .wrap(),
            )
    } else {
        actions.child(add_btn)
    }
}

pub(crate) fn repositories_screen(
    s: &RuneShellState,
    layout: ShellLayout,
    t: &Theme,
) -> El {
    let mut rows = col()
        .w_full()
        .min_w(0.0)
        .gap(sp(2.5))
        .child(repository_add_actions(s, layout, t));
    for repo in &s.repositories {
        let id = repo.id.clone();
        let expanded = s.repo_row_menu.as_ref() == Some(&id);
        let status_text = match repo.changed_files {
            0 => "Clean".to_owned(),
            1 => "1 change".to_owned(),
            n => format!("{n} changes"),
        };

        let mut card = col()
            .key(format!("repo-card-{}", repo.id.0))
            .w_full()
            .min_w(0.0)
            .radius(radius::CARD)
            .fill(t.card)
            .border(size::LINE, t.border)
            .child(
                row()
                    .key(format!("repo-{}", repo.name))
                    .role("button")
                    .label(repo.name.clone())
                    .focusable(true)
                    .w_full()
                    .min_w(0.0)
                    .min_h(size::SETTING_ROW)
                    .px(sp(3.5))
                    .py(sp(2.5))
                    .center_y()
                    .justify_between()
                    .gap(sp(2.0))
                    .cursor(Cursor::Pointer)
                    .on_press(move |state: &mut RuneShellState| {
                        if state.repo_row_menu.as_ref() == Some(&id) {
                            state.repo_row_menu = None;
                        } else {
                            state.repo_row_menu = Some(id.clone());
                        }
                    })
                    .child(
                        col()
                            .grow(1.0)
                            .min_w(0.0)
                            .gap(sp(0.5))
                            .child(
                                text(&repo.name)
                                    .font(text_style(Type::PATH))
                                    .color(t.text)
                                    .truncate(),
                            )
                            .child(
                                text(status_text)
                                    .font(text_style(Type::CAPTION))
                                    .color(t.muted)
                                    .truncate(),
                            ),
                    )
                    .child(pieces::mono_pill(&repo.branch, t)),
            );

        if expanded {
            let update_repo = repo.name.clone();
            let remove_repo = repo.name.clone();

            let mut actions = row()
                .w_full()
                .min_w(0.0)
                .flex_wrap()
                .center_y()
                .gap(sp(2.0))
                .child(
                    pieces::btn(
                        "Update",
                        BtnKind::Secondary,
                        BtnSize::Small,
                        t,
                    )
                    .key(format!("repo-update-{}", repo.name))
                    .on_press(
                        move |state: &mut RuneShellState| {
                            state.pending_workspace_events.push(
                                WorkspaceEvent::UpdateRepo {
                                    repo: update_repo.clone(),
                                    scope: None,
                                },
                            );
                        },
                    ),
                );

            let owner = {
                s.with_workspace(|ws| {
                    ws.synced
                        .catalog
                        .listed()
                        .find(|entry| entry.id == repo.id)
                        .map(|entry| entry.project.0.clone())
                })
            };
            if let Some(owner) = owner {
                for project in
                    s.projects.iter().filter(|project| project.id != owner)
                {
                    let move_repo = repo.name.clone();
                    let project_id = project.id.clone();
                    actions = actions.child(
                        pieces::btn(
                            format!("Move to {}", project.name),
                            BtnKind::Secondary,
                            BtnSize::Small,
                            t,
                        )
                        .key(format!("repo-move-{}-{}", repo.name, project.id))
                        .on_press(
                            move |state: &mut RuneShellState| {
                                state.pending_workspace_events.push(
                                    WorkspaceEvent::MoveRepo {
                                        repo: move_repo.clone(),
                                        scope: None,
                                        project: project_id.clone().into(),
                                    },
                                );
                            },
                        ),
                    );
                }
            }

            actions = actions.child(
                pieces::btn("Remove", BtnKind::Danger, BtnSize::Small, t)
                    .key(format!("repo-remove-{}", repo.name))
                    .on_press(move |state: &mut RuneShellState| {
                        state.pending_workspace_events.push(
                            WorkspaceEvent::RemoveRepo {
                                repo: remove_repo.clone(),
                                scope: None,
                            },
                        );
                    }),
            );

            card = card.child(
                col()
                    .w_full()
                    .min_w(0.0)
                    .px(sp(3.5))
                    .py(sp(2.5))
                    .gap(sp(2.0))
                    .border_sides([size::LINE, 0.0, 0.0, 0.0], t.hairline)
                    .child(
                        text(format!("Branch: {}", repo.branch))
                            .font(text_style(Type::CAPTION))
                            .color(t.dim)
                            .truncate(),
                    )
                    .child(actions),
            );
        }

        rows = rows.child(card);
    }

    page_shell(layout, "Repositories", rows, t).key("repositories-scroll")
}
