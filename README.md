# Lumatone + Yamaha setup notes

## Devices (ALSA sequencer)

- Lumatone: client `Lumatone`, port `Lumatone MIDI 1`
  (`/dev/serial/by-id/usb-Lumatone_Lumatone_<serial>-if04`)
- Yamaha digital piano: client `Digital Piano`, port `Digital Piano MIDI 1`
  (port 2 is the auxiliary one; ignore it)

Client numbers (36, 40, ...) change between plug-ins, so the scripts match by name.

## Lumatone preset 1

Standard 12-EDO layout, MIDI notes 36–95.
Each of the 5 boards sends on its own channel (1–5), 56 keys per board.
Note numbers don't overlap between boards, so merging to one channel is collision-free.

Synths listening only on channel 1 play only one board — that was the "only some keys work" problem.

## Bridge — Lumatone → Yamaha (Rust)

Problems with a direct `aconnect` from Lumatone to Yamaha:

- the Yamaha choked with more than 1–2 held notes, probably from the flood of polyphonic aftertouch;
- velocity was too high.

The bridge (`core/src/filter.rs`):

- drops aftertouch, SysEx, etc.;
- passes CCs (sustain) and pitch bend through;
- merges all channels to channel 1, ref-counting note-offs per note;
- re-strikes a note pressed again while held (note-off, then note-on):
  the Yamaha releases only one voice per note-off, so stacking two
  note-ons for one note left a voice stuck;
- applies a gamma curve to velocity: `out = 127 * (in/127) ** gamma`.
  Gamma > 1 softens; default 1.8. Set at build time with `VELOCITY_GAMMA`.

The same `no_std` core runs in three modes:

| Mode | How | Needs |
|---|---|---|
| ALSA (default) | `cargo run -p lumatone-bridge-host` | nothing; devices stay shared |
| Raw USB | `cargo run -p lumatone-bridge-host -- usb` | device access (udev rule below) |
| RP2040 | `firmware/` (in progress) | Pico with USB host + hub |

Run inside `nix develop path:.` (plain `nix develop` can't read this repo yet:
it is SHA-256, which Nix's libgit2 doesn't support). Set `LOG_MIDI=1` to print the packets.
Don't also have a direct `aconnect` running, or notes double up.

After `usb` mode, run `lumatone-bridge-host reattach` to give the devices back to ALSA.
It USB-resets them: `snd-usb-audio` owns MIDI through the audio control interface
and drops the whole card when MIDI is detached, so re-attaching only the MIDI interface isn't enough.

udev rule for `usb` mode (temporarily in `/run/udev/rules.d/`, or in `services.udev.extraRules`):

```
SUBSYSTEM=="usb", ATTRS{idVendor}=="1d6b", ATTRS{idProduct}=="0104", ATTRS{product}=="Lumatone", TAG+="uaccess"
SUBSYSTEM=="usb", ATTRS{idVendor}=="0499", ATTRS{idProduct}=="1718", TAG+="uaccess"
```

The Lumatone's `1d6b:0104` is a generic Linux gadget ID, hence the product match.

## `lumatone-night.py` — dim warm piano colors

Reads each key's note number back from the Lumatone (SysEx `GET_NOTE_CONFIG`, `0x17`),
then sets key colors (`SET_KEY_COLOUR`, `0x01`):
tan for white-key notes, orange for black-key notes.
Argument is brightness, default 0.25.
Run inside `nix develop path:.`: `python3 lumatone-night.py 0.25`.

Changes are live only (no `SAVE_PROGRAM`); switching presets restores the original colors.

SysEx format, from the Lumatone editor source (<https://github.com/hsstraub/TerpstraSysEx.2014>,
`Source/LumatoneFirmwareDefinitions.h`, `Source/TerpstraMidiDriver.cpp`):

- header `F0 00 21 50 <board 1–5> <cmd>`
- set colour: `... 01 <key 0–55> rH rL gH gL bH bL F7` (each channel split into 4-bit nibbles)
- request: `... <cmd> 00 00 00 00 F7`; the reply payload starts after one status byte
  (56 bytes, one per key, for the note config)

## Browser / Web MIDI

- Firefox Web MIDI worked but latency was bad; Chromium is likely better.
- Possible audio-side fix: `pw-metadata -n settings 0 clock.force-quantum 128` (reset with `0`).

## Preset 1 now has the night colors saved

`lumatone-night.py 0.25` followed by `lumatone-colors.py save 0`.
Preset slot numbering is 0-based: the "1" button is slot `0` (confirmed on the device).

Original preset 1 colors (white/blue) are backed up in `preset1-original-colors.json`.
To restore them: `lumatone-colors.py restore preset1-original-colors.json`, then `lumatone-colors.py save 0`.

## Firmware (RP2040)

The Pico's USB port runs as host (via `cotton-usb-host`) with a hub; plug both
instruments into the hub. Tested working: Lumatone → hub → Pico → Yamaha.

The Lumatone (`1d6b:0104`) and Yamaha (`0499:1718`) are configured from a table
of their known MIDI layouts (`KNOWN` in `firmware/src/main.rs`), without reading
their 300-odd-byte configuration descriptors: multi-packet control transfers can
stall on the RP2040 host when the device NAKs mid-transfer. Other MIDI devices
still go through the descriptor read, best effort.

LED: solid = bridging. A burst of fast blinks = one device set up. Otherwise a
code, N short blinks then a pause, for the last thing seen: 1 nothing, 2 hub,
3 device connected, 4 enumeration error, 5 setup failed, 6 not MIDI, 7 timed
out reading descriptors, 8 timed out configuring. A panic flashes three long
pulses twice, then the Pico resets itself.

`cotton-usb-host` comes from a branch on a fork (via `[patch.crates-io]`): 0.3.0
plus a larger configuration-descriptor buffer, a fix for a buffer-status race
that hung multi-packet transfers, and `configure_with_endpoints`. (Not a
submodule: this repo is SHA-256 and git can't yet mix in SHA-1 submodules.)

```
cd firmware
cargo build --release
elf2uf2-rs target/thumbv6m-none-eabi/release/lumatone-bridge target/lumatone-bridge.uf2
```

Hold BOOTSEL while plugging in the Pico, then copy the `.uf2` to the `RPI-RP2` drive.
With a second Pico running `debugprobe`, `cargo run --release` flashes over SWD and shows `defmt` logs.
The probe here runs debugprobe built with SWCLK on GP6 and SWDIO on GP5 (branch `swd-gp6-gp5`
in `~/src/debugprobe`). Its RTT channel blocks when full while a host is attached, so if the SWD
link drops mid-session the firmware can freeze inside a log call; power-cycle, or use
`probe-rs download` + `probe-rs reset` instead of `run`. Set `DEFMT_LOG=info,cotton_usb_host=trace`
for cotton's per-packet trace.

`-Tlink-rp.x` in `.cargo/config.toml` is essential: it places embassy-rp's boot2 at
the start of flash. Without it the boot ROM falls back to BOOTSEL and nothing runs.
