//! The scales that need no session state worth a module of their own.
//!
//! ACAIA and BooKoo have modules because their framing is involved: reassembly, checksums on
//! what arrives, two generations. Everything here is simpler. One notification is one reading
//! at a fixed offset, a command is a handful of bytes, and the differences between makes fit in
//! a table. So there is one driver for all of them, and adding a scale is a row in [`Model::info`],
//! a name in [`model_from_name`], an arm in [`Protocol::decode`] and an arm in
//! [`Protocol::command`].
//!
//! # Where the bytes come from, and how far to trust them
//!
//! The layouts are interoperability facts: UUIDs, offsets and command bytes, as documented by
//! the open-source coffee-scale community and gathered by the maintainer of
//! `ESP32Arduino-BLEScale`. The code here is written for this crate.
//!
//! **Only Felicita has been confirmed on real hardware**, there and not here. Every other model
//! is implemented from its description and has yet to meet the scale it claims to speak to. The
//! tests in this file prove that the code does what the description says; they cannot prove that
//! the description is right.
//!
//! # Weights are always grams
//!
//! [`Protocol::decode`] returns grams whatever the display shows, and refuses a frame it does not
//! recognise instead of guessing. A wrong weight stops a shot early or never; a missing one is
//! noticed and handled.

/// A Bluetooth UUID, short or long. The driver turns it into the radio stack's own type, which
/// this crate deliberately does not know about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Id {
    /// A 16-bit id in the Bluetooth base range.
    Short(u16),
    /// A vendor's own 128-bit id, written as it reads: most significant digit first.
    Long(u128),
}

/// A scale that [`Protocol`] can speak to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Model {
    /// Felicita Arc, Incline and Parallel.
    Felicita,
    /// Decent Scale.
    Decent,
    /// Espressi Scale. The Decent protocol without its keep-alive.
    Espressi,
    /// Hiroia Jimmy.
    HiroiaJimmy,
    /// Atomax Skale 2.
    Skale,
    /// Eureka Precisa.
    EurekaPrecisa,
    /// SmartChef. Takes no commands, so it is tared in software.
    SmartChef,
    /// DiFluid Microbalance.
    Difluid,
    /// DiFluid Microbalance Ti: the same protocol on another service.
    DifluidTi,
    /// Varia Aku and Aku Mini.
    VariaAku,
    /// The older Timemore scale.
    Timemore,
    /// Timemore Basic 3 and Dot, which use a framed protocol with a CRC.
    TimemoreBasic,
    /// Blackcoffee.io. Takes no commands.
    Blackcoffee,
    /// Futula and LFSmart scales, made by Lefu.
    Futula,
    /// WeighMyBru, a do-it-yourself scale.
    WeighMyBru,
    /// WeighMaster ECS-02 and Mantabrew.
    WeighMaster,
    /// The do-it-yourself "mpy-coffee" scale. Takes no commands.
    MpyCoffee,
    /// The do-it-yourself "coffee-scale" written in Rust. Takes no commands.
    CoffeeScale,
}

/// What the radio side needs to know about a [`Model`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Info {
    /// Name for log lines.
    pub name: &'static str,
    /// The service that holds both characteristics.
    pub service: Id,
    /// Sends the weights.
    pub notify: Id,
    /// Accepts commands. `None` for a scale that takes none.
    pub write: Option<Id>,
    /// Whether the scale acknowledges a command. Some ignore a command sent the other way.
    pub write_with_response: bool,
}

impl Model {
    /// Every model, for tests and lists.
    pub const ALL: [Self; 18] = [
        Self::Felicita, Self::Decent, Self::Espressi, Self::HiroiaJimmy, Self::Skale,
        Self::EurekaPrecisa, Self::SmartChef, Self::Difluid, Self::DifluidTi, Self::VariaAku,
        Self::Timemore, Self::TimemoreBasic, Self::Blackcoffee, Self::Futula, Self::WeighMyBru,
        Self::WeighMaster, Self::MpyCoffee, Self::CoffeeScale,
    ];

    /// Services, characteristics and how to write.
    pub const fn info(self) -> Info {
        // Shared by half the table. Several makes use the same generic service, which is why
        // these scales are recognised by name first and by service only where it is unique.
        const FFF0: Id = Id::Short(0xFFF0);
        let (name, service, notify, write, write_with_response) = match self {
            Self::Felicita => ("Felicita", Id::Short(0xFFE0), Id::Short(0xFFE1), Some(Id::Short(0xFFE1)), true),
            Self::Decent => ("Decent", FFF0, Id::Short(0xFFF4), Some(Id::Short(0x36F5)), true),
            Self::Espressi => ("Espressi", FFF0, Id::Short(0xFFF4), Some(Id::Short(0x36F5)), true),
            Self::HiroiaJimmy => (
                "Hiroia Jimmy",
                Id::Long(0x06c31822_8682_4744_9211_febc93e3bece),
                Id::Long(0x06c31824_8682_4744_9211_febc93e3bece),
                Some(Id::Long(0x06c31823_8682_4744_9211_febc93e3bece)),
                true,
            ),
            Self::Skale => ("Skale", Id::Short(0xFF08), Id::Short(0xEF81), Some(Id::Short(0xEF80)), true),
            Self::EurekaPrecisa => ("Eureka Precisa", FFF0, Id::Short(0xFFF1), Some(Id::Short(0xFFF2)), false),
            Self::SmartChef => ("SmartChef", FFF0, Id::Short(0xFFF1), None, false),
            Self::Difluid => ("DiFluid", Id::Short(0x00EE), Id::Short(0xAA01), Some(Id::Short(0xAA01)), true),
            Self::DifluidTi => ("DiFluid Ti", Id::Short(0x00DD), Id::Short(0xAA01), Some(Id::Short(0xAA01)), true),
            Self::VariaAku => ("Varia Aku", FFF0, Id::Short(0xFFF1), Some(Id::Short(0xFFF2)), false),
            Self::Timemore => (
                "Timemore",
                Id::Short(0x181D),
                Id::Short(0x2A9D),
                Some(Id::Long(0x553f4e49_bf21_4468_9c6c_0e4fb5b17697)),
                true,
            ),
            Self::TimemoreBasic => ("Timemore Basic/Dot", FFF0, Id::Short(0xFFF1), Some(Id::Short(0xFFF2)), false),
            Self::Blackcoffee => ("Blackcoffee", Id::Short(0xFFB0), Id::Short(0xFFB2), None, false),
            Self::Futula => ("Futula", FFF0, Id::Short(0xFFF4), Some(Id::Short(0xFFF1)), true),
            Self::WeighMyBru => (
                "WeighMyBru",
                Id::Long(0x6e400001_b5a3_f393_e0a9_e50e24dcca9e),
                Id::Long(0x6e400004_b5a3_f393_e0a9_e50e24dcca9e),
                Some(Id::Long(0x6e400003_b5a3_f393_e0a9_e50e24dcca9e)),
                true,
            ),
            Self::WeighMaster => ("WeighMaster", FFF0, Id::Short(0xFFF4), Some(Id::Short(0xFFF1)), false),
            Self::MpyCoffee => ("mpy-coffee", Id::Short(0x1815), Id::Short(0x2A59), None, false),
            Self::CoffeeScale => ("coffee-scale", Id::Short(0x181D), Id::Short(0x2A9D), None, false),
        };
        Info { name, service, notify, write, write_with_response }
    }

    /// Whether the scale zeroes itself. Where it cannot, [`Protocol`] subtracts instead.
    pub const fn has_tare(self) -> bool {
        self.info().write.is_some()
    }
}

/// Recognise a model from the name it advertises, or `None`.
///
/// ACAIA and BooKoo are not here; see [`crate::acaia::acaia_generation_from_name`] and
/// [`crate::bookoo::is_bookoo_name`]. The first rule that matches wins, so the order matters
/// where one name contains another: "Microbalance Ti" before "Microbalance".
pub fn model_from_name(name: &str) -> Option<Model> {
    let has = |part: &str| contains_ignore_case(name, part);
    let starts = |prefix: &str| starts_ignore_case(name, prefix);

    Some(if has("felic") {
        Model::Felicita
    } else if starts("decent") {
        Model::Decent
    } else if starts("espressiscale") {
        Model::Espressi
    } else if starts("hiroia") {
        Model::HiroiaJimmy
    } else if starts("skale") {
        Model::Skale
    } else if name == "CFS-9002" || name == "LSJ-001" {
        Model::EurekaPrecisa
    } else if has("smartchef") {
        Model::SmartChef
    } else if has("microbalance ti") || has("mb ti") {
        Model::DifluidTi
    } else if has("microbalance") {
        Model::Difluid
    } else if has("varia aku") || has("aku mini") {
        Model::VariaAku
    } else if has("timemore scale") {
        Model::Timemore
    } else if has("basic3") || has("basic 3") || (has("timemore") && has("basic")) {
        Model::TimemoreBasic
    // Not simply "contains dot", which would also try to weigh coffee on an Echo Dot.
    } else if has("tes017") || (has("timemore") && has("dot")) || starts("dot") {
        Model::TimemoreBasic
    } else if has("blackcoffee") || has("my_scale") {
        Model::Blackcoffee
    } else if has("lfsmart scale") || has("lefu") {
        Model::Futula
    } else if has("weighmybru") {
        Model::WeighMyBru
    } else if has("weighmaster") || has("mantabrew") {
        Model::WeighMaster
    } else if has("mpy-coffee") {
        Model::MpyCoffee
    } else if has("coffee-scale") {
        Model::CoffeeScale
    } else {
        return None;
    })
}

/// Recognise a model from an advertised service, for a scale that sends no name.
///
/// Only services that belong to one make. `FFF0` and `181D` are shared by many devices, and
/// taking one of those for a scale would connect to somebody's thermometer.
pub fn model_from_service(service: Id) -> Option<Model> {
    match service {
        Id::Short(0xFFE0) => Some(Model::Felicita),
        Id::Short(0xFF08) => Some(Model::Skale),
        Id::Long(_) => [Model::HiroiaJimmy].into_iter().find(|m| m.info().service == service),
        _ => None,
    }
}

pub(crate) fn starts_ignore_case(name: &str, prefix: &str) -> bool {
    name.len() >= prefix.len()
        && name.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
}

pub(crate) fn contains_ignore_case(name: &str, part: &str) -> bool {
    name.len() >= part.len()
        && name.as_bytes().windows(part.len()).any(|w| w.eq_ignore_ascii_case(part.as_bytes()))
}

/// What one notification said. Absent means the notification did not carry it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Reading {
    /// Grams, after a software tare where that applies.
    pub grams: Option<f32>,
    /// Battery charge, 0-100.
    pub battery_percent: Option<u8>,
}

/// One write to the scale, and how long to wait before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Write {
    /// Pause before sending. Several scales miss a command that follows the previous one directly,
    /// and some want each command twice.
    pub delay_ms: u16,
    bytes: [u8; Self::CAPACITY],
    len: u8,
}

impl Write {
    const CAPACITY: usize = 20;

    fn new(delay_ms: u16, data: &[u8]) -> Self {
        let mut bytes = [0; Self::CAPACITY];
        // Every frame is built in this file and none is near the limit; the tests walk them all.
        let len = data.len().min(Self::CAPACITY);
        bytes[..len].copy_from_slice(&data[..len]);
        Self { delay_ms, bytes, len: len as u8 }
    }

    /// The bytes to send.
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.len as usize]
    }
}

/// The writes that make up one operation, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Writes {
    items: [Option<Write>; Self::CAPACITY],
}

impl Writes {
    const CAPACITY: usize = 6;

    const fn none() -> Self {
        Self { items: [None; Self::CAPACITY] }
    }

    fn one(data: &[u8]) -> Self {
        Self::none().then(0, data)
    }

    /// The same command twice, 200 ms apart, for scales that miss the first.
    fn twice(data: &[u8]) -> Self {
        Self::one(data).then(REPEAT_MS, data)
    }

    fn then(mut self, delay_ms: u16, data: &[u8]) -> Self {
        if let Some(free) = self.items.iter_mut().find(|w| w.is_none()) {
            *free = Some(Write::new(delay_ms, data));
        }
        self
    }

    /// The writes, in order.
    pub fn iter(&self) -> impl Iterator<Item = &Write> {
        self.items.iter().flatten()
    }

    /// Nothing to send.
    pub fn is_empty(&self) -> bool {
        self.items[0].is_none()
    }
}

/// Between the two copies of a command sent twice.
const REPEAT_MS: u16 = 200;
/// The Decent scale switches its Bluetooth off without one of these about every five seconds.
const DECENT_KEEP_ALIVE_MS: u64 = 2_000;
/// How long a Jimmy gets to report the result of one toggle before the next.
const JIMMY_RETRY_MS: u64 = 250;
/// A Jimmy that has not reached grams and weigh-only mode after this many toggles will not.
const JIMMY_MAX_TOGGLES: u8 = 8;

/// What the machine can ask of a scale.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Op {
    /// Zero it.
    Tare,
    /// Start its timer.
    StartTimer,
    /// Stop its timer.
    StopTimer,
    /// Set its timer to zero.
    ResetTimer,
}

/// One connected scale: turns notifications into grams and operations into bytes.
///
/// Holds what little a link has to remember, so make a new one for every connection.
#[derive(Debug, Clone)]
pub struct Protocol {
    model: Model,
    /// The last weight before the software tare is applied.
    raw_grams: f32,
    /// Subtracted from every weight, for a scale that cannot tare itself.
    tare_offset: f32,
    /// Decent numbers its tares, and ignores one with the number of the last.
    decent_tare_count: u8,
    last_keep_alive_ms: Option<u64>,
    jimmy: Jimmy,
}

/// The Jimmy reports its mode and unit and has to be toggled into the ones we want.
#[derive(Debug, Clone, Copy, Default)]
struct Jimmy {
    mode: Option<u8>,
    ounces: bool,
    toggles: u8,
    next_ms: u64,
}

impl Protocol {
    /// Start a session.
    pub const fn new(model: Model) -> Self {
        Self {
            model,
            raw_grams: 0.0,
            tare_offset: 0.0,
            decent_tare_count: 0,
            last_keep_alive_ms: None,
            jimmy: Jimmy { mode: None, ounces: false, toggles: 0, next_ms: 0 },
        }
    }

    /// Which scale this speaks to.
    pub const fn model(&self) -> Model {
        self.model
    }

    /// What to send once notifications are on.
    pub fn setup(&self) -> Writes {
        match self.model {
            // The frames ACAIA uses. A Felicita streams without them according to one source,
            // but this is the sequence that has been seen working on real scales.
            Model::Felicita => Writes::one(&crate::acaia::identification())
                .then(0, &crate::acaia::notification_request()),
            // Weight and timer LEDs on.
            Model::Decent => Writes::twice(&xor_terminated([0x03, 0x0A, 0x01, 0x01, 0x00, 0x00])),
            // Display on, show the weight, use grams.
            Model::Skale => Writes::twice(&[0xED])
                .then(REPEAT_MS, &[0xEC])
                .then(REPEAT_MS, &[0xEC])
                .then(REPEAT_MS, &[0x03])
                .then(REPEAT_MS, &[0x03]),
            // Grams, then "send weights by yourself".
            Model::Difluid | Model::DifluidTi => Writes::none()
                .then(100, &difluid(0x01, 0x04, 0x00))
                .then(100, &difluid(0x01, 0x00, 0x01)),
            // Grams, then the ordinary weighing mode.
            Model::TimemoreBasic => Writes::none()
                .then(500, TimemoreFrame::new(0x06, &[0x00]).as_bytes())
                .then(200, TimemoreFrame::new(0x08, &[0x01, 0x00]).as_bytes()),
            // Grams.
            Model::Futula => Writes::one(&futula(0x00, 0x04)),
            _ => Writes::none(),
        }
    }

    /// Decode one notification.
    ///
    /// [`Reading::default`] for anything that is not a weight or a battery level: several scales
    /// also send acknowledgements and button presses on the same characteristic.
    pub fn decode(&mut self, d: &[u8]) -> Reading {
        let mut battery_percent = None;
        let grams = match self.model {
            // Six ASCII digits, hundredths of a gram. The battery is a raw voltage step.
            Model::Felicita => {
                if d.len() < 18 || !d[3..=8].iter().all(u8::is_ascii_digit) {
                    return Reading::default();
                }
                let digits = d[3..=8].iter().fold(0u32, |v, b| v * 10 + (b - b'0') as u32);
                if (120..=170).contains(&d[15]) {
                    let step = d[15].clamp(129, 158) - 129;
                    battery_percent = Some((step as u16 * 100 / 29) as u8);
                }
                Some(signed(d[2] == b'-', digits as f32 / 100.0))
            }
            // CE is a settled weight, CA a moving one. Everything else is a button or an LED reply.
            Model::Decent | Model::Espressi => {
                (d.len() >= 4 && matches!(d[1], 0xCE | 0xCA)).then(|| be16(&d[2..]) / 10.0)
            }
            Model::HiroiaJimmy => self.decode_jimmy(d),
            Model::Skale | Model::Timemore => {
                (d.len() >= 3).then(|| i16::from_le_bytes([d[1], d[2]]) as f32 / 10.0)
            }
            Model::EurekaPrecisa => (d.len() >= 9)
                .then(|| signed(d[6] != 0, u16::from_le_bytes([d[7], d[8]]) as f32 / 10.0)),
            Model::SmartChef => (d.len() > 8)
                .then(|| signed(d[3] > 10, u16::from_be_bytes([d[5], d[6]]) as f32 / 10.0)),
            Model::Difluid | Model::DifluidTi => {
                (d.len() >= 19 && d[3] == 0).then(|| be32(&d[5..]) / 10.0)
            }
            Model::VariaAku => (d.len() >= 6 && d[1] == 0x01).then(|| {
                let raw = u32::from_be_bytes([0, d[3] & 0x0F, d[4], d[5]]);
                signed(d[3] & 0x10 != 0, raw as f32 / 100.0)
            }),
            Model::TimemoreBasic => return self.decode_timemore_basic(d),
            Model::Blackcoffee => (d.len() > 14).then(|| {
                let raw = u32::from_be_bytes([d[3] & 0x0F, d[4], d[5], d[6]]);
                signed(matches!(d[2] >> 4, 0x8 | 0xC), raw as f32 / 1000.0)
            }),
            Model::Futula => (d.len() >= 9)
                .then(|| signed(d[5] > 0, u16::from_le_bytes([d[3], d[4]]) as f32 / 10.0)),
            Model::WeighMyBru => (d.len() >= 4)
                .then(|| f32::from_le_bytes([d[0], d[1], d[2], d[3]]))
                .filter(|g| g.is_finite()),
            Model::WeighMaster => (d.len() >= 7 && d[0] == 0x01 && d[1] == 0x02).then(|| {
                let raw = u32::from_be_bytes([0, d[4], d[5], d[6]]);
                signed(d[3] & 0x10 != 0, raw as f32 / 10.0)
            }),
            Model::MpyCoffee => (d.len() >= 2).then(|| be16(d) / 100.0),
            Model::CoffeeScale => (d.len() >= 4).then(|| be32(d) / 100.0),
        };
        Reading { grams: grams.map(|g| self.apply_offset(g)), battery_percent }
    }

    /// The bytes for an operation. Empty where the scale has no such command, and for a software
    /// tare, which happens here instead.
    pub fn command(&mut self, op: Op) -> Writes {
        if op == Op::Tare && !self.model.has_tare() {
            self.tare_offset = self.raw_grams;
            return Writes::none();
        }
        // 1 start, 2 stop, 3 reset. Several makes number their timer commands in this order.
        let nth = match op {
            Op::Tare => 0,
            Op::StartTimer => 1,
            Op::StopTimer => 2,
            Op::ResetTimer => 3,
        };
        match (self.model, op) {
            (Model::Felicita, _) => Writes::one(&[[b'T', b'R', b'S', b'C'][nth]]),
            (Model::Decent | Model::Espressi, Op::Tare) => {
                let count = self.decent_tare_count;
                self.decent_tare_count = count.wrapping_add(1);
                Writes::twice(&xor_terminated([0x03, 0x0F, 0xFD, count, 0x00, 0x01]))
            }
            (Model::Decent | Model::Espressi, _) => {
                let mode = [0x00, 0x03, 0x00, 0x02][nth];
                Writes::twice(&xor_terminated([0x03, 0x0B, mode, 0x00, 0x00, 0x00]))
            }
            (Model::HiroiaJimmy, Op::Tare) => Writes::twice(&[0x07, 0x00]),
            (Model::Skale, Op::Tare) => Writes::twice(&[0x10]),
            (Model::EurekaPrecisa, _) => {
                let code = [0x31, 0x33, 0x34, 0x35][nth];
                Writes::one(&[0xAA, 0x02, code, code])
            }
            (Model::Difluid | Model::DifluidTi, Op::Tare) => Writes::one(&difluid(0x03, 0x02, 0x01)),
            (Model::Difluid | Model::DifluidTi, Op::StartTimer) => {
                Writes::one(&difluid(0x03, 0x02, 0x00))
            }
            (Model::Difluid | Model::DifluidTi, Op::StopTimer) => {
                Writes::one(&difluid(0x03, 0x01, 0x00))
            }
            (Model::VariaAku, _) => {
                let code = [0x82, 0x88, 0x89, 0x8A][nth];
                // The last byte is the xor of the three before it. The published reset frame ends
                // in 0x89 and breaks that rule, so it is taken for a copying mistake.
                Writes::one(&[0xFA, code, 0x01, 0x01, code])
            }
            (Model::Timemore, _) => Writes::one(&[[0x00, 0x08, 0x09, 0x0A][nth]]),
            (Model::TimemoreBasic, Op::Tare) => {
                Writes::one(TimemoreFrame::new(0x0D, &[]).as_bytes())
            }
            (Model::TimemoreBasic, _) => {
                Writes::one(TimemoreFrame::new(0x02, &[nth as u8]).as_bytes())
            }
            (Model::Futula, Op::Tare) => Writes::one(&futula(0x32, 0x00)),
            (Model::WeighMyBru, _) => Writes::one(&[0x03, 0x0A, nth as u8 + 1, 0x01, 0x00]),
            // The tare, then a short buzz so that the user knows it was heard.
            (Model::WeighMaster, Op::Tare) => Writes::one(&[0x02]).then(300, &[0x05, 0x00]),
            (Model::WeighMaster, _) => {
                let mode = [0x00, 0x01, 0x00, 0x02][nth];
                Writes::one(&[0x52, 0x0B, mode, 0x00, 0x00, 0x00, 0x00])
            }
            _ => Writes::none(),
        }
    }

    /// Anything the scale needs from time to time. Call it often; it decides when.
    pub fn tick(&mut self, now_ms: u64) -> Writes {
        match self.model {
            Model::Decent => {
                let due = self
                    .last_keep_alive_ms
                    .is_none_or(|last| now_ms.saturating_sub(last) >= DECENT_KEEP_ALIVE_MS);
                if !due {
                    return Writes::none();
                }
                self.last_keep_alive_ms = Some(now_ms);
                Writes::one(&[0x03, 0x0A, 0x03, 0xFF, 0xFF, 0x00, 0x0A])
            }
            Model::HiroiaJimmy => {
                let jimmy = &mut self.jimmy;
                let Some(mode) = jimmy.mode else { return Writes::none() };
                let toggle: &[u8] = if jimmy.ounces {
                    &[0x0B, 0x00]
                } else if mode != 1 {
                    &[0x04, 0x00]
                } else {
                    return Writes::none();
                };
                if jimmy.toggles >= JIMMY_MAX_TOGGLES || now_ms < jimmy.next_ms {
                    return Writes::none();
                }
                jimmy.toggles += 1;
                jimmy.next_ms = now_ms + JIMMY_RETRY_MS;
                Writes::one(toggle)
            }
            _ => Writes::none(),
        }
    }

    fn apply_offset(&mut self, grams: f32) -> f32 {
        self.raw_grams = grams;
        grams - self.tare_offset
    }

    fn decode_jimmy(&mut self, d: &[u8]) -> Option<f32> {
        if d.len() < 7 {
            return None;
        }
        let raw = u16::from_le_bytes([d[4], d[5]]) as f32;
        let raw = if d[6] == 0xFF { raw - 65536.0 } else { raw };
        // Modes above 8 are the same modes, displayed in ounces.
        self.jimmy.ounces = d[0] > 0x08;
        self.jimmy.mode = Some(if self.jimmy.ounces { d[0] - 0x08 } else { d[0] });
        Some(if self.jimmy.ounces { raw / 1000.0 * GRAMS_PER_OUNCE } else { raw / 10.0 })
    }

    /// One notification can hold several frames, so this walks them.
    fn decode_timemore_basic(&mut self, d: &[u8]) -> Reading {
        let mut reading = Reading::default();
        let mut i = 0;
        while i + TimemoreFrame::OVERHEAD <= d.len() {
            if d[i] != 0xA5 || d[i + 1] != 0x5A {
                i += 1;
                continue;
            }
            let len = u16::from_be_bytes([d[i + 4], d[i + 5]]) as usize;
            let end = i + 6 + len;
            // The CRC is checked, so a frame that was cut off or damaged cannot become a weight.
            if end + 2 > d.len() || crc16(&d[i..end]) != u16::from_be_bytes([d[end], d[end + 1]]) {
                i += 1;
                continue;
            }
            let data = &d[i + 6..end];
            if matches!(d[i + 2], 0x01 | 0x02) {
                match d[i + 3] {
                    0x01 if len >= 8 => reading.grams = Some(self.apply_offset(be32(data) / 10.0)),
                    0x05 if len >= 2 && data[1] <= 100 => reading.battery_percent = Some(data[1]),
                    _ => {}
                }
            }
            i = end + 2;
        }
        reading
    }
}

const GRAMS_PER_OUNCE: f32 = 28.349_523;

fn signed(negative: bool, magnitude: f32) -> f32 {
    if negative { -magnitude } else { magnitude }
}

fn be16(d: &[u8]) -> f32 {
    i16::from_be_bytes([d[0], d[1]]) as f32
}

fn be32(d: &[u8]) -> f32 {
    i32::from_be_bytes([d[0], d[1], d[2], d[3]]) as f32
}

/// Six bytes and their xor: the Decent frame.
fn xor_terminated(d: [u8; 6]) -> [u8; 7] {
    let xor = d.iter().fold(0, |a, b| a ^ b);
    [d[0], d[1], d[2], d[3], d[4], d[5], xor]
}

/// A DiFluid command with one data byte. Ends in the sum of everything before it.
fn difluid(function: u8, command: u8, value: u8) -> [u8; 7] {
    let head = [0xDF, 0xDF, function, command, 0x01, value];
    let sum = head.iter().fold(0u8, |a, b| a.wrapping_add(*b));
    [head[0], head[1], head[2], head[3], head[4], head[5], sum]
}

/// A Futula command. Ends in the xor of everything before it.
fn futula(command: u8, value: u8) -> [u8; 11] {
    let mut frame = [0u8; 11];
    frame[0] = 0xFD;
    frame[1] = command;
    frame[2] = value;
    frame[10] = frame[0] ^ command ^ value;
    frame
}

/// `A5 5A 03 <command> <length, 2 bytes> <data> <CRC, 2 bytes>`.
struct TimemoreFrame {
    bytes: [u8; 12],
    len: usize,
}

impl TimemoreFrame {
    /// Header, length and CRC.
    const OVERHEAD: usize = 8;

    fn new(command: u8, data: &[u8]) -> Self {
        let mut bytes = [0u8; 12];
        bytes[..6].copy_from_slice(&[0xA5, 0x5A, 0x03, command, 0, data.len() as u8]);
        let end = 6 + data.len();
        bytes[6..end].copy_from_slice(data);
        let crc = crc16(&bytes[..end]).to_be_bytes();
        bytes[end..end + 2].copy_from_slice(&crc);
        Self { bytes, len: end + 2 }
    }

    fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

/// CRC-16/MODBUS: polynomial 0xA001 reflected, starting at 0xFFFF.
fn crc16(data: &[u8]) -> u16 {
    data.iter().fold(0xFFFF, |crc, byte| {
        (0..8).fold(crc ^ *byte as u16, |c, _| if c & 1 != 0 { (c >> 1) ^ 0xA001 } else { c >> 1 })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    extern crate std;
    use std::vec::Vec;

    fn grams(model: Model, frame: &[u8]) -> Option<f32> {
        Protocol::new(model).decode(frame).grams
    }

    fn sent(writes: Writes) -> Vec<Vec<u8>> {
        writes.iter().map(|w| w.as_bytes().to_vec()).collect()
    }

    fn close(found: Option<f32>, expected: f32) {
        let found = found.expect("a weight");
        assert!((found - expected).abs() < 0.001, "{found} is not {expected}");
    }

    #[test]
    fn names_find_their_model() {
        for (name, model) in [
            ("FELICITA", Model::Felicita),
            ("Decent Scale", Model::Decent),
            ("EspressiScale 1", Model::Espressi),
            ("HIROIA JIMMY", Model::HiroiaJimmy),
            ("Skale", Model::Skale),
            ("CFS-9002", Model::EurekaPrecisa),
            ("LSJ-001", Model::EurekaPrecisa),
            ("smartchef", Model::SmartChef),
            ("Microbalance", Model::Difluid),
            ("Microbalance Ti", Model::DifluidTi),
            ("VARIA AKU", Model::VariaAku),
            ("AKU MINI SCALE", Model::VariaAku),
            ("Timemore Scale", Model::Timemore),
            ("TIMEMORE Basic3", Model::TimemoreBasic),
            ("TES017", Model::TimemoreBasic),
            ("Dot 12", Model::TimemoreBasic),
            ("blackcoffee", Model::Blackcoffee),
            ("LFSmart Scale", Model::Futula),
            ("WeighMyBru", Model::WeighMyBru),
            ("Mantabrew", Model::WeighMaster),
            ("mpy-coffee", Model::MpyCoffee),
            ("coffee-scale", Model::CoffeeScale),
        ] {
            assert_eq!(model_from_name(name), Some(model), "{name}");
        }
    }

    #[test]
    fn other_devices_are_not_scales() {
        for name in ["", "Echo Dot", "Living room TV", "BOOKOO_SC 123456", "PEARLS-1", "iPhone"] {
            assert_eq!(model_from_name(name), None, "{name}");
        }
        for shared in [0xFFF0, 0x181D, 0x180F, 0x1812] {
            assert_eq!(model_from_service(Id::Short(shared)), None, "{shared:04X}");
        }
        assert_eq!(model_from_service(Id::Short(0xFFE0)), Some(Model::Felicita));
    }

    #[test]
    fn felicita_reads_ascii_digits_and_battery() {
        let mut frame = *b"\x01\x02-001805 g    \x9E\x00\x00";
        let reading = Protocol::new(Model::Felicita).decode(&frame);
        close(reading.grams, -18.05);
        assert_eq!(reading.battery_percent, Some(100));
        frame[2] = b'+';
        frame[15] = 129;
        let reading = Protocol::new(Model::Felicita).decode(&frame);
        close(reading.grams, 18.05);
        assert_eq!(reading.battery_percent, Some(0));
        frame[5] = b'x';
        assert_eq!(grams(Model::Felicita, &frame), None);
    }

    #[test]
    fn every_other_layout_decodes_both_signs() {
        close(grams(Model::Decent, &[3, 0xCE, 0x01, 0x68, 0, 0, 0]), 36.0);
        close(grams(Model::Decent, &[3, 0xCA, 0xFF, 0xF6, 0, 0, 0]), -1.0);
        assert_eq!(grams(Model::Decent, &[3, 0xAA, 1, 1, 0, 0, 0]), None);
        close(grams(Model::Skale, &[0, 0x68, 0x01]), 36.0);
        close(grams(Model::Skale, &[0, 0xF6, 0xFF]), -1.0);
        // Above 200.1 g, where a common decoder goes wrong.
        close(grams(Model::Skale, &[0, 0xB8, 0x0B]), 300.0);
        close(grams(Model::EurekaPrecisa, &[0, 0, 0, 0, 0, 0, 0, 0x68, 0x01]), 36.0);
        close(grams(Model::EurekaPrecisa, &[0, 0, 0, 0, 0, 0, 1, 0x68, 0x01]), -36.0);
        close(grams(Model::SmartChef, &[0, 0, 0, 0, 0, 0x01, 0x68, 0, 0]), 36.0);
        close(grams(Model::SmartChef, &[0, 0, 0, 11, 0, 0x01, 0x68, 0, 0]), -36.0);
        let mut difluid = [0u8; 19];
        difluid[5..9].copy_from_slice(&(-360i32).to_be_bytes());
        close(grams(Model::Difluid, &difluid), -36.0);
        difluid[3] = 1;
        assert_eq!(grams(Model::DifluidTi, &difluid), None);
        close(grams(Model::VariaAku, &[0xFA, 0x01, 3, 0x00, 0x0E, 0x10]), 36.0);
        close(grams(Model::VariaAku, &[0xFA, 0x01, 3, 0x10, 0x0E, 0x10]), -36.0);
        let mut black = [0u8; 15];
        black[3..7].copy_from_slice(&36_000u32.to_be_bytes());
        close(grams(Model::Blackcoffee, &black), 36.0);
        black[2] = 0xC0;
        close(grams(Model::Blackcoffee, &black), -36.0);
        close(grams(Model::Futula, &[0, 0, 0, 0x68, 0x01, 0, 0, 0, 0]), 36.0);
        close(grams(Model::WeighMaster, &[1, 2, 0, 0x10, 0, 0x01, 0x68]), -36.0);
        close(grams(Model::WeighMyBru, &36.5f32.to_le_bytes()), 36.5);
        assert_eq!(grams(Model::WeighMyBru, &f32::NAN.to_le_bytes()), None);
        close(grams(Model::MpyCoffee, &3600i16.to_be_bytes()), 36.0);
        close(grams(Model::CoffeeScale, &(-3600i32).to_be_bytes()), -36.0);
    }

    #[test]
    fn a_short_notification_never_panics() {
        for model in Model::ALL {
            for len in 0..24 {
                for fill in [0x00, 0x01, 0xA5, 0xFF] {
                    Protocol::new(model).decode(&std::vec![fill; len]);
                }
            }
        }
    }

    #[test]
    fn a_jimmy_is_brought_to_grams_and_weigh_only() {
        let mut jimmy = Protocol::new(Model::HiroiaJimmy);
        assert!(jimmy.tick(0).is_empty(), "nothing to correct before it has reported");
        close(jimmy.decode(&[0x0A, 0, 0, 0, 0xE8, 0x03, 0]).grams, GRAMS_PER_OUNCE);
        assert_eq!(sent(jimmy.tick(1_000)), [[0x0B, 0x00]]);
        assert!(jimmy.tick(1_100).is_empty(), "it gets time to report back");
        close(jimmy.decode(&[0x02, 0, 0, 0, 0xF6, 0xFF, 0xFF]).grams, -1.0);
        assert_eq!(sent(jimmy.tick(1_300)), [[0x04, 0x00]]);
        jimmy.decode(&[0x01, 0, 0, 0, 0, 0, 0]);
        assert!(jimmy.tick(9_000).is_empty());
        jimmy.decode(&[0x02, 0, 0, 0, 0, 0, 0]);
        let sent = (0..100).filter(|i| !jimmy.tick(10_000 + i * 1_000).is_empty()).count();
        assert_eq!(sent, JIMMY_MAX_TOGGLES as usize - 2, "it stops trying");
    }

    #[test]
    fn timemore_basic_checks_the_crc() {
        assert_eq!(crc16(b"123456789"), 0x4B37, "the published check value");
        let mut frame = std::vec![0xA5, 0x5A, 0x01, 0x01, 0, 8, 0, 0, 0x01, 0x68, 0, 0, 0, 0];
        let crc = crc16(&frame);
        frame.extend(crc.to_be_bytes());
        close(grams(Model::TimemoreBasic, &frame), 36.0);
        // A battery frame behind it in the same notification.
        let mut battery = std::vec![0xA5, 0x5A, 0x02, 0x05, 0, 2, 0, 80];
        let crc = crc16(&battery);
        battery.extend(crc.to_be_bytes());
        frame.extend(&battery);
        let reading = Protocol::new(Model::TimemoreBasic).decode(&frame);
        close(reading.grams, 36.0);
        assert_eq!(reading.battery_percent, Some(80));
        frame[9] ^= 1;
        assert_eq!(grams(Model::TimemoreBasic, &frame), None, "damaged");
    }

    #[test]
    fn a_scale_without_a_tare_command_is_tared_here() {
        let mut scale = Protocol::new(Model::CoffeeScale);
        close(scale.decode(&5000i32.to_be_bytes()).grams, 50.0);
        assert!(scale.command(Op::Tare).is_empty());
        close(scale.decode(&8600i32.to_be_bytes()).grams, 36.0);
        // A second tare counts from the scale's own reading, not from the corrected one.
        scale.command(Op::Tare);
        close(scale.decode(&8600i32.to_be_bytes()).grams, 0.0);
    }

    #[test]
    fn commands_match_the_published_frames() {
        let one = |model, op| sent(Protocol::new(model).command(op));
        assert_eq!(one(Model::Felicita, Op::Tare), [[0x54]]);
        assert_eq!(one(Model::Felicita, Op::ResetTimer), [[0x43]]);
        assert_eq!(one(Model::EurekaPrecisa, Op::Tare), [[0xAA, 0x02, 0x31, 0x31]]);
        assert_eq!(one(Model::Difluid, Op::Tare), [[0xDF, 0xDF, 3, 2, 1, 1, 0xC5]]);
        assert_eq!(one(Model::Difluid, Op::StopTimer), [[0xDF, 0xDF, 3, 1, 1, 0, 0xC3]]);
        assert!(one(Model::Difluid, Op::ResetTimer).is_empty());
        assert_eq!(one(Model::VariaAku, Op::Tare), [[0xFA, 0x82, 1, 1, 0x82]]);
        assert_eq!(one(Model::Futula, Op::Tare), [[0xFD, 0x32, 0, 0, 0, 0, 0, 0, 0, 0, 0xCF]]);
        assert_eq!(one(Model::WeighMyBru, Op::StartTimer), [[3, 0x0A, 2, 1, 0]]);
        assert_eq!(one(Model::WeighMaster, Op::Tare), [std::vec![2], std::vec![5, 0]]);
        assert_eq!(
            one(Model::Decent, Op::StartTimer),
            [[3, 0x0B, 3, 0, 0, 0, 0x0B], [3, 0x0B, 3, 0, 0, 0, 0x0B]]
        );
        assert_eq!(
            sent(Protocol::new(Model::Futula).setup()),
            [[0xFD, 0, 4, 0, 0, 0, 0, 0, 0, 0, 0xF9]]
        );
        assert_eq!(
            sent(Protocol::new(Model::Difluid).setup()),
            [[0xDF, 0xDF, 1, 4, 1, 0, 0xC4], [0xDF, 0xDF, 1, 0, 1, 1, 0xC1]]
        );
    }

    #[test]
    fn decent_numbers_its_tares_and_keeps_the_link_alive() {
        let mut decent = Protocol::new(Model::Decent);
        let first = sent(decent.command(Op::Tare));
        let second = sent(decent.command(Op::Tare));
        assert_eq!(first.len(), 2);
        assert_eq!(first[0], first[1], "one tare, sent twice, keeps one number");
        assert_eq!((first[0][3], second[0][3]), (0, 1));
        assert!(!decent.tick(0).is_empty());
        assert!(decent.tick(1_999).is_empty());
        assert!(!decent.tick(2_000).is_empty());
        assert!(Protocol::new(Model::Espressi).tick(0).is_empty());
    }

    #[test]
    fn a_scale_that_takes_commands_can_be_tared() {
        for model in Model::ALL {
            let writes = Protocol::new(model).command(Op::Tare);
            assert_eq!(writes.is_empty(), !model.has_tare(), "{model:?}");
        }
    }
}
