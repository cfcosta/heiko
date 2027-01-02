//! Rune element rendering, virtual scroll wrapping, and failure recovery UI.

use std::{
    cell::RefCell,
    rc::Rc,
    sync::{Arc, Mutex},
};

use heiko_ui_client::{
    activation::Source,
    bridge::search as search_contract,
    plan::{NodeKey, VirtualList, VirtualViewport},
};
use heiko_ui_data::theme::{Palette, radius, size};
use heiko_ui_kit_rune::{
    pieces::{self, BtnKind, BtnSize},
    theme::sp,
};
use heiko_ui_state::{route::Route, setup::SetupStep};
use heiko_ui_tree_rune::client::{Draw, control_id};
use rune::{El, col, row, text};

use super::{
    Live,
    native_slots,
    overlays,
    ui_state::{
        self,
        run::{TRANSCRIPT_LIST_KEY, TranscriptPosition},
    },
    ui_state_usize,
};
use crate::{
    RuneShellState,
    shell::{ContentFrame, frame, root::ActiveRoot, search},
};

/// How wide a page of the setup or the pairing grows in a wide window.
const SETUP_PAGE: f32 = 640.;
/// The page that connects a model lists dozens of providers.
const CONNECT_PAGE: f32 = 1104.;

/// A page without a sidebar: the brand on the window's ground and the page
/// on the same panel that holds every other one.
fn alone(page: El, width: f32, frame: &ContentFrame<'_>) -> El {
    let theme = frame.theme;
    let page = page.max_w(width).key("luau-setup-page");
    if frame.layout.is_phone() {
        return page.px(sp(3.)).pt(sp(6.)).pb(sp(2.));
    }
    let corners = [radius::LARGE; 4];
    col()
        .w_full()
        .h_full()
        .fill(theme.panel)
        .px(sp(2.))
        .pb(sp(2.))
        .child(
            row()
                .w_full()
                .h(size::TAB_STRIP)
                .shrink_by(0.)
                .center_y()
                .px(sp(2.))
                .child(crate::shell::sidebar_brand(
                    frame.titlebar_inset,
                    theme,
                )),
        )
        .child(
            col()
                .w_full()
                .h(0.)
                .grow(1.)
                .items_center()
                .fill(theme.bg)
                .pt(sp(10.))
                .pb(sp(4.))
                .corners(corners)
                .clip_corners(corners)
                .child(page),
        )
}

impl Live {
    fn wrap_virtual_scroll(
        &self,
        key: &NodeKey,
        list: &VirtualList,
        view: El,
    ) -> El {
        if key.0 == TRANSCRIPT_LIST_KEY {
            let position = self
                .input
                .as_ref()
                .map(|input| input.transcript_position)
                .unwrap_or_default();
            let follow_tail = position == TranscriptPosition::Tail;
            let y = match position {
                TranscriptPosition::Tail => list.count,
                TranscriptPosition::Reading { first } => first,
            } as f32
                * f32::from(list.row_height);
            let scroller = format!("client-list-{}", key.0);
            return view
                .scroll(rune::ScrollSpec {
                    stick_bottom: follow_tail,
                })
                .on_mount(move |_: &mut RuneShellState, tx| {
                    if y > 0. {
                        tx.scroll_to_instant(scroller.clone(), 0., y);
                    }
                });
        }
        let Some(navigation) = self.navigation.get(key.0.as_str()) else {
            return view;
        };
        let scroll = Arc::clone(&navigation.scroll);
        let first = ui_state_usize(
            self.input.as_ref(),
            navigation.state_key,
            "anchor_index",
        )
        .or_else(|| self.viewports.get(key).map(|vp| vp.start));
        let height = f32::from(list.row_height);
        let offset = *scroll.lock().expect("list scroll");
        let repository_list = key.0 == ui_state::setup_helpers::REPO_LIST;
        let conversation_list =
            key.0 == native_slots::widgets::CONVERSATION_LIST_KEY;
        let restore = first.map_or_else(
            || {
                if repository_list || conversation_list {
                    offset
                } else {
                    offset.rem_euclid(height)
                }
            },
            |first| first as f32 * height + offset.rem_euclid(height),
        );
        let scroller = format!("client-list-{}", key.0);
        view.on_mount(move |state: &mut RuneShellState, tx| {
            let requested = repository_list
                .then(|| state.repository_focus.take())
                .flatten()
                .and_then(|id| {
                    state.with_workspace(|ws| {
                        ws.synced
                            .catalog
                            .listed()
                            .position(|repo| repo.id == id)
                    })
                });
            let offset =
                requested.map_or(restore, |index| index as f32 * height);
            if offset > 0.0 {
                tx.scroll_to_instant(scroller.clone(), 0.0, offset);
            }
        })
        .on_scroll_offset(move |position| {
            *scroll.lock().expect("list scroll") = position.offset[1];
        })
    }

    pub(super) fn draw(
        &mut self,
        state: &RuneShellState,
        frame: ContentFrame<'_>,
        live: &Arc<Mutex<Self>>,
    ) -> El {
        let Some(current) = &self.rendered else {
            return self.draw_recovery(frame.theme, live);
        };
        let controller = Arc::clone(live);
        let viewport_owner = Arc::downgrade(live);
        let viewport_epoch = Arc::clone(&current.viewport_epoch);
        let live = Arc::downgrade(live);
        let modals = RefCell::new(Vec::new());
        let collect_modal = |modal| modals.borrow_mut().push(modal);
        let child_frame = frame.with_modal_mount(&collect_modal);
        let remember_sidebar_scroll =
            |key: &NodeKey, list: &VirtualList, view: El| {
                self.wrap_virtual_scroll(key, list, view)
            };
        let draw = Draw {
            palette: &Palette::HEIKO,
            registry: &self.registry,
            mount: current.mount,
            bindings: &current.frame.bindings,
            virtual_scroll: Some(&remember_sidebar_scroll),
            on_virtual_range: Some(Rc::new(
                move |key, range, anchor, revision| {
                    let Some(live) = viewport_owner.upgrade() else {
                        return false;
                    };
                    let mut live = live.lock().expect("client list viewport");
                    if live.rendered.as_ref().is_none_or(|frame| {
                        !Arc::ptr_eq(&frame.viewport_epoch, &viewport_epoch)
                    }) {
                        return false;
                    }
                    let mut viewport = VirtualViewport {
                        start: range.start,
                        end_exclusive: range.end,
                        anchor: anchor.cloned(),
                        revision: revision.to_owned(),
                    };
                    if viewport.anchor.is_none()
                        && let Some(previous) = live.viewports.get(key)
                        && previous.revision != revision
                    {
                        viewport.anchor.clone_from(&previous.anchor);
                        viewport.revision.clone_from(&previous.revision);
                    }
                    if live.viewports.get(key) == Some(&viewport) {
                        return false;
                    }
                    live.viewports.insert(key.clone(), viewport);
                    live.viewport_changed = true;
                    true
                },
            )),
            preserve_focus: None,
            is_open: None,
            on_press: Rc::new(move |state: &mut RuneShellState, handle, tx| {
                if let Some(live) = live.upgrade() {
                    let mut live = live.lock().expect("client root");
                    if state.overlay.is_search() {
                        live.activate_search(
                            state,
                            handle,
                            Source::Pointer,
                            tx,
                        );
                    } else {
                        live.press_with_tx(state, handle, tx);
                    }
                }
            }),
            child: &|token| {
                if current.frame.body == Some(token) {
                    return None;
                }
                let mount = *current.frame.children.get(&token)?;
                let _placement = current.children.get(&mount)?;
                if let Some(slot) = self.mounts.native.slot_of(mount) {
                    return self.draw_native_slot(
                        slot,
                        state,
                        &frame,
                        &child_frame,
                    );
                }
                self.mounts.draw_dynamic_mount(
                    mount,
                    self.input.as_ref(),
                    state,
                    &frame,
                    &child_frame,
                    self.installation,
                )
            },
            compact: frame.layout.is_phone(),
            width: frame.viewport.0,
        };
        let input = |_key: &NodeKey, _label: &str| None;
        let hint = |handle| self.shortcut_for(handle);
        let drawn = (|| {
            let base =
                draw.render_with_shortcuts(&current.frame.plan, &input, &hint)?;
            let mut rendered_overlays = Vec::new();
            for (id, overlay, opened_from) in
                current.overlays.visible(&current.frame)
            {
                let anchor = self
                    .registry
                    .control_key(current.mount, opened_from)
                    .map(|key| control_id(&key))
                    .ok_or("missing client overlay anchor")?;
                let contents =
                    draw.render_with_shortcuts(&overlay.plan, &input, &hint)?;
                let id = id.clone();
                let mount = current.mount;
                let dismiss = Arc::downgrade(&controller);
                let panel = overlays::surface(
                    &id,
                    overlay,
                    &anchor,
                    frame::CLIENT_OVERLAY_BOUNDARY,
                    contents.view,
                    frame.theme,
                    frame.client_overlay_viewport,
                )
                .modal_tx(
                    true,
                    move |state: &mut RuneShellState, tx| {
                        if let Some(live) = dismiss.upgrade()
                            && live
                                .lock()
                                .expect("client overlay")
                                .dismiss(state, mount, &id)
                        {
                            tx.instant();
                        }
                    },
                );
                rendered_overlays.push(panel);
            }
            let mut view = base.view.w_full().h_full();
            if self
                .input
                .as_ref()
                .is_some_and(|input| input.ui_state.is_alone())
            {
                let connects = state.with_workspace(|ws| {
                    ws.route() == &Route::Setup(SetupStep::Connect)
                });
                let width = if connects { CONNECT_PAGE } else { SETUP_PAGE };
                view = alone(view, width, &frame);
            }
            let view = view.key("luau-window-root");
            let search = current
                .frame
                .search
                .as_ref()
                .map(|palette| {
                    let active = palette
                        .selected
                        .as_ref()
                        .and_then(|id| self.search_control(id))
                        .and_then(|control| {
                            self.registry.control_key(current.mount, control)
                        })
                        .map(|key| control_id(&key));
                    let input = |key: &NodeKey, label: &str| {
                        (key.0 == search_contract::QUERY_FIELD).then(|| {
                            search::input(
                                state,
                                &controller,
                                current.mount,
                                label,
                                active.clone(),
                            )
                        })
                    };
                    let header = draw.render_with_shortcuts(
                        &palette.header,
                        &input,
                        &|_| None,
                    )?;
                    let results = draw.render_with_shortcuts(
                        &palette.results,
                        &input,
                        &|_| None,
                    )?;
                    Ok::<_, String>(search::dialog(
                        header.view,
                        results.view,
                        active,
                        &controller,
                        current.mount,
                        frame.client_overlay_viewport,
                        frame.theme,
                    ))
                })
                .transpose()?;
            Ok::<_, String>((view, rendered_overlays, search))
        })();
        match drawn {
            Ok((view, overlays, search)) => {
                for overlay in overlays {
                    (frame.mount_client_overlay)(overlay);
                }
                if let Some(search) = search {
                    (frame.mount_search)(search);
                }
                for modal in modals.into_inner() {
                    (frame.mount_modal)(modal);
                }
                view
            }
            Err(_) => {
                self.overlays.clear();
                self.expire_frame();
                self.failure = Some(self.root.validation_summary());
                self.draw_recovery(frame.theme, &controller)
            }
        }
    }

    fn draw_recovery(
        &self,
        theme: &heiko_ui_kit_rune::theme::Theme,
        live: &Arc<Mutex<Self>>,
    ) -> El {
        let retry = Arc::downgrade(live);
        let recover = retry.clone();
        let generation = self.installation;
        let is_selected = move |state: &RuneShellState| {
            matches!(&state.window_root, ActiveRoot::Installed { installation, .. }
                if *installation == generation)
        };
        let is_default_root =
            self.root.identity().package.as_str() == "heiko-default-root";
        let controls = row().gap(sp(2.0)).child(
            pieces::btn(
                "Retry layout",
                BtnKind::Primary,
                BtnSize::Medium,
                theme,
            )
            .key("client-root-retry")
            .on_press(move |state: &mut RuneShellState| {
                if is_selected(state)
                    && let Some(live) = retry.upgrade()
                {
                    let mut live = live.lock().expect("client root");
                    if live.failure.is_some() {
                        live.input = None;
                    }
                }
            }),
        );
        let controls = if is_default_root {
            controls.child(
                pieces::btn(
                    "Go to Issues",
                    BtnKind::Secondary,
                    BtnSize::Medium,
                    theme,
                )
                .key("client-root-home")
                .on_press(move |state: &mut RuneShellState| {
                    if is_selected(state)
                        && let Some(live) = recover.upgrade()
                    {
                        state.local_plugin_ui.clear();
                        state.apply(crate::ShellAction::Navigate(
                            heiko_ui_state::route::Route::board(),
                        ));
                        let mut live = live.lock().expect("client root");
                        live.input = None;
                        live.failure = None;
                    }
                }),
            )
        } else {
            controls.child(
                pieces::btn(
                    "Reset client",
                    BtnKind::Secondary,
                    BtnSize::Medium,
                    theme,
                )
                .key("client-root-recover")
                .on_press(move |state: &mut RuneShellState| {
                    if is_selected(state)
                        && recover.upgrade().is_some_and(|live| {
                            live.lock().expect("client root").failure.is_some()
                        })
                    {
                        let _ = state.recover_bundled_root();
                    }
                }),
            )
        };
        col()
            .key("client-root-failure")
            .w_full()
            .px(sp(4.0))
            .py(sp(4.0))
            .gap(sp(3.0))
            .child(text("The window layout could not be rendered"))
            .child(text(
                self.failure
                    .clone()
                    .unwrap_or_else(|| self.root.validation_summary()),
            ))
            .child(controls)
    }
}
