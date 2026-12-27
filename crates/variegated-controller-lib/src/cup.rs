//! What is in the cup, when the scale can no longer say.
//!
//! Once coffee runs, a ml into the group is about a gram into the cup. The two differ by what the
//! puck and the group hold back, and that hardly changes any more. So the scale's last good
//! reading, together with the flow meter, tells what the scale would have read from there on.
//!
//! This is the only thing the shot engine needs to do without a scale: it goes on asking for a
//! weight, and gets this one.

/// Less than this is a drop or a draught, not coffee.
pub(crate) const LEAST_WEIGHT_G: f32 = 1.0;

/// See the module documentation. Everything counts from the start of the shot.
#[derive(Clone, Copy, Debug, Default)]
pub struct Cup {
    /// The last weight that was measured.
    grams: f32,
    /// How many ml went in that aren't in the cup. `None` as long as nothing tells.
    held_back: Option<f32>,
}

impl Cup {
    /// From an earlier run: `millilitres` went in for `grams` in the cup.
    pub fn expect(&mut self, millilitres: f32, grams: f32) {
        self.held_back = Some(millilitres - grams);
    }

    /// The scale reads `grams` after `millilitres`.
    pub fn weigh(&mut self, grams: f32, millilitres: f32) {
        // More than went in is a cup that isn't tared yet. And the same reading twice may be an old
        // one that is being repeated, while the water goes on.
        if grams >= LEAST_WEIGHT_G && grams <= millilitres && grams != self.grams {
            self.grams = grams;
            self.held_back = Some(millilitres - grams);
        }
    }

    /// What the scale would read after `millilitres`. Zero as long as nothing tells.
    pub fn estimate(&self, millilitres: f32) -> f32 {
        self.held_back.map_or(0.0, |held_back| (millilitres - held_back).max(0.0))
    }

    /// The ml that `grams` took, if that much was really weighed.
    pub fn millilitres_for(&self, grams: f32) -> Option<f32> {
        self.held_back.filter(|_| self.grams >= grams).map(|held_back| held_back + grams)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_carries_on_from_the_last_reading() {
        let mut cup = Cup::default();
        assert_eq!(cup.estimate(50.0), 0.0);
        cup.weigh(20.0, 60.0);
        // The scale goes quiet, and its last reading is repeated.
        cup.weigh(20.0, 65.0);
        assert_eq!(cup.estimate(76.0), 36.0);
        assert_eq!(cup.millilitres_for(36.0), None, "that much was never weighed");
        assert_eq!(cup.millilitres_for(20.0), Some(60.0));
    }

    #[test]
    fn what_was_measured_counts_for_more_than_an_earlier_run() {
        let mut cup = Cup::default();
        cup.expect(80.0, 36.0);
        assert_eq!(cup.estimate(80.0), 36.0);
        cup.weigh(10.0, 50.0);
        assert_eq!(cup.estimate(76.0), 36.0);
    }

    #[test]
    fn a_cup_that_is_not_tared_and_a_few_drops_say_nothing() {
        let mut cup = Cup::default();
        cup.weigh(210.0, 0.0);
        cup.weigh(0.4, 30.0);
        assert_eq!(cup.estimate(40.0), 0.0);
    }
}
