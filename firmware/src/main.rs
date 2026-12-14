//! Lumatone → Yamaha bridge on an RP2040, as USB host behind a hub.
//!
//! The Pico's USB port runs in host mode (via `cotton-usb-host`); both
//! instruments hang off a hub. MIDI goes through the same filter as the
//! desktop runner (`lumatone-bridge-core`).
//!
//! LED: solid = bridging; fast blink = one of the two set up. Otherwise it
//! blinks a code (N short blinks, then a pause) for the last thing seen:
//!   1 nothing yet       2 hub connected       3 device connected
//!   4 enumeration error 5 device setup failed 6 device isn't MIDI
//!   7 timed out reading the configuration descriptor
//!   8 timed out configuring (SET_CONFIGURATION, or re-reading descriptors)
//! With one device set up, a burst of fast blinks precedes the code.
//! A panic shows as three long flashes, twice, then the Pico resets itself.

#![no_std]
#![no_main]

use core::pin::pin;
use core::sync::atomic::{AtomicU8, Ordering};

use cotton_usb_host::host::rp2040::{Rp2040HostController, UsbShared, UsbStatics};
use cotton_usb_host::host_controller::{TransferType, UsbError};
use cotton_usb_host::usb_bus::{BulkIn, BulkOut, DeviceEvent, DeviceInfo, HubState, UnconfiguredDevice, UsbBus};
use cotton_usb_host::wire::{ConfigurationDescriptor, DescriptorVisitor, EndpointDescriptor, InterfaceDescriptor};
use defmt::{info, warn};
use embassy_executor::Spawner;
use embassy_futures::select::{Either, select};
use embassy_rp::gpio::{Level, Output};
use embassy_time::{Duration, Timer, with_timeout};
use futures::StreamExt;
use lumatone_bridge_core::{BridgeError, MidiIn, MidiOut, descriptor, filter::Filter};
use defmt_rtt as _;

const YAMAHA_VID: u16 = 0x0499;

type Bus = UsbBus<Rp2040HostController>;

static USB_SHARED: UsbShared = UsbShared::new();
/// `UsbStatics` holds the pipe pool, which uses `Cell`s and so isn't `Sync`.
/// It's only used from the single executor thread (the interrupt handler
/// only touches `UsbShared`), so sharing it as a static is sound.
struct Statics(UsbStatics);
unsafe impl Sync for Statics {}
static USB_STATICS: Statics = Statics(UsbStatics::new());

#[unsafe(no_mangle)]
extern "C" fn USBCTRL_IRQ() {
    USB_SHARED.on_irq();
}

// LED modes, overriding the diagnostic code below.
const NONE: u8 = 0;
const HALF: u8 = 1;
const BRIDGING: u8 = 2;
static LED_MODE: AtomicU8 = AtomicU8::new(NONE);

// Diagnostic codes: the last notable thing seen, blinked out when no
// device is set up yet (no debug probe to read logs from).
const SEEN_NOTHING: u8 = 1;
const SEEN_HUB: u8 = 2;
const SEEN_DEVICE: u8 = 3;
const SEEN_ENUMERATION_ERROR: u8 = 4;
const SEEN_SETUP_FAILED: u8 = 5;
const SEEN_NOT_MIDI: u8 = 6;
const SEEN_TIMEOUT_DESCRIPTORS: u8 = 7;
const SEEN_TIMEOUT_CONFIGURE: u8 = 8;

/// Generous: these are a few control transfers each.
const SETUP_TIMEOUT: Duration = Duration::from_secs(5);
static LAST_SEEN: AtomicU8 = AtomicU8::new(SEEN_NOTHING);

fn seen(code: u8) {
    LAST_SEEN.store(code, Ordering::Relaxed);
}

#[embassy_executor::task]
async fn led_task(mut led: Output<'static>) {
    loop {
        match LED_MODE.load(Ordering::Relaxed) {
            BRIDGING => {
                led.set_high();
                Timer::after_millis(50).await;
            }
            mode => {
                if mode == HALF {
                    for _ in 0..6 {
                        led.toggle();
                        Timer::after_millis(60).await;
                    }
                    led.set_low();
                    Timer::after_millis(800).await;
                }
                for _ in 0..LAST_SEEN.load(Ordering::Relaxed) {
                    led.set_high();
                    Timer::after_millis(200).await;
                    led.set_low();
                    Timer::after_millis(300).await;
                }
                Timer::after_millis(1500).await;
            }
        }
    }
}

/// Rebuilds the raw configuration descriptor from cotton's parsed
/// callbacks, so the core's `find_midi` (shared with the desktop runner)
/// can do the matching.
struct RawConfig {
    buf: [u8; 1024],
    len: usize,
}

impl RawConfig {
    fn push(&mut self, bytes: &[u8]) {
        if let Some(dst) = self.buf.get_mut(self.len..self.len + bytes.len()) {
            dst.copy_from_slice(bytes);
            // cotton hands over the standard-length prefix, so make bLength
            // match what was actually stored.
            dst[0] = bytes.len() as u8;
            self.len += bytes.len();
        }
    }
}

impl DescriptorVisitor for RawConfig {
    fn on_configuration(&mut self, c: &ConfigurationDescriptor) {
        self.push(&[
            9, 2, c.wTotalLength[0], c.wTotalLength[1], c.bNumInterfaces,
            c.bConfigurationValue, c.iConfiguration, c.bmAttributes, c.bMaxPower,
        ]);
    }
    fn on_interface(&mut self, i: &InterfaceDescriptor) {
        self.push(&[
            9, 4, i.bInterfaceNumber, i.bAlternateSetting, i.bNumEndpoints,
            i.bInterfaceClass, i.bInterfaceSubClass, i.bInterfaceProtocol, i.iInterface,
        ]);
    }
    fn on_endpoint(&mut self, e: &EndpointDescriptor) {
        self.push(&[
            7, 5, e.bEndpointAddress, e.bmAttributes, e.wMaxPacketSize[0],
            e.wMaxPacketSize[1], e.bInterval,
        ]);
    }
    fn on_other(&mut self, d: &[u8]) {
        self.push(d);
    }
}

struct In<'a> {
    bus: &'a Bus,
    ep: &'a BulkIn,
}

impl MidiIn for In<'_> {
    type Error = UsbError;
    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, UsbError> {
        // Full speed: bulk packets are at most 64 bytes.
        self.bus.bulk_in_transfer(self.ep, &mut buf[..64], TransferType::VariableSize).await
    }
}

struct Out<'a> {
    bus: &'a Bus,
    ep: &'a BulkOut,
}

impl MidiOut for Out<'_> {
    type Error = UsbError;
    async fn write(&mut self, data: &[u8]) -> Result<(), UsbError> {
        for chunk in data.chunks(64) {
            self.bus.bulk_out_transfer(self.ep, chunk, TransferType::VariableSize).await?;
        }
        Ok(())
    }
}

struct Lumatone {
    address: u8,
    ep: BulkIn,
}

struct Yamaha {
    address: u8,
    ep: BulkOut,
}

#[derive(Default)]
struct Devices {
    lumatone: Option<Lumatone>,
    yamaha: Option<Yamaha>,
}

impl Devices {
    fn update_led(&self) {
        let mode = match (&self.lumatone, &self.yamaha) {
            (Some(_), Some(_)) => BRIDGING,
            (None, None) => NONE,
            _ => HALF,
        };
        LED_MODE.store(mode, Ordering::Relaxed);
    }
}

async fn handle(bus: &Bus, devices: &mut Devices, filter: &mut Filter, event: DeviceEvent) {
    match event {
        DeviceEvent::Connect(device, info) => {
            info!("connect: {:04x}:{:04x} at {}", info.vid, info.pid, device.address());
            seen(SEEN_DEVICE);
            if let Err(e) = connect(bus, devices, device, info).await {
                warn!("setup failed: {}", e);
                seen(SEEN_SETUP_FAILED);
            }
        }
        DeviceEvent::HubConnect(_) => {
            info!("hub connected");
            seen(SEEN_HUB);
        }
        DeviceEvent::Disconnect(gone) => {
            if devices.lumatone.as_ref().is_some_and(|d| gone.contains(d.address)) {
                info!("Lumatone gone");
                devices.lumatone = None;
                // Don't leave notes hanging on the Yamaha.
                if let Some(y) = &devices.yamaha {
                    let mut out = Out { bus, ep: &y.ep };
                    let mut offs = [0u8; 4 * 128];
                    let mut n = 0;
                    filter.release_all(|p| {
                        offs[n..n + 4].copy_from_slice(&p);
                        n += 4;
                    });
                    let _ = out.write(&offs[..n]).await;
                }
            }
            if devices.yamaha.as_ref().is_some_and(|d| gone.contains(d.address)) {
                info!("Yamaha gone");
                devices.yamaha = None;
                *filter = Filter::new();
            }
        }
        DeviceEvent::EnumerationError(hub, port, e) => {
            warn!("enumeration error on hub {} port {}: {}", hub, port, e);
            seen(SEEN_ENUMERATION_ERROR);
        }
        _ => {}
    }
    devices.update_led();
}

/// MIDI layout of devices we know, as found by the desktop runner. These are
/// configured without reading their configuration descriptors: those are
/// 300+ bytes, and multi-packet control transfers are unreliable on the
/// RP2040 host (they can stall when the device NAKs mid-transfer).
struct Known {
    vid: u16,
    pid: u16,
    configuration: u8,
    midi: descriptor::MidiEndpoints,
}

const KNOWN: [Known; 2] = [
    Known {
        vid: 0x1d6b,
        pid: 0x0104,
        configuration: 1,
        midi: descriptor::MidiEndpoints { interface: 7, alt_setting: 0, ep_in: Some(0x87), ep_out: Some(0x04) },
    },
    Known {
        vid: YAMAHA_VID,
        pid: 0x1718,
        configuration: 1,
        midi: descriptor::MidiEndpoints { interface: 3, alt_setting: 0, ep_in: Some(0x82), ep_out: Some(0x03) },
    },
];

/// Endpoint-number bitmap, as cotton's `UsbDevice` keeps them.
fn endpoint_bit(ep: Option<u8>) -> u16 {
    ep.map_or(0, |ep| 1 << (ep & 0x0F))
}

async fn connect(bus: &Bus, devices: &mut Devices, device: UnconfiguredDevice, info: DeviceInfo) -> Result<(), UsbError> {
    let is_yamaha = info.vid == YAMAHA_VID;
    if (is_yamaha && devices.yamaha.is_some()) || (!is_yamaha && devices.lumatone.is_some()) {
        info!("already have one of these; ignoring");
        return Ok(());
    }
    let address = device.address();
    let known = KNOWN.iter().find(|k| k.vid == info.vid && k.pid == info.pid);
    let (midi, configured) = if let Some(k) = known {
        info!("known device; configuring without reading descriptors");
        let configuring = bus.configure_with_endpoints(
            device,
            k.configuration,
            endpoint_bit(k.midi.ep_in),
            endpoint_bit(k.midi.ep_out),
        );
        (k.midi, with_timeout(SETUP_TIMEOUT, configuring).await)
    } else {
        let mut raw = RawConfig { buf: [0; 1024], len: 0 };
        let Ok(result) = with_timeout(SETUP_TIMEOUT, bus.get_configuration(&device, &mut raw)).await else {
            warn!("timed out reading configuration descriptor");
            seen(SEEN_TIMEOUT_DESCRIPTORS);
            return Ok(());
        };
        result?;
        let Some(midi) = descriptor::find_midi(&raw.buf[..raw.len]) else {
            info!("not a MIDI device; ignoring");
            seen(SEEN_NOT_MIDI);
            return Ok(());
        };
        let configuration = raw.buf[5];
        (midi, with_timeout(SETUP_TIMEOUT, bus.configure(device, configuration)).await)
    };
    let Ok(result) = configured else {
        warn!("timed out configuring");
        seen(SEEN_TIMEOUT_CONFIGURE);
        return Ok(());
    };
    let mut device = result?;
    if is_yamaha {
        let ep = midi.ep_out.ok_or(UsbError::NoSuchEndpoint)?;
        devices.yamaha = Some(Yamaha { address, ep: device.open_out_endpoint(ep & 0x0F)? });
        info!("Yamaha ready (OUT {:02x})", ep);
    } else {
        let ep = midi.ep_in.ok_or(UsbError::NoSuchEndpoint)?;
        devices.lumatone = Some(Lumatone { address, ep: device.open_in_endpoint(ep & 0x0F)? });
        info!("Lumatone ready (IN {:02x})", ep);
    }
    Ok(())
}

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    let p = embassy_rp::init(Default::default());
    spawner.spawn(led_task(Output::new(p.PIN_25, Level::Low)).unwrap());

    // embassy-rp has set up the clocks (including the 48 MHz USB clock);
    // the USB controller itself is cotton's. Nothing else uses these.
    let pac = unsafe { rp2040_pac::Peripherals::steal() };
    let mut resets = pac.RESETS;
    let driver = Rp2040HostController::new(
        &mut resets,
        pac.USBCTRL_REGS,
        pac.USBCTRL_DPRAM,
        &USB_SHARED,
        &USB_STATICS.0,
    );
    let bus = UsbBus::new(driver);
    let hub_state = HubState::default();
    let mut events = pin!(bus.device_events(&hub_state, |ms| Timer::after_millis(ms as u64)));

    let mut devices = Devices::default();
    let mut filter = Filter::new();
    info!("waiting for devices");

    loop {
        let event = match (&devices.lumatone, &devices.yamaha) {
            (Some(l), Some(y)) => {
                let mut input = In { bus: &bus, ep: &l.ep };
                let mut output = Out { bus: &bus, ep: &y.ep };
                let bridge = lumatone_bridge_core::run(&mut input, &mut output, &mut filter);
                match select(bridge, events.next()).await {
                    Either::First(Err(e)) => {
                        match e {
                            BridgeError::In(e) => warn!("Lumatone transfer failed: {}", e),
                            BridgeError::Out(e) => warn!("Yamaha transfer failed: {}", e),
                        }
                        // Wait for the disconnect that likely caused it.
                        events.next().await
                    }
                    Either::First(Ok(())) => continue,
                    Either::Second(event) => event,
                }
            }
            _ => events.next().await,
        };
        match event {
            Some(event) => handle(&bus, &mut devices, &mut filter, event).await,
            None => Timer::after_millis(100).await,
        }
    }
}

/// Log the panic, flash three long pulses twice, then reset and start over.
/// Without a debugger attached, halting (as `panic-probe` does) would just
/// freeze the LED until someone power-cycles the board.
#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    defmt::error!("panic: {}", defmt::Display2Format(info));
    cortex_m::interrupt::disable();
    // Drive GPIO25 directly; the LED task can't run any more.
    let sio = unsafe { &*rp2040_pac::SIO::ptr() };
    let led = 1 << 25;
    sio.gpio_oe_set().write(|w| unsafe { w.bits(led) });
    for _ in 0..2 {
        for _ in 0..3 {
            sio.gpio_out_set().write(|w| unsafe { w.bits(led) });
            cortex_m::asm::delay(60_000_000); // ~0.5 s at 125 MHz
            sio.gpio_out_clr().write(|w| unsafe { w.bits(led) });
            cortex_m::asm::delay(30_000_000);
        }
        cortex_m::asm::delay(150_000_000);
    }
    cortex_m::peripheral::SCB::sys_reset()
}
