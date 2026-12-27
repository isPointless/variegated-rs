//! Connecting to a scale without anybody assigning it.
//!
//! With nothing saved, the machine looks for a few seconds and takes the supported scale with the
//! strongest signal. That one is only remembered while the machine is on. Once it is saved, or one
//! was assigned on the web page, only that scale connects and nothing is searched for.

use variegated_controller_types::bluetooth::{
    BluetoothPeripheralAssociation, BluetoothPeripheralList, DiscoveredBluetoothPeripheral,
};
use variegated_controller_types::PeripheralId;

/// One look around. Short, because Wi-Fi shares the antenna.
pub const SCAN_MS: u16 = 3_000;
/// Between two looks, just after switching on.
const SOON_MS: u64 = 10_000;
/// And later, when it seems nobody is going to switch a scale on.
const LATER_MS: u64 = 30_000;
const JUST_ON_MS: u64 = 120_000;
/// Without a connection for this long the pick was wrong, or that scale left. Look again.
const GIVE_UP_MS: u64 = 60_000;

#[derive(Clone, Copy, Debug)]
pub struct AutoScaleInputs<'a> {
    pub now: u64,
    pub on: bool,
    /// A shot or anything else that shouldn't be disturbed by a search.
    pub busy: bool,
    /// A search is already going on, ours or somebody else's.
    pub scanning: bool,
    /// Which role the scale is to fill.
    pub role: PeripheralId,
    pub saved: &'a BluetoothPeripheralList,
    pub discovered: &'a [DiscoveredBluetoothPeripheral],
    pub connected: bool,
}

/// What to do now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutoScaleAction {
    Nothing,
    /// Start a search of [`SCAN_MS`].
    Scan,
    /// The temporary scale changed: tell the Bluetooth side.
    Changed,
}

/// See the module documentation.
#[derive(Clone, Debug, Default)]
pub struct AutoScale {
    picked: Option<BluetoothPeripheralAssociation>,
    on_since: Option<u64>,
    last_scan: Option<u64>,
    /// Our own search is running or has just ended, so its results are for us to look at.
    looking: bool,
    last_connected: u64,
}

impl AutoScale {
    /// The scale the machine picked by itself.
    pub fn picked(&self) -> Option<&BluetoothPeripheralAssociation> {
        self.picked.as_ref()
    }

    /// Let go of it, because it was saved or is to be forgotten.
    pub fn take(&mut self) -> Option<BluetoothPeripheralAssociation> {
        self.looking = false;
        self.picked.take()
    }

    pub fn update(&mut self, inputs: AutoScaleInputs) -> AutoScaleAction {
        let has_saved = inputs.saved.iter().any(|saved| saved.id == inputs.role);
        if !inputs.on || has_saved {
            self.on_since = None;
            self.last_scan = None;
            return if self.take().is_some() { AutoScaleAction::Changed } else { AutoScaleAction::Nothing };
        }
        let on_since = *self.on_since.get_or_insert(inputs.now);

        if self.picked.is_some() {
            if inputs.connected || inputs.busy {
                self.last_connected = inputs.now;
            } else if inputs.now.saturating_sub(self.last_connected) >= GIVE_UP_MS {
                self.take();
                return AutoScaleAction::Changed;
            }
            return AutoScaleAction::Nothing;
        }

        if inputs.scanning || inputs.busy {
            return AutoScaleAction::Nothing;
        }
        if self.looking {
            self.looking = false;
            let best = inputs
                .discovered
                .iter()
                .filter(|found| found.suggested_driver.is_some_and(|driver| driver.is_scale()))
                // One that has another job, on the grinder for instance.
                .filter(|found| !inputs.saved.iter().any(|saved| saved.address == found.address))
                .max_by_key(|found| found.rssi);
            if let Some(best) = best {
                self.picked = Some(BluetoothPeripheralAssociation {
                    id: inputs.role,
                    address: best.address,
                    address_random: best.address_random,
                    driver: best.suggested_driver.unwrap_or_default(),
                    enabled: true,
                    name: best.name.clone(),
                });
                self.last_connected = inputs.now;
                return AutoScaleAction::Changed;
            }
        }
        let pause = if inputs.now.saturating_sub(on_since) < JUST_ON_MS { SOON_MS } else { LATER_MS };
        if self.last_scan.is_none_or(|last| inputs.now.saturating_sub(last) >= pause) {
            self.last_scan = Some(inputs.now);
            self.looking = true;
            return AutoScaleAction::Scan;
        }
        AutoScaleAction::Nothing
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use variegated_controller_types::bluetooth::{bluetooth_name, BluetoothDriverKind};

    const ROLE: PeripheralId = 7;

    fn found(address: u8, rssi: i8, driver: Option<BluetoothDriverKind>) -> DiscoveredBluetoothPeripheral {
        DiscoveredBluetoothPeripheral {
            address: [address; 6],
            address_random: false,
            name: bluetooth_name("scale"),
            rssi,
            suggested_driver: driver,
        }
    }

    fn inputs<'a>(
        now: u64,
        saved: &'a BluetoothPeripheralList,
        discovered: &'a [DiscoveredBluetoothPeripheral],
    ) -> AutoScaleInputs<'a> {
        AutoScaleInputs { now, on: true, busy: false, scanning: false, role: ROLE, saved, discovered, connected: false }
    }

    #[test]
    fn the_strongest_supported_scale_wins() {
        let saved = BluetoothPeripheralList::new();
        let around = [
            found(1, -80, Some(BluetoothDriverKind::Bookoo)),
            found(2, -50, Some(BluetoothDriverKind::AcaiaNew)),
            found(3, -30, None),
            found(4, -20, Some(BluetoothDriverKind::BelkaPortal)),
        ];
        let mut auto = AutoScale::default();
        assert_eq!(auto.update(inputs(0, &saved, &around)), AutoScaleAction::Scan);
        let searching = AutoScaleInputs { scanning: true, ..inputs(1_000, &saved, &around) };
        assert_eq!(auto.update(searching), AutoScaleAction::Nothing);
        assert_eq!(auto.update(inputs(3_100, &saved, &around)), AutoScaleAction::Changed);
        assert_eq!(auto.picked().unwrap().address, [2; 6]);
    }

    #[test]
    fn a_saved_scale_is_the_only_one() {
        let mut saved = BluetoothPeripheralList::new();
        saved.push(BluetoothPeripheralAssociation { id: ROLE, ..Default::default() }).unwrap();
        let mut auto = AutoScale::default();
        assert_eq!(auto.update(inputs(0, &saved, &[])), AutoScaleAction::Nothing);
    }

    #[test]
    fn a_scale_with_another_job_is_left_alone() {
        let mut saved = BluetoothPeripheralList::new();
        saved
            .push(BluetoothPeripheralAssociation { id: 9, address: [1; 6], ..Default::default() })
            .unwrap();
        let around = [found(1, -40, Some(BluetoothDriverKind::Bookoo))];
        let mut auto = AutoScale::default();
        auto.update(inputs(0, &saved, &around));
        assert_eq!(auto.update(inputs(3_000, &saved, &around)), AutoScaleAction::Nothing);
    }

    #[test]
    fn switching_off_lets_go_and_a_shot_is_not_disturbed() {
        let saved = BluetoothPeripheralList::new();
        let around = [found(1, -40, Some(BluetoothDriverKind::Bookoo))];
        let mut auto = AutoScale::default();
        let busy = AutoScaleInputs { busy: true, ..inputs(0, &saved, &around) };
        assert_eq!(auto.update(busy), AutoScaleAction::Nothing);
        auto.update(inputs(0, &saved, &around));
        auto.update(inputs(3_000, &saved, &around));
        let off = AutoScaleInputs { on: false, ..inputs(4_000, &saved, &around) };
        assert_eq!(auto.update(off), AutoScaleAction::Changed);
        assert!(auto.picked().is_none());
    }

    #[test]
    fn a_scale_that_does_not_connect_is_dropped_and_searching_slows_down() {
        let saved = BluetoothPeripheralList::new();
        let around = [found(1, -40, Some(BluetoothDriverKind::Bookoo))];
        let mut auto = AutoScale::default();
        auto.update(inputs(0, &saved, &around));
        auto.update(inputs(3_000, &saved, &around));
        assert_eq!(auto.update(inputs(62_900, &saved, &around)), AutoScaleAction::Nothing);
        assert_eq!(auto.update(inputs(63_000, &saved, &around)), AutoScaleAction::Changed);

        let mut auto = AutoScale::default();
        let scans = |auto: &mut AutoScale, from: u64, to: u64| {
            (from..to)
                .step_by(100)
                .filter(|now| auto.update(inputs(*now, &saved, &[])) == AutoScaleAction::Scan)
                .count()
        };
        assert_eq!(scans(&mut auto, 0, 60_000), 6);
        scans(&mut auto, 60_000, 180_000);
        assert_eq!(scans(&mut auto, 180_000, 240_000), 2);
    }
}
