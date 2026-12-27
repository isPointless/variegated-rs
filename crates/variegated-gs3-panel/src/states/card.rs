//! Two lines with the whole window to themselves: a question, a procedure, a warning, a setting
//! being made.
//!
//! The first line says what it is about, small. The second is the value or the answer, in the
//! face the panel gives an answer everywhere else.

use embedded_graphics::pixelcolor::Rgb565;
use embedded_graphics::prelude::*;
use u8g2_fonts::types::{HorizontalAlignment, VerticalPosition};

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
    // An empty run draws nothing, and the layout test counts runs.
    if !line.left.is_empty() {
        let at = Point::new(w.text_left(), y);
        draw::run(face, format_args!("{}", line.left), at, VerticalPosition::Baseline, colour, target);
    }
    if !line.right.is_empty() {
        draw::aligned(
            face,
            format_args!("{}", line.right),
            Point::new(w.body_right(), y),
            VerticalPosition::Baseline,
            HorizontalAlignment::Right,
            colour,
            target,
        );
    }
}
