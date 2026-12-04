//! The plugins built in (ADR 0029), in ADR 0075's look: a list beside
//! the page, rows grouped by what each plugin is for under quiet
//! labels, the roles first and the agents last; and a page for the one
//! selected, its title over tabs for its settings, what it did and how
//! it works. On a phone the list and the page are two steps. The
//! person's own plugins have their own page (ADR 0036), which the list
//! links to.

use gpui::{AnyElement, Context, SharedString, div, prelude::*};
use heiko_ui_plugin::{CatalogEntry, Group, Note, Seam, StoreReach};

use crate::{
    catalog::PluginInfo,
    route::Route,
    theme::{Design as _, Theme, Type, size, sp},
    ui::{self, BtnKind, BtnSize, State},
    workspace::Workspace,
};

/// The pane's tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Settings,
    Work,
    About,
}

impl Tab {
    const ALL: [Self; 3] = [Self::Settings, Self::Work, Self::About];

    fn label(self) -> &'static str {
        match self {
            Self::Settings => "Settings",
            Self::Work => "What it did",
            Self::About => "How it works",
        }
    }
}

/// What the Plugins screen shows: the plugin selected (and its entry,
/// for one that lists its own), the pane's tab, and the scope its
/// settings show, a repository or everywhere.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Selection {
    pub plugin: Option<String>,
    pub entry: Option<String>,
    pub tab: Tab,
    pub scope: Option<String>,
}

/// A row of the list: a plugin, or one of its entries.
struct Row<'a> {
    plugin: &'a PluginInfo,
    entry: Option<&'a CatalogEntry>,
}

impl Row<'_> {
    fn name(&self) -> &str {
        self.entry.map_or(&self.plugin.name, |entry| &entry.name)
    }

    fn description(&self) -> &str {
        self.entry
            .map_or(&self.plugin.description, |entry| &entry.description)
    }

    fn group(&self) -> Group {
        self.entry.map_or(self.plugin.group, |entry| entry.group)
    }

    fn note(&self) -> Option<&Note> {
        self.entry
            .map_or(self.plugin.note.as_ref(), |entry| entry.note.as_ref())
    }

    fn seams(&self) -> &[Seam] {
        self.entry
            .map_or(&self.plugin.reach.seams, |entry| &entry.seams)
    }

    fn is(&self, selection: &Selection) -> bool {
        selection.plugin.as_deref() == Some(self.plugin.name.as_str())
            && selection.entry.as_deref() == self.entry.map(|e| e.name.as_str())
    }
}

/// Every row, in the catalog's order: each plugin built in, then its
/// entries. The person's own plugins have a page of their own.
fn rows(ws: &Workspace) -> Vec<Row<'_>> {
    ws.catalog
        .built_in()
        .flat_map(|plugin| {
            std::iter::once(Row {
                plugin,
                entry: None,
            })
            .chain(plugin.entries.iter().map(move |entry| Row {
                plugin,
                entry: Some(entry),
            }))
        })
        .collect()
}

impl Workspace {
    /// Selects `plugin` (and its `entry`) on the Plugins screen.
    pub fn pick_plugin(
        &mut self,
        plugin: &str,
        entry: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let screen = &mut self.plugins_screen;
        screen.plugin = Some(plugin.to_owned());
        screen.entry = entry.map(str::to_owned);
        cx.notify();
    }

    /// Back to the list, on a phone.
    pub fn unpick_plugin(&mut self, cx: &mut Context<Self>) {
        self.plugins_screen.plugin = None;
        self.plugins_screen.entry = None;
        cx.notify();
    }

    pub fn set_plugin_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.plugins_screen.tab = tab;
        cx.notify();
    }

    /// Shows the settings everywhere (`None`), or a repository's.
    pub fn set_plugin_scope(
        &mut self,
        scope: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.plugins_screen.scope = scope;
        cx.notify();
    }

    /// Opens `plugin`'s settings in the inspector, or closes them.
    pub fn toggle_inspector_plugin(
        &mut self,
        plugin: &str,
        cx: &mut Context<Self>,
    ) {
        self.inspector_plugin = match &self.inspector_plugin {
            Some(open) if open == plugin => None,
            _ => Some(plugin.to_owned()),
        };
        cx.notify();
    }

    /// The plugin and entry the screen shows: the one picked, else the
    /// first (on a computer; a phone starts on the list).
    fn shown_selection(&self) -> Option<(String, Option<String>)> {
        let screen = &self.plugins_screen;
        if let Some(plugin) = &screen.plugin
            && rows(self).iter().any(|row| row.is(screen))
        {
            return Some((plugin.clone(), screen.entry.clone()));
        }
        if self.compact() {
            return None;
        }
        // The first row the list shows.
        let rows = rows(self);
        Group::ALL.into_iter().find_map(|group| {
            rows.iter().find(|row| row.group() == group).map(|row| {
                (
                    row.plugin.name.clone(),
                    row.entry.map(|entry| entry.name.clone()),
                )
            })
        })
    }
}

pub fn render(
    ws: &Workspace,
    compact: bool,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let shown = ws.shown_selection();
    let selection = Selection {
        plugin: shown.as_ref().map(|(plugin, _)| plugin.clone()),
        entry: shown.and_then(|(_, entry)| entry),
        ..ws.plugins_screen.clone()
    };
    if compact {
        return if selection.plugin.is_some() {
            ui::screen("plugins", true, pane(ws, &selection, true, t, cx))
                .into_any_element()
        } else {
            div()
                .id("plugins")
                .flex_1()
                .min_h(size::NONE)
                .overflow_y_scroll()
                .child(
                    div()
                        .px(sp(2.))
                        .py(sp(2.))
                        .child(list(ws, &selection, t, cx)),
                )
                .into_any_element()
        };
    }
    div()
        .flex_1()
        .min_h(size::NONE)
        .flex()
        .child(
            div()
                .id("plugins-list")
                .w(size::PROPS)
                .flex_shrink_0()
                .overflow_y_scroll()
                .px(sp(3.))
                .pb(sp(4.))
                .border_r_1()
                .border_color(t.border)
                .child(list(ws, &selection, t, cx)),
        )
        .child(
            div()
                .id("plugins-pane")
                .flex_1()
                .min_w(size::NONE)
                .overflow_y_scroll()
                .child(
                    ui::page_column().child(pane(ws, &selection, false, t, cx)),
                ),
        )
        .into_any_element()
}

/// The list: how many plugins are built in and the way to the person's
/// own, the roles, each group's rows, then the agents.
fn list(
    ws: &Workspace,
    selection: &Selection,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let rows = rows(ws);
    let roles = roles(ws, t, cx);
    // The person's own plugins are on a page of their own.
    let yours = ws.yours_route(None).map(|route| {
        div()
            .id("plugins-yours-link")
            .ml_auto()
            .child(ui::btn("Your own", BtnKind::Ghost, BtnSize::Small, t))
            .on_click(
                cx.listener(move |ws, _, _, cx| ws.navigate(route.clone(), cx)),
            )
    });
    let groups = Group::ALL.into_iter().filter_map(|group| {
        let rows: Vec<AnyElement> = rows
            .iter()
            .filter(|row| row.group() == group)
            .map(|row| list_row(row, row.is(selection), t, cx))
            .collect();
        (!rows.is_empty()).then(|| {
            div()
                .flex()
                .flex_col()
                .child(ui::side_section(group.label(), t))
                .children(rows)
        })
    });
    div()
        .flex()
        .flex_col()
        .child(
            div()
                .flex()
                .items_center()
                .gap(sp(2.))
                .min_h(size::TOP_BAR)
                .px(sp(2.))
                .child(ui::sub_heading("Built in", t))
                .child(ui::badge(
                    ws.catalog.built_in().count().to_string(),
                    false,
                    t,
                ))
                .children(yours),
        )
        // Choices first: who fills a slot several plugins can.
        .children(roles)
        .children(groups)
        // What plugins make that runs work in: the agents, each with
        // its conversation.
        .children(
            Some(ui::chrome::agents(ws, t, cx))
                .filter(|rows| !rows.is_empty())
                .map(|rows| {
                    div()
                        .debug_selector(|| "plugins-kinds".to_owned())
                        .flex()
                        .flex_col()
                        .children(rows)
                }),
        )
        .into_any_element()
}

/// The slots several plugins can fill (ADR 0045): each with those
/// plugins in the slot's order, the one that fills it checked. Picking
/// another is the person's choice, kept in the UI state, so phones show
/// it and it outlives a restart.
fn roles(
    ws: &Workspace,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Option<AnyElement> {
    let contested: Vec<_> = ws
        .catalog
        .slots
        .iter()
        .filter(|slot| slot.candidates.len() > 1)
        .collect();
    if contested.is_empty() {
        return None;
    }
    let slots = contested.into_iter().map(|slot| {
        let filler = ws.slot_filler(&slot.name).map(str::to_owned);
        let rows = slot.candidates.iter().map(|plugin| {
            let on = filler.as_deref() == Some(plugin.as_str());
            let id = format!("slot:{}:{plugin}", slot.name);
            let (name, picked) = (slot.name.clone(), plugin.clone());
            div()
                .id(SharedString::from(id.clone()))
                .debug_selector(move || id.clone())
                .child(ui::side_row(
                    Some(ui::checkbox(on, false, t).into_any_element()),
                    plugin.clone(),
                    None,
                    false,
                    t,
                ))
                .on_click(cx.listener(move |ws, _, _, cx| {
                    ws.pick_slot(&name, &picked, cx)
                }))
        });
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .px(sp(2.))
                    .py(sp(1.))
                    .typeset(Type::NUM)
                    .text_color(t.dim)
                    .child(slot.name.clone()),
            )
            .children(rows)
    });
    Some(
        div()
            .flex()
            .flex_col()
            .child(ui::side_section("Roles", t))
            .children(slots)
            .into_any_element(),
    )
}

/// A row of the list: the name, and its note at the end. The selected
/// one is on the card's fill.
fn list_row(
    row: &Row<'_>,
    selected: bool,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let name = row.name().to_owned();
    let plugin = row.plugin.name.clone();
    let entry = row.entry.map(|entry| entry.name.clone());
    div()
        .id(SharedString::from(format!("plugin-row-{plugin}-{name}")))
        .when(row.entry.is_some(), |row| row.pl(sp(4.)))
        .child(ui::side_row(
            None,
            name.clone(),
            row.note().map(|note| {
                ui::row_meta(note.text.clone(), t)
                    .text_color(t.tone(note.tone))
                    .into_any_element()
            }),
            selected,
            t,
        ))
        .on_click(cx.listener(move |ws, _, _, cx| {
            ws.pick_plugin(&plugin, entry.as_deref(), cx)
        }))
        .into_any_element()
}

/// The pane: the row's head, its tabs, and the tab shown.
fn pane(
    ws: &Workspace,
    selection: &Selection,
    compact: bool,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let rows = rows(ws);
    let Some(row) = rows.iter().find(|row| row.is(selection)) else {
        return ui::empty("No plugin selected.", t).into_any_element();
    };
    let back = compact.then(|| {
        div()
            .id("plugins-back")
            .flex()
            .cursor_pointer()
            .child(ui::phone_back("Plugins", t))
            .on_click(cx.listener(|ws, _, _, cx| ws.unpick_plugin(cx)))
    });
    // The name as the page's title, with its note beside it, and what
    // it is for under it.
    let head = div()
        .flex()
        .flex_col()
        .gap(sp(2.5))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(sp(3.))
                .child(ui::page_title(row.name().to_owned(), compact, t))
                .children(row.note().map(|note| {
                    ui::pill(note.text.clone(), t).text_color(t.tone(note.tone))
                })),
        )
        .child(ui::description(row.description().to_owned(), t));
    // The tabs it has: settings when it draws them, its work when it
    // keeps a page; the one picked, else the first.
    let has = |tab: Tab| match tab {
        Tab::Settings => row.plugin.settings,
        Tab::Work => row.plugin.page.is_some(),
        Tab::About => true,
    };
    let shown = if has(selection.tab) {
        selection.tab
    } else {
        Tab::ALL
            .into_iter()
            .find(|tab| has(*tab))
            .unwrap_or(Tab::About)
    };
    let tabs = ui::run_tabs(
        Tab::ALL
            .into_iter()
            .filter(|tab| has(*tab))
            .map(|tab| {
                div()
                    .id(SharedString::from(format!(
                        "plugin-tab-{}",
                        tab.label()
                    )))
                    .child(ui::tab_with(
                        None,
                        tab.label(),
                        None,
                        tab == shown,
                        compact,
                        t,
                    ))
                    .on_click(cx.listener(move |ws, _, _, cx| {
                        ws.set_plugin_tab(tab, cx)
                    }))
                    .into_any_element()
            })
            .collect(),
        t,
    );
    let body = match shown {
        Tab::Settings => settings(ws, row, selection, t, cx),
        Tab::Work => work(ws, row, t, cx),
        Tab::About => about(row, t),
    };
    div()
        .flex()
        .flex_col()
        .gap(sp(5.))
        .children(back)
        .child(head)
        .child(tabs)
        .child(body)
        .into_any_element()
}

/// The settings tab: the scope switch, the plugin's pane for that
/// scope, and what the scope means.
fn settings(
    ws: &Workspace,
    row: &Row<'_>,
    selection: &Selection,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let plugin = row.plugin.name.clone();
    if !row.plugin.settings {
        return ui::empty(format!("{} has nothing to set.", row.name()), t)
            .into_any_element();
    }
    // A project no longer listed shows everywhere.
    let scope = selection.scope.clone().filter(|project| {
        ws.catalog
            .is_listed_project(&heiko_ui_plugin::ProjectId::from(&**project))
    });
    let drawn = ws.plugin_settings_pane(
        &plugin,
        scope.as_deref(),
        row.entry.map(|entry| entry.name.as_str()),
        cx,
    );
    div()
        .flex()
        .flex_col()
        .gap(sp(4.))
        .child(scope_switch(
            ws,
            &plugin,
            scope.as_deref(),
            t,
            cx,
            |ws, scope, cx| ws.set_plugin_scope(scope, cx),
        ))
        .children(drawn)
        .child(scope_line(ws, &plugin, scope.as_deref(), t, cx))
        .into_any_element()
}

/// "Applies to", then everywhere and each project as segments, the one
/// shown raised; a project with its own copy of `plugin`'s settings
/// carries a dot. A scope is a project's id; its segment says the
/// project's name.
pub fn scope_switch(
    ws: &Workspace,
    plugin: &str,
    scope: Option<&str>,
    t: &Theme,
    cx: &mut Context<Workspace>,
    pick: impl Fn(&mut Workspace, Option<String>, &mut Context<Workspace>)
    + Clone
    + 'static,
) -> AnyElement {
    let options = std::iter::once((None, "Everywhere".to_owned())).chain(
        ws.catalog
            .listed_projects()
            .map(|project| (Some(project.id.0.clone()), project.name.clone())),
    );
    ui::setting_row(
        "Applies to",
        ui::seg_control(
            options.map(|(option, label)| {
                let on = option.as_deref() == scope;
                let own = option.as_deref().is_some_and(|project| {
                    ws.catalog.has_own_settings(project, plugin)
                });
                let pick = pick.clone();
                div()
                    .id(SharedString::from(format!("scope-{label}")))
                    .child(
                        ui::segment(label, on, t)
                            .gap(sp(1.5))
                            .when(own, |segment| {
                                segment.child(ui::attention_dot(t))
                            }),
                    )
                    .on_click(cx.listener(move |ws, _, _, cx| {
                        pick(ws, option.clone(), cx)
                    }))
            }),
            t,
        ),
        t,
    )
    .into_any_element()
}

/// Under the settings: the way back to the value everywhere for a
/// project with its own copy, and when a change applies.
pub fn scope_line(
    ws: &Workspace,
    plugin: &str,
    scope: Option<&str>,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let own = scope
        .filter(|repo| ws.catalog.has_own_settings(repo, plugin))
        .map(|repo| {
            let (plugin, repo) = (plugin.to_owned(), repo.to_owned());
            let name = ws
                .catalog
                .project_name(&heiko_ui_plugin::ProjectId::from(&*repo))
                .to_owned();
            div()
                .flex()
                .items_baseline()
                .gap(sp(2.))
                .child(format!("{name} keeps its own copy"))
                .child(
                    div()
                        .id("drop-own-settings")
                        .child(ui::btn(
                            "Use the value everywhere",
                            BtnKind::Ghost,
                            BtnSize::Small,
                            t,
                        ))
                        .on_click(cx.listener(move |ws, _, _, cx| {
                            let plugin = crate::plugins::intern(&plugin);
                            ws.plugin_handle(plugin).drop_settings(&repo);
                            ws.drain_plugin_requests(cx);
                        })),
                )
        });
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(sp(2.))
        .typeset(Type::CAPTION)
        .text_color(t.dim)
        .children(own)
        .child(div().ml_auto().child("From each chat's next message"))
        .into_any_element()
}

/// What it did: the plugin's page, drawn in the pane.
fn work(
    ws: &Workspace,
    row: &Row<'_>,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let Some(Route::Plugin {
        plugin,
        page,
        mut params,
    }) = ws.plugin_route(row.plugin)
    else {
        let text = if row.plugin.page.is_some() {
            "Open a project to see what it did there."
        } else {
            "It keeps no page of what it did."
        };
        return ui::empty(text, t).into_any_element();
    };
    if let Some(entry) = row.entry {
        params.insert(heiko_ui_plugin::ENTRY.to_owned(), entry.name.clone());
    }
    ws.plugin_page(&plugin, &page, &params, cx)
        .unwrap_or_else(|| {
            ui::empty("Nothing to show yet.", t).into_any_element()
        })
}

/// How it works: where it steps into a run, and what it reaches, as
/// properties.
fn about(row: &Row<'_>, t: &Theme) -> AnyElement {
    let seams = row.seams();
    let pills = |names: Vec<String>| {
        div()
            .flex()
            .flex_wrap()
            .gap(sp(1.5))
            .py(sp(1.5))
            .children(names.into_iter().map(|name| ui::small_pill(name, t)))
    };
    let steps = if seams.is_empty() {
        div()
            .flex()
            .items_center()
            .gap(sp(2.))
            .text_color(t.dim)
            .child(ui::status_icon(State::Idle, t))
            .child("Only in the interface")
    } else {
        pills(
            seams
                .iter()
                .map(|seam| seam_label(*seam).to_owned())
                .collect(),
        )
    };
    let mut groups = vec![
        ui::prop_group(
            Some("Where it steps in".into()),
            vec![steps.into_any_element()],
            t,
        )
        .into_any_element(),
    ];
    groups.extend(reach(row, t));
    div()
        .flex()
        .flex_col()
        .gap(sp(5.5))
        .children(groups)
        .into_any_element()
}

/// What the plugin declares it reaches beyond its seams, when it
/// declares any (`Declaration`): the slots it fills, the services it
/// provides and uses, the tools it calls, the store beyond its own
/// records, the network, secrets, and paths outside repositories.
fn reach(row: &Row<'_>, t: &Theme) -> Option<AnyElement> {
    if row.entry.is_some() {
        return None;
    }
    let reach = &row.plugin.reach;
    let store = if reach.store == StoreReach::Read {
        vec!["every run's records".to_owned()]
    } else {
        Vec::new()
    };
    let groups: Vec<(&str, &[String])> = vec![
        ("Slots it fills", &reach.fills),
        ("Services it gives", &reach.provides),
        ("Services it uses", &reach.services),
        ("Tools it calls", &reach.tools),
        ("The store it reads", &store),
        ("Where it connects", &reach.network),
        ("Secrets it keeps", &reach.secrets),
        ("Reads outside repositories", &reach.reads),
    ];
    let groups: Vec<_> = groups
        .into_iter()
        .filter(|(_, names)| !names.is_empty())
        .collect();
    if groups.is_empty() {
        return None;
    }
    Some(
        div()
            .id("plugin-reach")
            .debug_selector(|| "plugin-reach".to_owned())
            .flex()
            .flex_col()
            .gap(sp(2.))
            .child(ui::prop_group(
                Some("What it reaches".into()),
                groups
                    .into_iter()
                    .map(|(heading, names)| {
                        div()
                            .flex()
                            .items_start()
                            .gap(sp(3.))
                            .py(sp(1.))
                            .border_b_1()
                            .border_color(t.border)
                            .child(
                                div()
                                    .w(size::PROPS_MAX * 0.6)
                                    .flex_shrink_0()
                                    .py(sp(1.5))
                                    .text_color(t.dim)
                                    .child(heading),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .flex_1()
                                    .min_w(size::NONE)
                                    .gap(sp(1.5))
                                    .py(sp(1.))
                                    .children(names.iter().map(|name| {
                                        ui::small_pill(name.clone(), t)
                                    })),
                            )
                            .into_any_element()
                    })
                    .collect(),
                t,
            ))
            .child(div().typeset(Type::CAPTION).text_color(t.dim).child(
                "What the plugin declares. heiko calls only its seams, gives \
                 it only its services and takes only its slots; the rest \
                 is a statement, not a limit, for a plugin built into it.",
            ))
            .into_any_element(),
    )
}

fn seam_label(seam: Seam) -> &'static str {
    match seam {
        Seam::Start => "as a run starts",
        Seam::Tools => "tools it adds",
        Seam::StartIdle => "compacting an idle run",
        Seam::BeforeRequest => "before each request",
        Seam::BeforeTool => "before each call",
        Seam::AfterTool => "after each call",
        Seam::OnEvent => "every run event",
        Seam::Rewrite => "rewrites the context",
        Seam::Rewritten => "after a rewrite",
        Seam::BeforeStop => "before a run stops",
        Seam::Finish => "as a run ends",
    }
}
