#!/usr/bin/env python3
"""Color Lumatone keys like a piano in dim night colors (live only, not saved).

White-key notes get tan, black-key notes get orange, based on each key's
current MIDI note number (read back from the device).
"""
import sys, time, rtmidi

BRIGHT = float(sys.argv[1]) if len(sys.argv) > 1 else 0.25
TAN, ORANGE = (210, 150, 90), (255, 80, 0)
BLACK_KEYS = {1, 3, 6, 8, 10}
HDR = [0xF0, 0x00, 0x21, 0x50]
GET_NOTE_CONFIG, SET_KEY_COLOUR = 0x17, 0x01

def open_port(cls):
    p = cls()
    p.open_port(next(i for i, n in enumerate(p.get_ports()) if "Lumatone" in n))
    return p

out, inp = open_port(rtmidi.MidiOut), open_port(rtmidi.MidiIn)
inp.ignore_types(sysex=False)

def get_notes(board):
    out.send_message(HDR + [board, GET_NOTE_CONFIG, 0, 0, 0, 0, 0xF7])
    deadline = time.time() + 2
    while time.time() < deadline:
        m = inp.get_message()
        if m and m[0][:6] == HDR + [board, GET_NOTE_CONFIG]:
            return m[0][7:7 + 56]
        time.sleep(0.005)
    sys.exit(f"no note config reply from board {board}")

for board in range(1, 6):
    notes = get_notes(board)
    print(board, notes, flush=True)
    for key, note in enumerate(notes):
        base = ORANGE if note % 12 in BLACK_KEYS else TAN
        r, g, b = (round(c * BRIGHT) for c in base)
        out.send_message(HDR + [board, SET_KEY_COLOUR, key,
                                r >> 4, r & 15, g >> 4, g & 15, b >> 4, b & 15, 0xF7])
        time.sleep(0.02)
print("done")
