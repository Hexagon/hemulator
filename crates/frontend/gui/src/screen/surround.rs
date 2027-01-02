//! Frames around the picture, such as the case of a television. All are drawn with
//! simple shapes, and look like no product in particular.

use crate::settings::PictureFrame;
use egui::{pos2, vec2, Color32, CornerRadius, Painter, Pos2, Rect, Stroke, StrokeKind, Vec2};

/// Width of the frame on each side, in percent of the height of the picture
struct Margins {
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
}

impl Margins {
    const fn of(frame: PictureFrame) -> Self {
        let [left, top, right, bottom] = match frame {
            PictureFrame::None => [0.0; 4],
            PictureFrame::WoodTv => [9.0, 9.0, 27.0, 11.0],
            PictureFrame::Monitor => [10.0, 10.0, 10.0, 16.0],
            PictureFrame::Arcade => [12.0, 17.0, 12.0, 20.0],
            PictureFrame::Handheld => [36.0, 10.0, 36.0, 10.0],
        };
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    /// Width and height of both sides together, as a part of the height of the picture
    fn total(&self) -> Vec2 {
        vec2(self.left + self.right, self.top + self.bottom) / 100.0
    }
}

/// Largest picture with this aspect ratio that leaves room for the frame
pub fn fit(frame: PictureFrame, area: Vec2, aspect_ratio: f32) -> Vec2 {
    let total = Margins::of(frame).total();
    let height = (area.x / (aspect_ratio + total.x)).min(area.y / (1.0 + total.y));
    vec2(height * aspect_ratio, height)
}

/// Picture of any shape that fills the area together with the frame
pub fn stretch(frame: PictureFrame, area: Vec2) -> Vec2 {
    let total = Margins::of(frame).total();
    let height = area.y / (1.0 + total.y);
    // In a narrow window the sides may go out of it, but the picture stays.
    vec2((area.x - height * total.x).max(area.x * 0.3), height)
}

/// From the middle of the frame to the middle of the picture
pub fn offset(frame: PictureFrame, picture: Vec2) -> Vec2 {
    let m = Margins::of(frame);
    vec2(m.left - m.right, m.top - m.bottom) * picture.y / 200.0
}

/// Draw the frame. The picture comes on top of it.
pub fn paint(frame: PictureFrame, painter: &Painter, picture: Rect) {
    let m = Margins::of(frame);
    let pen = Pen {
        painter,
        unit: picture.height() / 100.0,
    };
    let case = Rect::from_min_max(
        picture.min - vec2(m.left, m.top) * pen.unit,
        picture.max + vec2(m.right, m.bottom) * pen.unit,
    );
    match frame {
        PictureFrame::None => {}
        PictureFrame::WoodTv => wood_tv(&pen, case, picture),
        PictureFrame::Monitor => monitor(&pen, case, picture),
        PictureFrame::Arcade => arcade(&pen, case, picture),
        PictureFrame::Handheld => handheld(&pen, case, picture),
    }
}

/// Draws with sizes in percent of the height of the picture
struct Pen<'a> {
    painter: &'a Painter,
    unit: f32,
}

impl Pen<'_> {
    fn block(&self, rect: Rect, radius: f32, color: Color32) {
        let radius = CornerRadius::same((radius * self.unit).clamp(0.0, 255.0) as u8);
        self.painter.rect_filled(rect, radius, color);
    }

    fn outline(&self, rect: Rect, radius: f32, width: f32, color: Color32) {
        let radius = CornerRadius::same((radius * self.unit).clamp(0.0, 255.0) as u8);
        let stroke = Stroke::new(width * self.unit, color);
        self.painter
            .rect_stroke(rect, radius, stroke, StrokeKind::Inside);
    }

    fn line(&self, from: Pos2, to: Pos2, width: f32, color: Color32) {
        let stroke = Stroke::new(width * self.unit, color);
        self.painter.line_segment([from, to], stroke);
    }

    fn disc(&self, center: Pos2, radius: f32, color: Color32) {
        self.painter
            .circle_filled(center, radius * self.unit, color);
    }

    /// A knob or a button, with light from above
    fn knob(&self, center: Pos2, radius: f32, color: Color32) {
        self.disc(
            center + vec2(0.0, 0.6) * self.unit,
            radius,
            shade(color, 0.4),
        );
        self.disc(center, radius, color);
        let light = center - vec2(0.25, 0.3) * radius * self.unit;
        self.disc(light, radius * 0.45, shade(color, 1.4));
    }

    /// The dark edge between the case and the glass
    fn glass_edge(&self, picture: Rect, width: f32, color: Color32) {
        let edge = picture.expand(width * self.unit);
        self.block(edge, 3.0, color);
        self.outline(edge, 3.0, 0.5, shade(color, 0.5));
    }
}

fn shade(color: Color32, factor: f32) -> Color32 {
    let part = |v: u8| (f32::from(v) * factor).min(255.0) as u8;
    Color32::from_rgb(part(color.r()), part(color.g()), part(color.b()))
}

fn wood_tv(pen: &Pen, case: Rect, picture: Rect) {
    const WOOD: Color32 = Color32::from_rgb(112, 68, 36);
    const METAL: Color32 = Color32::from_rgb(176, 170, 156);
    let u = pen.unit;
    pen.block(case, 4.0, WOOD);
    // The grain, not too even
    let mut y = case.top() + 2.5 * u;
    let mut i = 0_u32;
    while y < case.bottom() - 2.0 * u {
        let tone = [0.86, 1.1, 0.93, 0.8][i as usize % 4];
        let bend = ((i * 7 % 5) as f32 - 2.0) * 0.4 * u;
        let (left, right) = (case.left() + 1.5 * u, case.right() - 1.5 * u);
        pen.line(
            pos2(left, y),
            pos2(right, y + bend),
            0.35,
            shade(WOOD, tone),
        );
        y += (2.0 + (i * 3 % 4) as f32 * 0.6) * u;
        i += 1;
    }
    pen.outline(case, 4.0, 1.0, shade(WOOD, 0.55));
    pen.glass_edge(picture, 4.0, Color32::from_rgb(28, 26, 24));

    let panel = Rect::from_min_max(
        pos2(picture.right() + 7.0 * u, picture.top() - 2.0 * u),
        pos2(case.right() - 4.0 * u, picture.bottom() + 3.0 * u),
    );
    pen.block(panel, 1.5, Color32::from_rgb(44, 40, 36));
    pen.outline(panel, 1.5, 0.6, METAL);
    let x = panel.center().x;
    for y in [12.0, 30.0] {
        let center = pos2(x, panel.top() + y * u);
        pen.disc(center, 6.6, shade(METAL, 0.5));
        pen.knob(center, 5.2, METAL);
        pen.line(
            center - vec2(0.0, 4.8) * u,
            center - vec2(0.0, 1.5) * u,
            0.8,
            Color32::from_rgb(40, 36, 32),
        );
    }
    // The speaker
    let mut y = panel.top() + 46.0 * u;
    while y < panel.bottom() - 4.0 * u {
        let (left, right) = (panel.left() + 2.5 * u, panel.right() - 2.5 * u);
        pen.line(
            pos2(left, y),
            pos2(right, y),
            1.1,
            Color32::from_rgb(14, 12, 10),
        );
        y += 3.0 * u;
    }
}

fn monitor(pen: &Pen, case: Rect, picture: Rect) {
    const BEIGE: Color32 = Color32::from_rgb(207, 198, 174);
    let u = pen.unit;
    pen.block(case, 4.0, BEIGE);
    pen.outline(case, 4.0, 0.9, shade(BEIGE, 0.72));
    // The slope down to the glass
    pen.block(picture.expand(6.5 * u), 4.0, shade(BEIGE, 0.86));
    pen.glass_edge(picture, 3.2, Color32::from_rgb(34, 34, 32));
    let y = case.bottom() - 5.0 * u;
    let button = Rect::from_center_size(pos2(picture.right() - 5.0 * u, y), vec2(9.0, 4.6) * u);
    pen.block(button, 0.8, shade(BEIGE, 0.9));
    pen.outline(button, 0.8, 0.5, shade(BEIGE, 0.6));
    let lamp = pos2(button.left() - 4.0 * u, y);
    pen.disc(lamp, 1.5, Color32::from_rgb(28, 70, 30));
    pen.disc(lamp, 1.0, Color32::from_rgb(96, 240, 104));
    for i in 0..8 {
        let x = picture.left() + (3.0 + i as f32 * 2.2) * u;
        let (from, to) = (pos2(x, y - 2.0 * u), pos2(x, y + 2.0 * u));
        pen.line(from, to, 0.8, shade(BEIGE, 0.62));
    }
}

fn arcade(pen: &Pen, case: Rect, picture: Rect) {
    const PINK: Color32 = Color32::from_rgb(255, 56, 148);
    const BLUE: Color32 = Color32::from_rgb(52, 200, 255);
    let u = pen.unit;
    pen.block(case, 2.0, Color32::from_rgb(24, 20, 44));
    for (x, color) in [(3.0, PINK), (5.5, BLUE)] {
        for side in [case.left() + x * u, case.right() - x * u] {
            let (from, to) = (pos2(side, case.top()), pos2(side, case.bottom()));
            pen.line(from, to, 1.1, color);
        }
    }
    // The lit sign, with a row of stars and no name
    let sign = Rect::from_min_max(case.min, pos2(case.right(), picture.top() - 5.0 * u));
    pen.block(sign, 2.0, PINK);
    pen.block(sign.shrink(1.2 * u), 1.5, Color32::from_rgb(70, 24, 110));
    let places = ((sign.width() / u / 12.0) as usize).clamp(1, 40);
    for i in 0..places {
        let x = sign.left() + sign.width() * (i as f32 + 0.5) / places as f32;
        let color = if i % 2 == 0 {
            Color32::from_rgb(255, 224, 96)
        } else {
            BLUE
        };
        let (center, r) = (pos2(x, sign.center().y), 2.6 * u);
        for reach in [
            vec2(r, 0.0),
            vec2(0.0, r),
            vec2(r, r) * 0.5,
            vec2(r, -r) * 0.5,
        ] {
            pen.line(center - reach, center + reach, 0.8, color);
        }
    }
    pen.glass_edge(picture, 3.0, Color32::from_rgb(8, 8, 12));

    let desk = Rect::from_min_max(pos2(case.left(), picture.bottom() + 5.0 * u), case.max);
    pen.block(desk, 2.0, Color32::from_rgb(52, 46, 84));
    pen.outline(desk, 2.0, 0.6, BLUE);
    let y = desk.center().y;
    let stick = pos2(picture.left() + 14.0 * u, y);
    pen.disc(stick, 5.2, Color32::from_rgb(16, 14, 24));
    let ball = stick + vec2(1.5, -2.0) * u;
    pen.line(stick, ball, 1.6, Color32::from_rgb(190, 190, 200));
    pen.knob(ball, 3.6, Color32::from_rgb(214, 36, 44));
    let colors = [
        Color32::from_rgb(232, 190, 40),
        Color32::from_rgb(48, 176, 84),
        Color32::from_rgb(52, 110, 224),
    ];
    for (i, color) in colors.into_iter().enumerate() {
        let x = picture.right() - (34.0 - 11.0 * i as f32) * u;
        pen.disc(pos2(x, y), 4.0, Color32::from_rgb(16, 14, 24));
        pen.knob(pos2(x, y), 3.1, color);
    }
}

fn handheld(pen: &Pen, case: Rect, picture: Rect) {
    const BODY: Color32 = Color32::from_rgb(92, 84, 150);
    const DARK: Color32 = Color32::from_rgb(38, 36, 48);
    let u = pen.unit;
    pen.block(case, 14.0, BODY);
    pen.outline(case, 14.0, 1.0, shade(BODY, 0.65));
    pen.glass_edge(picture, 5.0, Color32::from_rgb(30, 30, 38));

    let left = pos2(case.left() + 17.0 * u, picture.top() + 32.0 * u);
    for size in [vec2(22.0, 7.4), vec2(7.4, 22.0)] {
        let shadow = Rect::from_center_size(left + vec2(0.0, 0.8) * u, size * u);
        pen.block(shadow, 1.2, shade(BODY, 0.5));
    }
    for size in [vec2(22.0, 7.4), vec2(7.4, 22.0)] {
        pen.block(Rect::from_center_size(left, size * u), 1.2, DARK);
    }
    pen.disc(left, 2.2, shade(DARK, 0.75));

    let right = pos2(case.right() - 17.0 * u, picture.top() + 32.0 * u);
    let button = Color32::from_rgb(206, 52, 84);
    pen.knob(right + vec2(6.5, -4.5) * u, 5.0, button);
    pen.knob(right + vec2(-6.5, 4.5) * u, 5.0, button);
    for i in 0..5 {
        let corner = pos2(
            right.x + (i as f32 * 3.6 - 7.2) * u,
            picture.bottom() - 18.0 * u,
        );
        let to = corner + vec2(-3.0, 11.0) * u;
        pen.line(corner, to, 1.3, shade(BODY, 0.45));
    }
    pen.disc(
        pos2(left.x, picture.bottom() - 12.0 * u),
        1.4,
        Color32::from_rgb(240, 70, 60),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn case(frame: PictureFrame, picture: Vec2) -> Vec2 {
        picture + Margins::of(frame).total() * picture.y
    }

    #[test]
    fn the_frame_and_the_picture_fit_the_window() {
        for frame in PictureFrame::ALL {
            for area in [vec2(1600.0, 900.0), vec2(500.0, 900.0)] {
                let picture = fit(frame, area, 4.0 / 3.0);
                assert!((picture.x / picture.y - 4.0 / 3.0).abs() < 0.001);
                let case = case(frame, picture);
                assert!(case.x <= area.x + 0.01 && case.y <= area.y + 0.01);
                assert!((case.x - area.x).abs() < 0.01 || (case.y - area.y).abs() < 0.01);
            }
            let area = vec2(1600.0, 900.0);
            let rest = case(frame, stretch(frame, area)) - area;
            assert!(rest.length() < 0.01, "{frame:?}: {rest:?}");
        }
    }

    #[test]
    fn nothing_changes_without_a_frame() {
        let area = vec2(1000.0, 600.0);
        assert_eq!(fit(PictureFrame::None, area, 1.5), vec2(900.0, 600.0));
        assert_eq!(stretch(PictureFrame::None, area), area);
        assert_eq!(offset(PictureFrame::None, area), Vec2::ZERO);
    }
}
