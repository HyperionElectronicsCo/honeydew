//! A plugin module's card content (\`crate::plugins\`): a status line (the format and vendor, the plugin's latency,
//! or why it is not running) and its params as controls, a page at a time (the header's pop-out button opens the
//! plugin's own window). The sliders are the generic editor where the plugin has no window of its own (or it failed),
//! and each is a bound control: the recent control for REC and the CTRL menu, its moves \`SetParam\`s.

use eframe::egui::{Align2, Color32, Rect, Ui, pos2, vec2};

use crate::metrics::FontSize;
use crate::plugins::{self, State};
use crate::song::ModuleInstance;
use crate::song::plugin::PluginParam;
use crate::ui::UiCtx;
use crate::ui::widgets::{self, Control};

/// The status row and the page buttons, in U.
const ROW: f32 = 1.2;
/// One param slider, in U.
const SLIDER: f32 = 1.5;
/// The page buttons' width, in U.
const PAGE_W: f32 = 1.5;

/// Display names for the ten OBCT parameter groups, indexed by \`obct_section\`.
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

/// Draws module \`module\`'s plugin card in \`content\` (the module is on the channel with id \`channel_id\`); \`ink\` is the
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
    let obct = plugin_ref
        .filter(|p| {
            p.params.iter().any(|param| {
                param.name.starts_with("Osc 1")
                    || param.name.starts_with("Osc 2")
                    || param.name.starts_with("Osc 3")
            })
        })
        .map(|p| {
            let (columns, rows) = obct_grid(content.width(), content.height() - ROW * u, u);
            obct_pages(&p.params, columns, rows)
        });
    // Painted first, so that the status line and the page buttons stay on top of it.
    if obct.is_some() {
        paint_obct_rack_surface(ui, content, row);
    }
    let count = module.params.len().saturating_sub(1);
    let per_page = (((content.height() - ROW * u) / (SLIDER * u)).floor() as usize).max(1);
    let pages = obct
        .as_ref()
        .map_or_else(|| count.div_ceil(per_page), Vec::len)
        .max(1);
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
                // An OBCT page names its section instead of the vendor, to fit the row.
                let section = obct.as_ref().and_then(|o| o.get(card.page));
                if section.is_none() && !p.vendor.is_empty() {
                    s = format!("{s} · {}", p.vendor);
                }
                if info.latency > 0 {
                    s = format!("{s} · latency {} samples", info.latency);
                }
                if let Some(page) = section {
                    s = format!("{s} · {}", OBCT_SECTIONS[page.section]);
                }
                if pages > 1 {
                    s = format!("{s} · {}/{pages}", card.page + 1);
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
        // The OBCT surface is dark in every theme.
        if obct.is_some() {
            Color32::from_rgb(226, 229, 236)
        } else {
            text
        },
        5,
    );

    // OBCT CLAP and VST3 share a dedicated branded rack surface. Keep other plugins
    // on Honeydew's generic parameter editor.
    if let (Some(p), Some(page)) = (plugin_ref, obct.as_ref().and_then(|o| o.get(card.page))) {
        return show_obct_panel(ui, cx, content, row, channel_id, module, ink, p, page);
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

/// Draw the OBCT-specific rack skin behind its controls: charcoal, with an amber rule under the status row.
/// Sizes are in points.
fn paint_obct_rack_surface(ui: &Ui, content: Rect, row: Rect) {
    let painter = ui.painter();
    painter.rect_filled(content, 4.0, Color32::from_rgb(16, 18, 23));
    painter.rect_filled(row, 4.0, Color32::from_rgb(24, 27, 34));
    painter.rect_filled(
        Rect::from_min_max(pos2(content.left(), row.bottom() - 2.0), row.right_bottom()),
        0.0,
        Color32::from_rgb(232, 163, 61),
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
    } else if name.starts_with("Mod ") && name != "Mod Wheel" {
        8
    } else if name.starts_with("Insert") || name.starts_with("Delay") || name.starts_with("Reverb")
    {
        9
    } else {
        0
    }
}

/// The smallest knob cell that keeps its label and value readable, in U.
const OBCT_CELL_W: f32 = 2.7;
const OBCT_CELL_H: f32 = 2.6;

/// How many knob columns and rows fit in \`width\` × \`height\` points, at least one of each.
fn obct_grid(width: f32, height: f32, u: f32) -> (usize, usize) {
    let fit = |space: f32, cell: f32| ((space / (cell * u)).floor() as usize).max(1);
    (fit(width, OBCT_CELL_W), fit(height, OBCT_CELL_H))
}

/// One page of OBCT knobs.
struct ObctPage {
    section: usize,
    columns: usize,
    /// Indices into the plugin's parameter list.
    params: Vec<usize>,
}

/// The pages, section by section from Oscillator 1, with Global last.
fn obct_pages(params: &[PluginParam], columns: usize, rows: usize) -> Vec<ObctPage> {
    let mut pages = Vec::new();
    for section in (1..OBCT_SECTIONS.len()).chain([0]) {
        // A modulation route is Source, Dest and Amount: keep each route on one row.
        let columns = if section == 8 && columns >= 3 {
            columns / 3 * 3
        } else {
            columns
        };
        let indices: Vec<usize> = (0..params.len())
            .filter(|&i| obct_section(&params[i].name) == section)
            .collect();
        pages.extend(indices.chunks(columns * rows).map(|chunk| ObctPage {
            section,
            columns,
            params: chunk.to_vec(),
        }));
    }
    pages
}

/// A knob's short caption, so that neighbours do not run into each other.
fn obct_label(name: &str) -> String {
    // The page title already names the oscillator.
    for n in 1..=3 {
        if let Some(rest) = name.strip_prefix(&format!("Osc {n} ")) {
            return rest.to_owned();
        }
    }
    for (long, short) in [
        ("Master Volume", "Volume"),
        ("Velocity Sens", "Vel Sens"),
        ("Sustain Pedal", "Pedal"),
        ("Delay Ping-Pong", "Ping-Pong"),
    ] {
        if name == long {
            return short.to_owned();
        }
    }
    let mut label = name.to_owned();
    for (long, short) in [
        ("ModOsc ", "Mod "),
        ("Filter 1 ", "F1 "),
        ("Filter 2 ", "F2 "),
        ("Env ", "E"),
        ("LFO ", "L"),
        ("Insert ", "FX"),
        ("Delay ", "Dly "),
        ("Reverb ", "Rev "),
        ("Mod 1", "1"),
        ("Mod 2", "2"),
        ("Mod 3", "3"),
        ("Mod 4", "4"),
        ("Mod 5", "5"),
        ("Mod 6", "6"),
        ("Mod 7", "7"),
        ("Mod 8", "8"),
        ("Mod 9", "9"),
        ("Resonance", "Res"),
        ("Feedback", "Fdbk"),
        ("Damping", "Damp"),
        ("Key Sync", "Sync"),
    ] {
        label = label.replace(long, short);
    }
    label
}

/// The number of choices of a stepped OBCT parameter, \`None\` for a continuous one (\`obct_params.h\`).
fn obct_steps(name: &str) -> Option<usize> {
    Some(match name {
        "Voice Mode" => 3,
        "Bend Range" => 25,
        "Sustain Pedal" | "Filter Routing" | "Delay Ping-Pong" => 2,
        "ModOsc Mode" => 6,
        "ModOsc Pitch" => 73,
        "Filter 1 Type" | "Filter 2 Type" => 7,
        "Insert 1 Type" | "Insert 2 Type" => 6,
        _ if name.ends_with(" Table") => 10,
        _ if name.ends_with(" Coarse") => 73,
        _ if name.ends_with(" Warp Mode") => 7,
        _ if name.ends_with(" Unison") => 5,
        _ if name.ends_with(" Route") => 3,
        _ if name.ends_with(" Shape") => 6,
        _ if name.ends_with(" Key Sync") => 2,
        _ if name.ends_with(" Source") => 21,
        _ if name.ends_with(" Dest") => 26,
        _ => return None,
    })
}

/// Honeydew's OBCT editor: one page of knobs in the card, shared by CLAP and VST3. Controls bind directly to the
/// hosted plugin's normalized parameter array.
#[allow(clippy::too_many_arguments)]
fn show_obct_panel(
    ui: &mut Ui,
    cx: &UiCtx,
    content: Rect,
    row: Rect,
    channel_id: i32,
    module: &mut ModuleInstance,
    ink: Color32,
    plugin: &crate::song::plugin::PluginRef,
    page: &ObctPage,
) -> (Vec<i32>, Option<i32>) {
    let panel = Rect::from_min_max(pos2(content.left(), row.bottom()), content.max);
    let (_, rows) = obct_grid(panel.width(), panel.height(), cx.m.u(1.0));
    let cell = vec2(
        panel.width() / page.columns as f32,
        panel.height() / rows as f32,
    );
    let instance = module.instance_id;
    let disabled = !matches!(plugins::state(channel_id, instance), Some(State::Live(_)));
    let (mut changed, mut pressed) = (Vec::new(), None);
    for (slot, &index) in page.params.iter().enumerate() {
        let Some(param) = plugin.params.get(index) else {
            continue;
        };
        let module_index = index + 1;
        let Some(value) = module.params.get_mut(module_index) else {
            continue;
        };
        let min = panel.min
            + vec2(
                (slot % page.columns) as f32 * cell.x,
                (slot / page.columns) as f32 * cell.y,
            );
        let label = obct_label(&param.name);
        let control = Control {
            label_font: FontSize::Pt8,
            disabled,
            steps: obct_steps(&param.name),
            ..Control::new(
                ui.id().with(("obct", channel_id, instance, param.id)),
                Rect::from_min_size(min, cell).shrink(0.1 * cx.m.u(1.0)),
                &label,
                ink,
                param.default,
            )
        };
        let display = |v: f32| {
            plugins::param_text(channel_id, instance, module_index, v)
                .unwrap_or_else(|| format!("{:.0}%", v * 100.0))
        };
        let response = widgets::knob(ui, cx, &control, value, display);
        if response.changed() {
            changed.push(module_index as i32);
        }
        if response.is_pointer_button_down_on() || response.changed() {
            pressed = Some(module_index as i32);
        }
    }
    (changed, pressed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(names: &[&str]) -> Vec<PluginParam> {
        names
            .iter()
            .enumerate()
            .map(|(i, name)| PluginParam {
                id: i as u32,
                name: (*name).to_owned(),
                default: 0.0,
            })
            .collect()
    }

    #[test]
    fn every_parameter_lands_on_one_page_that_fits_the_grid() {
        let params = params(&[
            "Master Volume",
            "Osc 1 Level",
            "Osc 1 Position",
            "Osc 1 Warp",
            "Mod 1 Source",
            "Mod 1 Dest",
            "Mod 1 Amount",
        ]);
        let pages = obct_pages(&params, 5, 2);
        assert!(pages.iter().all(|p| p.params.len() <= p.columns * 2));
        let mut seen: Vec<usize> = pages.iter().flat_map(|p| p.params.clone()).collect();
        seen.sort_unstable();
        assert_eq!(seen, (0..params.len()).collect::<Vec<_>>());
        assert_eq!(pages[0].section, 1);
    }

    #[test]
    fn a_card_too_small_for_one_cell_still_has_a_grid() {
        assert_eq!(obct_grid(1.0, 1.0, 40.0), (1, 1));
        assert_eq!(obct_grid(676.0, 223.0, 40.0), (6, 2));
    }

    #[test]
    fn captions_and_choice_counts() {
        assert_eq!(obct_label("Osc 2 Warp Mode"), "Warp Mode");
        assert_eq!(obct_label("Filter 1 Resonance"), "F1 Res");
        assert_eq!(obct_label("Mod 10 Amount"), "10 Amount");
        assert_eq!(obct_steps("Osc 1 Table"), Some(10));
        assert_eq!(obct_steps("Mod 3 Dest"), Some(26));
        assert_eq!(obct_steps("Osc 1 Level"), None);
        assert_eq!(obct_section("Mod Wheel"), 0);
    }
}