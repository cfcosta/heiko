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

fn plugin_card(plugin: &PluginEntry, p: &Palette, t: &Theme) -> El {
    let open_name = plugin.name.clone();
    let toggle_name = plugin.name.clone();
    let is_luau = plugin.is_luau;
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

    let open_area = col()
        .key(format!("plugin-{}", plugin.name))
        .role("button")
        .label(plugin.name.clone())
        .focusable(true)
        .grow(1.0)
        .min_w(0.0)
        .gap(sp(0.5))
        .cursor(Cursor::Pointer)
        .on_press(move |state: &mut RuneShellState| {
            if state.workspace_backed {
                if is_luau {
                    let mut params = BTreeMap::new();
                    params.insert(
                        heiko_ui_plugin::ENTRY.to_owned(),
                        open_name.clone(),
                    );
                    state.navigate_workspace(Route::Plugin {
                        plugin: "heiko-luau-plugins".to_owned(),
                        page: "luau-plugins".to_owned(),
                        params,
                    });
                    return;
                }
                if let Some(erased) = registry().get(&open_name)
                    && let Some(first_page) = erased.pages().first()
                {
                    state.navigate_workspace(Route::Plugin {
                        plugin: open_name.clone(),
                        page: first_page.name.to_owned(),
                        params: Default::default(),
                    });
                    return;
                }
            }
            state.apply(ShellAction::TogglePlugin(open_name.clone()));
        })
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

    let toggle_pill = row()
        .key(format!("plugin-toggle-{}", plugin.name))
        .role("button")
        .label(status_label)
        .focusable(true)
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
        .hover_fill(t.raised)
        .cursor(Cursor::Pointer)
        .on_press(move |state: &mut RuneShellState| {
            state.apply(ShellAction::TogglePlugin(toggle_name.clone()));
        })
        .child(
            text(status_label)
                .font(text_style(Type::COUNT))
                .color(if plugin.enabled { t.green } else { t.dim }),
        );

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
        .child(toggle_pill)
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
        let name = repo.name.clone();
        let expanded = s.repo_row_menu.as_deref() == Some(repo.name.as_str());
        let status_text = match repo.changed_files {
            0 => "Clean".to_owned(),
            1 => "1 change".to_owned(),
            n => format!("{n} changes"),
        };

        let mut card = col()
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
                        if state.repo_row_menu.as_deref() == Some(name.as_str())
                        {
                            state.repo_row_menu = None;
                        } else {
                            state.repo_row_menu = Some(name.clone());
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

            if s.projects.len() > 1 {
                let current_project = if s.workspace_backed {
                    s.with_workspace(|ws| {
                        ws.synced
                            .catalog
                            .listed()
                            .find(|r| r.name == repo.name)
                            .map(|r| r.project.0.clone())
                    })
                    .or_else(|| s.selected_project.clone())
                } else {
                    s.selected_project.clone()
                };

                if let Some(other) = s
                    .projects
                    .iter()
                    .find(|p| Some(p.id.as_str()) != current_project.as_deref())
                {
                    let move_repo = repo.name.clone();
                    let proj_id = other.id.clone();
                    actions = actions.child(
                        pieces::btn(
                            format!("Move to {}", other.name),
                            BtnKind::Secondary,
                            BtnSize::Small,
                            t,
                        )
                        .key(format!("repo-move-{}-{}", repo.name, other.id))
                        .on_press(
                            move |state: &mut RuneShellState| {
                                state.pending_workspace_events.push(
                                    WorkspaceEvent::MoveRepo {
                                        repo: move_repo.clone(),
                                        project: proj_id.clone().into(),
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

    page_shell(layout, "Repositories", rows, t)
}
