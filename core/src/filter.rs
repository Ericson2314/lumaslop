//! The MIDI transformation: same behaviour as `lumatone-filter.py`.
//!
//! - drop aftertouch, SysEx, and everything else not listed below;
//! - pass CC (e.g. sustain) and pitch bend through;
//! - merge all channels to channel 1, ref-counting note-offs per note;
//! - re-strike (note-off, then note-on) a note pressed again while held,
//!   so the receiver never has two voices for one note: the Yamaha
//!   releases only one voice per note-off, leaving the other stuck;
//! - map note-on velocity through a gamma curve.

include!(concat!(env!("OUT_DIR"), "/velocity.rs"));

// USB MIDI code index numbers (low nibble of the packet header).
const CIN_NOTE_OFF: u8 = 0x8;
const CIN_NOTE_ON: u8 = 0x9;
const CIN_CC: u8 = 0xB;
const CIN_PITCH_BEND: u8 = 0xE;

pub struct Filter {
    held: [u8; 128],
}

impl Default for Filter {
    fn default() -> Self {
        Self::new()
    }
}

impl Filter {
    pub const fn new() -> Self {
        Self { held: [0; 128] }
    }

    /// Transform the 4-byte USB MIDI packets in `input`, writing the result
    /// to `output` (cable 0), which must be at least twice as long as
    /// `input` (a re-strike turns one packet into two).
    /// Returns the number of bytes written.
    pub fn process(&mut self, input: &[u8], output: &mut [u8]) -> usize {
        let mut n = 0;
        for p in input.chunks_exact(4) {
            self.packet([p[0], p[1], p[2], p[3]], |q| {
                output[n..n + 4].copy_from_slice(&q);
                n += 4;
            });
        }
        n
    }

    fn packet(&mut self, [header, status, d1, d2]: [u8; 4], mut emit: impl FnMut([u8; 4])) {
        let note = (d1 & 0x7F) as usize;
        match header & 0x0F {
            CIN_NOTE_ON if d2 > 0 => {
                if self.held[note] > 0 {
                    emit([CIN_NOTE_OFF, 0x80, d1, 0]);
                }
                self.held[note] = self.held[note].saturating_add(1);
                emit([CIN_NOTE_ON, 0x90, d1, VELOCITY[(d2 & 0x7F) as usize]]);
            }
            CIN_NOTE_ON | CIN_NOTE_OFF => {
                self.held[note] = self.held[note].saturating_sub(1);
                if self.held[note] == 0 {
                    emit([CIN_NOTE_OFF, 0x80, d1, 0]);
                }
            }
            cin @ (CIN_CC | CIN_PITCH_BEND) => emit([cin, status & 0xF0, d1, d2]),
            _ => {}
        }
    }

    /// Note-offs for everything still held, e.g. when a device disappears.
    pub fn release_all(&mut self, mut emit: impl FnMut([u8; 4])) {
        for (note, h) in self.held.iter_mut().enumerate() {
            if *h > 0 {
                *h = 0;
                emit([CIN_NOTE_OFF, 0x80, note as u8, 0]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(f: &mut Filter, packets: &[[u8; 4]]) -> [[u8; 4]; 16] {
        let input: [u8; 64] = {
            let mut b = [0; 64];
            for (i, p) in packets.iter().enumerate() {
                b[i * 4..i * 4 + 4].copy_from_slice(p);
            }
            b
        };
        let mut out = [0; 128];
        let n = f.process(&input[..packets.len() * 4], &mut out);
        let mut r = [[0xFF; 4]; 16];
        for i in 0..n / 4 {
            r[i].copy_from_slice(&out[i * 4..i * 4 + 4]);
        }
        r
    }

    #[test]
    fn velocity_curve_endpoints() {
        assert_eq!(VELOCITY[0], 0);
        assert_eq!(VELOCITY[127], 127);
        assert!(VELOCITY[1] >= 1);
        assert!(VELOCITY.windows(2).all(|w| w[0] <= w[1]));
    }

    #[test]
    fn note_on_merged_to_channel_1_and_curved() {
        let r = run(&mut Filter::new(), &[[0x09, 0x93, 60, 127], [0x09, 0x92, 61, 64]]);
        assert_eq!(r[0], [0x09, 0x90, 60, 127]);
        assert_eq!(r[1], [0x09, 0x90, 61, VELOCITY[64]]);
        assert!(VELOCITY[64] < 64);
    }

    #[test]
    fn aftertouch_and_sysex_dropped() {
        let r = run(&mut Filter::new(), &[[0x0A, 0xA1, 60, 50], [0x0D, 0xD0, 9, 0], [0x04, 0xF0, 0, 0x21]]);
        assert_eq!(r[0], [0xFF; 4]);
    }

    #[test]
    fn cc_and_pitch_bend_pass_on_channel_1() {
        let r = run(&mut Filter::new(), &[[0x0B, 0xB4, 64, 127], [0x0E, 0xE2, 0, 64]]);
        assert_eq!(r[0], [0x0B, 0xB0, 64, 127]);
        assert_eq!(r[1], [0x0E, 0xE0, 0, 64]);
    }

    #[test]
    fn shared_note_restruck_and_released_only_when_all_keys_up() {
        let mut f = Filter::new();
        let r = run(&mut f, &[[0x09, 0x90, 60, 127], [0x09, 0x91, 60, 127]]);
        assert_eq!(r[0], [0x09, 0x90, 60, 127]);
        assert_eq!(r[1], [0x08, 0x80, 60, 0]);
        assert_eq!(r[2], [0x09, 0x90, 60, 127]);
        assert_eq!(run(&mut f, &[[0x08, 0x80, 60, 0]])[0], [0xFF; 4]);
        assert_eq!(run(&mut f, &[[0x09, 0x91, 60, 0]])[0], [0x08, 0x80, 60, 0]);
    }

    /// Every note-on sent is balanced by exactly one note-off, with at most
    /// one voice per note, for the interleaving seen from the real Lumatone.
    #[test]
    fn interleaved_presses_never_stack_voices() {
        let mut f = Filter::new();
        let mut voices = 0i32;
        for p in [
            [0x09, 0x90, 61, 100], [0x09, 0x91, 61, 100], [0x08, 0x81, 61, 0],
            [0x09, 0x91, 61, 100], [0x08, 0x80, 61, 0], [0x09, 0x90, 61, 100],
            [0x08, 0x81, 61, 0], [0x08, 0x80, 61, 0],
        ] {
            for q in run(&mut f, &[p]).iter().take_while(|q| **q != [0xFF; 4]) {
                voices += if q[0] == 0x09 { 1 } else { -1 };
                assert!((0..=1).contains(&voices));
            }
        }
        assert_eq!(voices, 0);
    }

    #[test]
    fn release_all() {
        let mut f = Filter::new();
        run(&mut f, &[[0x09, 0x90, 60, 100], [0x09, 0x90, 64, 100]]);
        let mut n = 0;
        f.release_all(|p| {
            assert_eq!(p[0], 0x08);
            n += 1;
        });
        assert_eq!(n, 2);
    }
}
