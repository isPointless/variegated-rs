//! Any device can call itself a scale, so every decoder gets nonsense here. None may panic: on the
//! comms processor that is a restart, over and over for as long as the device keeps sending.

use variegated_scale_codec::acaia::{parse_legacy, parse_modern, Generation, WeightUnit};
use variegated_scale_codec::simple::{model_from_name, Id, Model, Op, Protocol};
use variegated_scale_codec::{acaia, bookoo};

/// The same "random" bytes on every run.
struct Noise(u64);

impl Noise {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// Up to 63 bytes, often beginning the way a real message does.
    fn message(&mut self) -> Vec<u8> {
        const STARTS: [&[u8]; 12] = [
            &[0xEF, 0xDD, 0x0C],
            &[0xEF, 0xDF],
            &[0xEF, 0xDD, 0x08],
            &[0x03, 0x0B],
            &[0x03, 0x0A],
            &[0x03, 0xCE],
            &[0xA5, 0x5A],
            &[0xFA, 0x01],
            &[0x01, 0x02],
            &[0x10, 0x01],
            &[0x20, 0x00],
            &[],
        ];
        let mut message = STARTS[self.next() as usize % STARTS.len()].to_vec();
        let len = self.next() as usize % 64;
        while message.len() < len {
            let byte = self.next() as u8;
            // Ends of ranges are where sums go wrong.
            message.push(match self.next() % 8 {
                0 => 0x00,
                1 => 0xFF,
                2 => b'0' + byte % 10,
                3 => byte % 24,
                _ => byte,
            });
        }
        message.truncate(len);
        message
    }
}

#[test]
fn the_simple_scales_survive_anything() {
    let mut noise = Noise(0x9E37_79B9_7F4A_7C15);
    for model in Model::ALL {
        let mut protocol = Protocol::new(model);
        for round in 0..20_000u64 {
            let _ = protocol.decode(&noise.message());
            if round % 16 == 0 {
                for op in [Op::Tare, Op::StartTimer, Op::StopTimer, Op::ResetTimer] {
                    let _ = protocol.command(op);
                }
                let _ = protocol.tick(noise.next());
            }
        }
    }
}

#[test]
fn acaia_and_bookoo_survive_anything() {
    let mut noise = Noise(0x2545_F491_4F6C_DD1D);
    let mut bookoo = bookoo::Reassembler::new();
    let mut reassemblers =
        [Generation::Modern, Generation::Legacy].map(acaia::Reassembler::new);
    for _ in 0..200_000 {
        let message = noise.message();
        let _ = bookoo::parse_notification(&message);
        let _ = parse_modern(&message, WeightUnit::Gram);
        let _ = parse_legacy(&message, WeightUnit::Gram);
        bookoo.push(&message);
        while bookoo.next_frame().is_some() {}
        for reassembler in &mut reassemblers {
            reassembler.push(&message);
            while reassembler.next_frame().is_some() {}
        }
    }
}

#[test]
fn names_may_be_anything() {
    let mut noise = Noise(0xD1B5_4A32_D192_ED03);
    for _ in 0..50_000 {
        let message = noise.message();
        let name = String::from_utf8_lossy(&message);
        let _ = model_from_name(&name);
        let _ = bookoo::is_bookoo_name(&name);
        let _ = acaia::acaia_generation_from_name(&name);
        let _ = variegated_scale_codec::simple::model_from_service(Id::Short(noise.next() as u16));
    }
}
