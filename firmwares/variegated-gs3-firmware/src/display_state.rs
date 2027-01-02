//! Shared display state model for dual boiler espresso machines
//!
//! This module provides a shared state model that can be used by both
//! the LCD renderer and the graphical renderer. It determines the current
//! display mode based on machine status.

use embassy_time::Instant;
use variegated_controller_lib::routine::Routine;
use variegated_controller_types::{MachineMode, RoutineIndex, Status, SingleGroupControllerGroups};
use variegated_machine_menu::RoutineRows;
use variegated_menu_content::lcd::{Lcd, ShotOutline};
use variegated_menu_content::panel::shot_summary_showing;
use crate::menu::MenuSnapshot;

/// Which screen is showing. Shared with the panel host, which reads input against the same
/// screens -- see `variegated_menu_content::panel::DisplayMode`.
pub use variegated_menu_content::panel::DisplayMode;

/// Shared display state tracker
pub struct DisplayState {
    /// Current system status
    pub status: Status,
    /// Last display update time for rate limiting
    ///
    /// Read only by `should_update`, which only the character LCD task calls -- the TFT
    /// renderer paces itself. `cfg_attr` rather than a bare `allow` so this still reports
    /// as dead if the LCD stops using it too.
    #[cfg_attr(not(feature = "character-display"), allow(dead_code))]
    last_update: Instant,
    /// Where the menu is, cached from `MENU_WATCH` by whichever display task owns this.
    pub menu: MenuSnapshot,
    /// The routines the menu is listing, cached from the repository by the display task.
    ///
    /// Fetched here rather than published in `MenuSnapshot` because that payload is `Copy`
    /// and this is not, and because a routine's name -- unlike its value column -- does not
    /// change under a stationary selection, so there is nothing for a stale copy to get
    /// wrong. Both this and the button task build it through
    /// `variegated_machine_menu::routine_rows`, so the order is the same list on both sides.
    pub menu_routines: Option<RoutineRows>,
    /// What this machine declares it can sense, for deciding whether a routine can run.
    ///
    /// `None` until the first menu fetch populates it from `MACHINE_DEFINITION_REF`; that
    /// global is behind an async mutex and `menu_data` is sync, so it is latched at the one
    /// point that is already async. `None` reads as runnable -- see
    /// `variegated_menu_content::capabilities`.
    pub machine_definition: Option<&'static variegated_controller_types::MachineDefinition>,
    /// The routine whose parameter screen is open, and which one it is.
    ///
    /// The parameter rows need its names and units on every frame. The Silvia re-locks the
    /// repository for these per frame; this caches, the way `current_routine` already does
    /// for the routine-execution screen.
    ///
    /// Doubly optional, and the distinction matters. The outer says whether the fetch has
    /// happened; the inner is its result, `None` for a routine that has been deleted over
    /// HTTP while its screen was open. Collapsing them would make "not found" indistinguishable
    /// from "not fetched", and `menu_pending_fetch` would then ask again on every frame --
    /// re-taking the repository lock in a render loop, forever.
    pub menu_routine: Option<(RoutineIndex, Option<Routine>)>,
    /// What the menu reads out of `Configuration`, and the associations it lists.
    ///
    /// This task subscribes to the configuration channel purely for these. Until the
    /// Settings menu grew rows backed by `Configuration` it had no reason to -- the button
    /// task kept the one float that was needed, and both renderers passed `None`, which is
    /// why a config-backed row would have drawn blank here.
    ///
    /// `None` until the first `Configuration` arrives. The controller republishes every ten
    /// seconds whether or not anything changed, so the gap after boot is bounded.
    menu_config: Option<crate::menu::MenuConfig>,
    /// Where the panel's content sits. See [`Self::panel_origin`].
    panel_origin: variegated_controller_types::panel::PanelOrigin,
    /// Which optional data points the routine screen may draw. See
    /// [`Self::panel_data_points`].
    panel_data_points: variegated_controller_types::panel::PanelDataPoints,
    /// The Bluetooth associations, for the Bluetooth submenu.
    ///
    /// Cloned out of the published `Configuration` rather than borrowed from it: this task
    /// does not keep the `Configuration`, and the list is at most four entries of a name and
    /// a few scalars.
    bluetooth: Option<variegated_controller_types::bluetooth::BluetoothPeripheralList>,
    /// The schedule list, for the Schedules submenu.
    ///
    /// **Not fetched by this task**, unlike `menu_routines`. The button task is the sole
    /// builder and publishes it here, because a sparse-indexed list fetched independently on
    /// two sides is two chances to disagree about its length -- and this one changes under the
    /// user, since toggling `Enabled` rewrites it.
    schedules: Option<variegated_machine_menu::ScheduleRows>,
    /// Whether the machine is ready, kept here as the button panel keeps it: once hot, it
    /// stays hot. Both are fed the same statuses, so the screen and the lights agree.
    readiness: variegated_menu_content::panel::Readiness,
    readiness_latch: variegated_menu_content::panel::lights::ReadinessLatch,
}

impl DisplayState {
    /// Create a new display state tracker
    pub fn new() -> Self {
        Self {
            status: Status::default(),
            last_update: Instant::now(),
            menu: MenuSnapshot::default(),
            menu_routines: None,
            machine_definition: None,
            menu_routine: None,
            menu_config: None,
            panel_origin: variegated_controller_types::panel::PanelOrigin::DEFAULT,
            panel_data_points: variegated_controller_types::panel::PanelDataPoints::DEFAULT,
            bluetooth: None,
            schedules: None,
            readiness: variegated_menu_content::panel::Readiness::Ready,
            readiness_latch: Default::default(),
        }
    }

    /// Take what the menu needs from a freshly published projection.
    pub fn update_menu_config(&mut self, snapshot: crate::menu::MenuConfigSnapshot) {
        self.menu_config = Some(snapshot.config);
        self.panel_origin = snapshot.panel_origin;
        self.panel_data_points = snapshot.panel_data_points;
        self.bluetooth = Some(snapshot.bluetooth);
        self.schedules = Some(snapshot.schedules);
    }

    /// Which optional data points the routine screen may draw.
    ///
    /// Non-`Option` for the reason [`Self::panel_origin`] is: the shipped default is a real
    /// answer -- show everything measurable -- so the frames before the button task has
    /// published are not a state the panel has to represent.
    pub fn panel_data_points(&self) -> variegated_controller_types::panel::PanelDataPoints {
        self.panel_data_points
    }

    /// Where the panel's content sits inside the bezel's aperture.
    ///
    /// Non-`Option`, unlike everything else that arrives on this watch: the trim always has a
    /// value, because the shipped default is one. Before the button task has published, this
    /// is that default -- which is what the firmware has always drawn at, so a machine that
    /// has never been trimmed does not move on the first frame after boot.
    pub fn panel_origin(&self) -> variegated_controller_types::panel::PanelOrigin {
        self.panel_origin
    }

    /// The configuration projection, or its `Default` before the first one arrives.
    ///
    /// `Default` is deliberately the "nothing known" shape -- absent ceilings and a brew
    /// mode of `Off` -- so the rows it feeds grey out rather than showing invented numbers.
    pub fn menu_config(&self) -> crate::menu::MenuConfig {
        self.menu_config.unwrap_or_default()
    }

    /// What the menu needs in order to have rows, as this task has it cached.
    pub fn menu_data(&self) -> crate::menu::MenuData<'_> {
        // Recomputed per frame from the live status rather than cached with the routine, so a
        // scale that drops while a screen is open greys what depends on it. Cheap: a handful of
        // map lookups over at most sixteen peripherals.
        let capabilities = variegated_menu_content::capabilities::MachineCapabilities::new(
            self.machine_definition,
            &self.status.peripheral_status,
        );
        let lists = variegated_menu_content::capabilities::MenuLists {
            routines: self.menu_routines.as_ref(),
            routine: self.menu_routine.as_ref().and_then(|(_, routine)| routine.as_ref()),
            schedules: self.schedules.as_ref(),
            bluetooth: self.bluetooth.as_ref(),
        };
        // The edited values come over the watch rather than from the repository: they are the
        // one part of a parameter screen that no renderer could derive.
        crate::menu::MenuData::assemble(
            lists,
            self.menu.state.values(),
            &capabilities,
            &self.menu_config(),
        )
    }

    /// What this task still has to fetch for the open menu. See `menu::pending_fetch`.
    pub fn menu_pending_fetch(&self) -> Option<crate::menu::MenuFetch> {
        crate::menu::pending_fetch(
            self.menu.state.top(),
            self.menu_routines.is_some(),
            self.menu_routine.as_ref().map(|(index, _)| *index),
        )
    }

    /// Drop what was fetched for a menu that is no longer open.
    pub fn release_menu_data(&mut self) {
        self.menu_routines = None;
        self.menu_routine = None;
        // **`schedules` is deliberately not cleared.** It arrives on the config watch rather
        // than from a fetch here, so nothing in this task would ask for it again -- dropping
        // it would leave the Schedules list blank until the button task next happened to
        // republish, which on an unchanged machine is never.
    }

    /// Everything the menu's value column needs, for this frame.
    pub fn menu_context(&self) -> crate::menu::MenuContext {
        crate::menu::MenuContext::from_status(
            &self.status,
            self.menu.wifi_pending,
            self.menu_config(),
            self.panel_origin,
            crate::menu::PANEL_ORIGIN_MAX,
            self.panel_data_points,
            self.menu.service_action,
        )
    }

    /// The 16x2 screens for this moment. The colour display takes from the same ones what it has
    /// no screen of its own for, so the two can't say different things.
    pub fn lcd(&self, shot: ShotOutline, now_ms: u64) -> Lcd<'_> {
        Lcd {
            status: &self.status,
            panel: &self.menu,
            data: self.menu_data(),
            ctx: self.menu_context(),
            profile: &crate::menu::PANEL,
            shot,
            now_ms,
        }
    }

    /// A refusal that should still be on screen.
    ///
    /// **The deadline comes from the button task and is compared here**, which is why nothing
    /// takes this down: the notice rides on `MenuSnapshot` and stays there after it expires,
    /// so a second publish would be needed to clear it and there is nothing to publish. Each
    /// display simply stops drawing it.
    ///
    /// Both tasks read the same `Instant` from the same clock, so the two panels take it down
    /// together.
    pub fn active_notice(&self) -> Option<crate::menu::Notice> {
        self.menu.notice.filter(|notice| notice.is_showing(Instant::now().as_millis()))
    }

    /// Whether the character display is due for a frame: ten times a second. The colour display
    /// paces itself.
    #[cfg_attr(not(feature = "character-display"), allow(dead_code))]
    pub fn should_update(&mut self) -> bool {
        let now = Instant::now();
        if now.saturating_duration_since(self.last_update).as_millis() >= 100 {
            self.last_update = now;
            true
        } else {
            false
        }
    }

    /// Take a new status.
    pub fn update_status(&mut self, new_status: Status) {
        self.readiness = self.readiness_latch.update(&new_status);
        self.status = new_status;
    }

    /// Whether the machine is ready to pull. See
    /// `variegated_menu_content::panel::lights::ReadinessLatch`.
    #[cfg_attr(not(feature = "tft-display"), allow(dead_code))]
    pub fn readiness(&self) -> variegated_menu_content::panel::Readiness {
        self.readiness
    }

    /// Whether a shot is running.
    fn is_brewing(&self) -> bool {
        self.status
            .get_group_status(SingleGroupControllerGroups::SingleGroup.as_index())
            .is_some_and(|group| group.is_brewing)
    }

    /// Determine the current display mode based on machine status
    pub fn get_display_mode(&self) -> DisplayMode {
        // Check machine mode first
        match self.status.mode {
            MachineMode::Off => return DisplayMode::Off,
            MachineMode::PowerSaveStandby => return DisplayMode::PowerSaveStandby,
            MachineMode::On => {
                // Continue with normal logic when machine is on
            }
        }

        // Check for routine execution
        if self.status.routine_execution.is_some() {
            return DisplayMode::RoutineExecution;
        }

        if self.is_brewing() {
            return DisplayMode::Brewing;
        }

        // The finished shot: ten seconds, or until a button is pressed.
        if shot_summary_showing(&self.status, self.menu.last_press_ms, Instant::now().as_millis()) {
            return DisplayMode::PostBrew;
        }

        // Default to idle
        DisplayMode::Idle
    }
}

impl Default for DisplayState {
    fn default() -> Self {
        Self::new()
    }
}
