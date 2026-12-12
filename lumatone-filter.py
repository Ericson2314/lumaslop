#!/usr/bin/env python3
"""Lumatone -> Yamaha MIDI filter: drop aftertouch, gamma-correct velocity, merge channels."""
import sys, time, rtmidi

GAMMA = float(sys.argv[1]) if len(sys.argv) > 1 else 1.8  # >1 softens, <1 hardens

def open_port(cls, name):
    p = cls()
    for i, n in enumerate(p.get_ports()):
        if name in n:
            p.open_port(i)
            return p
    sys.exit(f"port not found: {name}")

inp = open_port(rtmidi.MidiIn, "Lumatone")
out = open_port(rtmidi.MidiOut, "Digital Piano MIDI 1")
held = {}  # note -> count, since merged channels can share a note number

def cb(event, _):
    msg = event[0]
    kind = msg[0] & 0xF0
    if kind == 0x90 and msg[2] > 0:
        n = msg[1]
        held[n] = held.get(n, 0) + 1
        out.send_message([0x90, n, max(1, min(127, round(127 * (msg[2] / 127) ** GAMMA)))])
    elif kind == 0x80 or (kind == 0x90 and msg[2] == 0):
        n = msg[1]
        held[n] = held.get(n, 0) - 1
        if held[n] <= 0:
            held.pop(n, None)
            out.send_message([0x80, n, 0])
    elif kind in (0xB0, 0xE0):  # CC (e.g. sustain) and pitch bend
        out.send_message([kind] + list(msg[1:]))
    # aftertouch, sysex, etc. dropped

inp.ignore_types(sysex=True, timing=True, active_sense=True)
inp.set_callback(cb)
print(f"running, velocity gamma {GAMMA}", flush=True)
try:
    while True:
        time.sleep(1)
finally:
    for n in list(held):
        out.send_message([0x80, n, 0])
