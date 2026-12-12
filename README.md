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

## `lumatone-filter.py` — Lumatone → Yamaha

Problems with a direct `aconnect` from Lumatone to Yamaha:

- the Yamaha choked with more than 1–2 held notes, probably from the flood of polyphonic aftertouch;
- velocity was too high.

The filter:

- drops aftertouch, SysEx, etc.;
- passes CCs (sustain) and pitch bend through;
- merges all channels to channel 1, ref-counting note-offs per note;
- applies a gamma curve to velocity: `out = 127 * (in/127) ** gamma`.
  Gamma > 1 softens; default 1.8.

Run:

```
nix --extra-experimental-features 'nix-command flakes' shell --impure \
  --expr 'with (builtins.getFlake "nixpkgs").legacyPackages.${builtins.currentSystem}; python3.withPackages (p: [p.python-rtmidi])' \
  -c python3 lumatone-filter.py 1.8
```

Don't also have a direct `aconnect` running, or notes double up.

## `lumatone-night.py` — dim warm piano colors

Reads each key's note number back from the Lumatone (SysEx `GET_NOTE_CONFIG`, `0x17`),
then sets key colors (`SET_KEY_COLOUR`, `0x01`):
tan for white-key notes, orange for black-key notes.
Argument is brightness, default 0.25.
Run it the same way as the filter.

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
