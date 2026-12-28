use async_trait::async_trait;
use embassy_sync::blocking_mutex::raw::RawMutex;
use embassy_sync::mutex::Mutex;
use embassy_time::{Duration, Instant};
use variegated_control_algorithm::pump_guard::{Outputs, PumpGuard, Readings, Rules};
use crate::{Supervision, SupervisionReport, BrewMechanism, BrewMechanismError, WaterTapMechanism, WaterTapMechanismError, HexadecimalDutyCycleType, WaterLevelType, Pump, ServiceAction, ServiceMechanism, ServiceMechanismError, ValveMechanism};
use super::BREW_BOILER_FILL_DUTY;
use alloc::boxed::Box;
use defmt::Format;

#[derive(Debug, Clone, Format)]
pub struct DualBoilerConfig {
    pub heating_element_interlock: bool,
    pub allow_simultaneous_operations: bool,
}

impl Default for DualBoilerConfig {
    fn default() -> Self {
        DualBoilerConfig {
            heating_element_interlock: true,
            allow_simultaneous_operations: true,
        }
    }
}

pub struct DualBoilerMechanism<'a> {
    pump: Option<Box<dyn Pump + Send + 'a>>,
    group_solenoid: Option<Box<dyn ValveMechanism + Send + 'a>>,
    fill_solenoid: Option<Box<dyn ValveMechanism + Send + 'a>>,
    water_dispersal_solenoid: Option<Box<dyn ValveMechanism + Send + 'a>>,
    steam_dispersal_solenoid: Option<Box<dyn ValveMechanism + Send + 'a>>,
    config: DualBoilerConfig,
    // Unified resource requests
    brew_request: Option<HexadecimalDutyCycleType>,
    water_dispersal_request: Option<HexadecimalDutyCycleType>,
    fill_request: Option<HexadecimalDutyCycleType>,
    steam_dispersal_request: bool,
    service_request: Option<ServiceAction>,
    // Everything below decides what becomes of the requests above.
    guard: PumpGuard,
    supervision: Supervision,
    outputs: Outputs,
}

impl<'a> DualBoilerMechanism<'a> {
    pub fn new(
        pump: Option<Box<dyn Pump + Send + 'a>>,
        group_solenoid: Option<Box<dyn ValveMechanism + Send + 'a>>,
        fill_solenoid: Option<Box<dyn ValveMechanism + Send + 'a>>,
        water_dispersal_solenoid: Option<Box<dyn ValveMechanism + Send + 'a>>,
        steam_dispersal_solenoid: Option<Box<dyn ValveMechanism + Send + 'a>>,
        config: DualBoilerConfig,
    ) -> Self {
        DualBoilerMechanism {
            pump,
            group_solenoid,
            fill_solenoid,
            water_dispersal_solenoid,
            steam_dispersal_solenoid,
            config,
            brew_request: None,
            water_dispersal_request: None,
            fill_request: None,
            steam_dispersal_request: false,
            service_request: None,
            guard: PumpGuard::new(),
            // Off until the controller says otherwise, so nothing can run before it does.
            supervision: Supervision::default(),
            outputs: Outputs::default(),
        }
    }

    pub fn get_pump_duty_cycle(&self) -> Option<HexadecimalDutyCycleType> {
        self.pump.as_ref().map(|pump| pump.get_duty_cycle())
    }

    pub fn get_group_solenoid_state(&self) -> Option<bool> {
        self.group_solenoid.as_ref().map(|solenoid| solenoid.get_binary_state())
    }

    /// Which request gets the pump and the valves, before the guard has its say. Highest first:
    ///
    /// 0. A procedure (emptying, backflush, first start), then a service operation. Exclusive.
    /// 1. Brewing. Blocks filling and hot water: there is one pump.
    /// 2. Hot water, with the fill next to it if the operator allows that.
    /// 3. Filling.
    ///
    /// Steam needs no pump and can run next to 1 and 2.
    ///
    /// While the machine is off only the first group passes. That one test covers everything that
    /// can ask for something, now and later, instead of each asking for itself.
    fn wanted_outputs(&self) -> (Outputs, bool) {
        let pump = |duty: HexadecimalDutyCycleType| Outputs { pump: duty.value(), ..Outputs::default() };
        let steam = self.steam_dispersal_request;

        if let Some(procedure) = self.supervision.procedure {
            (procedure, false)
        } else if let Some(operation) = self.service_request {
            let outputs = match operation {
                ServiceAction::BrewBoilerFill => {
                    Outputs { group: true, ..pump(BREW_BOILER_FILL_DUTY.into()) }
                }
                ServiceAction::ServiceBoilerFill => {
                    Outputs { fill: true, ..pump(HexadecimalDutyCycleType::FULL) }
                }
                ServiceAction::OpenBrewSolenoid => Outputs { group: true, ..Outputs::default() },
                ServiceAction::OpenTeaSolenoid => Outputs { water: true, ..Outputs::default() },
            };
            (outputs, false)
        } else if !self.supervision.machine_on {
            (Outputs::default(), false)
        } else if let Some(duty) = self.brew_request {
            (
                Outputs { group: true, ..pump(duty) },
                steam && self.config.allow_simultaneous_operations,
            )
        } else if let Some(duty) = self.water_dispersal_request {
            match self.fill_request.filter(|_| self.supervision.fill_while_dispensing) {
                // One pump feeds both, so the faster of the two speeds.
                Some(fill) => {
                    let duty = if fill.value() > duty.value() { fill } else { duty };
                    (Outputs { water: true, fill: true, ..pump(duty) }, steam)
                }
                None => (Outputs { water: true, ..pump(duty) }, steam),
            }
        } else if let Some(duty) = self.fill_request {
            (Outputs { fill: true, ..pump(duty) }, false)
        } else {
            (Outputs::default(), steam)
        }
    }

    /// Switch the hardware to what is wanted, as far as the guard allows.
    ///
    /// The only place in the firmware that drives the pump and these valves. Called when a request
    /// changes and on every pass of the controller, because the guard has to notice things that
    /// *stop* happening.
    fn arbitrate_all_resources(&mut self) {
        let (wanted, steam) = self.wanted_outputs();
        let rules = Rules {
            guard_group: self.supervision.boiler_guard,
            has_tacho: self.supervision.has_tacho,
            cold_fill: self.supervision.coffee_boiler_cold
                && self.supervision.procedure.is_none()
                && self.service_request == Some(ServiceAction::BrewBoilerFill),
        };
        let readings = Readings { rpm: self.supervision.rpm, pressure: self.supervision.pressure };
        let outputs = self.guard.step(Instant::now().as_millis(), wanted, readings, rules);
        self.outputs = outputs;

        let position = |open: bool| if open { 100 } else { 0 };
        // The group before the pump: when both stop in one pass, the valve must not be the last.
        if let Some(solenoid) = &mut self.group_solenoid {
            let _ = solenoid.set_valve_state(position(outputs.group));
        }
        if let Some(pump) = &mut self.pump {
            let _ = pump.set_duty_cycle(HexadecimalDutyCycleType::new(outputs.pump));
        }
        if let Some(solenoid) = &mut self.water_dispersal_solenoid {
            let _ = solenoid.set_valve_state(position(outputs.water));
        }
        if let Some(solenoid) = &mut self.fill_solenoid {
            let _ = solenoid.set_valve_state(position(outputs.fill));
        }
        if let Some(solenoid) = &mut self.steam_dispersal_solenoid {
            let _ = solenoid.set_valve_state(position(steam));
        }
    }

    /// Take in this moment's readings and rules, act on them, and say how it went.
    pub fn supervise(&mut self, supervision: Supervision) -> SupervisionReport {
        self.supervision = supervision;
        self.arbitrate_all_resources();
        SupervisionReport {
            fault: self.guard.fault(),
            group_open: self.guard.group_open(),
            outputs: self.outputs,
        }
    }

    // Unified resource request methods
    pub fn request_brew_state(&mut self, brewing: bool, duty_cycle: HexadecimalDutyCycleType) {
        self.brew_request = if brewing {
            Some(duty_cycle)
        } else {
            None
        };
        self.arbitrate_all_resources();
    }

    pub fn request_water_dispersal_state(&mut self, dispensing: bool, duty_cycle: HexadecimalDutyCycleType) {
        self.water_dispersal_request = if dispensing {
            Some(duty_cycle)
        } else {
            None
        };
        self.arbitrate_all_resources();
    }

    pub fn request_fill_state(&mut self, filling: bool, duty_cycle: HexadecimalDutyCycleType) {
        self.fill_request = if filling {
            Some(duty_cycle)
        } else {
            None
        };
        self.arbitrate_all_resources();
    }

    pub fn request_steam_dispersal_state(&mut self, steaming: bool) {
        self.steam_dispersal_request = steaming;
        self.arbitrate_all_resources();
    }

    /// Hold the actuators for a service operation, or release them with `None`.
    ///
    /// Refuses to start one over a brew or a water tap, which would otherwise be cut off mid-pour
    /// by the arbitration above. A pending fill is not a reason to refuse: filling is the lowest
    /// priority already, and resumes when the operation is released.
    pub fn request_service(&mut self, operation: Option<ServiceAction>) -> Result<(), ServiceMechanismError> {
        if let Some(operation) = operation {
            if !self.supports_service(operation) {
                return Err(ServiceMechanismError::NotFitted);
            }
            if self.brew_request.is_some() || self.water_dispersal_request.is_some() {
                return Err(ServiceMechanismError::Busy);
            }
        }
        self.service_request = operation;
        self.arbitrate_all_resources();
        Ok(())
    }

    pub fn service_operation(&self) -> Option<ServiceAction> {
        self.service_request
    }

    pub fn supports_service(&self, operation: ServiceAction) -> bool {
        match operation {
            ServiceAction::BrewBoilerFill => self.pump.is_some() && self.group_solenoid.is_some(),
            ServiceAction::ServiceBoilerFill => self.pump.is_some() && self.fill_solenoid.is_some(),
            ServiceAction::OpenBrewSolenoid => self.group_solenoid.is_some(),
            ServiceAction::OpenTeaSolenoid => self.water_dispersal_solenoid.is_some(),
        }
    }
}

/// How long a boiler's level must read at or above its fill threshold before a fill counts as
/// done.
const FILL_LEVEL_HOLD: Duration = Duration::from_secs(2);

/// Whether a filling boiler's level has held at or above its threshold for [`FILL_LEVEL_HOLD`].
///
/// For a fill started by hand from the service menu. The automatic fill has the same two seconds in
/// `variegated-controller-lib`'s `operation::water`.
#[derive(Debug, Clone, Copy, Default)]
pub struct LevelHold {
    reached_at: Option<Instant>,
}

impl LevelHold {
    pub const fn new() -> Self {
        LevelHold { reached_at: None }
    }

    /// Record a reading, and answer whether the level has now held long enough.
    ///
    /// A reading below the threshold restarts the hold.
    pub fn observe(&mut self, level: WaterLevelType, threshold: WaterLevelType, now: Instant) -> bool {
        if level < threshold {
            self.reached_at = None;
            return false;
        }
        let reached_at = *self.reached_at.get_or_insert(now);
        now.saturating_duration_since(reached_at) >= FILL_LEVEL_HOLD
    }

    pub fn reset(&mut self) {
        self.reached_at = None;
    }
}

pub struct DualBoilerFillMechanism<'a, M: RawMutex> {
    mechanism: &'a Mutex<M, DualBoilerMechanism<'a>>,
}

impl<'a, M: RawMutex> DualBoilerFillMechanism<'a, M> {
    pub fn new(mechanism: &'a Mutex<M, DualBoilerMechanism<'a>>) -> Self {
        DualBoilerFillMechanism {
            mechanism,
        }
    }

    pub async fn set_fill_state(&mut self, filling: bool, duty_cycle: HexadecimalDutyCycleType) {
        let mut mechanism = self.mechanism.lock().await;
        mechanism.request_fill_state(filling, duty_cycle);
    }

}

pub struct DualBoilerBrewMechanism<'a, M: RawMutex> {
    mechanism: &'a Mutex<M, DualBoilerMechanism<'a>>,
}

impl<'a, M: RawMutex> DualBoilerBrewMechanism<'a, M> {
    pub fn new(mechanism: &'a Mutex<M, DualBoilerMechanism<'a>>) -> Self {
        DualBoilerBrewMechanism { mechanism }
    }
}

#[async_trait]
impl<'a, M: RawMutex + Sync> BrewMechanism for DualBoilerBrewMechanism<'a, M> {
    async fn set_state(&mut self, brewing: bool, duty_cycle: HexadecimalDutyCycleType) -> Result<(), BrewMechanismError> {
        let mut mechanism = self.mechanism.lock().await;
        mechanism.request_brew_state(brewing, duty_cycle);
        Ok(())
    }

    fn get_pump_duty_cycle(&self) -> Option<HexadecimalDutyCycleType> {
        let mechanism = self.mechanism.try_lock();
        mechanism.ok().and_then(|m| m.get_pump_duty_cycle())
    }

    fn get_brew_state(&self) -> bool {
        let mechanism = self.mechanism.try_lock();
        mechanism.map_or(false, |m| m.brew_request.is_some())
    }

    fn get_three_way_valve_open(&self) -> Option<bool> {
        let mechanism = self.mechanism.try_lock();
        mechanism.ok().and_then(|m| m.get_group_solenoid_state())
    }
}

pub struct DualBoilerServiceMechanism<'a, M: RawMutex> {
    mechanism: &'a Mutex<M, DualBoilerMechanism<'a>>,
}

impl<'a, M: RawMutex> DualBoilerServiceMechanism<'a, M> {
    pub fn new(mechanism: &'a Mutex<M, DualBoilerMechanism<'a>>) -> Self {
        DualBoilerServiceMechanism { mechanism }
    }
}

#[async_trait]
impl<'a, M: RawMutex + Sync> ServiceMechanism for DualBoilerServiceMechanism<'a, M> {
    async fn set_operation(&mut self, operation: Option<ServiceAction>) -> Result<(), ServiceMechanismError> {
        let mut mechanism = self.mechanism.lock().await;
        mechanism.request_service(operation)
    }

    fn get_operation(&self) -> Option<ServiceAction> {
        self.mechanism.try_lock().ok().and_then(|m| m.service_operation())
    }

    async fn supervise(&mut self, supervision: Supervision) -> SupervisionReport {
        self.mechanism.lock().await.supervise(supervision)
    }

    fn supports(&self, operation: ServiceAction) -> bool {
        // `try_lock` like the getters above; the actuator set never changes after construction,
        // so a contended lock answering "no" can only delay a start by one press.
        self.mechanism.try_lock().map_or(false, |m| m.supports_service(operation))
    }
}

pub struct DualBoilerWaterTapMechanism<'a, M: RawMutex> {
    mechanism: &'a Mutex<M, DualBoilerMechanism<'a>>,
}

impl<'a, M: RawMutex> DualBoilerWaterTapMechanism<'a, M> {
    pub fn new(mechanism: &'a Mutex<M, DualBoilerMechanism<'a>>) -> Self {
        DualBoilerWaterTapMechanism { mechanism }
    }
}

#[async_trait]
impl<'a, M: RawMutex + Sync> WaterTapMechanism for DualBoilerWaterTapMechanism<'a, M> {
    async fn set_state(&mut self, dispensing: bool, duty_cycle: HexadecimalDutyCycleType) -> Result<(), WaterTapMechanismError> {
        let mut mechanism = self.mechanism.lock().await;
        mechanism.request_water_dispersal_state(dispensing, duty_cycle);
        Ok(())
    }

    fn get_pump_duty_cycle(&self) -> Option<HexadecimalDutyCycleType> {
        let mechanism = self.mechanism.try_lock();
        mechanism.ok().and_then(|m| m.get_pump_duty_cycle())
    }

    fn get_dispensing_state(&self) -> bool {
        let mechanism = self.mechanism.try_lock();
        mechanism.map_or(false, |m| m.water_dispersal_request.is_some())
    }
}