//! The hardware half of the 16x2 character display.
//!
//! What it shows is [`variegated_menu_content::lcd`], where every screen is tested to the column.
//! This file teaches the display the three characters it doesn't have, writes only the characters
//! that changed, and does the identify flash.

use embassy_time::Instant;
use hd44780_controller::command::SetCGRamAddress;
use hd44780_controller::controller::{Controller, Error, state::Init};
use hd44780_controller::device::{AsyncDevice, CommandExtAsync};
use variegated_menu_content::lcd::{LcdRows, ShotOutline, GLYPHS};

use crate::display_state::DisplayState;

const COLUMNS: usize = 16;
const ROWS: usize = 2;

/// What the display shows, and what was last written to it.
pub struct LcdDisplayState {
    /// Shared display state
    pub shared_state: DisplayState,
    /// The characters on the display, or `None` when that isn't known and all must be written.
    shown: Option<[[char; COLUMNS]; ROWS]>,
    /// The running routine's length and stop, read once when it starts.
    pub shot: ShotOutline,
    /// When the Improv identify flash ends, if one is running. Set by the display task.
    pub identify_until: Option<Instant>,
}

/// The code the display has for a character: one of our own, or plain ASCII. Anything else is a
/// gap instead of whatever happens to sit at that code.
fn code(character: char) -> u8 {
    if let Some(own) = GLYPHS.iter().position(|(glyph, _)| *glyph == character) {
        return own as u8;
    }
    if (' '..='}').contains(&character) { character as u8 } else { b' ' }
}

/// Put our own characters in the display's memory, which it loses with its power.
///
/// Leaves the display pointing at that memory, so whoever writes next sets a position first.
pub async fn load_glyphs<D: AsyncDevice>(lcd: &mut Controller<D, Init>) -> Result<(), Error> {
    for (own, (_, dots)) in GLYPHS.iter().enumerate() {
        lcd.device().execute_command_async(&SetCGRamAddress((own * dots.len()) as u8)).await?;
        for line in dots {
            lcd.write_raw_char(*line).await?;
        }
    }
    lcd.set_cursor_position(0, 0).await
}

impl LcdDisplayState {
    /// Nothing known about the machine or the display yet.
    pub fn new() -> Self {
        Self {
            shared_state: DisplayState::new(),
            shown: None,
            shot: ShotOutline::default(),
            identify_until: None,
        }
    }

    /// The frame for this moment.
    fn frame(&self) -> LcdRows {
        let now = Instant::now();
        // Improv's "which of these machines is it": the whole display on and off, four times a
        // second. Before everything else, because someone is standing there looking for it.
        if self.identify_until.is_some_and(|until| now < until) {
            let lit = (now.as_millis() / 250) % 2 == 0;
            let mut rows = LcdRows::BLANK;
            if lit {
                rows.rows = [['*'; COLUMNS]; ROWS];
            }
            return rows;
        }
        self.shared_state.lcd(self.shot, now.as_millis()).rows()
    }

    /// Write what changed. After an error everything is written again.
    pub async fn update<D: AsyncDevice>(&mut self, lcd: &mut Controller<D, Init>) -> Result<(), Error> {
        let frame = self.frame();
        let written = Self::write(lcd, self.shown.as_ref(), &frame).await;
        self.shown = written.is_ok().then_some(frame.rows);
        written
    }

    async fn write<D: AsyncDevice>(
        lcd: &mut Controller<D, Init>,
        shown: Option<&[[char; COLUMNS]; ROWS]>,
        frame: &LcdRows,
    ) -> Result<(), Error> {
        for (row, wanted) in frame.rows.iter().enumerate() {
            // Writing moves the display on by one, so a run of changes needs one position.
            let mut positioned = false;
            for (column, character) in wanted.iter().enumerate() {
                if shown.is_some_and(|shown| shown[row][column] == *character) {
                    positioned = false;
                    continue;
                }
                if !positioned {
                    lcd.set_cursor_position(row as u8, column as u8).await?;
                    positioned = true;
                }
                lcd.write_raw_char(code(*character)).await?;
            }
        }
        Self::apply_cursor(lcd, frame.cursor).await
    }

    /// Put the display's blinking block where the frame asked, or take it away.
    ///
    /// After the characters, never before: every character written moves the position along.
    ///
    /// Both states are checked against the controller's own first, because this runs ten times a
    /// second on the bus the buttons and lights share, and every screen but one has no cursor.
    async fn apply_cursor<D: AsyncDevice>(
        lcd: &mut Controller<D, Init>,
        cursor: Option<(u8, u8)>,
    ) -> Result<(), Error> {
        if let Some((row, column)) = cursor {
            lcd.set_cursor_position(row, column).await?;
        }
        let wanted = cursor.is_some();
        if lcd.cursor_visible() != wanted {
            lcd.set_cursor_visible(wanted).await?;
        }
        if lcd.cursor_blinking() != wanted {
            lcd.set_cursor_blinking(wanted).await?;
        }
        Ok(())
    }
}
