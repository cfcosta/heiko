//! Native Rune slot renderer for plugin-owned [`ClientSurface`] native slots.

use base64::Engine as _;
use heiko_ui_client::binding::MountId;
use heiko_ui_kit_rune::{
    diff::unified_diff,
    pieces::{self, BtnKind, BtnSize},
    theme::{
        Theme,
        Type,
        Weight,
        mono_style,
        radius,
        size,
        sp,
        text_style,
        text_style_weighted,
    },
};
use heiko_ui_plugin::client_surface::NativeSlot;
use rune::{El, Pixels, SurfaceFit, col, el, row, text};
use serde_json::Value;

use crate::{
    RuneShellState,
    shell::luau_root::{
        ContentFrame,
        client_surfaces::{
            CapturedClientSurfaces,
            ClientSurfaceMounts,
            try_dispatch,
        },
        native_slots::transcript_tools::{draw_mark_slot, draw_receipt_slot},
    },
};

const MAX_IMAGE_WIDTH: u32 = 8192;
const MAX_IMAGE_HEIGHT: u32 = 8192;
const MAX_IMAGE_ALLOC: u64 = 32 * 1024 * 1024;
const THUMBNAIL_W: u32 = 320;
const THUMBNAIL_H: u32 = 200;

pub(crate) fn draw_mount(
    state: &RuneShellState,
    mounts: &ClientSurfaceMounts,
    mount: MountId,
    captured: &CapturedClientSurfaces,
    frame: &ContentFrame<'_>,
    child_frame: &ContentFrame<'_>,
) -> Option<El> {
    let slot = mounts.mounted_slot(mount, captured)?;
    Some(draw_native_slot(state, slot, frame, child_frame))
}

fn draw_native_slot(
    state: &RuneShellState,
    slot: &NativeSlot,
    frame: &ContentFrame<'_>,
    child_frame: &ContentFrame<'_>,
) -> El {
    match slot {
        NativeSlot::Input(spec) => {
            crate::shell::luau_root::plugin_helpers::draw_plugin_input_box(
                state,
                frame.theme,
                spec,
                None,
            )
        }
        NativeSlot::BoundInput { surface, input } => {
            crate::shell::luau_root::plugin_helpers::draw_plugin_input_box(
                state,
                frame.theme,
                input,
                Some(surface),
            )
        }
        NativeSlot::Mark {
            call_id,
            tool,
            mark_text,
            kind,
        } => draw_mark_slot(call_id, tool, mark_text, *kind, child_frame.theme),
        NativeSlot::Receipt {
            call_id,
            text,
            has_body,
            expanded,
        } => draw_receipt_slot(
            call_id,
            text,
            *has_body,
            *expanded,
            child_frame.theme,
        ),
        NativeSlot::Diff {
            dom_key,
            label,
            path,
            unified,
            horizontal_scroll,
        } => diff_scroll_box(
            dom_key.clone(),
            label.clone(),
            *horizontal_scroll,
            unified,
            path,
            frame.theme,
        ),
        NativeSlot::ImageBase64 {
            artifact_id,
            title,
            base64,
            error,
        } => draw_image_slot(
            artifact_id,
            title,
            base64.as_deref(),
            error.as_deref(),
            frame.theme,
        ),
        NativeSlot::ReviewPrompt(prompt) => {
            let decision_btn =
                |label: &str, kind: BtnKind, key: &str, action: Value| {
                    pieces::btn(label, kind, BtnSize::Medium, frame.theme)
                        .key(key.to_owned())
                        .on_press(move |state: &mut RuneShellState| {
                            try_dispatch(state, &action);
                        })
                };
            let code = col()
                .key(prompt.body_key.clone())
                .w_full()
                .padding(sp(2.0))
                .fill(frame.theme.well)
                .radius(radius::CARD)
                .border(size::LINE, frame.theme.border)
                .gap(sp(1.0))
                .child(
                    text(prompt.file_label.clone())
                        .font(mono_style(12.0, Weight::SEMIBOLD))
                        .color(frame.theme.muted),
                )
                .child(
                    text(prompt.body.trim_end().to_owned())
                        .font(mono_style(13.0, Weight::NORMAL))
                        .color(frame.theme.text),
                );
            let buttons = row()
                .gap(sp(2.0))
                .child(decision_btn(
                    &prompt.approve_label,
                    BtnKind::Primary,
                    &prompt.approve_key,
                    prompt.approve_action.clone(),
                ))
                .child(decision_btn(
                    &prompt.decline_label,
                    BtnKind::Secondary,
                    &prompt.decline_key,
                    prompt.decline_action.clone(),
                ));
            col()
                .key(prompt.container_key.clone())
                .w_full()
                .padding(sp(3.0))
                .fill(frame.theme.card)
                .radius(radius::CARD)
                .border(size::LINE, frame.theme.border)
                .gap(sp(2.0))
                .child(
                    row()
                        .gap(sp(2.0))
                        .child(
                            text(prompt.title.clone())
                                .font(text_style_weighted(
                                    Type::BODY,
                                    Weight::SEMIBOLD,
                                ))
                                .color(frame.theme.text),
                        )
                        .child(
                            text(prompt.badge.clone())
                                .font(text_style(Type::CAPTION))
                                .color(frame.theme.muted),
                        ),
                )
                .child(code)
                .child(buttons)
        }
    }
}

fn diff_scroll_box(
    key: String,
    label: String,
    focusable: bool,
    diff_text: &str,
    path: &str,
    theme: &Theme,
) -> El {
    let mut box_el = col()
        .key(key)
        .role("region")
        .label(label)
        .w_full()
        .min_w(0.0)
        .max_h(sp(128.0))
        .scroll(Default::default());
    if focusable {
        box_el = box_el.focusable(true).selection_group(true);
    }
    box_el.child(unified_diff(diff_text, Some(path), theme))
}

fn draw_image_slot(
    artifact_id: &str,
    title: &str,
    encoded: Option<&str>,
    error: Option<&str>,
    theme: &Theme,
) -> El {
    let key = format!("tool-artifact-image-{artifact_id}");
    if let Some((width, height, rgba)) = encoded.and_then(decode_image_preview)
    {
        let pixels = Pixels::from_rgba(width, height, rgba);
        el().key(key)
            .role("img")
            .label(format!("Image preview for {title}"))
            .w_full()
            .max_w(320.0)
            .h(160.0)
            .radius(radius::CONTROL)
            .pixels_fit(&pixels, SurfaceFit::Fit)
    } else {
        let caption = if error.is_some() {
            "Image preview unavailable"
        } else {
            "Preview image to view"
        };
        text(caption)
            .key(key)
            .font(text_style(Type::CAPTION))
            .color(theme.dim)
    }
}

fn decode_image_preview(encoded: &str) -> Option<(u32, u32, Vec<u8>)> {
    let raw = base64::engine::general_purpose::STANDARD
        .decode(encoded.trim())
        .ok()?;
    let mut reader = image::ImageReader::new(std::io::Cursor::new(&raw))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_WIDTH);
    limits.max_image_height = Some(MAX_IMAGE_HEIGHT);
    limits.max_alloc = Some(MAX_IMAGE_ALLOC);
    reader.limits(limits);
    let rgba = reader
        .decode()
        .ok()?
        .thumbnail(THUMBNAIL_W, THUMBNAIL_H)
        .into_rgba8();
    Some((rgba.width(), rgba.height(), rgba.into_raw()))
}
