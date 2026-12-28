//! Two lines with the whole window to themselves: a question, a procedure, a warning, a setting
//! being made.
//!
//! The first line says what it is about, small. The second is the value or the answer, in the
//! face the panel gives an answer everywhere else.

use embedded_graphics::pixelcolor::Rgb565;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{self, PrimitiveStyle, Triangle};
use u8g2_fonts::types::VerticalPosition;

use crate::draw;
use crate::geometry::Window;
use crate::palette;
use crate::type_scale::{self, Face};
use crate::view::{Card, Line};

/// The baselines of the two lines, from the window's top.
const TITLE_BASELINE: i32 = 34;
const TEXT_BASELINE: i32 = 78;

/// Between the two lines, for an overlay that comes over a card.
pub const OVERLAY_FLOOR: i32 = 42;

/// "Falls below", next to a plain `<`. None of the faces has it, so it is drawn.
const FALLS: char = '\u{2198}';

/// Draw a card.
pub fn draw<D>(card: &Card<'_>, w: Window, target: &mut D) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Rgb565>,
{
    // One line on its own, a warning mostly, is all there is to read: it gets the large face.
    if card.text.is_empty() {
        line(&card.title, &type_scale::ANSWER, palette::INK, TEXT_BASELINE, w, target);
        return Ok(());
    }
    line(&card.title, &type_scale::UNIT_14, palette::INK_MUTED, TITLE_BASELINE, w, target);
    line(&card.text, &type_scale::ANSWER, palette::INK, TEXT_BASELINE, w, target);
    Ok(())
}

fn line<D>(line: &Line<'_>, face: &Face, colour: Rgb565, baseline: i32, w: Window, target: &mut D)
where
    D: DrawTarget<Color = Rgb565>,
{
    let y = w.at(0, baseline).y;
    if !line.left.is_empty() {
        text(face, line.left, Point::new(w.text_left(), y), colour, target);
    }
    if !line.right.is_empty() {
        let left = w.body_right() - text_width(face, line.right);
        text(face, line.right, Point::new(left, y), colour, target);
    }
}

/// A run with the arrows drawn in their places.
fn text<D>(face: &Face, text: &str, mut at: Point, colour: Rgb565, target: &mut D)
where
    D: DrawTarget<Color = Rgb565>,
{
    for (index, part) in text.split(FALLS).enumerate() {
        if index > 0 {
            arrow(face, at, colour, target);
            at.x += arrow_width(face);
        }
        // An empty run draws nothing, and the layout test counts runs.
        if !part.is_empty() {
            at.x = draw::run(face, format_args!("{part}"), at, VerticalPosition::Baseline, colour, target);
        }
    }
}

fn text_width(face: &Face, text: &str) -> i32 {
    let parts: i32 = text.split(FALLS).map(|part| draw::width(face, format_args!("{part}"))).sum();
    parts + text.matches(FALLS).count() as i32 * arrow_width(face)
}

/// With a little air on both sides.
fn arrow_width(face: &Face) -> i32 {
    arrow_size(face) + 4
}

fn arrow_size(face: &Face) -> i32 {
    face.ascent() * 3 / 5
}

/// From the upper left to the lower right, standing on the baseline.
fn arrow<D>(face: &Face, at: Point, colour: Rgb565, target: &mut D)
where
    D: DrawTarget<Color = Rgb565>,
{
    let size = arrow_size(face);
    let tip = at + Point::new(size + 1, -1);
    let stroke = PrimitiveStyle::with_stroke(colour, (face.ascent() / 8).max(2) as u32);
    let middle = tip - Point::new(size / 4, size / 4);
    let _ = primitives::Line::new(tip - Point::new(size, size), middle).into_styled(stroke).draw(target);
    let head = size * 3 / 5;
    let _ = Triangle::new(tip, tip - Point::new(head, 0), tip - Point::new(0, head))
        .into_styled(PrimitiveStyle::with_fill(colour))
        .draw(target);
}
