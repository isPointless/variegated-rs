//! What the machine asks after being powered up: the time zone, the time, and whether it still has
//! to be filled.
//!
//! A machine that doesn't know the time has been without power, and may well have been emptied or
//! moved since. That is why the two belong together.

use variegated_controller_types::StartupQuestion;

/// How long to wait for internet time before asking.
pub const WAIT_FOR_INTERNET_MS: u64 = 30_000;
/// Without Wi-Fi there is nothing to wait for but the clock chip.
pub const WAIT_FOR_CLOCK_MS: u64 = 3_000;
/// A coffee boiler above this has been filled.
pub const FILLED_ABOVE_C: f32 = 40.0;

#[derive(Clone, Copy, Debug)]
pub struct StartupInputs {
    pub now: u64,
    pub clock_known: bool,
    /// The time came from the internet, not from the panel.
    pub internet_time: bool,
    pub wifi_configured: bool,
    pub timezone_set: bool,
    pub brew_temperature: Option<f32>,
}

/// What came out of a pass.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Startup {
    pub question: Option<StartupQuestion>,
    /// Nothing may heat until the first start question has an answer. Already true while waiting
    /// for the time, because the answer could still be "it is empty".
    pub hold_heating: bool,
}

/// See the module documentation.
#[derive(Clone, Copy, Debug)]
pub struct StartupQuestions {
    /// Asked whatever the clock says: a machine that was never set up, or was reset.
    always_ask_first_start: bool,
    first_start_done: bool,
    clock_done: bool,
    timezone_done: bool,
    clock_was_missing: bool,
}

impl StartupQuestions {
    pub const fn new(first_start_answered: bool) -> Self {
        Self {
            always_ask_first_start: !first_start_answered,
            first_start_done: false,
            clock_done: false,
            timezone_done: false,
            clock_was_missing: false,
        }
    }

    pub fn update(&mut self, inputs: StartupInputs) -> Startup {
        // A hot machine is a full one. This also keeps anybody from opening the bleed screw of a
        // boiler under pressure. No reading doesn't count as hot.
        if inputs.brew_temperature.is_some_and(|t| t > FILLED_ABOVE_C) {
            self.first_start_done = true;
        }
        // Internet time answers for the clock at any moment. For the first start it does too,
        // unless this machine has never been told that it is filled.
        let known_by_itself = inputs.clock_known && (inputs.internet_time || !self.clock_was_missing);
        if known_by_itself {
            self.clock_done = true;
            self.timezone_done = true;
            self.first_start_done |= !self.always_ask_first_start;
        }

        let wait = if inputs.wifi_configured { WAIT_FOR_INTERNET_MS } else { WAIT_FOR_CLOCK_MS };
        if !inputs.clock_known && inputs.now >= wait {
            self.clock_was_missing = true;
        }
        self.timezone_done |= inputs.timezone_set;

        let may_ask_first_start = self.clock_was_missing || known_by_itself;
        let question = if self.clock_was_missing && !self.timezone_done {
            Some(StartupQuestion::Timezone)
        } else if self.clock_was_missing && !self.clock_done {
            Some(StartupQuestion::Clock)
        } else if may_ask_first_start && !self.first_start_done {
            Some(StartupQuestion::FirstStart)
        } else {
            None
        };
        Startup { question, hold_heating: !self.first_start_done }
    }

    /// The question on the display was answered or skipped.
    pub fn answered(&mut self, question: StartupQuestion) {
        match question {
            StartupQuestion::Timezone => self.timezone_done = true,
            StartupQuestion::Clock => self.clock_done = true,
            StartupQuestion::FirstStart => {
                self.first_start_done = true;
                self.always_ask_first_start = false;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cut(now: u64) -> StartupInputs {
        StartupInputs {
            now,
            clock_known: false,
            internet_time: false,
            wifi_configured: true,
            timezone_set: false,
            brew_temperature: Some(20.0),
        }
    }

    #[test]
    fn three_questions_in_order_after_waiting_for_the_internet() {
        let mut questions = StartupQuestions::new(true);
        assert_eq!(questions.update(cut(29_000)), Startup { question: None, hold_heating: true });
        for expected in [StartupQuestion::Timezone, StartupQuestion::Clock, StartupQuestion::FirstStart] {
            assert_eq!(questions.update(cut(30_000)).question, Some(expected));
            questions.answered(expected);
        }
        assert_eq!(questions.update(cut(31_000)), Startup::default());
    }

    #[test]
    fn a_zone_that_is_stored_is_not_asked_again() {
        let mut questions = StartupQuestions::new(true);
        let inputs = StartupInputs { timezone_set: true, wifi_configured: false, ..cut(3_000) };
        assert_eq!(questions.update(inputs).question, Some(StartupQuestion::Clock));
    }

    #[test]
    fn a_time_set_by_hand_still_asks_for_the_first_start_and_internet_time_ends_it() {
        let mut questions = StartupQuestions::new(true);
        questions.answered(StartupQuestion::Timezone);
        questions.update(cut(30_000));
        questions.answered(StartupQuestion::Clock);
        let by_hand = StartupInputs { clock_known: true, ..cut(40_000) };
        assert_eq!(questions.update(by_hand).question, Some(StartupQuestion::FirstStart));
        let internet = StartupInputs { internet_time: true, ..by_hand };
        assert_eq!(questions.update(internet), Startup::default());
    }

    #[test]
    fn a_running_clock_asks_nothing() {
        let mut questions = StartupQuestions::new(true);
        assert_eq!(questions.update(StartupInputs { clock_known: true, ..cut(100) }), Startup::default());
    }

    #[test]
    fn a_reset_machine_asks_whatever_the_clock_says() {
        let mut questions = StartupQuestions::new(false);
        let known = StartupInputs { clock_known: true, internet_time: true, ..cut(100) };
        assert_eq!(
            questions.update(known),
            Startup { question: Some(StartupQuestion::FirstStart), hold_heating: true }
        );
        questions.answered(StartupQuestion::FirstStart);
        assert_eq!(questions.update(known), Startup::default());
    }

    #[test]
    fn a_hot_machine_is_a_full_one() {
        let mut questions = StartupQuestions::new(false);
        let hot = StartupInputs { brew_temperature: Some(40.5), ..cut(100) };
        assert!(!questions.update(hot).hold_heating);
        let mut questions = StartupQuestions::new(true);
        let blind = StartupInputs { brew_temperature: None, ..cut(100) };
        assert!(questions.update(blind).hold_heating);
    }
}
