//! Find the USB MIDI streaming interface and its bulk endpoints in a raw
//! configuration descriptor. Needed on the RP2040, where there's no OS
//! to do it for us; the host runner uses it too so it gets tested.

const DT_INTERFACE: u8 = 4;
const DT_ENDPOINT: u8 = 5;
const CLASS_AUDIO: u8 = 1;
const SUBCLASS_MIDI_STREAMING: u8 = 3;
const TRANSFER_BULK: u8 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MidiEndpoints {
    pub interface: u8,
    pub alt_setting: u8,
    /// Endpoint address, with bit 7 set.
    pub ep_in: Option<u8>,
    pub ep_out: Option<u8>,
}

/// Scan a full configuration descriptor (as returned by GET_DESCRIPTOR)
/// for the first MIDI streaming interface.
pub fn find_midi(config: &[u8]) -> Option<MidiEndpoints> {
    let mut found: Option<MidiEndpoints> = None;
    let mut i = 0;
    while i + 2 <= config.len() {
        let len = config[i] as usize;
        if len < 2 || i + len > config.len() {
            break;
        }
        let d = &config[i..i + len];
        match d[1] {
            DT_INTERFACE if len >= 9 => {
                if found.is_some() {
                    break; // endpoints of the MIDI interface are done
                }
                if d[5] == CLASS_AUDIO && d[6] == SUBCLASS_MIDI_STREAMING {
                    found = Some(MidiEndpoints {
                        interface: d[2],
                        alt_setting: d[3],
                        ep_in: None,
                        ep_out: None,
                    });
                }
            }
            DT_ENDPOINT if len >= 7 => {
                if let Some(m) = found.as_mut() {
                    if d[3] & 0x03 == TRANSFER_BULK {
                        let addr = d[2];
                        let slot = if addr & 0x80 != 0 { &mut m.ep_in } else { &mut m.ep_out };
                        slot.get_or_insert(addr);
                    }
                }
            }
            _ => {}
        }
        i += len;
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typical_class_compliant_device() {
        #[rustfmt::skip]
        let cfg = [
            9, 2, 65, 0, 2, 1, 0, 0x80, 50,           // configuration
            9, 4, 0, 0, 0, 1, 1, 0, 0,                // audio control
            9, 36, 1, 0, 1, 9, 0, 1, 1,               // AC header (class-specific)
            9, 4, 1, 0, 2, 1, 3, 0, 0,                // MIDI streaming
            7, 36, 1, 0, 1, 7, 0,                     // MS header
            9, 5, 0x02, 2, 64, 0, 0, 0, 0,            // bulk OUT 0x02 (audio-style 9-byte)
            5, 37, 1, 1, 1,                           // CS endpoint
            9, 5, 0x81, 2, 64, 0, 0, 0, 0,            // bulk IN 0x81
            5, 37, 1, 1, 3,
        ];
        assert_eq!(
            find_midi(&cfg),
            Some(MidiEndpoints { interface: 1, alt_setting: 0, ep_in: Some(0x81), ep_out: Some(0x02) })
        );
    }

    #[test]
    fn no_midi() {
        assert_eq!(find_midi(&[9, 2, 18, 0, 1, 1, 0, 0x80, 50, 9, 4, 0, 0, 0, 3, 0, 0, 0]), None);
    }
}
