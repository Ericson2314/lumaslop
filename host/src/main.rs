//! Desktop runner for the bridge core, in one of two modes:
//!
//!   lumatone-bridge-host [alsa]     unprivileged, through the kernel's MIDI
//!                                   driver (ALSA), like `lumatone-filter.py`
//!   lumatone-bridge-host usb        raw USB via `nusb`, standing in for the
//!                                   RP2040's USB host controller; detaches
//!                                   the kernel driver and needs device access
//!   lumatone-bridge-host reattach   give the devices back to the kernel
//!
//! Set `LOG_MIDI` to print the packets going through.

mod alsa;

use futures_lite::future::block_on;
use lumatone_bridge_core::{MidiIn, MidiOut, descriptor, filter::Filter};
use nusb::{
    DeviceInfo, Interface, MaybeFuture,
    transfer::{Bulk, Completion, In, Out, TransferError},
};
use std::{env, process::exit};

pub(crate) const LUMATONE: &str = "Lumatone";
pub(crate) const YAMAHA: &str = "Digital Piano";

struct Opened {
    interface: Interface,
    midi: descriptor::MidiEndpoints,
}

fn find(name: &str) -> DeviceInfo {
    nusb::list_devices()
        .wait()
        .expect("list USB devices")
        .find(|d| d.product_string().is_some_and(|p| p.contains(name)))
        .unwrap_or_else(|| {
            eprintln!("{name}: not found");
            exit(1)
        })
}

fn open(name: &str) -> Opened {
    let info = find(name);
    let device = info.open().wait().expect("open device");
    let config = device.active_configuration().expect("active configuration");
    let midi = descriptor::find_midi(config.as_bytes()).unwrap_or_else(|| {
        eprintln!("{name}: no MIDI streaming interface");
        exit(1)
    });
    eprintln!("{name}: {midi:x?}");
    let interface = device
        .detach_and_claim_interface(midi.interface)
        .wait()
        .unwrap_or_else(|e| {
            eprintln!("{name}: claim interface {}: {e}", midi.interface);
            exit(1)
        });
    if midi.alt_setting != 0 {
        interface.set_alt_setting(midi.alt_setting).wait().expect("set alt setting");
    }
    Opened { interface, midi }
}

/// Give a device back to the kernel. Re-attaching just the MIDI interface
/// isn't enough: `snd-usb-audio` owns MIDI through the audio control
/// interface, and drops the whole card when MIDI is detached. A USB reset
/// makes the kernel re-enumerate and re-probe everything.
fn reattach(name: &str) {
    let device = find(name).open().wait().expect("open device");
    match device.reset().wait() {
        Ok(()) => eprintln!("{name}: reset; kernel drivers will re-probe"),
        Err(e) => eprintln!("{name}: reset: {e}"),
    }
}

/// Print raw packets to stderr when `LOG_MIDI` is set.
pub(crate) fn log(dir: &str, data: &[u8]) {
    if env::var_os("LOG_MIDI").is_some() {
        for p in data.chunks_exact(4) {
            eprintln!("{dir} {:02x?}", p);
        }
    }
}

struct BulkIn(nusb::Endpoint<Bulk, In>);

impl MidiIn for BulkIn {
    type Error = TransferError;
    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, TransferError> {
        // Keep several transfers queued so no input is missed between reads.
        // Linux requires IN transfers to be a multiple of the packet size.
        let size = self.0.max_packet_size().min(lumatone_bridge_core::MAX_TRANSFER);
        while self.0.pending() < 4 {
            let b = self.0.allocate(size);
            self.0.submit(b);
        }
        let Completion { buffer, actual_len, status } = self.0.next_complete().await;
        status?;
        buf[..actual_len].copy_from_slice(&buffer[..actual_len]);
        log("in ", &buf[..actual_len]);
        self.0.submit(buffer);
        Ok(actual_len)
    }
}

struct BulkOut(nusb::Endpoint<Bulk, Out>);

impl MidiOut for BulkOut {
    type Error = TransferError;
    async fn write(&mut self, data: &[u8]) -> Result<(), TransferError> {
        log("out", data);
        let mut b = self.0.allocate(data.len());
        b.extend_from_slice(data);
        self.0.submit(b);
        self.0.next_complete().await.status
    }
}

fn main() {
    let mut filter = Filter::new();
    match env::args().nth(1).as_deref() {
        None | Some("alsa") => {
            let (mut input, mut output) = alsa::open();
            if let Err(e) = block_on(lumatone_bridge_core::run(&mut input, &mut output, &mut filter)) {
                eprintln!("bridge stopped: {e:?}");
            }
        }
        Some("usb") => usb(&mut filter),
        Some("reattach") => {
            reattach(LUMATONE);
            reattach(YAMAHA);
        }
        Some(other) => {
            eprintln!("unknown mode {other:?}; expected alsa, usb, or reattach");
            exit(2)
        }
    }
}

fn usb(filter: &mut Filter) {
    let lumatone = open(LUMATONE);
    let yamaha = open(YAMAHA);
    let mut input = BulkIn(
        lumatone
            .interface
            .endpoint(lumatone.midi.ep_in.expect("Lumatone has no bulk IN"))
            .expect("Lumatone IN endpoint"),
    );
    let mut output = BulkOut(
        yamaha
            .interface
            .endpoint(yamaha.midi.ep_out.expect("Yamaha has no bulk OUT"))
            .expect("Yamaha OUT endpoint"),
    );

    eprintln!("bridging; Ctrl-C to stop, then `reattach` to give the devices back to ALSA");
    match block_on(lumatone_bridge_core::run(&mut input, &mut output, filter)) {
        Ok(()) => {}
        Err(e) => eprintln!("bridge stopped: {e:?}"),
    }
}
