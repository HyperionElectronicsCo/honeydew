//! A plugin module's card content (`crate::plugins`): a status line (the format and vendor, the plugin's latency,
//! or why it is not running) and its params as controls, a page at a time (the header's pop-out button opens the
//! plugin's own window). The sliders are the generic editor where the plugin has no window of its own (or it failed),
//! and each is a bound control: the recent control for REC and the CTRL menu, its moves `SetParam`s.

use eframe::egui::{Align2, Color32, Rect, Ui, pos2, vec2};

use crate::metrics::FontSize;
use crate::plugins::{self, State};
use crate::song::ModuleInstance;
use crate::ui::UiCtx;
use crate::ui::widgets::{self, Control};

/// The status row and the page buttons, in U.
const ROW: f32 = 1.2;
/// One param slider, in U.
const SLIDER: f32 = 1.5;
/// The page buttons' width, in U.
const PAGE_W: f32 = 1.5;

/// Display names for the ten OBCT parameter groups, indexed by `obct_section`.
const OBCT_SECTIONS: [&str; 10] = [
    "Global",
    "Oscillator 1",
    "Oscillator 2",
    "Oscillator 3",
    "Mod Osc + Noise",
    "Filters",
    "Envelopes",
    "LFOs",
    "Modulation",
    "Effects",
];

/// A plugin card's own state: its page of params.
#[derive(Debug, Default)]
pub(super) struct PluginCard {
    page: usize,
}

/// Draws module `module`'s plugin card in `content` (the module is on the channel with id `channel_id`); `ink` is the
/// channel colour. Returns the params the user moved (module indices, ≥ 1) and the last one pressed.
pub(super) fn show(
    ui: &mut Ui,
    cx: &UiCtx,
    content: Rect,
    channel_id: i32,
    module: &mut ModuleInstance,
    card: &mut PluginCard,
    ink: Color32,
) -> (Vec<i32>, Option<i32>) {
    let (m, colors) = (cx.m, &cx.theme.colors);
    let u = m.u(1.0);
    let text = colors.text.to_color32();
    let id = ui
        .id()
        .with(("plugin card", channel_id, module.instance_id));
    let row = Rect::from_min_size(content.min, vec2(content.width(), ROW * u));
    let state = plugins::state(channel_id, module.instance_id);
    let live = match &state {
        Some(State::Live(info)) => Some(info.clone()),
        _ => None,
    };
    // The status line, left; the page buttons, right. The plugin's own editor window opens with the card header's
    // pop-out button.
    let mut right = row.right();
    // Keep an owned plugin handle so rendering can mutably access module parameters.
    let plugin = module.file.plugin.clone();
    let plugin_ref = plugin.as_deref();
    let obct_ranges = plugin_ref
        .filter(|p| {
            p.params.iter().any(|param| {
                param.name.starts_with("Osc 1")
                    || param.name.starts_with("Osc 2")
                    || param.name.starts_with("Osc 3")
            })
        })
        .map(|p| obct_page_ranges(p, content, u));
    let count = module.params.len().saturating_sub(1);
    let per_page = (((content.height() - ROW * u) / (SLIDER * u)).floor() as usize).max(1);
    let pages = obct_ranges
        .as_ref()
        .map_or_else(|| count.div_ceil(per_page).max(1), Vec::len);
    card.page = card.page.min(pages.saturating_sub(1));
    if pages > 1 {
        for (k, (label, step)) in [("<", -1isize), (">", 1)].into_iter().enumerate() {
            let left = right - (2 - k) as f32 * PAGE_W * u;
            let rect = Rect::from_min_size(pos2(left, row.top()), vec2(PAGE_W * u, ROW * u));
            let c = Control {
                label_font: FontSize::Pt10,
                ..Control::new(id.with(("page", k)), rect, label, ink, 0.0)
            };
            if widgets::text_button(ui, cx, &c).clicked() {
                card.page = (card.page as isize + step).rem_euclid(pages as isize) as usize;
            }
        }
        right -= 2.0 * PAGE_W * u;
    }
    let status = match (&state, plugin_ref) {
        (_, None) => "No plugin".to_owned(),
        (Some(State::Missing(why)), _) => why.clone(),
        (_, Some(p)) => match &live {
            Some(info) if info.stopped.is_some() => info.stopped.clone().unwrap_or_default(),
            Some(info) if info.editor_failed.is_some() => {
                info.editor_failed.clone().unwrap_or_default()
            }
            Some(info) => {
                let mut s = p.format_label().to_owned();
                if !p.vendor.is_empty() {
                    s = format!("{s} · {}", p.vendor);
                }
                if info.latency > 0 {
                    s = format!("{s} · latency {} samples", info.latency);
                }
                if pages > 1 {
                    if let Some(ranges) = &obct_ranges {
                        if let Some((section, _, _)) = ranges.get(card.page) {
                            s = format!(
                                "{s} · {} · {}/{}",
                                OBCT_SECTIONS[*section],
                                card.page + 1,
                                pages
                            );
                        }
                    } else {
                        s = format!("{s} · {}/{pages}", card.page + 1);
                    }
                }
                s
            }
            None => format!("{} · not running", p.format_label()),
        },
    };
    let status_rect = row.with_max_x(right).shrink2(vec2(0.2 * u, 0.0));
    let font = m.font_id(FontSize::Pt10);
    widgets::truncated(
        ui.painter(),
        status_rect,
        Align2::LEFT_CENTER,
        &status,
        font,
        text,
        5,
    );

    // OBCT CLAP and VST3 share a dedicated branded rack surface. Keep other plugins
    // on Honeydew's generic parameter editor.
    if let (Some(p), Some(ranges)) = (plugin_ref, obct_ranges.as_deref()) {
        paint_obct_rack_surface(ui, content, row, cx, card.page, ranges);
        return show_obct_panel(
            ui, cx, content, row, channel_id, module, card, ink, p, ranges,
        );
    }

    // The params of the generic plugin page.
    let (mut changed, mut pressed) = (Vec::new(), None);
    let names: Vec<(String, f32)> = plugin_ref
        .into_iter()
        .flat_map(|p| p.params.iter().map(|p| (p.name.clone(), p.default)))
        .collect();
    let first = card.page * per_page;
    for (k, index) in (first..count.min(first + per_page)).enumerate() {
        let param = index + 1;
        let top = row.bottom() + k as f32 * SLIDER * u;
        let rect =
            Rect::from_min_size(pos2(content.left(), top), vec2(content.width(), SLIDER * u))
                .shrink2(vec2(0.3 * u, 0.0));
        let (name, default) = names.get(index).cloned().unwrap_or_default();
        let c = Control {
            value_text: true,
            disabled: live.is_none(),
            ..Control::new(id.with(("param", param)), rect, &name, ink, default)
        };
        let (channel, instance) = (channel_id, module.instance_id);
        let display = |v: f32| {
            plugins::param_text(channel, instance, param, v)
                .unwrap_or_else(|| format!("{:.0}%", v * 100.0))
        };
        let Some(value) = module.params.get_mut(param) else {
            continue;
        };
        let response = widgets::h_slider(ui, cx, &c, value, display);
        if response.changed() {
            changed.push(param as i32);
        }
        if response.is_pointer_button_down_on() || response.changed() {
            pressed = Some(param as i32);
        }
    }
    (changed, pressed)
}

/// Draw the OBCT-specific rack skin behind its interactive parameter controls.
///
/// This is Honeydew's in-process editor surface (not a native plugin window): it
/// keeps the synth's charcoal/amber identity visible on Android and desktop while
/// the existing widgets continue to write normal hosted-plugin parameter changes.
fn paint_obct_rack_surface(
    ui: &Ui,
    content: Rect,
    row: Rect,
    cx: &UiCtx,
    page: usize,
    ranges: &[(usize, usize, usize)],
) {
    let painter = ui.painter();
    let scale = cx.m.u(1.0);
    let background = Color32::from_rgb(16, 18, 23);
    let header = Color32::from_rgb(24, 27, 34);
    let accent = Color32::from_rgb(232, 163, 61);
    let border = Color32::from_rgb(48, 53, 64);
    let text = Color32::from_rgb(226, 229, 236);
    let dim = Color32::from_rgb(128, 135, 150);

    painter.rect_filled(content, 8.0 * scale, background);
    painter.rect_filled(row, 8.0 * scale, header);
    painter.rect_filled(
        Rect::from_min_max(
            eframe::egui::pos2(content.left(), row.bottom() - 2.0 * scale),
            eframe::egui::pos2(content.right(), row.bottom()),
        ),
        0.0,
        accent,
    );
    painter.text(
        eframe::egui::pos2(content.left() + 0.8 * scale, row.center().y),
        Align2::LEFT_CENTER,
        "INDIGENOUS ORCHESTRA'S",
        cx.m.font_id(FontSize::Pt10),
        dim,
    );
    painter.text(
        eframe::egui::pos2(content.center().x, row.center().y),
        Align2::CENTER_CENTER,
        "OBCT",
        cx.m.font_id(FontSize::Pt14),
        accent,
    );
    if let Some((section, _, _)) = ranges.get(page) {
        painter.text(
            eframe::egui::pos2(content.right() - 0.8 * scale, row.center().y),
            Align2::RIGHT_CENTER,
            OBCT_SECTIONS[*section].to_uppercase(),
            cx.m.font_id(FontSize::Pt10),
            text,
        );
    }
    painter.rect_stroke(
        content,
        8.0 * scale,
        eframe::egui::Stroke::new(1.0 * scale, border),
        eframe::egui::StrokeKind::Inside,
    );
    painter.line_segment(
        [
            eframe::egui::pos2(content.left() + 0.5 * scale, row.bottom()),
            eframe::egui::pos2(content.right() - 0.5 * scale, row.bottom()),
        ],
        eframe::egui::Stroke::new(1.0 * scale, border),
    );
}
/// OBCT parameter sections are derived from the stable parameter names exported by both wrappers.
fn obct_section(name: &str) -> usize {
    if name.starts_with("Osc 1") {
        1
    } else if name.starts_with("Osc 2") {
        2
    } else if name.starts_with("Osc 3") {
        3
    } else if name.starts_with("ModOsc") || name.starts_with("Noise") {
        4
    } else if name.starts_with("Filter") {
        5
    } else if name.starts_with("Env") {
        6
    } else if name.starts_with("LFO") {
        7
    } else if name.starts_with("Mod ") {
        8
    } else if name.starts_with("Insert") || name.starts_with("Delay") || name.starts_with("Reverb")
    {
        9
    } else {
        0
    }
}

/// A page is (section, first parameter-list index, exclusive end).
fn obct_page_ranges(
    plugin: &crate::song::plugin::PluginRef,
    content: Rect,
    u: f32,
) -> Vec<(usize, usize, usize)> {
    let columns = ((content.width() / (4.5 * u)).floor() as usize).max(1);
    let rows = (((content.height() - ROW * u) / (4.5 * u)).floor() as usize).max(1);
    let capacity = columns.saturating_mul(rows).max(1);
    let mut pages = Vec::new();
    for section in 0..OBCT_SECTIONS.len() {
        let indices: Vec<usize> = plugin
            .params
            .iter()
            .enumerate()
            .filter_map(|(index, param)| (obct_section(&param.name) == section).then_some(index))
            .collect();
        for chunk in indices.chunks(capacity) {
            if let (Some(first), Some(last)) = (chunk.first(), chunk.last()) {
                pages.push((section, *first, *last + 1));
            }
        }
    }
    pages
}

/// The OBCT panel uses the same ring knobs and parameter bindings for CLAP and VST3.
#[allow(clippy::too_many_arguments)]
fn show_obct_panel(
    ui: &mut Ui,
    cx: &UiCtx,
    content: Rect,
    row: Rect,
    channel_id: i32,
    module: &mut ModuleInstance,
    card: &PluginCard,
    ink: Color32,
    plugin: &crate::song::plugin::PluginRef,
    ranges: &[(usize, usize, usize)],
) -> (Vec<i32>, Option<i32>) {
    let u = cx.m.u(1.0);
    let Some((section, _, _)) = ranges.get(card.page).copied() else {
        return (Vec::new(), None);
    };
    let columns = ((content.width() / (4.5 * u)).floor() as usize).max(1);
    let cell_w = content.width() / columns as f32;
    let cell_h = 4.5 * u;
    let disabled = !matches!(
        plugins::state(channel_id, module.instance_id),
        Some(State::Live(_))
    );
    let (mut changed, mut pressed) = (Vec::new(), None);
    for (index, param) in plugin.params.iter().enumerate() {
        if obct_section(&param.name) != section {
            continue;
        }
        let Some(range) = ranges.get(card.page) else {
            continue;
        };
        if index < range.1 || index >= range.2 {
            continue;
        }
        let local = index - range.1;
        let col = local % columns;
        let line = local / columns;
        let rect = Rect::from_min_size(
            pos2(
                content.left() + col as f32 * cell_w,
                row.bottom() + line as f32 * cell_h,
            ),
            vec2(cell_w, cell_h),
        )
        .shrink2(vec2(0.15 * u, 0.05 * u));
        let param_index = index + 1;
        let control = Control {
            label_font: FontSize::Pt10,
            disabled,
            ..Control::new(
                ui.id()
                    .with(("obct", channel_id, module.instance_id, param.id)),
                rect,
                &param.name,
                ink,
                param.default,
            )
        };
        let Some(value) = module.params.get_mut(param_index) else {
            continue;
        };
        let display = |v: f32| {
            plugins::param_text(channel_id, module.instance_id, param_index, v)
                .unwrap_or_else(|| format!("{:.0}%", v * 100.0))
        };
        let response = widgets::knob(ui, cx, &control, value, display);
        if response.changed() {
            changed.push(param_index as i32);
        }
        if response.is_pointer_button_down_on() || response.changed() {
            pressed = Some(param_index as i32);
        }
    }
    (changed, pressed)
}
