//! Editing a [`ShotPlan`] with four buttons on two rows of sixteen characters.
//!
//! First when the shot stops, then a list of its steps. From that list a step is opened, deleted or
//! added; an open one has two screens, what it holds and when it goes on, and then it is back to
//! the list. One value blinks at a time.
//!
//! ```text
//! STOP SHOT AT       1P 3.0b     >10s   2P 9.0>4.0  F4.0   CNT:F<1.0 P>10.5
//!  --s   80ml  36g   2P 9.0>4.0 >30ml   RAMP OVER 15s       10s    30ml  --g
//! ```
//!
//! The caller hands in what the buttons mean ([`Edit`]) and draws [`Editor::rows`]; this has no
//! clock and no display of its own.

use crate::{button_shot_name, Over, PlanStep, Ramp, ShotPlan, Target, Until, When, MAX_STEPS};
use core::fmt::Write;
use core::ops::Range;
use variegated_controller_types::Routine;

/// Characters on one display row.
pub const ROW_WIDTH: usize = 16;

/// Longest stop or step in seconds: no shot runs longer than this anyway.
const MAX_SECONDS: u16 = 120;
/// Largest ml and weight.
const MAX_AMOUNT: u16 = 250;
/// What a new ramp takes.
const USUAL_RAMP: Over = Over::Seconds(10);
/// Pressures and flows in tenths. The pump stops by itself at 11.5 bar.
const PRESSURE: Range<u16> = 5..110;
const FLOW: Range<u16> = 5..99;
const DUTY: Range<u16> = 0..100;
/// Slowest pump speed that surely turns. Below it there is only 0: a rest, with the group open so
/// that the puck keeps its pressure. The boiler guard keeps the pump turning slowly then.
const SLOWEST: u16 = 10;
/// What a step may wait for. Lower than what it may ask for: "under 0.3 ml/s" is a fine end.
const WAIT_PRESSURE: Range<u16> = 1..110;
const WAIT_FLOW: Range<u16> = 1..99;
/// Where a condition starts when it is switched on.
const USUAL_WAIT_FLOW: u16 = 10;
const USUAL_WAIT_PRESSURE: u16 = 30;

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
    /// When the shot stops.
    Stop,
    /// The steps, and a last line to add one.
    List,
    /// What a step holds.
    Target(usize),
    /// When a step goes on to the next.
    Continue(usize),
}

/// The value that blinks. In the list that is a line, and there is no field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Field {
    Target,
    Value,
    /// Where a ramp ends up, or `--` for no ramp.
    End,
    Limit,
    /// Seconds or ml. Only with a ramp.
    OverWhat,
    /// How many of them.
    Over,
    Seconds,
    Millilitres,
    Grams,
    /// Off, below or above.
    FlowWhen,
    Flow,
    PressureWhen,
    Pressure,
}

/// Room for the fields of any screen.
type Fields = heapless::Vec<Field, 8>;

/// What to do with the step that was picked from the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Choice {
    Edit,
    Delete,
}

type Row = heapless::String<ROW_WIDTH>;

/// Two rows of text, and which part of which row blinks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rows {
    pub text: [Row; 2],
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
    /// Position in the list. One past the last step is `ADD STEP`.
    line: usize,
    /// Asked about the step on that line.
    choice: Option<Choice>,
    /// The last step only needs an end because another one is to follow it.
    adding: bool,
    /// This step was left without an end; its second row says so until it is touched.
    missing_end: bool,
    /// What the ramp that was just switched off took, for when it is switched on again.
    usual_ramp: Over,
}

impl Editor {
    /// Edit what is stored on a button, or that button's default when nothing is. `None` for a shot
    /// these screens can't show completely.
    pub fn open(stored: Option<&Routine>, button: usize) -> Option<Self> {
        let fallback = ShotPlan::default_for(button);
        match stored {
            Some(stored) => {
                let (plan, origins) = ShotPlan::read(stored)?;
                Some(Self::new(plan, &origins, fallback, stored.clone()))
            }
            None => {
                let stored = fallback.to_routine(&button_shot_name(button));
                Some(Self::new(fallback.clone(), &[0], fallback, stored))
            }
        }
    }

    fn new(plan: ShotPlan, origins: &[usize], fallback: ShotPlan, stored: Routine) -> Self {
        Self {
            origins: origins.iter().copied().map(Some).collect(),
            stored,
            plan,
            fallback,
            screen: Screen::Stop,
            field: Field::Seconds,
            line: 0,
            choice: None,
            adding: false,
            missing_end: false,
            usual_ramp: USUAL_RAMP,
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
        // Asking for a scale first is something the web page can choose for any weight.
        let weighs = self.plan.steps.iter().any(|step| step.until.grams.is_some());
        if weighs && routine.prerequisites.is_empty() {
            routine.prerequisites = self.stored.prerequisites.clone();
        }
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

    /// Whether holding button 1 or 2 keeps going. Racing through P, F and D, or a list, is no use to
    /// anyone.
    pub fn repeats(&self) -> bool {
        use Field::*;
        self.screen != Screen::List && !matches!(self.field, Target | OverWhat | FlowWhen | PressureWhen)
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
        self.plan.settle();
        Outcome::Editing
    }

    fn save(&mut self) -> Outcome {
        self.adding = false;
        match (0..self.plan.steps.len()).find(|index| self.plan.needs_an_end(*index)) {
            Some(index) => {
                self.ask_for_an_end(index);
                Outcome::Editing
            }
            None => Outcome::Save,
        }
    }

    fn ask_for_an_end(&mut self, index: usize) {
        self.enter(Screen::Continue(index));
        self.missing_end = true;
    }

    /// The fields of the current screen, in the order button 3 visits them.
    fn fields(&self) -> Fields {
        use Field::*;
        let mut fields = Fields::new();
        let mut add = |some: &[Field]| fields.extend(some.iter().copied());
        match self.screen {
            Screen::List => {}
            Screen::Stop => add(&[Seconds, Millilitres, Grams]),
            Screen::Target(index) => {
                add(&[Target, Value, End, Limit]);
                if self.plan.steps[index].ramp.is_some() {
                    add(&[OverWhat, Over]);
                }
            }
            // The usual ones first, although they are on the second row.
            Screen::Continue(index) => {
                let step = &self.plan.steps[index];
                add(&[Seconds, Millilitres, Grams, FlowWhen]);
                if step.flow.is_some() {
                    add(&[Flow]);
                }
                add(&[PressureWhen]);
                if step.pressure.is_some() {
                    add(&[Pressure]);
                }
            }
        }
        fields
    }

    fn field_position(&self, fields: &Fields) -> usize {
        fields.iter().position(|field| *field == self.field).unwrap_or(0)
    }

    fn next(&mut self) {
        if self.screen == Screen::List {
            return match self.choice {
                None if self.line == self.plan.steps.len() => self.add(),
                None => self.choice = Some(Choice::Edit),
                Some(Choice::Edit) => self.enter(Screen::Target(self.line)),
                Some(Choice::Delete) => self.delete(),
            };
        }
        let fields = self.fields();
        match fields.get(self.field_position(&fields) + 1) {
            Some(field) => self.field = *field,
            None => self.next_screen(),
        }
    }

    fn next_screen(&mut self) {
        match self.screen {
            Screen::Stop => self.show_line(0),
            Screen::List if self.line == self.plan.steps.len() => self.add(),
            Screen::List => self.enter(Screen::Target(self.line)),
            Screen::Target(index) => self.enter(Screen::Continue(index)),
            Screen::Continue(_) if self.adding => self.add(),
            // A step that has others after it needs an end, so don't walk away from one without.
            Screen::Continue(index) if self.plan.needs_an_end(index) => self.ask_for_an_end(index),
            Screen::Continue(index) => self.show_line(index + 1),
        }
    }

    fn enter(&mut self, screen: Screen) {
        self.screen = screen;
        self.choice = None;
        self.usual_ramp = USUAL_RAMP;
        if let Some(first) = self.fields().first() {
            self.field = *first;
        }
    }

    /// The list, on this line or the nearest there is.
    fn show_line(&mut self, line: usize) {
        self.adding = false;
        self.line = line.min(self.lines() - 1);
        self.enter(Screen::List);
    }

    /// Lines in the list. A full shot has nothing to add.
    fn lines(&self) -> usize {
        self.plan.steps.len() + if self.plan.steps.is_full() { 0 } else { 1 }
    }

    fn previous(&mut self) -> Outcome {
        let fields = self.fields();
        let at = self.field_position(&fields);
        if at > 0 {
            self.field = fields[at - 1];
            return Outcome::Editing;
        }
        match self.screen {
            Screen::Stop => return Outcome::Discard,
            Screen::List if self.choice.is_some() => self.choice = None,
            Screen::List => self.enter_at_end(Screen::Stop),
            Screen::Target(index) => self.show_line(index),
            // Not adding one after all.
            Screen::Continue(index) if self.adding => self.show_line(index + 1),
            Screen::Continue(index) => self.enter_at_end(Screen::Target(index)),
        }
        Outcome::Editing
    }

    fn enter_at_end(&mut self, screen: Screen) {
        self.enter(screen);
        if let Some(last) = self.fields().last() {
            self.field = *last;
        }
    }

    fn add(&mut self) {
        let last = self.plan.steps.len() - 1;
        // The step that was last may have run until the end of the shot. Now it cannot.
        if !self.plan.says_when(last) {
            self.adding = true;
            return self.ask_for_an_end(last);
        }
        self.adding = false;
        let before = self.plan.steps[last];
        let value = before.ramp.map_or(before.value, |ramp| ramp.to);
        let step = PlanStep { limit: before.limit, ..PlanStep::holding(before.target, value) };
        if self.plan.steps.push(step).is_ok() {
            let _ = self.origins.push(None);
            self.enter(Screen::Target(last + 1));
        }
    }

    fn delete(&mut self) {
        if self.plan.steps.len() == 1 {
            self.plan = self.fallback.clone();
            self.origins = self.plan.steps.iter().map(|_| None).collect();
        } else {
            self.plan.steps.remove(self.line);
            self.origins.remove(self.line);
        }
        self.show_line(self.line);
    }

    fn change(&mut self, by: i16) {
        if by == 0 {
            return;
        }
        match self.screen {
            Screen::Stop => {
                let stop = &mut self.plan.stop;
                match self.field {
                    Field::Seconds => adjust(&mut stop.seconds, by, 1, MAX_SECONDS),
                    Field::Millilitres => adjust(&mut stop.millilitres, by, 1, MAX_AMOUNT),
                    Field::Grams => adjust(&mut stop.grams, by, 1, MAX_AMOUNT),
                    _ => {}
                }
            }
            Screen::List => match &mut self.choice {
                Some(choice) => {
                    *choice = if *choice == Choice::Edit { Choice::Delete } else { Choice::Edit }
                }
                None => {
                    let line = self.line.saturating_add_signed(by.signum() as isize);
                    self.line = line.min(self.lines() - 1);
                }
            },
            Screen::Target(index) => self.change_target(index, by),
            Screen::Continue(index) => self.change_end(index, by),
        }
    }

    fn change_target(&mut self, index: usize, by: i16) {
        let starts_anywhere = self.plan.start_of(index).is_none();
        let step = &mut self.plan.steps[index];
        match self.field {
            Field::Target => {
                const ORDER: [Target; 3] = [Target::Pressure, Target::Flow, Target::Duty];
                step.target = ORDER[(step.target as usize + if by > 0 { 1 } else { 2 }) % 3];
                // The old numbers mean something else now, so start from the usual ones.
                step.value = match step.target {
                    Target::Pressure => 90,
                    Target::Flow => 20,
                    Target::Duty => 100,
                };
                step.ramp = None;
                step.limit = Some(if step.target == Target::Pressure { 40 } else { 90 });
            }
            // A ramp that carried on from the step before now starts at a value of its own.
            Field::Value => {
                step.carries_on = false;
                step.value = changed(step.value, by, step.target);
            }
            // No ramp is the same as one that ends where it starts. So `--` lies between ending
            // higher and ending lower, and both are one press away.
            Field::End => {
                let to = step.ramp.map_or(step.value, |ramp| ramp.to);
                let to = changed(to, by, step.target);
                let over = step.ramp.map_or(self.usual_ramp, |ramp| ramp.over);
                self.usual_ramp = over;
                step.ramp = (starts_anywhere || to != step.value).then_some(Ramp { to, over });
            }
            // A ramp over ml needs a value to start from.
            Field::OverWhat if starts_anywhere => {}
            Field::OverWhat => {
                if let Some(ramp) = &mut step.ramp {
                    // The number stays, as far as it can.
                    ramp.over = match ramp.over {
                        Over::Seconds(value) => Over::Millilitres(value),
                        Over::Millilitres(value) => Over::Seconds(value.min(MAX_SECONDS)),
                    };
                }
            }
            Field::Over => match step.ramp.as_mut().map(|ramp| &mut ramp.over) {
                Some(Over::Seconds(value)) => *value = clamped(*value, by, 1..MAX_SECONDS),
                Some(Over::Millilitres(value)) => *value = clamped(*value, by, 1..MAX_AMOUNT),
                None => {}
            },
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
            _ => {}
        }
    }

    fn change_end(&mut self, index: usize, by: i16) {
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
            Field::Seconds => adjust(&mut step.until.seconds, by, 1, MAX_SECONDS),
            Field::Millilitres => adjust(&mut step.until.millilitres, by, millilitres.0, millilitres.1),
            Field::Grams => adjust(&mut step.until.grams, by, grams.0, grams.1),
            Field::FlowWhen => step.flow = other_side(step.flow, by, USUAL_WAIT_FLOW),
            Field::Flow => step.flow = moved(step.flow, by, WAIT_FLOW),
            Field::PressureWhen => step.pressure = other_side(step.pressure, by, USUAL_WAIT_PRESSURE),
            Field::Pressure => step.pressure = moved(step.pressure, by, WAIT_PRESSURE),
            _ => {}
        }
    }

    /// What the display shows now.
    pub fn rows(&self) -> Rows {
        let mut top = Row::new();
        let mut bottom = Row::new();
        let mut blinking;
        match self.screen {
            Screen::Stop => {
                let _ = top.push_str("STOP SHOT AT");
                let stop = &self.plan.stop;
                let own = |value: Option<u16>| value.map(|value| (value, false));
                blinking =
                    amounts(&mut bottom, stop.seconds, own(stop.millilitres), own(stop.grams), self.field);
            }
            Screen::List => {
                // The chosen line on top, as long as there is one to put below it.
                let first = self.line.min(self.lines() - 2);
                let selected = self.line - first;
                top = self.list_row(first);
                bottom = self.list_row(first + 1);
                let row = if selected == 0 { &mut top } else { &mut bottom };
                let columns = match self.choice {
                    Some(choice) => self.choice_row(row, choice),
                    None => 0..row.len(),
                };
                blinking = Some((selected, columns));
            }
            Screen::Target(index) => {
                let step = &self.plan.steps[index];
                blinking = step_row(&mut top, index, step, self.plan.start_of(index), self.field).map(|columns| (0, columns));
                if let Some(ramp) = &step.ramp {
                    blinking = blinking.or(ramp_row(&mut bottom, ramp.over, self.field));
                }
            }
            Screen::Continue(index) => {
                let last = index + 1 == self.plan.steps.len() && !self.adding;
                let step = &self.plan.steps[index];
                blinking = conditions_row(&mut top, if last { "END:" } else { "CNT:" }, step, self.field)
                    .map(|columns| (0, columns));
                let (millilitres, grams) = (self.plan.millilitres_of(index), self.plan.grams_of(index));
                blinking = blinking.or(amounts(
                    &mut bottom,
                    step.until.seconds,
                    millilitres,
                    grams,
                    self.field,
                ));
            }
        }
        if self.missing_end {
            bottom.clear();
            let _ = bottom.push_str("SET AN END");
            blinking = Some((1, 0..10));
        }
        Rows { text: [top, bottom], blinking }
    }

    /// `2P 9.0>4.0 >30ml`: a step, and on the right what makes it go on.
    fn list_row(&self, line: usize) -> Row {
        let Some(step) = self.plan.steps.get(line) else {
            return Row::try_from("ADD STEP").unwrap_or_default();
        };
        let (reason, more) = self.reason(line);
        let more = if more { "+" } else { "" };
        // Of a flow or pressure the sign is already in the text, and `=` stands in its place.
        let lead = if reason.starts_with(|first: char| first.is_ascii_digit() || first == '?' || first == 'R') {
            ">"
        } else {
            ""
        };
        // The widest steps leave little room. First the `>` goes, then the space after the letter,
        // and at last only the `+` is left, to say that there is something.
        for (gap, lead, reason, more) in [
            (" ", lead, reason.as_str(), more),
            (" ", "", reason.as_str(), more),
            ("", "", reason.as_str(), more),
        ] {
            let mut row = self.short_step(line, step, gap);
            let width = lead.len() + reason.len() + more.len();
            if width == 0 {
                return row;
            }
            if row.len() + 1 + width <= ROW_WIDTH {
                let _ = write!(row, "{:>1$}", "", ROW_WIDTH - width - row.len());
                let _ = write!(row, "{lead}{reason}{more}");
                return row;
            }
        }
        let mut row = self.short_step(line, step, "");
        let _ = write!(row, "{:>1$}", "+", ROW_WIDTH - row.len());
        row
    }

    /// The first thing that makes a step go on, and whether there are more.
    fn reason(&self, index: usize) -> (heapless::String<6>, bool) {
        let step = &self.plan.steps[index];
        let mut found = heapless::Vec::<heapless::String<6>, 5>::new();
        let mut add = |text: core::fmt::Arguments| {
            let mut reason = heapless::String::new();
            let _ = reason.write_fmt(text);
            let _ = found.push(reason);
        };
        if let Some(seconds) = step.until.seconds {
            add(format_args!("{seconds}s"));
        }
        if let Some(millilitres) = step.until.millilitres {
            add(format_args!("{millilitres}ml"));
        }
        if let Some(grams) = step.until.grams {
            add(format_args!("{grams}g"));
        }
        for (letter, when) in [('F', step.flow), ('P', step.pressure)] {
            if let Some(when) = when {
                add(format_args!("{letter}{}{}.{}", when.sign(), when.value() / 10, when.value() % 10));
            }
        }
        if step.is_open_ended() {
            if self.plan.needs_an_end(index) {
                add(format_args!("?"));
            } else if step.ramp.is_some() && index + 1 < self.plan.steps.len() {
                add(format_args!("RAMP"));
            } else if let Some((millilitres, _)) = self.plan.millilitres_of(index) {
                add(format_args!("={millilitres}ml"));
            }
        }
        let more = found.len() > 1;
        (found.into_iter().next().unwrap_or_default(), more)
    }

    /// The start of a list row: `1P 3.0b`, `2P 9.0>4.0`.
    fn short_step(&self, index: usize, step: &PlanStep, gap: &str) -> Row {
        let mut row = Row::new();
        let _ = write!(row, "{}{}{gap}", index + 1, step.target.letter());
        write_start(&mut row, step.target, self.plan.start_of(index));
        match step.ramp {
            Some(ramp) => {
                let _ = row.push('>');
                write_value(&mut row, step.target, ramp.to);
            }
            // A flow has no unit here: "ml/s" doesn't fit, and the letter already says it.
            None => {
                let _ = row.push_str(match step.target {
                    Target::Pressure => "b",
                    Target::Flow => "",
                    Target::Duty => "%",
                });
            }
        }
        row
    }

    /// Put `EDIT` or `DELETE` where the reason was.
    fn choice_row(&self, row: &mut Row, choice: Choice) -> Range<usize> {
        let word = if choice == Choice::Edit { "EDIT" } else { "DELETE" };
        let step = &self.plan.steps[self.line];
        *row = self.short_step(self.line, step, " ");
        if row.len() + 1 + word.len() > ROW_WIDTH {
            // Which step it is matters here, not the whole of it.
            row.truncate(2);
        }
        let _ = write!(row, "{:>1$}", word, ROW_WIDTH - row.len());
        ROW_WIDTH - word.len()..ROW_WIDTH
    }
}

/// `CNT:F<1.0 P>10.5`, with `--` for one that is off. Returns the columns of the blinking value.
fn conditions_row(row: &mut Row, name: &str, step: &PlanStep, field: Field) -> Option<Range<usize>> {
    let _ = row.push_str(name);
    let mut blinking = None;
    for (letter, when, sign_field, value_field) in [
        ('F', step.flow, Field::FlowWhen, Field::Flow),
        ('P', step.pressure, Field::PressureWhen, Field::Pressure),
    ] {
        let _ = row.push(letter);
        let sign = row.len();
        let value = match when {
            Some(when) => {
                let _ = row.push(when.sign());
                write_value(row, Target::Pressure, when.value());
                sign + 1
            }
            None => {
                let _ = row.push_str("--");
                row.len()
            }
        };
        if field == sign_field {
            blinking = Some(sign..value);
        } else if field == value_field {
            blinking = Some(value..row.len());
        }
        // The pressure always starts in the same column.
        while letter == 'F' && row.len() < 10 {
            let _ = row.push(' ');
        }
    }
    blinking
}

/// Off, falls below, below, above and round again. The one that is nearly always meant comes first.
fn other_side(when: Option<When>, by: i16, usual: u16) -> Option<When> {
    match (when, by > 0) {
        (None, true) => Some(When::FallsBelow(usual)),
        (Some(When::FallsBelow(value)), true) => Some(When::Below(value)),
        (None, false) => Some(When::Above(usual)),
        (Some(When::Below(value)), true) => Some(When::Above(value)),
        (Some(When::Above(value)), false) => Some(When::Below(value)),
        (Some(When::Below(value)), false) => Some(When::FallsBelow(value)),
        (Some(_), _) => None,
    }
}

fn moved(when: Option<When>, by: i16, range: Range<u16>) -> Option<When> {
    when.map(|when| match when {
        When::Above(value) => When::Above(clamped(value, by, range)),
        When::Below(value) => When::Below(clamped(value, by, range)),
        When::FallsBelow(value) => When::FallsBelow(clamped(value, by, range)),
    })
}

const fn value_range(target: Target) -> Range<u16> {
    match target {
        Target::Pressure => PRESSURE,
        Target::Flow => FLOW,
        Target::Duty => DUTY,
    }
}

/// A step's value, one press on.
fn changed(value: u16, by: i16, target: Target) -> u16 {
    match clamped(value, by, value_range(target)) {
        // A held button stops at the slowest speed first, before it goes to a rest.
        0..SLOWEST if target == Target::Duty => {
            if by > 0 || value > SLOWEST { SLOWEST } else { 0 }
        }
        value => value,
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

/// `1P 3.0>--   F4.0`, `2P 9.0>6.0  F4.0`. Returns the columns of the blinking value.
fn step_row(
    row: &mut Row,
    index: usize,
    step: &PlanStep,
    start: Option<u16>,
    field: Field,
) -> Option<Range<usize>> {
    let from = start;
    let mut blinking = None;
    let mut mark = |row: &Row, start: usize, of: Field| {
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
    write_start(row, step.target, from);
    mark(row, start, Field::Value);
    let _ = row.push('>');
    let start = row.len();
    match step.ramp {
        Some(ramp) => write_value(row, step.target, ramp.to),
        None => {
            let _ = row.push_str("--");
        }
    }
    mark(row, start, Field::End);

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

/// `--` for a ramp that starts from wherever the machine is.
fn write_start(row: &mut Row, target: Target, start: Option<u16>) {
    match start {
        Some(value) => write_value(row, target, value),
        None => {
            let _ = row.push_str("--");
        }
    }
}

fn write_value<const N: usize>(row: &mut heapless::String<N>, target: Target, stored: u16) {
    let _ = match target {
        Target::Duty => write!(row, "{stored}"),
        Target::Pressure | Target::Flow => write!(row, "{}.{}", stored / 10, stored % 10),
    };
}

/// `RAMP OVER 15s`. Returns the row and columns of the blinking value.
fn ramp_row(
    row: &mut Row,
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

/// ` 10s   --ml  --g`. An amount taken over from a later step is marked with `=`.
fn amounts(
    row: &mut Row,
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
    let _ = write!(row, " {text:<4}");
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
    fn button_three_walks_through_every_value_and_back_to_the_list() {
        let mut editor = editor();
        press(&mut editor, 3, Edit::Next);
        assert_eq!(text(&editor), ["1P 9.0b", "ADD STEP"]);
        editor.handle(Edit::Next);
        assert_eq!(text(&editor), ["1P 9.0b     EDIT", "ADD STEP"]);
        editor.handle(Edit::Next);
        assert_eq!(text(&editor), ["1P 9.0>--   F4.0", ""]);
        press(&mut editor, 4, Edit::Next);
        assert_eq!(text(&editor), ["END:F--   P--", " --s   --ml  --g"]);
        press(&mut editor, 5, Edit::Next);
        // The next line, which is where another step goes.
        assert_eq!((editor.screen(), editor.line), (Screen::List, 1));
        assert_eq!(editor.rows().dark().text[1].trim(), "");
        // And back again with button 4.
        editor.handle(Edit::Change(-1));
        press(&mut editor, 2, Edit::Next);
        press(&mut editor, 4, Edit::Next);
        editor.handle(Edit::Previous);
        assert_eq!((editor.screen(), editor.field), (Screen::Target(0), Field::Limit));
        press(&mut editor, 4, Edit::Previous);
        assert_eq!((editor.screen(), editor.line), (Screen::List, 0));
        editor.handle(Edit::Previous);
        assert_eq!((editor.screen(), editor.field), (Screen::Stop, Field::Grams));
    }

    #[test]
    fn holding_three_goes_a_screen_at_a_time() {
        let mut editor = editor();
        for screen in [Screen::List, Screen::Target(0), Screen::Continue(0), Screen::List] {
            editor.handle(Edit::NextScreen);
            assert_eq!(editor.screen(), screen);
        }
    }

    #[test]
    fn button_four_on_the_very_first_value_leaves() {
        assert_eq!(editor().handle(Edit::Previous), Outcome::Discard);
    }

    /// Steps of every kind, as the list shows them.
    #[test]
    fn the_list_says_what_makes_a_step_go_on() {
        let timed = PlanStep {
            until: Until { seconds: Some(10), ..Until::default() },
            ..step(Target::Pressure, 30)
        };
        let ramp = Some(Ramp { to: 40, over: Over::Seconds(15) });
        let program = PlanStep { ramp, ..step(Target::Pressure, 90) };
        let volume = Until { millilitres: Some(30), ..Until::default() };
        let stop = Until { millilitres: Some(80), ..Until::default() };
        let steps = [
            timed,
            PlanStep { until: volume, ..program },
            PlanStep { flow: Some(When::Below(10)), ..timed },
            PlanStep { pressure: Some(When::Above(105)), ..step(Target::Duty, 50) },
            program,
            step(Target::Flow, 20),
            PlanStep { until: Until { millilitres: Some(60), ..volume }, ..step(Target::Flow, 20) },
            step(Target::Pressure, 60),
        ];
        let mut editor = edit(plan(stop, &steps));
        editor.handle(Edit::NextScreen);
        let mut lines = std::vec::Vec::new();
        for _ in 0..7 {
            let [top, bottom] = text(&editor);
            lines.push(top);
            editor.handle(Edit::Change(1));
            if lines.len() == 7 {
                lines.push(bottom);
            }
        }
        assert_eq!(lines, [
            "1P 3.0b     >10s",
            "2P 9.0>4.0 >30ml",
            "3P 3.0b    >10s+",
            "4D 50%    P>10.5",
            "5P 9.0>4.0 >RAMP",
            "6F 2.0     =60ml",
            "7F 2.0     >60ml",
            "8P 6.0b",
        ]);
        // The last line has nothing below it, so it stands on the second row. Eight is full.
        editor.handle(Edit::Change(1));
        assert_eq!(editor.rows().blinking.unwrap().0, 1);
    }

    #[test]
    fn a_new_step_needs_the_old_one_to_end() {
        let mut editor = editor();
        editor.handle(Edit::NextScreen);
        editor.handle(Edit::Change(1));
        editor.handle(Edit::Next);
        assert_eq!(text(&editor), ["CNT:F--   P--", "SET AN END"]);
        // Not after all.
        editor.handle(Edit::Previous);
        assert_eq!((editor.screen(), editor.line), (Screen::List, 1));
        editor.handle(Edit::Next);
        editor.handle(Edit::NextScreen);
        assert_eq!(text(&editor)[1], "SET AN END", "still none");
        editor.handle(Edit::Change(10));
        assert_eq!(text(&editor)[1], " 1s    --ml  --g");
        // Straight on to the new one, which starts as a copy.
        editor.handle(Edit::NextScreen);
        assert_eq!(text(&editor), ["2P 9.0>--   F4.0", ""]);
        assert_eq!(editor.handle(Edit::Save), Outcome::Save);
        assert_eq!(editor.plan().steps.len(), 2);
    }

    #[test]
    fn a_flow_or_pressure_is_an_end_too() {
        let mut editor = editor();
        editor.handle(Edit::NextScreen);
        editor.handle(Edit::Change(1));
        editor.handle(Edit::Next);
        press(&mut editor, 3, Edit::Next);
        editor.handle(Edit::Change(1));
        assert_eq!(text(&editor)[0], "CNT:F\\1.0 P--");
        editor.handle(Edit::Next);
        editor.handle(Edit::Change(5));
        editor.handle(Edit::Next);
        editor.handle(Edit::Change(-1));
        editor.handle(Edit::Next);
        editor.handle(Edit::Change(75));
        assert_eq!(text(&editor), ["CNT:F\\1.5 P>10.5", " --s   --ml  --g"]);
        assert_eq!(editor.rows().dark().text[0].as_str(), "CNT:F\\1.5 P>    ");
        editor.handle(Edit::Next);
        assert_eq!(editor.screen(), Screen::Target(1));
        let first = editor.plan().steps[0];
        assert_eq!((first.flow, first.pressure), (Some(When::FallsBelow(15)), Some(When::Above(105))));
        assert_eq!(editor.handle(Edit::Save), Outcome::Save);
    }

    #[test]
    fn off_falling_below_and_above_go_round() {
        let mut now = None;
        for expected in [Some(When::FallsBelow(10)), Some(When::Below(10)), Some(When::Above(10)), None] {
            now = other_side(now, 1, 10);
            assert_eq!(now, expected);
        }
        for expected in [Some(When::Above(10)), Some(When::Below(10)), Some(When::FallsBelow(10)), None] {
            now = other_side(now, -1, 10);
            assert_eq!(now, expected);
        }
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
        editor.handle(Edit::NextScreen);
        editor.handle(Edit::Change(1));
        press(&mut editor, 2, Edit::NextScreen);
        assert_eq!(text(&editor)[1], " 5s   =40ml  --g");
        editor.handle(Edit::Next);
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
    fn a_second_value_makes_it_a_ramp() {
        let mut editor = editor();
        press(&mut editor, 2, Edit::NextScreen);
        press(&mut editor, 2, Edit::Next);
        assert_eq!(editor.rows().dark().text[0].as_str(), "1P 9.0>     F4.0");
        editor.handle(Edit::Change(-50));
        assert_eq!(text(&editor), ["1P 9.0>4.0  F4.0", "RAMP OVER 10s"]);
        press(&mut editor, 3, Edit::Next);
        assert_eq!(editor.rows().dark().text[1].as_str(), "RAMP OVER   s");
        editor.handle(Edit::Next);
        assert_eq!(editor.screen(), Screen::Continue(0));
        press(&mut editor, 1, Edit::Previous);
        editor.handle(Edit::Change(5));
        assert_eq!(text(&editor)[1], "RAMP OVER 15s");
        // Back to where it starts is no ramp, and past that is one the other way.
        press(&mut editor, 3, Edit::Previous);
        editor.handle(Edit::Change(50));
        assert_eq!(text(&editor), ["1P 9.0>--   F4.0", ""]);
        editor.handle(Edit::Change(1));
        assert_eq!(text(&editor), ["1P 9.0>9.1  F4.0", "RAMP OVER 15s"]);
    }

    #[test]
    fn the_pump_can_rest_but_not_crawl() {
        for (from, by, to) in [(11, -1, 10), (10, -1, 0), (0, 1, 10), (12, -5, 10), (12, -50, 10), (0, -1, 0)] {
            assert_eq!(changed(from, by, Target::Duty), to, "{from} {by}");
        }
        assert_eq!(changed(12, -5, Target::Flow), 7);
        let mut editor = edit(plan(Until::default(), &[step(Target::Duty, 0)]));
        editor.handle(Edit::NextScreen);
        assert_eq!(text(&editor)[0], "1D 0%");
    }

    #[test]
    fn what_a_ramp_takes_is_its_own() {
        let mut first = step(Target::Pressure, 30);
        first.until.millilitres = Some(30);
        let mut program = step(Target::Pressure, 90);
        program.ramp = Some(Ramp { to: 40, over: Over::Seconds(15) });
        let stop = Until { millilitres: Some(80), ..Until::default() };
        let mut editor = edit(plan(stop, &[first, program, step(Target::Pressure, 40)]));
        editor.enter(Screen::Target(1));
        press(&mut editor, 4, Edit::Next);
        editor.handle(Edit::Change(1));
        editor.handle(Edit::Next);
        // Not held back by the 30 before it or the 80 after.
        editor.handle(Edit::Change(-100));
        assert_eq!(text(&editor)[1], "RAMP OVER 1ml");
        editor.handle(Edit::Change(39));
        // From the start of the shot, so these do begin at the 30 before it.
        press(&mut editor, 2, Edit::Next);
        editor.handle(Edit::Change(1));
        assert_eq!(text(&editor)[1], " --s   30ml  --g");
        editor.handle(Edit::Change(-1));
        assert_eq!(editor.handle(Edit::Save), Outcome::Save);
        assert_eq!(editor.plan().steps[1].ramp, Some(Ramp { to: 40, over: Over::Millilitres(40) }));
    }

    /// Something added behind a ramp starts when that is done, so nothing is asked.
    #[test]
    fn a_ramp_needs_no_end() {
        let mut program = step(Target::Pressure, 90);
        program.ramp = Some(Ramp { to: 40, over: Over::Seconds(15) });
        let mut editor = edit(plan(Until::default(), &[program]));
        editor.handle(Edit::NextScreen);
        editor.handle(Edit::Change(1));
        editor.handle(Edit::Next);
        assert_eq!(text(&editor)[0], "2P 4.0>--    F--");
        assert_eq!(editor.handle(Edit::Save), Outcome::Save);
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
        editor.handle(Edit::Next);
        editor.handle(Edit::Change(1));
        assert_eq!(text(&editor)[0], "1P 3.0b   DELETE");
        editor.handle(Edit::Next);
        editor.handle(Edit::NextScreen);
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
        editor.handle(Edit::Next);
        editor.handle(Edit::Change(1));
        // Button 4 is a way out.
        editor.handle(Edit::Previous);
        assert_eq!((editor.screen(), editor.choice), (Screen::List, None));
        editor.handle(Edit::Next);
        editor.handle(Edit::Change(1));
        editor.handle(Edit::Next);
        assert_eq!(editor.plan(), &ShotPlan::default_for(1));
    }

    /// Deleting the step whose ml an earlier one used leaves that one without an end.
    #[test]
    fn saving_finds_a_step_that_lost_its_end() {
        let mut second = step(Target::Pressure, 60);
        second.until.millilitres = Some(30);
        let steps = [step(Target::Pressure, 30), second, step(Target::Pressure, 90)];
        let mut editor = edit(plan(Until::default(), &steps));
        editor.handle(Edit::NextScreen);
        editor.handle(Edit::Change(1));
        editor.handle(Edit::Next);
        editor.handle(Edit::Change(1));
        editor.handle(Edit::Next);
        editor.handle(Edit::Change(-1));
        assert_eq!(text(&editor)[0], "1P 3.0b       >?");
        assert_eq!(editor.handle(Edit::Save), Outcome::Editing);
        assert_eq!((editor.screen(), text(&editor)[1].as_str()), (Screen::Continue(0), "SET AN END"));
        // Nor can it be walked away from.
        editor.handle(Edit::NextScreen);
        assert_eq!(editor.screen(), Screen::Continue(0));
    }

    #[test]
    fn the_widest_values_fit() {
        let mut wide = step(Target::Pressure, 105);
        wide.ramp = Some(Ramp { to: 100, over: Over::Millilitres(250) });
        wide.limit = Some(40);
        wide.until.seconds = Some(120);
        wide.flow = Some(When::Below(99));
        wide.pressure = Some(When::Above(110));
        let mut later = step(Target::Duty, 100);
        later.ramp = Some(Ramp { to: 90, over: Over::Seconds(120) });
        later.limit = Some(105);
        later.until = Until { millilitres: Some(110), grams: Some(110), ..Until::default() };
        let mut short = step(Target::Pressure, 105);
        short.ramp = Some(Ramp { to: 100, over: Over::Seconds(9) });
        short.until.seconds = Some(12);
        let last = step(Target::Pressure, 90);
        let mut editor = edit(plan(Until::default(), &[wide, later, short, last]));
        editor.handle(Edit::NextScreen);
        assert_eq!(text(&editor), ["1P10.5>10.0    +", "2D 100>90 110ml+"]);
        editor.handle(Edit::Next);
        assert_eq!(text(&editor)[0], "1P          EDIT");
        editor.handle(Edit::Next);
        assert_eq!(text(&editor), ["1P 10.5>10.0F4.0", "RAMP OVER 250ml"]);
        editor.handle(Edit::NextScreen);
        assert_eq!(text(&editor), ["CNT:F<9.9 P>11.0", " 120s=110ml=110g"]);
        editor.handle(Edit::NextScreen);
        editor.handle(Edit::NextScreen);
        assert_eq!(text(&editor), ["2D 100>90  P10.5", "RAMP OVER 120s"]);
        press(&mut editor, 2, Edit::NextScreen);
        assert_eq!(text(&editor)[0], "3P 10.5>10.0 12s");
    }

    #[test]
    fn the_blinking_value_goes_dark() {
        let mut editor = editor();
        editor.handle(Edit::Next);
        assert_eq!(editor.rows().dark().text[1].as_str(), " --s         --g");
    }

    /// Preparation, a tare, a limit said once, a ramp from "the current target": a shot as the web
    /// page makes it, changed on the machine.
    #[test]
    fn a_web_shot_keeps_its_ways() {
        use variegated_controller_types::*;
        let value = ParameterValue::Static;
        let step = |entry_command: &[RoutineCommand], condition, then, text: &str| RoutineStep {
            entry_command: entry_command.to_vec(),
            exits: vec![RoutineExit::new(condition, then)],
            description: Some(text.to_string()),
        };
        let next = RoutineStepExitType::NextStep;
        let to_four = RoutineCommand::SetGroupPressureWithTransition(
            0,
            value(4.0),
            value(15.0),
            TransitionOrigin::CurrentTarget,
        );
        let mut web = plan(Until::default(), &[PlanStep::holding(Target::Pressure, 90)]).to_routine("Turbo");
        web.steps = vec![
            step(&[RoutineCommand::TareGroupScale(0)], RoutineExitCondition::Always, next, "Tare"),
            step(
                &[RoutineCommand::StartBrewing(0), RoutineCommand::SetGroupPressure(0, value(9.0))],
                RoutineExitCondition::After(value(10.0)),
                next,
                "Fill",
            ),
            step(
                &[to_four],
                RoutineExitCondition::StateConditionMet(StateCondition::OutputWeightAbove(0, value(36.0))),
                RoutineStepExitType::Finished,
                "Fall",
            ),
        ];
        let mut editor = Editor::open(Some(&web), 1).unwrap();
        assert_eq!(postcard::to_allocvec(&editor.routine()), postcard::to_allocvec(&web));
        editor.handle(Edit::NextScreen);
        assert_eq!(text(&editor), ["1P 9.0b     >10s", "2P 9.0>4.0  >36g"]);
        editor.handle(Edit::NextScreen);
        editor.handle(Edit::Next);
        editor.handle(Edit::Change(-10));
        editor.handle(Edit::NextScreen);
        assert_eq!(text(&editor)[1], " 10s   --ml  --g", "it never looked at the 36 g");
        editor.handle(Edit::NextScreen);
        assert_eq!(text(&editor)[0], "2P 8.0>4.0  >36g");
        // A last step may end on weight alone, like the shot itself.
        assert_eq!(editor.handle(Edit::Save), Outcome::Save);
        let saved = editor.routine();
        assert_eq!(saved.steps[0].entry_command[0], RoutineCommand::TareGroupScale(0));
        assert_eq!(saved.steps[1].entry_command[0], web.steps[2].entry_command[0], "still carries on");
        assert_eq!(saved.steps[0].exits.len(), 1);
        let texts: std::vec::Vec<_> = saved.steps.iter().map(|step| step.description.as_deref()).collect();
        assert_eq!(texts, [Some("Fill"), Some("Fall")]);

        // Without a step to carry on from, it starts from wherever the machine is.
        editor.show_line(0);
        editor.handle(Edit::Next);
        editor.handle(Edit::Change(1));
        editor.handle(Edit::Next);
        assert_eq!(text(&editor)[0], "1P -->4.0   >36g");
        assert!(editor.routine().steps[0].entry_command.contains(&RoutineCommand::TareGroupScale(0)));
        editor.handle(Edit::NextScreen);
        editor.handle(Edit::Next);
        editor.handle(Edit::Change(10));
        assert_eq!(text(&editor), ["1P 5.0>4.0   F--", "RAMP OVER 15s"]);
    }
}
