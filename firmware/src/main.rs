//! Stage 1: blink the on-board LED to prove the build and flash pipeline.

#![no_std]
#![no_main]

use defmt::info;
use embassy_executor::Spawner;
use embassy_rp::gpio::{Level, Output};
use embassy_time::Timer;
use {defmt_rtt as _, panic_probe as _};

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    let p = embassy_rp::init(Default::default());
    // Plain Pico: LED on GPIO25. (A Pico W's LED is behind the wifi chip.)
    let mut led = Output::new(p.PIN_25, Level::Low);
    loop {
        info!("blink");
        led.set_high();
        Timer::after_millis(200).await;
        led.set_low();
        Timer::after_millis(800).await;
    }
}
