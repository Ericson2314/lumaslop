//! Unprivileged mode: through the kernel's MIDI driver via ALSA (`midir`),
//! like `lumatone-filter.py`. The devices stay shared with other programs.
//!
//! ALSA deals in MIDI messages, the core in USB MIDI event packets; this
//! converts between them. Only channel voice messages are passed in,
//! which is all the filter forwards anyway.

use crate::{LUMATONE, YAMAHA, log};
use lumatone_bridge_core::{MidiIn, MidiOut};
use midir::{Ignore, MidiInput, MidiInputConnection, MidiOutput, MidiOutputConnection};
use std::process::exit;

pub struct AlsaIn {
    _conn: MidiInputConnection<()>,
    rx: async_channel::Receiver<[u8; 4]>,
}

pub struct AlsaOut(MidiOutputConnection);

#[derive(Debug)]
pub struct Closed;

fn port<T: midir::MidiIO>(io: &T, name: &str) -> T::Port {
    io.ports()
        .into_iter()
        .find(|p| io.port_name(p).is_ok_and(|n| n.contains(name)))
        .unwrap_or_else(|| {
            eprintln!("{name}: no ALSA MIDI port");
            exit(1)
        })
}

pub fn open() -> (AlsaIn, AlsaOut) {
    let mut input = MidiInput::new("lumatone-bridge").expect("ALSA input");
    input.ignore(Ignore::All);
    let p = port(&input, LUMATONE);
    let (tx, rx) = async_channel::unbounded();
    let conn = input
        .connect(
            &p,
            "from-lumatone",
            move |_, msg, _| {
                // Channel voice message → USB MIDI packet, CIN = status high nibble.
                if let [status @ 0x80..=0xEF, rest @ ..] = msg {
                    let mut p = [status >> 4, *status, 0, 0];
                    p[2..2 + rest.len().min(2)].copy_from_slice(&rest[..rest.len().min(2)]);
                    let _ = tx.try_send(p);
                }
            },
            (),
        )
        .expect("connect to Lumatone");

    let output = MidiOutput::new("lumatone-bridge").expect("ALSA output");
    let p = port(&output, YAMAHA);
    let out = output.connect(&p, "to-yamaha").expect("connect to Yamaha");
    eprintln!("ALSA: {LUMATONE} → {YAMAHA}");
    (AlsaIn { _conn: conn, rx }, AlsaOut(out))
}

impl MidiIn for AlsaIn {
    type Error = Closed;
    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, Closed> {
        // Wait for one message, then take whatever else is already queued.
        let mut n = 0;
        let mut next = Some(self.rx.recv().await.map_err(|_| Closed)?);
        while let Some(p) = next {
            buf[n..n + 4].copy_from_slice(&p);
            n += 4;
            next = if n + 4 <= buf.len() { self.rx.try_recv().ok() } else { None };
        }
        log("in ", &buf[..n]);
        Ok(n)
    }
}

impl MidiOut for AlsaOut {
    type Error = midir::SendError;
    async fn write(&mut self, data: &[u8]) -> Result<(), midir::SendError> {
        log("out", data);
        for p in data.chunks_exact(4) {
            // Everything the filter emits is a 3-byte channel message.
            self.0.send(&p[1..4])?;
        }
        Ok(())
    }
}
