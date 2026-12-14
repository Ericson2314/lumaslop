//! Portable core of the Lumatone → Yamaha bridge.
//!
//! Everything here is `no_std` and runs both on the RP2040 firmware and on
//! a desktop host (passing USB through to the real devices).

#![no_std]
// Single-threaded use only (embassy executor, `block_on`), so `Send` bounds
// on the returned futures are not needed.
#![allow(async_fn_in_trait)]

pub mod descriptor;
pub mod filter;

/// Largest transfer handled: one high-speed bulk packet.
pub const MAX_TRANSFER: usize = 512;

/// A USB MIDI bulk IN endpoint.
pub trait MidiIn {
    type Error;
    /// Wait for the next transfer; returns the number of bytes read
    /// (a multiple of 4: USB MIDI event packets). `buf` is at least
    /// [`MAX_TRANSFER`] bytes.
    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, Self::Error>;
}

/// A USB MIDI bulk OUT endpoint.
pub trait MidiOut {
    type Error;
    async fn write(&mut self, data: &[u8]) -> Result<(), Self::Error>;
}

/// Error from either side of the bridge.
#[derive(Debug)]
pub enum BridgeError<I, O> {
    In(I),
    Out(O),
}

/// Forward MIDI from `input` to `output` through `filter`, forever.
pub async fn run<I: MidiIn, O: MidiOut>(
    input: &mut I,
    output: &mut O,
    filter: &mut filter::Filter,
) -> Result<(), BridgeError<I::Error, O::Error>> {
    let mut buf = [0u8; MAX_TRANSFER];
    let mut out = [0u8; 2 * MAX_TRANSFER];
    loop {
        let n = input.read(&mut buf).await.map_err(BridgeError::In)?;
        let m = filter.process(&buf[..n], &mut out);
        if m > 0 {
            output.write(&out[..m]).await.map_err(BridgeError::Out)?;
        }
    }
}
