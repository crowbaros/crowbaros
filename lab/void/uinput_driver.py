"""A keyboard and an absolute pointer for a real machine, made with uinput.

The desktop check drives the VM through QEMU's keyboard and tablet. On real
hardware this does the same: run as root on the machine, it makes one input
device with an absolute pointer, three buttons, a wheel, and a keyboard.
Fulcrum takes it up as a new device, as it would a USB mouse and keyboard,
and maps the pointer's axes across all its displays, as it does QEMU's tablet.

It reads one command a line on its standard input and answers each with `ok`,
or `error <why>`, once the events are written:

    pointer FX FY        move to FX, FY: fractions of the whole desktop, 0 to 1
    key QCODE 1|0        a key down or up, named by its QEMU qcode
    button NAME 1|0      left, right, or middle down or up
    wheel up|down        one notch of the wheel

It prints `ready` once the device is made and the desktop has had time to
find it, and removes the device when its input ends. It needs nothing but
Python's standard library, as the lab's image has it.
"""
import fcntl
import os
import struct
import sys
import time

# From <linux/input-event-codes.h>.
EV_SYN, EV_KEY, EV_REL, EV_ABS = 0, 1, 2, 3
SYN_REPORT = 0
ABS_X, ABS_Y = 0, 1
REL_WHEEL = 8
BUTTONS = {'left': 0x110, 'right': 0x111, 'middle': 0x112}
BUS_VIRTUAL = 0x06
# The axes run as QEMU's tablet's do, so a fraction lands where it would there.
AXIS_MAX = 0x7fff


def _iow(number, size):
    """`_IOW('U', number, size)` from <asm-generic/ioctl.h>."""
    return (1 << 30) | (size << 16) | (ord('U') << 8) | number


# From <linux/uinput.h>.
UI_DEV_CREATE = (ord('U') << 8) | 1
UI_DEV_DESTROY = (ord('U') << 8) | 2
SETUP = struct.Struct('=HHHH80sI')          # struct uinput_setup
ABS_SETUP = struct.Struct('=H2x6i')         # struct uinput_abs_setup
UI_DEV_SETUP = _iow(3, SETUP.size)
UI_ABS_SETUP = _iow(4, ABS_SETUP.size)
UI_SET_EVBIT = _iow(100, 4)
UI_SET_KEYBIT = _iow(101, 4)
UI_SET_RELBIT = _iow(102, 4)
UI_SET_ABSBIT = _iow(103, 4)
# struct input_event on a 64-bit machine: the time, which the kernel sets for
# uinput, then the type, the code, and the value.
EVENT = struct.Struct('=qqHHi')

NAME = b'CrowbarOS lab keyboard and pointer'

# QEMU's qcodes (its `QKeyCode`), as the desktop check names keys, and the
# Linux key each is.
QCODES = {
    'esc': 1, 'minus': 12, 'equal': 13, 'backspace': 14, 'tab': 15,
    'bracket_left': 26, 'bracket_right': 27, 'ret': 28, 'ctrl': 29, 'semicolon': 39, 'apostrophe': 40,
    'grave_accent': 41, 'shift': 42, 'backslash': 43, 'comma': 51, 'dot': 52, 'slash': 53, 'shift_r': 54,
    'asterisk': 55, 'kp_multiply': 55, 'alt': 56, 'spc': 57, 'caps_lock': 58, 'num_lock': 69,
    'scroll_lock': 70, 'kp_7': 71, 'kp_8': 72, 'kp_9': 73, 'kp_subtract': 74, 'kp_4': 75, 'kp_5': 76,
    'kp_6': 77, 'kp_add': 78, 'kp_1': 79, 'kp_2': 80, 'kp_3': 81, 'kp_0': 82, 'kp_decimal': 83,
    'less': 86, 'f11': 87, 'f12': 88, 'kp_enter': 96, 'ctrl_r': 97, 'kp_divide': 98, 'sysrq': 99,
    'print': 99, 'alt_r': 100, 'home': 102, 'up': 103, 'pgup': 104, 'left': 105, 'right': 106, 'end': 107,
    'down': 108, 'pgdn': 109, 'insert': 110, 'delete': 111, 'audiomute': 113, 'volumedown': 114,
    'volumeup': 115, 'power': 116, 'kp_equals': 117, 'pause': 119, 'kp_comma': 121, 'meta_l': 125,
    'meta_r': 126, 'compose': 127, 'menu': 139,
}
QCODES.update({str(digit): 2 + (digit - 1) % 10 for digit in range(10)})
for first, row in ((16, 'qwertyuiop'), (30, 'asdfghjkl'), (44, 'zxcvbnm')):
    QCODES.update({letter: first + at for at, letter in enumerate(row)})
QCODES.update({f'f{n}': 58 + n for n in range(1, 11)})
QCODES.update({f'f{n}': 170 + n for n in range(13, 25)})


def make(fd, ioctl=fcntl.ioctl):
    """Make the device on an open `/dev/uinput`: every key of a keyboard, the
    three buttons, the wheel, and two absolute axes."""
    for kind in (EV_KEY, EV_REL, EV_ABS, EV_SYN):
        ioctl(fd, UI_SET_EVBIT, kind)
    # Keys 1 to 255 make it a whole keyboard to udev and libinput.
    for code in [*range(1, 256), *BUTTONS.values()]:
        ioctl(fd, UI_SET_KEYBIT, code)
    ioctl(fd, UI_SET_RELBIT, REL_WHEEL)
    for axis in (ABS_X, ABS_Y):
        ioctl(fd, UI_SET_ABSBIT, axis)
        # value, minimum, maximum, fuzz, flat, resolution
        ioctl(fd, UI_ABS_SETUP, ABS_SETUP.pack(axis, 0, 0, AXIS_MAX, 0, 0, 0))
    ioctl(fd, UI_DEV_SETUP, SETUP.pack(BUS_VIRTUAL, 0x1209, 0x0001, 1, NAME, 0))
    ioctl(fd, UI_DEV_CREATE)


def event(kind, code, value):
    return EVENT.pack(0, 0, kind, code, value)


def events(line):
    """The events one command writes, each frame ended by a report."""
    words = line.split()
    if not words:
        raise ValueError('an empty command')
    command, arguments = words[0], words[1:]
    report = event(EV_SYN, SYN_REPORT, 0)
    if command == 'pointer' and len(arguments) == 2:
        x, y = (float(value) for value in arguments)
        if not (0 <= x <= 1 and 0 <= y <= 1):
            raise ValueError(f'{x}, {y} is not on the desktop: each is a fraction from 0 to 1')
        return [event(EV_ABS, ABS_X, int(x * AXIS_MAX)), event(EV_ABS, ABS_Y, int(y * AXIS_MAX)), report]
    if command == 'key' and len(arguments) == 2 and arguments[1] in ('0', '1'):
        if arguments[0] not in QCODES:
            raise ValueError(f'no key has the qcode {arguments[0]!r}')
        return [event(EV_KEY, QCODES[arguments[0]], int(arguments[1])), report]
    if command == 'button' and len(arguments) == 2 and arguments[1] in ('0', '1'):
        if arguments[0] not in BUTTONS:
            raise ValueError(f'no button is named {arguments[0]!r}')
        return [event(EV_KEY, BUTTONS[arguments[0]], int(arguments[1])), report]
    if command == 'wheel' and arguments in (['up'], ['down']):
        return [event(EV_REL, REL_WHEEL, 1 if arguments[0] == 'up' else -1), report]
    raise ValueError(f'not a command: {line.strip()!r}')


def serve(lines, write, answer):
    """Write each command's events with `write`, and `answer` each."""
    for line in lines:
        if not line.strip():
            continue
        try:
            frames = events(line)
        except ValueError as error:
            answer(f'error {error}')
            continue
        for frame in frames:
            write(frame)
        answer('ok')


def main():
    fd = os.open('/dev/uinput', os.O_WRONLY | os.O_NONBLOCK)
    try:
        make(fd)
        try:
            # udev and Fulcrum find a new device in well under this.
            time.sleep(1.5)

            def answer(text):
                print(text, flush=True)

            answer('ready')
            serve(sys.stdin, lambda frame: os.write(fd, frame), answer)
        finally:
            fcntl.ioctl(fd, UI_DEV_DESTROY)
    finally:
        os.close(fd)


if __name__ == '__main__':
    main()
