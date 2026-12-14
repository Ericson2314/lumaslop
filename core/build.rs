//! Generate the velocity gamma table at build time, so the device never
//! needs floating point. Override with `VELOCITY_GAMMA=<f64>`.

use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-env-changed=VELOCITY_GAMMA");
    let gamma: f64 = env::var("VELOCITY_GAMMA")
        .ok()
        .map(|s| s.parse().expect("VELOCITY_GAMMA must be a number"))
        .unwrap_or(1.8);
    let table: Vec<String> = (0..128u32)
        .map(|v| match v {
            0 => 0,
            _ => ((127.0 * (v as f64 / 127.0).powf(gamma)).round() as u8).max(1),
        })
        .map(|v| v.to_string())
        .collect();
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("velocity.rs");
    fs::write(
        out,
        format!(
            "/// Gamma {gamma}.\npub static VELOCITY: [u8; 128] = [{}];\n",
            table.join(", ")
        ),
    )
    .unwrap();
}
