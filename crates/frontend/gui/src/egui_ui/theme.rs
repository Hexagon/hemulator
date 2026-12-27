//! Colors of the window, and the icons.
//!
//! Every text has a contrast of at least 4.5:1 to what it can be on, and the edges of
//! controls 3:1 (WCAG 2.2, level AA). The tests check it.

use egui::{Color32, Context, CornerRadius, Margin, Stroke};
pub use egui_phosphor::regular as icons;

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// Behind the tabs in the middle
pub const BACKGROUND: Color32 = rgb(0x1C1F24);
/// Behind the bars and panels around the middle
pub const PANEL: Color32 = rgb(0x15181C);
/// Buttons, text fields, menus and dialogs
pub const RAISED: Color32 = rgb(0x262A31);
/// Between parts of the window. Too weak to be the only edge of a control.
pub const LINE: Color32 = rgb(0x343A43);
pub const BORDER: Color32 = rgb(0x7C8490);
pub const SELECTED: Color32 = rgb(0x22395F);
pub const STATUS: Color32 = rgb(0x1D5BD0);

pub const TEXT: Color32 = rgb(0xE2E5EA);
pub const STRONG: Color32 = rgb(0xFFFFFF);
pub const DIM: Color32 = rgb(0xA7AEB9);
pub const BLUE: Color32 = rgb(0x63AEFF);
pub const RED: Color32 = rgb(0xFF7A7D);
pub const AMBER: Color32 = rgb(0xFFC95C);
pub const GREEN: Color32 = rgb(0x53DBA5);
pub const VIOLET: Color32 = rgb(0xBBA2FF);
pub const ACCENT: Color32 = BLUE;

/// Give a window its colors and icons. Once is enough.
pub fn install(ctx: &Context) {
    let mut fonts = egui::FontDefinitions::default();
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
    ctx.set_fonts(fonts);
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|style| {
        let visuals = &mut style.visuals;
        visuals.panel_fill = BACKGROUND;
        visuals.window_fill = RAISED;
        visuals.window_stroke = Stroke::new(1.0, BORDER);
        visuals.extreme_bg_color = PANEL;
        visuals.faint_bg_color = RAISED;
        visuals.weak_text_color = Some(DIM);
        visuals.hyperlink_color = BLUE;
        visuals.warn_fg_color = AMBER;
        visuals.error_fg_color = RED;
        visuals.slider_trailing_fill = true;
        visuals.selection.bg_fill = SELECTED;
        visuals.selection.stroke = Stroke::new(1.0, STRONG);

        let widgets = &mut visuals.widgets;
        widgets.noninteractive.bg_fill = BACKGROUND;
        widgets.noninteractive.weak_bg_fill = BACKGROUND;
        for (widget, fill, edge, text) in [
            (&mut widgets.inactive, RAISED, BORDER, TEXT),
            (&mut widgets.hovered, SELECTED, ACCENT, STRONG),
            (&mut widgets.active, SELECTED, STRONG, STRONG),
            (&mut widgets.open, SELECTED, BORDER, STRONG),
        ] {
            widget.bg_fill = fill;
            widget.weak_bg_fill = fill;
            widget.bg_stroke = Stroke::new(1.0, edge);
            widget.fg_stroke.color = text;
            widget.expansion = 0.0;
        }
        widgets.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
        widgets.noninteractive.fg_stroke.color = TEXT;
    });
}

/// Look of the tabs in the middle and in the bottom panel, on `background`.
/// `margin` is around what is in them.
pub fn dock_style(ui: &egui::Ui, background: Color32, margin: i8) -> egui_dock::Style {
    let mut style = egui_dock::Style::from_egui(ui.style());
    style.tab_bar.bg_fill = PANEL;
    style.tab_bar.height = 30.0;
    style.tab_bar.hline_color = LINE;
    style.tab_bar.corner_radius = CornerRadius::ZERO;
    let tab = &mut style.tab;
    for (look, fill, text) in [
        (&mut tab.active, background, STRONG),
        (&mut tab.focused, background, STRONG),
        (&mut tab.active_with_kb_focus, background, STRONG),
        (&mut tab.focused_with_kb_focus, background, STRONG),
        (&mut tab.inactive, PANEL, DIM),
        (&mut tab.inactive_with_kb_focus, PANEL, STRONG),
        (&mut tab.hovered, SELECTED, STRONG),
    ] {
        look.bg_fill = fill;
        look.text_color = text;
        look.corner_radius = CornerRadius::ZERO;
        look.outline_color = LINE;
    }
    // Shows which of the tabs side by side is active
    tab.focused.outline_color = BLUE;
    tab.focused_with_kb_focus.outline_color = BLUE;
    tab.tab_body.bg_fill = background;
    tab.tab_body.stroke = Stroke::NONE;
    tab.tab_body.inner_margin = Margin::same(margin);
    style
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Contrast as WCAG 2.2 defines it
    fn contrast(a: Color32, b: Color32) -> f32 {
        let luminance = |color: Color32| {
            let [r, g, b, _] = egui::Rgba::from(color).to_array();
            0.2126 * r + 0.7152 * g + 0.0722 * b
        };
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn texts_can_be_read_everywhere() {
        let texts = [TEXT, STRONG, DIM, BLUE, RED, AMBER, GREEN, VIOLET];
        for background in [BACKGROUND, PANEL, RAISED, SELECTED] {
            for text in texts {
                let contrast = contrast(text, background);
                assert!(contrast >= 4.5, "{text:?} on {background:?}: {contrast}");
            }
        }
        assert!(contrast(STRONG, STATUS) >= 4.5);
    }

    #[test]
    fn edges_of_controls_are_seen() {
        for background in [BACKGROUND, PANEL, RAISED] {
            assert!(contrast(BORDER, background) >= 3.0);
        }
    }
}
