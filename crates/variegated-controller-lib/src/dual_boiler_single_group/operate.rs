//! This machine's half of the on-machine controls.
//!
//! The rules are in [`crate::operation`], which knows nothing of hardware. Here the sensors are
//! read for it, and what it orders is carried out. A child of the controller's module rather than
//! more of the same file, which is long enough.

use super::*;
use crate::operation::auto_scale::{AutoScaleAction, AutoScaleInputs, SCAN_MS};
use crate::operation::scale_release::ScaleReleaseInputs;
use crate::operation::clock;
use crate::operation::operator::{Orders, Situation};
use crate::operation::startup::FILLED_ABOVE_C;
use core::sync::atomic::{AtomicU32, Ordering};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::signal::Signal;
use variegated_controller_types::{
    GroupBrewLimitMode, LearnedVolume, Operation, OperationStatus, OperatorRecord, OperatorSettings,
    PeripheralId, Procedure, Routine, ScaleStatus, SensorCapability,
    StartupQuestion, TeachResult, TeachTarget, MAX_HOT_WATER_SECONDS,
};
use crate::command::shot::RefusalReason;
use crate::cup::LEAST_WEIGHT_G;
use crate::routine::BACKFLUSH_ROUTINE;
use crate::routine_prerequisites::has_volume_backup;
use variegated_hal::gpio::coordinated_dual_heating_element::HeaterLine;
use variegated_hal::Supervision;
use variegated_shot_plan::{button_shot_name, teach, ShotPlan, Until};

/// How often the next planned start is looked up. It changes by the minute at most.
const NEXT_START_MS: u64 = 5_000;

/// What this machine connects to the on-machine controls.
pub struct OperatorWiring {
    /// What was stored, as loaded at boot.
    pub record: OperatorRecord,
    /// Where a changed record goes to be written to flash. The control loop doesn't wait for it.
    pub save: &'static Signal<CriticalSectionRawMutex, OperatorRecord>,
    /// Raised to erase everything stored and restart.
    pub reset: &'static Signal<CriticalSectionRawMutex, ()>,
    pub brew_heater: &'static HeaterLine,
    pub steam_heater: &'static HeaterLine,
    /// The role a scale has to fill to weigh shots.
    pub scale: PeripheralId,
    /// When that scale last sent a weight, in milliseconds since boot.
    pub last_weight: &'static AtomicU32,
    /// The pump reports its speed. Without that the boiler guard can't work.
    pub pump_tacho: bool,
}

/// A teach of one of the shot buttons.
pub(super) struct Teaching {
    slot: u8,
    /// The shot as it was, with its stop still in it. Made on the panel or on the web page.
    routine: Routine,
}

/// How a shot that may miss its scale is to start.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum WithoutScale {
    /// Only if it has ml to go by.
    IfItHasVolume,
    /// Somebody chose to. It then runs until a button, or the longest time a shot may take.
    Anyway,
}

fn button_routine(slot: u8) -> RoutineIndex {
    RoutineIndex::Function(slot as _)
}

impl<
    'a,
    ChannelM: RawMutex,
    BoilerM: RawMutex,
    GroupM: RawMutex,
    WaterTapM: RawMutex,
    TankM: RawMutex,
    FillM: RawMutex,
    StorageM: RawMutex + 'static,
    SettingsStoreT: SettingsStorage<DualBoilerSingleGroupPersistentConfiguration>,
    RoutineRepoT: RoutineRepository,
    ScheduleStoreT: ScheduleStore,
    BluetoothStoreT: SettingsStorage<BluetoothAssociations>,
    WifiStoreT: SettingsStorage<StoredWifiCredentials>,
    UploadStoreT: SettingsStorage<ShotUploadConfig>,
    TimezoneStoreT: SettingsStorage<TimezoneSetting>,
    const N_CHANNEL: usize,
    const N_WATCH: usize,
    const N_SUBS: usize,
    const N_CONFIG_SUBS: usize
> DualBoilerSingleGroupController<'a, ChannelM, BoilerM, GroupM, WaterTapM, TankM, FillM, StorageM, SettingsStoreT, RoutineRepoT, ScheduleStoreT, BluetoothStoreT, WifiStoreT, UploadStoreT, TimezoneStoreT, N_CHANNEL, N_WATCH, N_SUBS, N_CONFIG_SUBS> {
    fn now() -> u64 {
        Instant::now().as_millis()
    }

    fn is_on(&self) -> bool {
        self.configuration.ephemeral.mode == MachineMode::On
    }

    // ---- Once per pass ----------------------------------------------------------------

    /// Whether the scale is there. `None` on a machine that has none.
    pub(super) fn scale_connected(&self) -> Option<bool> {
        self.peripheral_registry
            .get_peripheral_status()
            .peripherals
            .get(&self.wiring.scale)
            .map(|scale| scale.is_available)
    }

    /// Read everything the rules look at.
    fn read_situation(&mut self) -> Situation {
        let tank_threshold = self.tank_empty_threshold();
        let tank_level = self.tank_water_level();
        let fill_threshold =
            self.configuration.persistent.steam_boiler.fill_config.as_ref().and_then(|fill| fill.fill_threshold);
        let steam_level = self.steam_boiler.get_water_level();
        let below = |level: Option<WaterLevelType>, threshold: Option<WaterLevelType>| {
            Some(level? < threshold?)
        };
        let now = Self::now();
        let scale_connected = self.scale_connected();
        #[cfg(feature = "pwm-steam-valve")]
        let steaming = self.steam_wand.get_steaming_state();
        #[cfg(not(feature = "pwm-steam-valve"))]
        let steaming = false;

        Situation {
            now,
            on: self.is_on(),
            brewing: self.group_brewing,
            group_wanted: self.group_brewing
                && self.configuration.ephemeral.group_brew_control_state.mode != GroupBrewControlMode::Off,
            routine: self.current_routine.is_some(),
            dispensing: self.water_tap_dispensing,
            other_use: self.service_action.is_some() || steaming,
            tank_reads_empty: below(tank_level, tank_threshold),
            tank_guard: self.configuration.machine_config().prevent_start_on_empty_tank,
            finish_run: self.configuration.machine_config().allow_continue_on_empty_tank,
            steam_dry: below(steam_level, fill_threshold),
            brew_temperature: self.brew_boiler.get_temperature(),
            steam_temperature: self.steam_boiler.get_temperature(),
            brew_pressure: self.brew_boiler.get_pressure(),
            steam_pressure: self.steam_boiler.get_pressure(),
            fault: self.pump_report.fault,
            group_open: self.pump_report.group_open,
            outputs: self.pump_report.outputs,
            clock_known: TimeKeeper::is_initialized(),
            internet_time: TimeKeeper::is_authoritative(),
            wifi_configured: self.wifi_credentials.0.is_some(),
            timezone_set: !self.timezone.name.is_empty(),
            scale_connected,
            scale_silent_ms: Some(
                (now as u32).wrapping_sub(self.wiring.last_weight.load(Ordering::Relaxed)) as u64,
            ),
            shot_uses_scale: self.shot_uses_scale(),
            service: self.service_action,
        }
    }

    /// Whether the running shot looks at the scale: to end, to hold its flow, or to be taught.
    fn shot_uses_scale(&self) -> bool {
        let control = &self.configuration.ephemeral.group_brew_control_state;
        let flow = matches!(
            control.mode,
            GroupBrewControlMode::OutputFlowRate | GroupBrewControlMode::OutputFlowRateCurve
        ) || control.limit == GroupBrewLimitMode::MaxOutputFlowRate;
        self.group_brewing && flow
            || self.teaching.is_some()
            || self.current_routine.as_ref().is_some_and(|routine| routine.final_weight().is_some())
    }

    /// The flow out of the group, for the pump to follow. Without a scale the flow into it: once
    /// the puck is soaked the two are the same.
    pub(super) fn output_flow_for_control(&mut self) -> f32 {
        if self.operator.shot_without_scale() {
            self.input_flow_for_control()
        } else {
            self.group.get_output_flow_rate().unwrap_or(0.0)
        }
    }

    /// Ask the rules what has to happen, and do it. Before the control loops, so that nothing
    /// heats or pumps for another pass on a permission that has just gone.
    pub(super) async fn run_operator(&mut self) {
        self.situation = self.read_situation();
        let orders = self.operator.tick(&self.situation);
        self.carry_out(orders).await;

        let permit = self.operator.permit();
        self.wiring.brew_heater.allow(permit.brew);
        self.wiring.steam_heater.allow(permit.steam);

        let filling = self.operator.filling();
        let duty = if filling { HexadecimalDutyCycleType::FULL } else { HexadecimalDutyCycleType::OFF };
        if let Some(fill_mechanism) = &mut self.fill_mechanism {
            fill_mechanism.set_fill_state(filling, duty).await;
        }

        self.remember_free_brew();
        self.run_scale_release();
        self.run_auto_scale();
        self.look_up_next_start().await;
    }

    async fn carry_out(&mut self, orders: Orders) {
        if self.group_brewing && (orders.group_opened || self.operator.waiting_for_group()) {
            // Until water can flow there is no shot to time. Moved along on every pass of the
            // wait, so that the display stands at zero instead of counting and jumping back.
            let now = Instant::now();
            self.brew_start_time = Some(now);
            self.brew_start_input_volume = self.input_volume;
            self.last_extraction_time = Some(now);
            self.curve_start_time = self.curve_start_time.map(|_| now);
            if let Some(routine) = &mut self.current_routine {
                routine.restart_clocks();
            }
        }
        if orders.scale_lost {
            log_warn!("Scale lost during a shot; going on by the flow meter");
            // From the scale's flow to the meter's, without a jump in pump speed.
            self.pump_pid_engagement.start_over();
            self.limit_engagement = Default::default();
        }
        if orders.stop_shot {
            // Whatever stopped it, it wasn't somebody deciding that the shot was good.
            self.finish_button_teach(false).await;
            self.end_shot().await;
        }
        if orders.stop_service {
            self.end_service_action().await;
        }
        if orders.stop_hot_water && self.water_tap_dispensing {
            let reached_the_end = self
                .operator
                .hot_water_seconds(self.situation.now)
                .is_some_and(|seconds| seconds >= MAX_HOT_WATER_SECONDS);
            self.finish_hot_water_teach(reached_the_end);
            self.stop_water_tap_dispensing().await;
        }
        if orders.switch_off {
            self.switch_mode(MachineMode::Off).await;
        }
        if orders.switch_on {
            self.switch_mode(MachineMode::On).await;
        }
        if orders.save {
            self.wiring.save.signal(self.operator.record().clone());
        }
    }

    /// Hand the mechanism what it needs to guard the pump. After the control loops, so that it
    /// judges what they have just asked for.
    pub(super) async fn supervise_pump(&mut self) {
        let settings = *self.operator.settings();
        let supervision = Supervision {
            machine_on: self.is_on(),
            boiler_guard: settings.boiler_guard,
            has_tacho: self.wiring.pump_tacho,
            rpm: self.group.get_pump_rpm(),
            pressure: self.brew_boiler.get_pressure(),
            fill_while_dispensing: settings.fill_while_dispensing,
            procedure: self.operator.procedure_outputs(),
            // No reading is not a cold boiler.
            coffee_boiler_cold: self.brew_boiler.get_temperature().is_some_and(|t| t <= FILLED_ABOVE_C),
        };
        if let Some(mechanism) = &mut self.service_mechanism {
            self.pump_report = mechanism.supervise(supervision).await;
        }
    }

    /// Whether a running routine may take its next step.
    pub(super) fn routine_may_step(&self) -> bool {
        !(self.group_brewing && self.operator.waiting_for_group())
    }

    pub(super) fn boiler_guard_on(&self) -> bool {
        self.operator.settings().boiler_guard && self.wiring.pump_tacho
    }

    pub(super) fn operator_settings(&self) -> OperatorSettings {
        *self.operator.settings()
    }

    // ---- Switching on and off ---------------------------------------------------------

    /// Switch the machine, ending what runs first.
    ///
    /// The routine before the mode, and that order matters: ending a routine puts back the
    /// configuration from before it, *including the mode*. The other way around the machine
    /// switched itself on again.
    pub(super) async fn switch_mode(&mut self, mode: MachineMode) {
        // Standby has gone; it was the same as off with another screen.
        let mode = if mode == MachineMode::On { mode } else { MachineMode::Off };
        self.operator.switched_by_hand(Self::now());
        if mode == MachineMode::Off {
            self.finish_button_teach(false).await;
            self.finish_hot_water_teach(false);
            if self.current_routine.is_some() {
                self.handle_routine_exit(true).await;
            }
            // The machine ends up off anyway, which is all that stopping a drain would add.
            let _ = self.operator.stop_procedure();
        }
        MachineCommandContext::set_machine_mode(self, mode).await;
    }

    async fn end_shot(&mut self) {
        if self.current_routine.is_some() {
            self.handle_routine_exit(true).await;
        } else {
            DualBoilerSingleGroupController::stop_brewing(self).await;
        }
    }

    // ---- What was asked for -----------------------------------------------------------

    pub(super) async fn operate(&mut self, operation: Operation) {
        let now = Self::now();
        match operation {
            Operation::Set(setting) => {
                self.operator.apply(now, setting);
                self.configuration_publish_pending = true;
            }
            Operation::ButtonPressed => self.operator.button_pressed(now),
            Operation::StartProcedure(procedure) => self.start_procedure(procedure).await,
            Operation::AdvanceProcedure => self.operator.advance_procedure(now),
            Operation::StepProcedureBack => self.operator.step_procedure_back(now),
            Operation::StopProcedure => {
                if self.operator.stop_procedure() {
                    self.switch_mode(MachineMode::Off).await;
                }
            }
            Operation::DeclineFirstStart => self.operator.answer(now, StartupQuestion::FirstStart),
            Operation::SkipQuestion => match self.operator.question() {
                Some(question @ (StartupQuestion::Timezone | StartupQuestion::Clock)) => {
                    self.operator.answer(now, question)
                }
                // Whether the machine is filled can't be left open.
                _ => {}
            },
            Operation::SetClock(time) => self.set_clock(time),
            Operation::Teach(TeachTarget::HotWater) => {
                MachineCommandContext::start_water_tap(self).await;
                if self.water_tap_dispensing {
                    self.operator.start_teaching(TeachTarget::HotWater);
                }
            }
            Operation::Teach(TeachTarget::Button(button)) => self.teach_button(button).await,
            Operation::RunWithoutScale(index) => {
                self.handle_routine_start(index, None, WithoutScale::Anyway).await
            }
            Operation::SaveScale => {
                if let Some(scale) = self.auto_scale.take() {
                    if command::bluetooth::associate(&mut self.bluetooth_associations, scale).wanted() {
                        self.save_bluetooth_associations().await;
                    }
                    self.configuration_publish_pending = true;
                }
            }
            Operation::ForgetScale => {
                if command::bluetooth::remove(&mut self.bluetooth_associations, self.wiring.scale)
                    .wanted()
                {
                    self.save_bluetooth_associations().await;
                }
            }
            Operation::ResetToDefaults => {
                if self.is_on() || self.is_busy() {
                    command::refuse("ResetToDefaults", "only while the machine is off");
                } else {
                    self.wiring.reset.signal(());
                }
            }
            Operation::ScheduledOff => self.operator.schedule_off(),
        }
    }

    async fn start_procedure(&mut self, procedure: Procedure) {
        let open_question = self
            .operator
            .question()
            .is_some_and(|question| {
                (question, procedure) != (StartupQuestion::FirstStart, Procedure::FirstStart)
            });
        if self.is_busy() || open_question {
            self.announce_refusal(RefusalReason::Busy);
            return;
        }
        if procedure == Procedure::Backflush {
            if !self.is_on() {
                return;
            }
            if self.should_block_water_operation() {
                self.note_refusal("backflush_water_tank_low", RefusalReason::TankEmpty);
                return;
            }
        }
        self.end_service_action().await;
        self.situation = self.read_situation();
        self.operator.start_procedure(procedure, &self.situation);
    }

    fn set_clock(&mut self, time: variegated_controller_types::ManualTime) {
        if TimeKeeper::is_authoritative() {
            self.announce_refusal(RefusalReason::ClockIsAutomatic);
            return;
        }
        let known = TimeKeeper::now_local().map(|now| now.date_naive());
        let set = clock::from_manual(known, time)
            .and_then(|local| TimeKeeper::timezone().from_local(&local))
            .is_some_and(|at| TimeKeeper::set_time_by_hand(at.to_utc()).is_ok());
        if set {
            self.operator.answer(Self::now(), StartupQuestion::Clock);
        } else {
            log_warn!("The clock could not be set to {}:{}", time.hour, time.minute);
        }
    }

    /// Whether something keeps a new shot or hot water from starting.
    pub(super) fn refuse_if_occupied(&mut self) -> bool {
        let occupied = self.operator.occupied();
        if occupied {
            self.announce_refusal(RefusalReason::Busy);
        }
        occupied
    }

    /// Whether a new shot has to be turned down: one thing at a time.
    pub(super) fn refuse_new_shot(&mut self) -> bool {
        if !self.is_on() {
            log_warn!("Cannot start a shot while not in On mode");
            return true;
        }
        if self.is_busy() || self.operator.occupied() {
            self.announce_refusal(RefusalReason::Busy);
            return true;
        }
        if self.should_block_water_operation() {
            self.note_refusal("run_routine_water_tank_low", RefusalReason::TankEmpty);
            return true;
        }
        false
    }

    // ---- Teaching ---------------------------------------------------------------------

    /// Run a button's own steps, without their stop.
    async fn teach_button(&mut self, button: u8) {
        let Some(slot) = button.checked_sub(1).filter(|slot| (*slot as usize) < 4) else { return };
        let stored = self.routine_repository.lock().await.get_routine(button_routine(slot)).await.cloned();
        let routine = stored.unwrap_or_else(|| {
            ShotPlan::default_for(slot as usize).to_routine(&button_shot_name(slot as usize))
        });
        let Some(teaching) = teach::for_teaching(&routine) else {
            // Something from the web page that never opens the group.
            self.announce_refusal(RefusalReason::MadeOnWeb);
            return;
        };
        if self.refuse_new_shot() {
            return;
        }
        self.launch_routine(button_routine(slot), 0, teaching, None).await;
        self.teaching = Some(Teaching { slot, routine });
        self.operator.start_teaching(TeachTarget::Button(button));
    }

    /// Store what the shot has reached as the button's new stop, or say that nothing was saved.
    /// The shot itself is ended by the caller.
    pub(super) async fn finish_button_teach(&mut self, good: bool) {
        let Some(Teaching { slot, routine }) = self.teaching.take() else { return };
        let whole = |value: f32| (value + 0.5) as u16;
        let seconds = self.brew_start_time.map_or(0.0, |start| start.elapsed().as_millis() as f32 / 1000.0);
        let millilitres = self
            .input_volume
            .zip(self.brew_start_input_volume)
            .map(|(now, start)| whole(now - start))
            .filter(|ml| *ml > 0);
        // A scale that dropped out leaves its last weight standing, or none, so there is nothing
        // to teach from: the coffee is fine, the button keeps its old stop. A teach that started
        // without a scale goes by ml from the start, also when one connects halfway: what that
        // one had on it before is anybody's guess.
        let without_scale = self.operator.shot_without_scale();
        let scale_dropped = self.operator.shot_lost_scale()
            || !without_scale && self.scale_connected() == Some(false);
        let grams = self
            .group
            .get_output_weight()
            .filter(|_| !without_scale && !scale_dropped)
            .filter(|grams| *grams >= LEAST_WEIGHT_G)
            .map(whole);
        // Without ml there is nothing to fall back on when the scale isn't there.
        let stop = Until { seconds: None, millilitres, grams };
        let taught = teach::with_stop(&routine, stop).filter(|_| good && !scale_dropped && millilitres.is_some());
        let saved = match taught {
            Some(taught) => {
                command::stores::update_routine(self.routine_repository, button_routine(slot), taught).await
            }
            None => false,
        };
        // Counted over the steps that brew, which on the panel are all of them.
        let brewing = teach::brewing_steps(&routine).unwrap_or_default();
        let steps = brewing.len() as u8;
        let step = self
            .current_routine
            .as_ref()
            .and_then(|running| running.current_step)
            .map_or(0, |step| (step + 1).saturating_sub(brewing.start) as u8)
            .min(steps);
        self.operator.finish_teaching(TeachResult {
            target: TeachTarget::Button(slot + 1),
            saved,
            seconds: whole(seconds),
            millilitres,
            grams,
            step,
            steps,
        });
    }

    pub(super) fn finish_hot_water_teach(&mut self, good: bool) {
        if self.operator.teaching() != Some(TeachTarget::HotWater) {
            return;
        }
        let now = Self::now();
        let seconds = self.operator.hot_water_seconds(now).unwrap_or(0);
        let saved = good && seconds > 0;
        if saved {
            self.operator.apply(now, variegated_controller_types::OperatorSetting::HotWaterSeconds(seconds));
            self.configuration_publish_pending = true;
        }
        self.operator.finish_teaching(TeachResult {
            target: TeachTarget::HotWater,
            saved,
            seconds: seconds as u16,
            millilitres: None,
            grams: None,
            step: 0,
            steps: 0,
        });
    }

    // ---- Shots that end on weight -----------------------------------------------------

    /// Whether anything but the weight can end this shot when there is no scale.
    pub(super) fn has_volume(&self, index: RoutineIndex, crc: u32, routine: &Routine) -> bool {
        has_volume_backup(routine)
            || self.operator.record().learned_volume(index, crc).is_some()
    }

    /// A shot that ended on its weight tells how many ml that takes, for when the scale is gone.
    pub(super) fn learn_from(
        &mut self,
        routine: &RoutineExecutionContext<u8, DualBoilerSingleGroupConfiguration>,
    ) {
        let Some(millilitres) = routine.volume_at_final_weight().filter(|ml| *ml >= 1.0) else { return };
        let (index, routine_crc) = (routine.routine_index, routine.routine_crc);
        // Only the first time, and not for a shot that brings its own ml.
        if has_volume_backup(&routine.routine) || self.operator.record().learned_volume(index, routine_crc).is_some() {
            return;
        }
        self.operator.change_record(Self::now(), |record| {
            record.learn_volume(LearnedVolume {
                routine: index,
                routine_crc,
                millilitres: (millilitres + 0.5) as u16,
            })
        });
    }

    /// The prerequisite this routine misses, not counting the scale's: a shot does without one.
    pub(super) fn missing_prerequisite(&self, routine: &Routine) -> Option<SensorCapability> {
        let peripherals = self.peripheral_registry.get_peripheral_status();
        crate::routine_prerequisites::unmet_prerequisites(
            &routine.prerequisites,
            self.machine_definition,
            &peripherals,
        )
        .map(|missing| missing.capability)
        .find(|capability| {
            !matches!(capability, SensorCapability::Weight | SensorCapability::OutputFlowRate)
        })
    }

    // ---- Free brewing, scale, next start ----------------------------------------------

    /// Keep the mode and target of free brewing through a power cut. A routine sets its own, and
    /// those end with the routine.
    fn remember_free_brew(&mut self) {
        if self.current_routine.is_some() {
            return;
        }
        let state = self.configuration.ephemeral.group_brew_control_state;
        // Off is what a routine leaves the group in; it is not something to brew with.
        if state.mode == GroupBrewControlMode::Off || self.operator.record().free_brew == Some(state) {
            return;
        }
        self.operator.change_record(Self::now(), |record| record.free_brew = Some(state));
    }

    /// The stored free brewing target, at boot.
    pub(super) fn restore_free_brew(&mut self) {
        if let Some(state) = self.operator.record().free_brew {
            self.configuration.ephemeral.group_brew_control_state = crate::safe_values::free_brew(state);
        }
    }

    fn run_scale_release(&mut self) {
        let settings = *self.operator.settings();
        let was_released = self.scale_release.released();
        let released = self.scale_release.update(ScaleReleaseInputs {
            now: self.situation.now,
            enabled: settings.release_idle_scale && self.is_on(),
            idle_ms: u64::from(settings.scale_idle_minutes) * 60_000,
            connected: self.situation.scale_connected == Some(true),
            weight: self.group.get_output_weight(),
            last_use: self.operator.last_use(),
        });
        // The list of peripherals to connect to goes with the configuration.
        if released != was_released {
            log_info!("Scale {}", if released { "let go: not used" } else { "wanted again" });
            self.configuration_publish_pending = true;
        }
    }

    fn run_auto_scale(&mut self) {
        // A machine that can't search can only use a scale that was assigned.
        if self.bluetooth_scan_sender.is_none() {
            return;
        }
        let busy = self.is_busy() || self.operator.occupied();
        let action = self.auto_scale.update(AutoScaleInputs {
            now: self.situation.now,
            on: self.is_on(),
            busy,
            scanning: self.bluetooth_status.scanning,
            role: self.wiring.scale,
            saved: &self.bluetooth_associations.0,
            discovered: &self.bluetooth_status.discovered,
            // A scale let go on purpose is not one that went missing: keep it, don't search.
            connected: self.situation.scale_connected == Some(true) || self.scale_release.released(),
        });
        match action {
            AutoScaleAction::Nothing => {}
            AutoScaleAction::Changed => self.configuration_publish_pending = true,
            AutoScaleAction::Scan => command::bluetooth::start_scan(
                &mut self.bluetooth_status,
                &mut self.bluetooth_scan_deadline,
                self.bluetooth_scan_sender,
                busy,
                SCAN_MS,
            ),
        }
    }

    async fn look_up_next_start(&mut self) {
        let now = self.situation.now;
        if self.next_start_looked_up.is_some_and(|at| now.saturating_sub(at) < NEXT_START_MS) {
            return;
        }
        // Busy means that flash is being rewritten. The answer from before will do.
        let Ok(mut store) = with_timeout(Duration::from_millis(20), self.schedule_store.lock()).await else {
            return;
        };
        self.next_start_looked_up = Some(now);
        let at = store.get_next_switch_on().await;
        self.next_start = TimeKeeper::now_local()
            .zip(at)
            .map(|(now, at)| clock::next_start(now.naive_local(), at.naive_local()));
    }

    // ---- What is reported -------------------------------------------------------------

    pub(super) fn operation_status(&self) -> OperationStatus {
        let role = self.wiring.scale;
        let saved = self.bluetooth_associations.0.iter().find(|scale| scale.id == role);
        let connecting = self.comms_status.as_ref().is_some_and(|comms| {
            comms.peripheral_connection_status.get(&role).is_some_and(|link| link.connecting)
        });
        let scale = saved.or(self.auto_scale.picked()).map(|scale| ScaleStatus {
            name: scale.name.clone(),
            connected: self.situation.scale_connected == Some(true),
            saved: saved.is_some(),
            connecting: connecting && self.situation.scale_connected != Some(true),
        });
        OperationStatus {
            brew_heater_on: self.wiring.brew_heater.is_on(),
            steam_heater_on: self.wiring.steam_heater.is_on(),
            next_start: self.next_start,
            scale,
            ..self.operator.status(&self.situation)
        }
    }

    /// Commands that a routine may not give and that need more than the shared dispatcher.
    ///
    /// Returns the command when it is an ordinary one.
    pub(super) async fn handle_operator_command(&mut self, command: MachineCommand) -> Option<MachineCommand> {
        match command {
            MachineCommand::Operate(operation) => self.operate(operation).await,
            MachineCommand::SetMachineMode(mode) => self.switch_mode(mode).await,
            // From the list, the web page or a schedule: the same backflush as on the buttons.
            MachineCommand::RunRoutine(BACKFLUSH_ROUTINE, _) => {
                self.start_procedure(Procedure::Backflush).await
            }
            // Stopping a teach is what saves it.
            MachineCommand::CancelRoutine if self.teaching.is_some() => {
                self.finish_button_teach(true).await;
                self.handle_routine_exit(true).await;
            }
            MachineCommand::StopPumpingToWaterTap(_)
                if self.operator.teaching() == Some(TeachTarget::HotWater) =>
            {
                self.finish_hot_water_teach(true);
                self.stop_water_tap_dispensing().await;
            }
            command => return Some(command),
        }
        None
    }
}
