//! Repositories and Plugins screens.

use std::collections::BTreeMap;

use heiko_ui_data::theme::Palette;
use heiko_ui_kit_rune::{
    pieces::{self, BtnKind, BtnSize},
    theme::{Theme, Type, color as kit_color, radius, size, sp, text_style},
};
use heiko_ui_state::{
    plugins::registry,
    route::Route,
    setup::SetupStep,
    workspace::WorkspaceEvent,
};
use rune::{Cursor, El, col, row, text};

use crate::{
    screens::page_shell,
    state::{PluginEntry, RuneShellState, ShellAction, ShellLayout},
};

fn plugin_card(
    plugin: &PluginEntry,
    workspace_backed: bool,
    p: &Palette,
    t: &Theme,
) -> El {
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

    let page = if !workspace_backed {
        None
    } else if plugin.is_luau {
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
    };
    if let Some(page) = page {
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

pub(crate) fn plugins_screen(
    s: &RuneShellState,
    layout: ShellLayout,
    t: &Theme,
) -> El {
    let p = Palette::HEIKO;
    let mut rows = col().w_full().min_w(0.0).gap(sp(2.0));

    let has_rust = s.plugins.iter().any(|plugin| !plugin.is_luau);
    let has_luau = s.plugins.iter().any(|plugin| plugin.is_luau);

    if has_rust && has_luau {
        rows = rows.child(pieces::sub_heading("Built-in", t));
        for plugin in s.plugins.iter().filter(|plugin| !plugin.is_luau) {
            rows = rows.child(plugin_card(plugin, s.workspace_backed, &p, t));
        }
        rows = rows.child(
            row()
                .w_full()
                .mt(sp(2.0))
                .child(pieces::sub_heading("Luau plugins", t)),
        );
        for plugin in s.plugins.iter().filter(|plugin| plugin.is_luau) {
            rows = rows.child(plugin_card(plugin, s.workspace_backed, &p, t));
        }
    } else {
        for plugin in &s.plugins {
            rows = rows.child(plugin_card(plugin, s.workspace_backed, &p, t));
        }
    }

    page_shell(layout, "Plugins", rows, t)
}

pub(crate) fn repositories_screen(
    s: &RuneShellState,
    layout: ShellLayout,
    t: &Theme,
) -> El {
    let mut rows = col().w_full().min_w(0.0).gap(sp(2.5));
    let add_btn =
        pieces::btn("Add a repository", BtnKind::Secondary, BtnSize::Base, t)
            .key("add-repository")
            .on_press(|state: &mut RuneShellState| {
                state.update_workspace(|ws| {
                    let events = ws.start_setup(SetupStep::Repos);
                    ((), events)
                });
            });
    rows = rows.child(row().w_full().justify_end().child(add_btn));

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
                                },
                            );
                        },
                    ),
                );

            let owner = if s.workspace_backed {
                s.with_workspace(|ws| {
                    ws.synced
                        .catalog
                        .listed()
                        .find(|entry| entry.id == repo.id)
                        .map(|entry| entry.project.0.clone())
                })
            } else {
                s.selected_project.clone()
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
