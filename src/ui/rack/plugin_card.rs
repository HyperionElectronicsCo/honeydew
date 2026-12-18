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
    // Page zero is the designed front panel; remaining pages expose every parameter group.
    let pages = obct_ranges
        .as_ref()
        .map_or_else(|| count.div_ceil(per_page).max(1), |ranges| ranges.len() + 1);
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
                        if card.page == 0 {
                            s = format!("{s} · Front Panel · 1/{pages}");
                        } else if let Some((section, _, _)) = ranges.get(card.page - 1) {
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
    if let Some(ranges) = obct_ranges.as_deref() {
        paint_obct_rack_surface(ui, content, row, cx, card.page, ranges);
    }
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

/// Draw one OBCT dial and report its module parameter index when it changes.
#[allow(clippy::too_many_arguments)]
fn add_obct_knob(
    ui: &mut Ui,
    cx: &UiCtx,
    plugin: &crate::song::plugin::PluginRef,
    module: &mut ModuleInstance,
    channel_id: i32,
    ink: Color32,
    disabled: bool,
    control_rect: Rect,
    name: &str,
    label: &str,
    changed: &mut Vec<i32>,
    pressed: &mut Option<i32>,
) {
    let Some((index, param)) = plugin.params.iter().enumerate().find(|(_, p)| p.name == name) else {
        return;
    };
    let module_index = index + 1;
    let steps = match name {
        "Voice Mode" => Some(2),
        "Filter Routing" => Some(1),
        "Osc 1 Table" | "Osc 2 Table" | "Osc 3 Table" => Some(9),
        "Osc 1 Warp Mode" | "Osc 2 Warp Mode" | "Osc 3 Warp Mode" => Some(6),
        "Osc 1 Unison" | "Osc 2 Unison" | "Osc 3 Unison" => Some(4),
        "Osc 1 Route" | "Osc 2 Route" | "Osc 3 Route" => Some(2),
        "Filter 1 Type" | "Filter 2 Type" => Some(6),
        _ if name.starts_with("Mod ") && name.ends_with(" Source") => Some(21),
        _ if name.starts_with("Mod ") && name.ends_with(" Dest") => Some(25),
        _ => None,
    };
    let control = Control {
        label_font: FontSize::Pt10,
        disabled,
        steps,
        ..Control::new(
            ui.id().with(("obct-front", channel_id, module.instance_id, param.id)),
            control_rect,
            label,
            ink,
            param.default,
        )
    };
    let Some(value) = module.params.get_mut(module_index) else {
        return;
    };
    let display = |v: f32| {
        plugins::param_text(channel_id, module.instance_id, module_index, v)
            .unwrap_or_else(|| format!("{:.0}%", v * 100.0))
    };
    let response = widgets::knob(ui, cx, &control, value, display);
    if response.changed() {
        changed.push(module_index as i32);
    }
    if response.is_pointer_button_down_on() || response.changed() {
        *pressed = Some(module_index as i32);
    }
}

/// Honeydew-native OBCT editor, matching the plugin's 1200x620 front-panel layout.
/// Controls bind directly to the hosted plugin's normalized parameter array, so this
/// editor is shared by CLAP and VST3 and remains usable on Android.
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
    let panel = Rect::from_min_max(pos2(content.left(), row.bottom()), content.max);
    let scale = (panel.width() / 1200.0).min(panel.height() / 562.0).max(0.05);
    let ox = panel.left() + (panel.width() - 1200.0 * scale) * 0.5;
    let oy = panel.top() + (panel.height() - 562.0 * scale) * 0.5;
    let rect = |x: f32, y: f32, w: f32, h: f32| {
        Rect::from_min_size(
            pos2(ox + x * scale, oy + (y - 58.0) * scale),
            vec2(w * scale, h * scale),
        )
    };

    let painter = ui.painter();
    let bg = Color32::from_rgb(16, 18, 23);

    // Secondary pages expose all exported parameters, including those not drawn on the front panel.
    if card.page > 0 {
        painter.rect_filled(panel, 7.0 * scale, bg);
        let Some((section, first, end)) = ranges.get(card.page - 1).copied() else {
            return (Vec::new(), None);
        };
        painter.text(
            pos2(panel.left() + 18.0 * scale, panel.top() + 14.0 * scale),
            Align2::LEFT_TOP,
            OBCT_SECTIONS.get(section).copied().unwrap_or("OBCT PARAMETERS"),
            cx.m.font_id(FontSize::Pt10),
            Color32::from_rgb(232, 163, 61),
        );
        painter.line_segment(
            [
                pos2(panel.left() + 18.0 * scale, panel.top() + 34.0 * scale),
                pos2(panel.right() - 18.0 * scale, panel.top() + 34.0 * scale),
            ],
            eframe::egui::Stroke::new(scale, Color32::from_rgb(48, 53, 64)),
        );
        let unit = cx.m.u(4.5);
        let columns = ((panel.width() / unit).floor() as usize).max(1);
        let cell_w = panel.width() / columns as f32;
        let cell_h = unit.min((panel.height() - 42.0 * scale).max(1.0));
        let disabled = !matches!(plugins::state(channel_id, module.instance_id), Some(State::Live(_)));
        let mut changed = Vec::new();
        let mut pressed = None;
        for (slot, index) in (first..end).enumerate() {
            let Some(param) = plugin.params.get(index) else { continue; };
            let module_index = index + 1;
            let Some(value) = module.params.get_mut(module_index) else { continue; };
            let x = panel.left() + (slot % columns) as f32 * cell_w;
            let y = panel.top() + 42.0 * scale + (slot / columns) as f32 * cell_h;
            let steps = match param.name.as_str() {
                "Voice Mode" => Some(2),
                "Filter Routing" => Some(1),
                name if name.ends_with(" Table") => Some(9),
                name if name.ends_with(" Warp Mode") => Some(6),
                name if name.ends_with(" Unison") => Some(4),
                name if name.ends_with(" Route") => Some(2),
                name if name.ends_with(" Type") => Some(6),
                name if name.ends_with(" Source") => Some(21),
                name if name.ends_with(" Dest") => Some(25),
                _ => None,
            };
            let control = Control {
                label_font: FontSize::Pt8,
                disabled,
                steps,
                ..Control::new(
                    ui.id().with(("obct-parameter-page", channel_id, module.instance_id, param.id)),
                    Rect::from_min_size(pos2(x, y), vec2(cell_w, cell_h)).shrink(2.0 * scale),
                    &param.name,
                    ink,
                    param.default,
                )
            };
            let display = |v: f32| {
                plugins::param_text(channel_id, module.instance_id, module_index, v)
                    .unwrap_or_else(|| format!("{:.0}%", v * 100.0))
            };
            let response = widgets::knob(ui, cx, &control, value, display);
            if response.changed() { changed.push(module_index as i32); }
            if response.is_pointer_button_down_on() || response.changed() {
                pressed = Some(module_index as i32);
            }
        }
        return (changed, pressed);
    }
    let card_bg = Color32::from_rgb(28, 31, 39);
    let border = Color32::from_rgb(48, 53, 64);
    let accent = Color32::from_rgb(232, 163, 61);
    let primary = Color32::from_rgb(226, 229, 236);
    let muted = Color32::from_rgb(128, 135, 150);
    painter.rect_filled(panel, 0.0, bg);
    painter.rect_filled(rect(0.0, 0.0, 1200.0, 58.0), 0.0, Color32::from_rgb(24, 27, 34));
    painter.rect_filled(rect(0.0, 58.0, 1200.0, 2.0), 0.0, accent);
    painter.rect_filled(rect(24.0, 20.0, 6.0, 22.0), 0.0, accent);
    painter.text(
        pos2(ox + 40.0 * scale, oy + 22.0 * scale),
        Align2::LEFT_TOP,
        "WAVETABLE SYNTHESIZER",
        cx.m.font_id(FontSize::Pt10),
        muted,
    );
    painter.text(
        pos2(ox + 1174.0 * scale, oy + 18.0 * scale),
        Align2::RIGHT_TOP,
        "INDIGENOUS ORCHESTRA'S - OBCT",
        cx.m.font_id(FontSize::Pt10),
        accent,
    );

    let draw_card = |x: f32, y: f32, w: f32, h: f32, title: &str| {
        let r = rect(x, y, w, h);
        painter.rect_filled(r, 7.0 * scale, border);
        painter.rect_filled(r.shrink(1.0 * scale), 6.0 * scale, card_bg);
        painter.text(
            pos2(r.left() + 14.0 * scale, r.top() + 10.0 * scale),
            Align2::LEFT_TOP,
            title,
            cx.m.font_id(FontSize::Pt10),
            accent,
        );
        painter.line_segment(
            [
                pos2(r.left() + 14.0 * scale, r.top() + 28.0 * scale),
                pos2(r.right() - 14.0 * scale, r.top() + 28.0 * scale),
            ],
            eframe::egui::Stroke::new(scale, border),
        );
    };

    // Exact card geometry from OBCT's own panel renderer.
    let margin = 18.0;
    let gutter = 14.0;
    let osc_w = (1200.0 - 2.0 * margin - 2.0 * gutter) / 3.0;
    for n in 1..=3 {
        let x = margin + (n as f32 - 1.0) * (osc_w + gutter);
        draw_card(x, 74.0, osc_w, 232.0, &format!("OSCILLATOR {n}"));
    }
    let filter_w = 392.0;
    for n in 1..=2 {
        draw_card(margin + (n as f32 - 1.0) * (filter_w + gutter), 320.0, filter_w, 130.0, &format!("FILTER {n}"));
    }
    let env_w = 352.0;
    draw_card(margin + 2.0 * (filter_w + gutter), 320.0, env_w, 130.0, "ENV 1 - AMP");
    draw_card(margin, 464.0, env_w, 130.0, "ENV 2");
    draw_card(margin + env_w + gutter, 464.0, 440.0, 130.0, "MOD MATRIX");
    draw_card(margin + env_w + gutter + 440.0 + gutter, 464.0, 344.0, 130.0, "DELAY + REVERB");

    let disabled = !matches!(plugins::state(channel_id, module.instance_id), Some(State::Live(_)));
    let mut changed = Vec::new();
    let mut pressed = None;

    // A parameter name is the stable contract shared by the CLAP and VST3 adapters.
    // Stepped controls snap to the plugin's enumerated choices while remaining normalized
    // in the song, exactly like Honeydew's other hosted plugin parameters.
    let mut add_knob = |name: &str, label: &str, x: f32, y: f32, w: f32, h: f32| {
        let Some((index, param)) = plugin.params.iter().enumerate().find(|(_, p)| p.name == name) else {
            return;
        };
        let module_index = index + 1;
        let steps = match name {
            "Voice Mode" => Some(2),
            "Filter Routing" => Some(1),
            "Osc 1 Table" | "Osc 2 Table" | "Osc 3 Table" => Some(9),
            "Osc 1 Warp Mode" | "Osc 2 Warp Mode" | "Osc 3 Warp Mode" => Some(6),
            "Osc 1 Unison" | "Osc 2 Unison" | "Osc 3 Unison" => Some(4),
            "Osc 1 Route" | "Osc 2 Route" | "Osc 3 Route" => Some(2),
            "Filter 1 Type" | "Filter 2 Type" => Some(6),
            _ if name.starts_with("Mod ") && name.ends_with(" Source") => Some(21),
            _ if name.starts_with("Mod ") && name.ends_with(" Dest") => Some(25),
            _ => None,
        };
        let control = Control {
            label_font: FontSize::Pt10,
            disabled,
            steps,
            ..Control::new(
                ui.id().with(("obct-front", channel_id, module.instance_id, param.id)),
                rect(x, y, w, h),
                label,
                ink,
                param.default,
            )
        };
        let Some(value) = module.params.get_mut(module_index) else {
            return;
        };
        let display = |v: f32| {
            plugins::param_text(channel_id, module.instance_id, module_index, v)
                .unwrap_or_else(|| format!("{:.0}%", v * 100.0))
        };
        let response = widgets::knob(ui, cx, &control, value, display);
        if response.changed() {
            changed.push(module_index as i32);
        }
        if response.is_pointer_button_down_on() || response.changed() {
            pressed = Some(module_index as i32);
        }
    };

    // Three oscillator banks. The first row carries table/unison selectors, with
    // the six principal controls below in the same order as OBCT's native panel.
    for n in 1..=3 {
        let x = margin + (n as f32 - 1.0) * (osc_w + gutter);
        let col_w = (osc_w - 24.0) / 3.0;
        // Table, unison and warp mode are editable on the oscillator parameter page.
        painter.text(
            pos2(ox + (x + 14.0) * scale, oy + 54.0 * scale),
            Align2::LEFT_TOP,
            "TABLE  ·  UNISON  ·  WARP MODE",
            cx.m.font_id(FontSize::Pt8),
            muted,
        );
        for (k, (suffix, label)) in [
            ("Level", "LEVEL"),
            ("Pos", "POS"),
            ("Coarse", "COARSE"),
            ("Fine", "FINE"),
            ("Warp", "WARP"),
            ("Detune", "DETUNE"),
        ]
        .iter()
        .enumerate()
        {
            let cxp = x + 12.0 + col_w * (k % 3) as f32 + col_w * 0.5;
            let yp = 74.0 + 66.0 + (k / 3) as f32 * 80.0;
            add_knob(&format!("Osc {n} {suffix}"), label, cxp - 48.0, yp, 96.0, 78.0);
        }
    }

    // Two filters, including their type selectors and all four front-panel dials.
    for n in 1..=2 {
        let x = margin + (n as f32 - 1.0) * (filter_w + gutter);
        let col_w = (filter_w - 24.0) / 4.0;
        // Filter type is editable on the Filters parameter page; show its live choice here.
        if let Some(index) = plugin.params.iter().position(|p| p.name == format!("Filter {n} Type")) {
            let value = module.params.get(index + 1).copied().unwrap_or(0.0);
            let shown = plugins::param_text(channel_id, module.instance_id, index + 1, value)
                .unwrap_or_else(|| "TYPE".to_owned());
            painter.text(
                pos2(ox + (x + filter_w - 112.0) * scale, oy + 270.0 * scale),
                Align2::RIGHT_TOP,
                shown,
                cx.m.font_id(FontSize::Pt8),
                primary,
            );
        }
        for (k, (suffix, label)) in [
            ("Cutoff", "CUTOFF"),
            ("Resonance", "RES"),
            ("Drive", "DRIVE"),
            ("Keytrack", "KEY"),
        ]
        .iter()
        .enumerate()
        {
            add_knob(&format!("Filter {n} {suffix}"), label, x + 12.0 + k as f32 * col_w, 354.0, col_w, 82.0);
        }
    }

    // Amp and modulation envelopes.
    for n in 1..=2 {
        let x = if n == 1 { margin + 2.0 * (filter_w + gutter) } else { margin };
        let col_w = (env_w - 24.0) / 4.0;
        for (k, (suffix, label)) in [
            ("Attack", "A"),
            ("Decay", "D"),
            ("Sustain", "S"),
            ("Release", "R"),
        ]
        .iter()
        .enumerate()
        {
            add_knob(&format!("Env {n} {suffix}"), label, x + 12.0 + k as f32 * col_w, 388.0 + (n as f32 - 1.0) * 144.0, col_w, 82.0);
        }
    }

    // Delay and reverb, matching the five dials in the native front panel.
    let fx_x = margin + env_w + gutter + 440.0 + gutter;
    let fx_w = (344.0 - 24.0) / 5.0;
    for (k, (name, label)) in [
        ("Delay Time", "TIME"),
        ("Delay Feedback", "FDBK"),
        ("Delay Mix", "DLY MIX"),
        ("Reverb Size", "SIZE"),
        ("Reverb Mix", "REV MIX"),
    ]
    .iter()
    .enumerate()
    {
        add_knob(name, label, fx_x + 12.0 + k as f32 * fx_w, 498.0, fx_w, 82.0);
    }

    // Modulation matrix: display each live route in the same panel region. The complete
    // source/destination/amount parameter set remains reachable through the parameter pages.
    let mod_x = margin + env_w + gutter;
    let mut line = 0;
    for slot in 1..=10 {
        let source = plugin.params.iter().position(|p| p.name == format!("Mod {slot} Source"));
        let destination = plugin.params.iter().position(|p| p.name == format!("Mod {slot} Dest"));
        let amount = plugin.params.iter().position(|p| p.name == format!("Mod {slot} Amount"));
        let (Some(s), Some(d), Some(a)) = (source, destination, amount) else { continue; };
        let sv = module.params.get(s + 1).copied().unwrap_or(0.0);
        let dv = module.params.get(d + 1).copied().unwrap_or(0.0);
        let av = module.params.get(a + 1).copied().unwrap_or(0.0);
        if sv <= 0.0001 || dv <= 0.0001 || av.abs() <= 0.0001 { continue; }
        let y = oy + (500.0 - 58.0 + line as f32 * 18.0) * scale;
        painter.text(
            pos2(ox + (mod_x + 14.0) * scale, y),
            Align2::LEFT_TOP,
            format!("ROUTE {slot}"),
            cx.m.font_id(FontSize::Pt8),
            primary,
        );
        painter.text(
            pos2(ox + (mod_x + 426.0) * scale, y),
            Align2::RIGHT_TOP,
            format!("{:.0}%", av * 100.0),
            cx.m.font_id(FontSize::Pt8),
            accent,
        );
        line += 1;
        if line == 5 { break; }
    }
    if line == 0 {
        painter.text(
            pos2(ox + (mod_x + 14.0) * scale, oy + 442.0 * scale),
            Align2::LEFT_TOP,
            "NO ASSIGNMENTS",
            cx.m.font_id(FontSize::Pt8),
            muted,
        );
    }

    (changed, pressed)
}
