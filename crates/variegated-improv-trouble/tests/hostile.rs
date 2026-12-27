//! Anyone in Bluetooth range may write to the Wi-Fi setup while its window is open.

use variegated_improv_trouble::codec::{parse_command, MAX_COMMAND_LEN};

#[test]
fn any_command_is_answered_or_refused() {
    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for _ in 0..300_000 {
        let len = next() as usize % (MAX_COMMAND_LEN + 8);
        let mut packet: Vec<u8> = (0..len).map(|_| next() as u8).collect();
        // A right length and checksum, so that the inside is looked at as well.
        if len >= 3 && next() % 4 != 0 {
            packet[0] = next() as u8 % 6;
            packet[1] = (len - 3) as u8;
            if len > 3 {
                packet[2] = next() as u8 % len as u8;
            }
            packet[len - 1] = packet[..len - 1].iter().fold(0, |sum: u8, byte| sum.wrapping_add(*byte));
        }
        let _ = parse_command(&packet);
    }
}
