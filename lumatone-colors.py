#!/usr/bin/env python3
"""Back up / restore Lumatone key colors, and save the live state to a preset.

  lumatone-colors.py backup FILE    read all key colors into FILE (JSON)
  lumatone-colors.py restore FILE   send colors from FILE (live only)
  lumatone-colors.py save N         save live state to preset slot N (0-based)
"""
import json, sys, time, rtmidi

HDR = [0xF0, 0x00, 0x21, 0x50]
GET_RED, GET_GREEN, GET_BLUE = 0x13, 0x14, 0x15
SET_KEY_COLOUR, SAVE_PROGRAM = 0x01, 0x02

def open_port(cls):
    p = cls()
    p.open_port(next(i for i, n in enumerate(p.get_ports()) if "Lumatone" in n))
    return p

out, inp = open_port(rtmidi.MidiOut), open_port(rtmidi.MidiIn)
inp.ignore_types(sysex=False)

def request(board, cmd, nbytes):
    out.send_message(HDR + [board, cmd, 0, 0, 0, 0, 0xF7])
    deadline = time.time() + 2
    while time.time() < deadline:
        m = inp.get_message()
        if m and m[0][:6] == HDR + [board, cmd]:
            return m[0][7:7 + nbytes]
        time.sleep(0.005)
    sys.exit(f"no reply to cmd {cmd:#x} from board {board}")

def read_channel(board, cmd):
    p = request(board, cmd, 112)
    return [(p[2 * i] << 4) | p[2 * i + 1] for i in range(56)]

cmd, arg = sys.argv[1], sys.argv[2]
if cmd == "backup":
    data = {}
    for board in range(1, 6):
        r, g, b = (read_channel(board, c) for c in (GET_RED, GET_GREEN, GET_BLUE))
        data[board] = [list(rgb) for rgb in zip(r, g, b)]
    json.dump(data, open(arg, "w"))
    print(f"backed up to {arg}")
elif cmd == "restore":
    for board, keys in json.load(open(arg)).items():
        for key, (r, g, b) in enumerate(keys):
            out.send_message(HDR + [int(board), SET_KEY_COLOUR, key,
                                    r >> 4, r & 15, g >> 4, g & 15, b >> 4, b & 15, 0xF7])
            time.sleep(0.02)
    print("restored (live only)")
elif cmd == "save":
    out.send_message(HDR + [0, SAVE_PROGRAM, int(arg), 0, 0, 0, 0xF7])
    time.sleep(0.5)
    print(f"saved to preset slot {arg}")
