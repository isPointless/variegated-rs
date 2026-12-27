//! Editing a [`ShotPlan`] with four buttons on two rows of sixteen characters.
//!
//! One screen per step and one blinking value, no menus. The caller hands in what the buttons
//! mean ([`Edit`]) and draws [`Editor::rows`]; this has no clock and no display of its own.

use crate::{button_shot_name, Over, PlanStep, Ramp, ShotPlan, Target, Until, MAX_STEPS};
use core::fmt::Write;
use core::ops::Range;
use variegated_controller_types::Routine;

/// Characters on one display row.
pub const ROW_WIDTH: usize = 16;

/// Longest stop or step in seconds: no shot runs longer than this anyway.
const MAX_SECONDS: u16 = 120;
/// Largest ml and weight.
const MAX_AMOUNT: u16 = 250;
/// What a new program ramps over.
const USUAL_RAMP: Over = Over::Seconds(10);
/// Pressures and flows in tenths. The pump stops by itself at 11.5 bar.
const PRESSURE: Range<u16> = 5..110;
const FLOW: Range<u16> = 5..99;
/// Below 10% the pump may not turn.
const DUTY: Range<u16> = 10..100;

/// What a button asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edit {
    /// Buttons 1 and 2. More than one while a button is held.
    Change(i16),
    /// Button 3.
    Next,
    /// Button 3, held.
    NextScreen,
    /// Button 4.
    Previous,
    /// FN.
    Save,
}

/// What the caller has to do after an [`Edit`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Keep showing the editor.
    Editing,
    /// Store the plan and leave.
    Save,
    /// Leave without storing.
    Discard,
}

/// Which screen is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    Stop,
    Step(usize),
    /// When a program goes on. It has a screen of its own because the ramp fills the other one.
    NextAt(usize),
    Add,
}

/// The value that blinks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Target,
    Value,
    /// Only for a program: where the ramp ends up.
    End,
    Limit,
    /// Only for a program: seconds or ml.
    OverWhat,
    /// Only for a program: how many of them.
    Over,
    Seconds,
    Millilitres,
    Grams,
    /// On the last screen: a step or a program.
    Kind,
}

/// Two rows of text, and which part of which row blinks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rows {
    pub text: [heapless::String<ROW_WIDTH>; 2],
    pub blinking: Option<(usize, Range<usize>)>,
}

impl Rows {
    /// The rows with the blinking part blanked, for the dark half of the blink.
    pub fn dark(mut self) -> Self {
        if let Some((row, range)) = self.blinking.clone() {
            self.text[row] = self.text[row]
                .chars()
                .enumerate()
                .map(|(column, character)| if range.contains(&column) { ' ' } else { character })
                .collect();
        }
        self
    }
}

/// See the module documentation.
#[derive(Clone, Debug)]
pub struct Editor {
    plan: ShotPlan,
    /// The shot as it was stored, for what it holds and the screens don't show.
    stored: Routine,
    /// Which step of `stored` each step came from. `None` for one that was added.
    origins: heapless::Vec<Option<usize>, MAX_STEPS>,
    /// What the shot goes back to when its only step is deleted.
    fallback: ShotPlan,
    screen: Screen,
    field: Field,
    /// `DELETE ?` is showing in place of the target.
    deleting: bool,
    add_program: bool,
    /// This step was left without an end; its second row says so until it is touched.
    missing_end: bool,
}

impl Editor {
    /// Edit what is stored on a button, or that button's default when nothing is. `None` for a shot
    /// these screens can't show completely.
    pub fn open(stored: Option<&Routine>, button: usize) -> Option<Self> {
        let fallback = ShotPlan::default_for(button);
        match stored {
            Some(stored) => Some(Self::new(ShotPlan::from_routine(stored)?, fallback, stored.clone())),
            None => {
                let stored = fallback.to_routine(&button_shot_name(button));
                Some(Self::new(fallback.clone(), fallback, stored))
            }
        }
    }

    fn new(plan: ShotPlan, fallback: ShotPlan, stored: Routine) -> Self {
        Self {
            origins: (0..plan.steps.len()).map(Some).collect(),
            stored,
            plan,
            fallback,
            screen: Screen::Stop,
            field: Field::Seconds,
            deleting: false,
            add_program: false,
            missing_end: false,
        }
    }

    pub fn plan(&self) -> &ShotPlan {
        &self.plan
    }

    /// The shot to store: as edited here, with everything these screens don't show still in it.
    pub fn routine(&self) -> Routine {
        // Not even written differently when nothing was changed.
        if ShotPlan::from_routine(&self.stored).as_ref() == Some(&self.plan) {
            return self.stored.clone();
        }
        let mut routine = self.plan.to_routine(&self.stored.name);
        routine.routine_type = self.stored.routine_type;
        routine.shot_annotations = self.stored.shot_annotations.clone();
        for (step, origin) in routine.steps.iter_mut().zip(&self.origins) {
            let Some(stored) = origin.and_then(|index| self.stored.steps.get(index)) else { continue };
            step.description = stored.description.clone();
            for exit in &mut step.exits {
                let same = stored.exits.iter().find(|other| other.condition == exit.condition);
                exit.description = same.and_then(|other| other.description.clone());
            }
        }
        routine
    }

    pub fn screen(&self) -> Screen {
        self.screen
    }

    pub fn field(&self) -> Field {
        self.field
    }

    pub fn handle(&mut self, edit: Edit) -> Outcome {
        self.missing_end = false;
        match edit {
            Edit::Change(by) => self.change(by),
            Edit::Next => self.next(),
            Edit::NextScreen => self.next_screen(),
            Edit::Previous => return self.previous(),
            Edit::Save => return self.save(),
        }
        Outcome::Editing
    }

    fn save(&mut self) -> Outcome {
        self.deleting = false;
        match (0..self.plan.steps.len()).find(|index| self.plan.needs_an_end(*index)) {
            Some(index) => {
                self.ask_for_an_end(index);
                Outcome::Editing
            }
            None => Outcome::Save,
        }
    }

    fn ask_for_an_end(&mut self, index: usize) {
        let program = self.plan.steps[index].ramp.is_some();
        self.screen = if program { Screen::NextAt(index) } else { Screen::Step(index) };
        self.field = Field::Seconds;
        self.missing_end = true;
    }

    /// The fields of the current screen, in the order button 3 visits them.
    fn fields(&self) -> &'static [Field] {
        use Field::*;
        match self.screen {
            Screen::Stop | Screen::NextAt(_) => &[Seconds, Millilitres, Grams],
            Screen::Step(index) if self.plan.steps[index].ramp.is_some() => {
                &[Target, Value, End, Limit, OverWhat, Over]
            }
            Screen::Step(_) => &[Target, Value, Limit, Seconds, Millilitres, Grams],
            Screen::Add => &[Kind],
        }
    }

    fn next(&mut self) {
        if self.deleting {
            return self.delete();
        }
        if self.screen == Screen::Add {
            return self.add();
        }
        let fields = self.fields();
        let at = fields.iter().position(|field| *field == self.field).unwrap_or(0);
        match fields.get(at + 1) {
            Some(field) => self.field = *field,
            None => self.next_screen(),
        }
    }

    /// Whether a program's second screen is there. The last one has nothing to go on to: it stays
    /// where it got to until the shot stops. Only a web shot may have given it an end of its own.
    fn has_next_at(&self, index: usize) -> bool {
        let step = &self.plan.steps[index];
        step.ramp.is_some() && (index + 1 < self.plan.steps.len() || !step.until.is_never())
    }

    fn next_screen(&mut self) {
        self.deleting = false;
        let to = match self.screen {
            Screen::Stop => Screen::Step(0),
            Screen::Step(index) if self.has_next_at(index) => return self.enter(Screen::NextAt(index)),
            Screen::Step(index) | Screen::NextAt(index) if index + 1 < self.plan.steps.len() => {
                Screen::Step(index + 1)
            }
            // Nothing to add when full, so go round to the start.
            Screen::Step(_) | Screen::NextAt(_) if self.plan.steps.is_full() => Screen::Stop,
            Screen::Step(_) | Screen::NextAt(_) => Screen::Add,
            Screen::Add => Screen::Stop,
        };
        // A step that has others after it needs an end, so don't walk away from one without. The
        // last step gets checked when something is added behind it.
        if let Screen::Step(index) | Screen::NextAt(index) = self.screen
            && index + 1 < self.plan.steps.len()
            && self.plan.needs_an_end(index)
        {
            return self.ask_for_an_end(index);
        }
        self.enter(to);
    }

    fn enter(&mut self, screen: Screen) {
        self.screen = screen;
        self.field = self.fields()[0];
    }

    fn previous(&mut self) -> Outcome {
        self.deleting = false;
        let fields = self.fields();
        let at = fields.iter().position(|field| *field == self.field).unwrap_or(0);
        if at > 0 {
            self.field = fields[at - 1];
            return Outcome::Editing;
        }
        let end_of = |index| if self.has_next_at(index) { Screen::NextAt(index) } else { Screen::Step(index) };
        self.screen = match self.screen {
            Screen::Stop => return Outcome::Discard,
            Screen::Step(0) => Screen::Stop,
            Screen::Step(index) => end_of(index - 1),
            Screen::NextAt(index) => Screen::Step(index),
            Screen::Add => end_of(self.plan.steps.len() - 1),
        };
        let fields = self.fields();
        self.field = fields[fields.len() - 1];
        Outcome::Editing
    }

    fn add(&mut self) {
        let last = self.plan.steps.len() - 1;
        let before = self.plan.steps[last];
        // The step that was last may have run until the end of the shot. Now it cannot. A program
        // goes on when its ramp is done.
        let open_ended = before.until.is_never() && before.ramp.is_none();
        if self.plan.needs_an_end(last) || open_ended {
            return self.ask_for_an_end(last);
        }
        let value = before.ramp.map_or(before.value, |ramp| ramp.to);
        let step = PlanStep {
            target: before.target,
            value,
            ramp: self.add_program.then_some(Ramp { to: value, over: USUAL_RAMP }),
            limit: before.limit,
            until: Until::default(),
        };
        if self.plan.steps.push(step).is_ok() {
            let _ = self.origins.push(None);
            self.enter(Screen::Step(last + 1));
            self.add_program = false;
        }
    }

    fn delete(&mut self) {
        self.deleting = false;
        let Screen::Step(index) = self.screen else { return };
        if self.plan.steps.len() == 1 {
            self.plan = self.fallback.clone();
            self.origins = self.plan.steps.iter().map(|_| None).collect();
            return self.enter(Screen::Stop);
        }
        self.plan.steps.remove(index);
        self.origins.remove(index);
        self.enter(Screen::Step(index.min(self.plan.steps.len() - 1)));
    }

    fn change(&mut self, by: i16) {
        if by == 0 {
            return;
        }
        match self.screen {
            Screen::Stop => {
                let (lowest, highest) = (1, MAX_AMOUNT);
                match self.field {
                    Field::Seconds => adjust(&mut self.plan.stop.seconds, by, 1, MAX_SECONDS),
                    Field::Millilitres => adjust(&mut self.plan.stop.millilitres, by, lowest, highest),
                    Field::Grams => adjust(&mut self.plan.stop.grams, by, lowest, highest),
                    _ => {}
                }
            }
            Screen::Add => self.add_program = !self.add_program,
            Screen::Step(index) | Screen::NextAt(index) => self.change_step(index, by),
        }
    }

    fn change_step(&mut self, index: usize, by: i16) {
        // How far this step's amounts may go: they count from the start of the shot, so they lie
        // between those of the steps around it.
        let bounds = |amount: fn(&Until) -> Option<u16>| {
            let before = self.plan.steps[..index].iter().rev().find_map(|step| amount(&step.until));
            let after = self.plan.steps[index + 1..].iter().find_map(|step| amount(&step.until));
            let lowest = before.unwrap_or(1);
            let highest = after.or(amount(&self.plan.stop)).unwrap_or(MAX_AMOUNT);
            (lowest, highest.max(lowest))
        };
        let millilitres = bounds(|until| until.millilitres);
        let grams = bounds(|until| until.grams);

        let step = &mut self.plan.steps[index];
        match self.field {
            Field::Target => self.change_target(index, by > 0),
            Field::Value => step.value = clamped(step.value, by, value_range(step.target)),
            Field::End => {
                if let Some(ramp) = &mut step.ramp {
                    ramp.to = clamped(ramp.to, by, value_range(step.target));
                }
            }
            Field::OverWhat => {
                if let Some(ramp) = &mut step.ramp {
                    // The number stays, as far as it can.
                    ramp.over = match ramp.over {
                        Over::Seconds(value) => Over::Millilitres(value),
                        Over::Millilitres(value) => Over::Seconds(value.min(MAX_SECONDS)),
                    };
                }
            }
            Field::Over => {
                if let Some(Ramp { over: Over::Seconds(value), .. }) = &mut step.ramp {
                    *value = clamped(*value, by, 1..MAX_SECONDS);
                } else if let Some(Ramp { over: Over::Millilitres(value), .. }) = &mut step.ramp {
                    *value = clamped(*value, by, 1..MAX_AMOUNT);
                }
            }
            Field::Limit => {
                let range = if step.target == Target::Pressure { FLOW } else { PRESSURE };
                // From "no limit" upwards starts at the usual value, not at the lowest one.
                match step.limit {
                    None if by > 0 => {
                        step.limit = Some(if step.target == Target::Pressure { 40 } else { 90 })
                    }
                    _ => adjust(&mut step.limit, by, range.start, range.end),
                }
            }
            Field::Seconds => adjust(&mut step.until.seconds, by, 1, MAX_SECONDS),
            Field::Millilitres => adjust(&mut step.until.millilitres, by, millilitres.0, millilitres.1),
            Field::Grams => adjust(&mut step.until.grams, by, grams.0, grams.1),
            Field::Kind => {}
        }
    }

    /// P, F, D, `DELETE ?` and round again.
    fn change_target(&mut self, index: usize, up: bool) {
        const ORDER: [Option<Target>; 4] =
            [Some(Target::Pressure), Some(Target::Flow), Some(Target::Duty), None];
        let step = &mut self.plan.steps[index];
        let now = if self.deleting { 3 } else { step.target as usize };
        let to = ORDER[(now + if up { 1 } else { 3 }) % 4];
        self.deleting = to.is_none();
        if let Some(target) = to
            && target != step.target
        {
            // The old numbers mean something else now, so start from the usual ones.
            let usual = match target {
                Target::Pressure => 90,
                Target::Flow => 20,
                Target::Duty => 100,
            };
            step.target = target;
            step.value = usual;
            step.ramp = step.ramp.map(|ramp| Ramp { to: usual, ..ramp });
            step.limit = Some(if target == Target::Pressure { 40 } else { 90 });
        }
    }

    /// What the display shows now.
    pub fn rows(&self) -> Rows {
        let mut top = heapless::String::new();
        let mut bottom = heapless::String::new();
        let mut blinking = None;
        match self.screen {
            Screen::Stop => {
                let _ = top.push_str("STOP SHOT AT");
                blinking = amounts(
                    &mut bottom,
                    ' ',
                    self.plan.stop.seconds,
                    self.plan.stop.millilitres.map(|value| (value, false)),
                    self.plan.stop.grams.map(|value| (value, false)),
                    self.field,
                );
            }
            Screen::Add => {
                let _ = write!(top, "{} ADD ", self.plan.steps.len() + 1);
                let start = top.len();
                let _ = top.push_str(if self.add_program { "PROG" } else { "STEP" });
                blinking = Some((0, start..start + 4));
                let _ = bottom.push_str("FN = SAVE");
            }
            Screen::Step(index) if self.deleting => {
                let _ = write!(top, "{} DELETE ?", index + 1);
                let _ = bottom.push_str("3 = YES");
                blinking = Some((0, 2..10));
            }
            Screen::Step(index) => {
                let step = &self.plan.steps[index];
                if let Some(range) = step_row(&mut top, index, step, self.field) {
                    blinking = Some((0, range));
                }
                if let Some(ramp) = &step.ramp {
                    blinking = blinking.or(ramp_row(&mut bottom, ramp.over, self.field));
                } else {
                    blinking = blinking.or(self.until_row(&mut bottom, index, '>'));
                }
            }
            Screen::NextAt(index) => {
                let last = index + 1 == self.plan.steps.len();
                let _ = write!(top, "{} {} STEP AT", index + 1, if last { "END" } else { "NEXT" });
                blinking = self.until_row(&mut bottom, index, ' ');
            }
        }
        if self.missing_end {
            bottom.clear();
            let _ = bottom.push_str("SET AN END");
            blinking = Some((1, 0..10));
        }
        Rows { text: [top, bottom], blinking }
    }

    /// When step `index` ends.
    fn until_row(
        &self,
        row: &mut heapless::String<ROW_WIDTH>,
        index: usize,
        lead: char,
    ) -> Option<(usize, Range<usize>)> {
        let seconds = self.plan.steps[index].until.seconds;
        amounts(row, lead, seconds, self.plan.millilitres_of(index), self.plan.grams_of(index), self.field)
    }
}

const fn value_range(target: Target) -> Range<u16> {
    match target {
        Target::Pressure => PRESSURE,
        Target::Flow => FLOW,
        Target::Duty => DUTY,
    }
}

/// Both ends of the range can be reached.
fn clamped(value: u16, by: i16, range: Range<u16>) -> u16 {
    value.saturating_add_signed(by).clamp(range.start, range.end)
}

/// A value that can be switched off by going below the lowest one. Switching it on again starts
/// at that lowest one, which for a step is the value of the step before it.
fn adjust(value: &mut Option<u16>, by: i16, lowest: u16, highest: u16) {
    *value = match *value {
        None if by > 0 => Some(lowest),
        None => None,
        // A held button stops at the lowest value first instead of rushing past it into "off".
        Some(now) if by < 0 && now <= lowest => None,
        Some(now) => Some(now.saturating_add_signed(by).clamp(lowest, highest)),
    };
}

/// `1P 3.0b     F4.0`, `2P 9.0>6.0  F4.0`. Returns the columns of the blinking value.
fn step_row(
    row: &mut heapless::String<ROW_WIDTH>,
    index: usize,
    step: &PlanStep,
    field: Field,
) -> Option<Range<usize>> {
    let mut blinking = None;
    let mut mark = |row: &heapless::String<ROW_WIDTH>, start: usize, of: Field| {
        if field == of {
            blinking = Some(start..row.len());
        }
    };
    let _ = write!(row, "{}", index + 1);
    let start = row.len();
    let _ = row.push(step.target.letter());
    mark(row, start, Field::Target);
    let _ = row.push(' ');

    let start = row.len();
    write_value(row, step.target, step.value);
    mark(row, start, Field::Value);
    match step.ramp {
        Some(Ramp { to, .. }) => {
            let _ = row.push('>');
            let start = row.len();
            write_value(row, step.target, to);
            mark(row, start, Field::End);
        }
        None => {
            // A flow has no unit here: "ml/s" doesn't fit, and the letter already says it.
            let unit = match step.target {
                Target::Pressure => "b",
                Target::Flow => "",
                Target::Duty => "%",
            };
            let _ = row.push_str(unit);
        }
    }

    let mut limit = heapless::String::<6>::new();
    let _ = limit.push(if step.target == Target::Pressure { 'F' } else { 'P' });
    match step.limit {
        Some(value) => write_value(&mut limit, Target::Pressure, value),
        None => {
            let _ = limit.push_str("--");
        }
    }
    while row.len() + limit.len() < ROW_WIDTH {
        let _ = row.push(' ');
    }
    let start = row.len();
    let _ = row.push_str(&limit);
    mark(row, start, Field::Limit);
    blinking
}

fn write_value<const N: usize>(row: &mut heapless::String<N>, target: Target, stored: u16) {
    let _ = match target {
        Target::Duty => write!(row, "{stored}"),
        Target::Pressure | Target::Flow => write!(row, "{}.{}", stored / 10, stored % 10),
    };
}

/// `RAMP OVER 15s`. Returns the row and columns of the blinking value.
fn ramp_row(
    row: &mut heapless::String<ROW_WIDTH>,
    over: Over,
    field: Field,
) -> Option<(usize, Range<usize>)> {
    let (value, unit) = match over {
        Over::Seconds(value) => (value, "s"),
        Over::Millilitres(value) => (value, "ml"),
    };
    let _ = row.push_str("RAMP OVER ");
    let number = row.len();
    let _ = write!(row, "{value}");
    let letters = row.len();
    let _ = row.push_str(unit);
    match field {
        Field::Over => Some((1, number..letters)),
        Field::OverWhat => Some((1, letters..row.len())),
        _ => None,
    }
}

/// `>10s   --ml  --g`. An amount taken over from a later step is marked with `=`.
fn amounts(
    row: &mut heapless::String<ROW_WIDTH>,
    lead: char,
    seconds: Option<u16>,
    millilitres: Option<(u16, bool)>,
    grams: Option<(u16, bool)>,
    field: Field,
) -> Option<(usize, Range<usize>)> {
    let mut text = heapless::String::<4>::new();
    let _ = match seconds {
        Some(seconds) => write!(text, "{seconds}s"),
        None => write!(text, "--s"),
    };
    let _ = write!(row, "{lead}{text:<4}");
    for (amount, unit) in [(millilitres, "ml"), (grams, "g")] {
        let _ = match amount {
            Some((value, later)) => {
                let mark = if later { "=" } else { "" };
                let mut text = heapless::String::<4>::new();
                let _ = write!(text, "{mark}{value}");
                write!(row, "{text:>4}{unit}")
            }
            None => write!(row, "  --{unit}"),
        };
    }
    match field {
        Field::Seconds => Some((1, 1..5)),
        Field::Millilitres => Some((1, 5..11)),
        Field::Grams => Some((1, 11..16)),
        _ => None,
    }
}

const _: () = assert!(MAX_STEPS < 10, "a step number is one character");

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use crate::tests::{plan, step};
    use alloc::vec;
    use std::string::ToString;
    use variegated_controller_types::{
        RoutineType, ShotAnnotation, ShotAnnotationKey, ShotAnnotationValue,
    };

    fn editor() -> Editor {
        Editor::open(None, 1).unwrap()
    }

    fn edit(plan: ShotPlan) -> Editor {
        Editor::open(Some(&plan.to_routine("Test")), 1).unwrap()
    }

    fn text(editor: &Editor) -> [std::string::String; 2] {
        editor.rows().text.map(|row| row.to_string())
    }

    fn press(editor: &mut Editor, times: usize, edit: Edit) {
        for _ in 0..times {
            editor.handle(edit);
        }
    }

    #[test]
    fn the_first_screen_is_when_the_shot_stops() {
        assert_eq!(text(&editor()), ["STOP SHOT AT", " --s   80ml  --g"]);
    }

    #[test]
    fn button_three_walks_through_every_value_and_screen() {
        let mut editor = editor();
        press(&mut editor, 3, Edit::Next);
        assert_eq!(editor.screen(), Screen::Step(0));
        assert_eq!(text(&editor), ["1P 9.0b     F4.0", ">--s   --ml  --g"]);
        press(&mut editor, 6, Edit::Next);
        assert_eq!(text(&editor), ["2 ADD STEP", "FN = SAVE"]);
        // And back again with button 4.
        editor.handle(Edit::Previous);
        assert_eq!((editor.screen(), editor.field()), (Screen::Step(0), Field::Grams));
    }

    #[test]
    fn button_four_on_the_very_first_value_leaves() {
        assert_eq!(editor().handle(Edit::Previous), Outcome::Discard);
    }

    #[test]
    fn a_new_step_needs_the_old_one_to_end() {
        let mut editor = editor();
        press(&mut editor, 2, Edit::NextScreen);
        editor.handle(Edit::Next);
        assert_eq!(text(&editor)[1], "SET AN END");
        editor.handle(Edit::Change(10));
        assert_eq!(text(&editor)[1], ">1s    --ml  --g");
        editor.handle(Edit::NextScreen);
        editor.handle(Edit::Change(1));
        assert_eq!(text(&editor)[0], "2 ADD PROG");
        editor.handle(Edit::Next);
        assert_eq!(text(&editor)[0], "2P 9.0>9.0  F4.0");
        assert_eq!(text(&editor)[1], "RAMP OVER 10s");
        assert_eq!(editor.handle(Edit::Save), Outcome::Save);
        assert_eq!(editor.plan().steps.len(), 2);
    }

    #[test]
    fn amounts_only_go_up_from_step_to_step() {
        let mut first = step(Target::Pressure, 30);
        first.until.millilitres = Some(20);
        let mut second = step(Target::Pressure, 60);
        second.until.seconds = Some(5);
        let mut third = step(Target::Pressure, 90);
        third.until.millilitres = Some(40);
        let stop = Until { millilitres: Some(80), ..Until::default() };
        let mut editor = edit(plan(stop, &[first, second, third]));
        press(&mut editor, 2, Edit::NextScreen);
        assert_eq!(text(&editor)[1], ">5s   =40ml  --g");
        press(&mut editor, 4, Edit::Next);
        assert_eq!(editor.field(), Field::Millilitres);
        // The first press takes over the value of the step before.
        editor.handle(Edit::Change(1));
        assert_eq!(editor.plan().steps[1].until.millilitres, Some(20));
        editor.handle(Edit::Change(100));
        assert_eq!(editor.plan().steps[1].until.millilitres, Some(40));
        editor.handle(Edit::Change(-100));
        assert_eq!(editor.plan().steps[1].until.millilitres, Some(20));
        editor.handle(Edit::Change(-1));
        assert_eq!(editor.plan().steps[1].until.millilitres, None);
    }

    #[test]
    fn a_program_says_what_it_ramps_over_and_then_when_to_go_on() {
        let mut first = step(Target::Pressure, 30);
        first.until.millilitres = Some(30);
        let mut program = step(Target::Pressure, 90);
        program.ramp = Some(Ramp { to: 40, over: Over::Seconds(15) });
        program.limit = Some(40);
        let last = step(Target::Pressure, 40);
        let stop = Until { millilitres: Some(80), ..Until::default() };
        let mut editor = edit(plan(stop, &[first, program, last]));
        press(&mut editor, 2, Edit::NextScreen);
        assert_eq!(text(&editor), ["2P 9.0>4.0  F4.0", "RAMP OVER 15s"]);
        press(&mut editor, 4, Edit::Next);
        assert_eq!(editor.field(), Field::OverWhat);
        assert_eq!(editor.rows().dark().text[1].as_str(), "RAMP OVER 15 ");
        editor.handle(Edit::Change(1));
        editor.handle(Edit::Next);
        // Its own ml, so not held back by the 30 before it or the 80 after.
        editor.handle(Edit::Change(-100));
        assert_eq!(text(&editor)[1], "RAMP OVER 1ml");
        editor.handle(Edit::Change(39));

        editor.handle(Edit::Next);
        assert_eq!(text(&editor), ["2 NEXT STEP AT", " --s   --ml  --g"]);
        // From the start of the shot, so these do begin at the 30 before it.
        editor.handle(Edit::Next);
        editor.handle(Edit::Change(1));
        assert_eq!(text(&editor)[1], " --s   30ml  --g");
        editor.handle(Edit::Change(-1));
        assert_eq!(text(&editor)[1], " --s   --ml  --g");

        // The last step has no such screen, whichever way it is reached.
        editor.handle(Edit::NextScreen);
        assert_eq!(editor.screen(), Screen::Step(2));
        editor.handle(Edit::Previous);
        assert_eq!((editor.screen(), editor.field()), (Screen::NextAt(1), Field::Grams));
        assert_eq!(editor.handle(Edit::Save), Outcome::Save);
        assert_eq!(editor.plan().steps[1].ramp, Some(Ramp { to: 40, over: Over::Millilitres(40) }));
    }

    #[test]
    fn a_last_program_just_holds() {
        let mut program = step(Target::Pressure, 90);
        program.ramp = Some(Ramp { to: 40, over: Over::Seconds(15) });
        let mut editor = edit(plan(Until::default(), &[program]));
        press(&mut editor, 2, Edit::NextScreen);
        assert_eq!(editor.screen(), Screen::Add);
        // Something added behind it starts when the ramp is done.
        editor.handle(Edit::Next);
        assert_eq!(editor.screen(), Screen::Step(1));
        assert_eq!(editor.handle(Edit::Save), Outcome::Save);

        // One that got an end on the web page does show it.
        program.until.seconds = Some(15);
        let mut editor = edit(plan(Until::default(), &[program]));
        press(&mut editor, 2, Edit::NextScreen);
        assert_eq!(text(&editor), ["1 END STEP AT", " 15s   --ml  --g"]);
    }

    /// A shot from the web page has more to it than these screens show.
    #[test]
    fn what_is_not_shown_is_kept() {
        let timed = |value| {
            let mut timed = step(Target::Pressure, value);
            timed.until.seconds = Some(8);
            timed
        };
        let stop = Until { millilitres: Some(80), ..Until::default() };
        let mut web = plan(stop, &[timed(30), timed(60), timed(90)]).to_routine("Turbo");
        web.routine_type = RoutineType::UserDefined;
        web.shot_annotations = vec![ShotAnnotation {
            key: ShotAnnotationKey::Beans,
            value: ShotAnnotationValue::Number(1.0),
        }];
        for (step, text) in web.steps.iter_mut().zip(["Fill", "Rise", "Hold"]) {
            step.description = Some(text.to_string());
            step.exits[0].description = Some("Enough".to_string());
        }
        web.finally.clear();
        let mut editor = Editor::open(Some(&web), 1).unwrap();
        let bytes = |routine: &Routine| postcard::to_allocvec(routine).unwrap();
        assert_eq!(bytes(&editor.routine()), bytes(&web), "saving without a change changes nothing");

        // Out goes the first step, and the second gets another pressure.
        editor.handle(Edit::NextScreen);
        editor.handle(Edit::Change(-1));
        editor.handle(Edit::Next);
        editor.handle(Edit::Next);
        editor.handle(Edit::Change(5));
        let saved = editor.routine();
        assert_eq!(ShotPlan::from_routine(&saved).unwrap().steps[0].value, 65);
        assert_eq!((saved.name.as_str(), saved.routine_type), ("Turbo", web.routine_type));
        assert_eq!(saved.shot_annotations, web.shot_annotations);
        let texts: std::vec::Vec<_> = saved.steps.iter().map(|step| step.description.as_deref()).collect();
        assert_eq!(texts, [Some("Rise"), Some("Hold")]);
        assert_eq!(saved.steps[0].exits[0].description.as_deref(), Some("Enough"));
    }

    #[test]
    fn deleting_the_only_step_brings_back_the_default() {
        let mut changed = ShotPlan::default_for(1);
        changed.steps[0].value = 60;
        let mut editor = edit(changed);
        editor.handle(Edit::NextScreen);
        editor.handle(Edit::Change(-1));
        assert_eq!(text(&editor), ["1 DELETE ?", "3 = YES"]);
        editor.handle(Edit::Next);
        assert_eq!(editor.plan(), &ShotPlan::default_for(1));
    }

    #[test]
    fn the_widest_values_fit() {
        let mut wide = step(Target::Pressure, 105);
        wide.ramp = Some(Ramp { to: 100, over: Over::Millilitres(250) });
        wide.limit = Some(40);
        wide.until = Until { seconds: Some(120), ..Until::default() };
        let mut later = step(Target::Duty, 100);
        later.ramp = Some(Ramp { to: 100, over: Over::Seconds(120) });
        later.limit = Some(105);
        later.until = Until { seconds: Some(120), millilitres: Some(110), grams: Some(110) };
        let last = step(Target::Pressure, 90);
        let mut editor = edit(plan(Until::default(), &[wide, later, last]));
        editor.handle(Edit::NextScreen);
        assert_eq!(text(&editor), ["1P 10.5>10.0F4.0", "RAMP OVER 250ml"]);
        editor.handle(Edit::NextScreen);
        assert_eq!(text(&editor), ["1 NEXT STEP AT", " 120s=110ml=110g"]);
        editor.handle(Edit::NextScreen);
        assert_eq!(text(&editor), ["2D 100>100 P10.5", "RAMP OVER 120s"]);
    }

    #[test]
    fn the_blinking_value_goes_dark() {
        let mut editor = editor();
        editor.handle(Edit::Next);
        assert_eq!(editor.rows().dark().text[1].as_str(), " --s         --g");
    }
}
