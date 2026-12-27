//! Editing a [`ShotPlan`] with four buttons on two rows of sixteen characters.
//!
//! One screen per step and one blinking value, no menus. The caller hands in what the buttons
//! mean ([`Edit`]) and draws [`Editor::rows`]; this has no clock and no display of its own.

use crate::{PlanStep, ShotPlan, Target, Until, MAX_STEPS};
use core::fmt::Write;
use core::ops::Range;

/// Characters on one display row.
pub const ROW_WIDTH: usize = 16;

/// Longest stop or step in seconds: no shot runs longer than this anyway.
const MAX_SECONDS: u16 = 120;
/// Largest ml and weight.
const MAX_AMOUNT: u16 = 250;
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
    Add,
}

/// The value that blinks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Target,
    Value,
    /// Only for a program.
    End,
    Limit,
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
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Editor {
    plan: ShotPlan,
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
    pub fn new(plan: ShotPlan, fallback: ShotPlan) -> Self {
        let plan = if plan.steps.is_empty() { fallback.clone() } else { plan };
        Self {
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
        self.screen = Screen::Step(index);
        self.field = Field::Seconds;
        self.missing_end = true;
    }

    /// The fields of the current screen, in the order button 3 visits them.
    fn fields(&self) -> &'static [Field] {
        use Field::*;
        match self.screen {
            Screen::Stop => &[Seconds, Millilitres, Grams],
            Screen::Step(index) if self.plan.steps[index].end.is_some() => {
                &[Target, Value, End, Limit, Seconds, Millilitres, Grams]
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

    fn next_screen(&mut self) {
        self.deleting = false;
        let to = match self.screen {
            Screen::Stop => Screen::Step(0),
            Screen::Step(index) if index + 1 < self.plan.steps.len() => Screen::Step(index + 1),
            // Nothing to add when full, so go round to the start.
            Screen::Step(_) if self.plan.steps.is_full() => Screen::Stop,
            Screen::Step(_) => Screen::Add,
            Screen::Add => Screen::Stop,
        };
        // A step that has others after it needs an end, so don't walk away from one without. The
        // last step gets checked when something is added behind it.
        if let Screen::Step(index) = self.screen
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
        self.screen = match self.screen {
            Screen::Stop => return Outcome::Discard,
            Screen::Step(0) => Screen::Stop,
            Screen::Step(index) => Screen::Step(index - 1),
            Screen::Add => Screen::Step(self.plan.steps.len() - 1),
        };
        let fields = self.fields();
        self.field = fields[fields.len() - 1];
        Outcome::Editing
    }

    fn add(&mut self) {
        let last = self.plan.steps.len() - 1;
        // The step that was last may have run until the end of the shot. Now it cannot.
        if self.plan.needs_an_end(last) || self.plan.steps[last].until.is_never() {
            return self.ask_for_an_end(last);
        }
        let before = self.plan.steps[last];
        let value = before.end.unwrap_or(before.value);
        let step = PlanStep {
            target: before.target,
            value,
            end: self.add_program.then_some(value),
            limit: before.limit,
            until: Until::default(),
        };
        if self.plan.steps.push(step).is_ok() {
            self.enter(Screen::Step(last + 1));
            self.add_program = false;
        }
    }

    fn delete(&mut self) {
        self.deleting = false;
        let Screen::Step(index) = self.screen else { return };
        if self.plan.steps.len() == 1 {
            self.plan = self.fallback.clone();
            return self.enter(Screen::Stop);
        }
        self.plan.steps.remove(index);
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
            Screen::Step(index) => self.change_step(index, by),
        }
    }

    fn change_step(&mut self, index: usize, by: i16) {
        // How far this step's amounts may go: they count from the start of the shot, so they lie
        // between those of the steps around it. The ml of a program are its own, so they are free.
        let bounds = |amount: fn(&PlanStep) -> Option<u16>, stop: Option<u16>| {
            let before = self.plan.steps[..index].iter().rev().find_map(amount);
            let after = self.plan.steps[index + 1..].iter().find_map(amount);
            let lowest = before.unwrap_or(1);
            let highest = after.or(stop).unwrap_or(MAX_AMOUNT);
            (lowest, highest.max(lowest))
        };
        let millilitres = if self.plan.steps[index].end.is_some() {
            (1, MAX_AMOUNT)
        } else {
            bounds(PlanStep::total_millilitres, self.plan.stop.millilitres)
        };
        let grams = bounds(|step| step.until.grams, self.plan.stop.grams);

        let step = &mut self.plan.steps[index];
        match self.field {
            Field::Target => self.change_target(index, by > 0),
            Field::Value => step.value = clamped(step.value, by, value_range(step.target)),
            Field::End => {
                if let Some(end) = &mut step.end {
                    *end = clamped(*end, by, value_range(step.target));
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
            step.end = step.end.map(|_| usual);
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
                    self.plan.stop.millilitres.map(|value| (value, "")),
                    self.plan.stop.grams.map(|value| (value, "")),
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
                let taken_over = |(value, later): (u16, bool)| (value, if later { "=" } else { "" });
                let millilitres = match (step.end, step.until.millilitres) {
                    (Some(_), Some(own)) => Some((own, "+")),
                    _ => self.plan.millilitres_of(index).map(taken_over),
                };
                let amounts = amounts(
                    &mut bottom,
                    '>',
                    step.until.seconds,
                    millilitres,
                    self.plan.grams_of(index).map(taken_over),
                    self.field,
                );
                blinking = blinking.or(amounts);
                if self.missing_end {
                    bottom.clear();
                    let _ = bottom.push_str("SET AN END");
                    blinking = Some((1, 0..10));
                }
            }
        }
        Rows { text: [top, bottom], blinking }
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
    match step.end {
        Some(end) => {
            let _ = row.push('>');
            let start = row.len();
            write_value(row, step.target, end);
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

/// `>10s   --ml  --g`. Each amount comes with its mark: `=` when it is taken over from a later step,
/// `+` for the ml of a program, which come on top of what the shot already had.
fn amounts(
    row: &mut heapless::String<ROW_WIDTH>,
    lead: char,
    seconds: Option<u16>,
    millilitres: Option<(u16, &str)>,
    grams: Option<(u16, &str)>,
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
            Some((value, mark)) => {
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
    use std::string::ToString;

    fn editor() -> Editor {
        Editor::new(ShotPlan::default_for(1), ShotPlan::default_for(1))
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
        // The program has nothing to ramp over yet.
        assert_eq!(editor.handle(Edit::Save), Outcome::Editing);
        assert_eq!(text(&editor)[1], "SET AN END");
        editor.handle(Edit::Change(1));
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
        let mut editor = Editor::new(plan(stop, &[first, second, third]), ShotPlan::default_for(0));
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
    fn a_program_counts_its_own_ml() {
        let mut first = step(Target::Pressure, 30);
        first.until.millilitres = Some(30);
        let mut program = step(Target::Pressure, 90);
        program.end = Some(40);
        let stop = Until { millilitres: Some(80), ..Until::default() };
        let mut editor = Editor::new(plan(stop, &[first, program]), ShotPlan::default_for(0));
        press(&mut editor, 2, Edit::NextScreen);
        press(&mut editor, 5, Edit::Next);
        assert_eq!(editor.field(), Field::Millilitres);
        // From 1, not from the 30 of the step before it.
        editor.handle(Edit::Change(1));
        editor.handle(Edit::Change(19));
        assert_eq!(text(&editor)[1], ">--s  +20ml  --g");
        // A held button stops at the lowest value; one press more is off.
        editor.handle(Edit::Change(-100));
        assert_eq!(text(&editor)[1], ">--s   +1ml  --g");
        editor.handle(Edit::Change(-1));
        assert_eq!(text(&editor)[1], ">--s   --ml  --g");
    }

    #[test]
    fn deleting_the_only_step_brings_back_the_default() {
        let mut changed = ShotPlan::default_for(1);
        changed.steps[0].value = 60;
        let mut editor = Editor::new(changed, ShotPlan::default_for(1));
        editor.handle(Edit::NextScreen);
        editor.handle(Edit::Change(-1));
        assert_eq!(text(&editor), ["1 DELETE ?", "3 = YES"]);
        editor.handle(Edit::Next);
        assert_eq!(editor.plan(), &ShotPlan::default_for(1));
    }

    #[test]
    fn the_widest_values_fit() {
        let mut wide = step(Target::Pressure, 105);
        wide.end = Some(100);
        wide.limit = Some(40);
        wide.until = Until { seconds: Some(120), ..Until::default() };
        let mut later = step(Target::Duty, 100);
        later.end = Some(100);
        later.limit = Some(105);
        later.until = Until { seconds: Some(120), millilitres: Some(110), grams: Some(110) };
        let mut last = step(Target::Pressure, 90);
        last.until = Until { seconds: None, millilitres: Some(110), grams: Some(110) };
        let steps = plan(Until::default(), &[wide, later, last]);
        let mut editor = Editor::new(steps, ShotPlan::default_for(0));
        editor.handle(Edit::NextScreen);
        assert_eq!(text(&editor), ["1P 10.5>10.0F4.0", ">120s=110ml=110g"]);
        press(&mut editor, 6, Edit::Next);
        editor.handle(Edit::Next);
        assert_eq!(text(&editor), ["2D 100>100 P10.5", ">120s+110ml 110g"]);
    }

    #[test]
    fn the_blinking_value_goes_dark() {
        let mut editor = editor();
        editor.handle(Edit::Next);
        assert_eq!(editor.rows().dark().text[1].as_str(), " --s         --g");
    }
}
