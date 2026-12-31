"""A keyboard and a pointer on a private wlroots display, for the live session."""
import os
import signal
import struct
import subprocess
import time

from live_wire import Connection

KEYS = {'esc': 1, 'backspace': 14, 'tab': 15, 'enter': 28, 'ctrl': 29, 'shift': 42, 'alt': 56, 'space': 57,
        'f2': 60, 'f10': 68, 'home': 102, 'up': 103, 'pageup': 104, 'left': 105, 'right': 106, 'end': 107,
        'down': 108, 'pagedown': 109, 'delete': 111, 'super': 125, 'menu': 127}
for characters, first in (('1234567890-=', 2), ('qwertyuiop[]', 16), ("asdfghjkl;'`", 30), ('\\zxcvbnm,./', 43)):
    KEYS.update({character: first + at for at, character in enumerate(characters)})
KEYS.update(escape=KEYS['esc'])
KEYS['return'] = KEYS['enter']
SHIFTED = dict(zip('!@#$%^&*()_+{}:"~|<>?', "1234567890-=[];'`\\,./", strict=True))
WHITESPACE = {' ': 'space', '\t': 'tab'}
LINE_BREAK = [KEYS['shift'], KEYS['enter']]
LEFT_BUTTON = 0x110
DRAG_STEPS = 12


def chord_codes(chord):
    """The key codes of a chord such as `ctrl+shift+l`, in the order they go down."""
    parts = [chord.lower()] if len(chord) == 1 else chord.lower().split('+')
    unknown = [part for part in parts if part not in KEYS]
    if unknown:
        raise ValueError(f"No key named {', '.join(map(repr, unknown))}. Names: {' '.join(sorted(KEYS, key=KEYS.get))}")
    return [KEYS[part] for part in parts]


def character_codes(character):
    """The key codes that type `character` on a US keyboard. A line break is Shift+Enter, since Enter sends."""
    if character == '\n':
        return LINE_BREAK
    name = WHITESPACE.get(character, character)
    if name in KEYS:
        return [KEYS[name]]
    plain = SHIFTED.get(name, name.lower())
    if plain not in KEYS:
        raise ValueError(f'{character!r} is not on the US keyboard this session types with')
    return [KEYS['shift'], KEYS[plain]]


class Input(Connection):
    def __init__(self, path):
        super().__init__(path)
        self.size = 1, 1
        self.at = 0, 0
        self.used = 0
        self.bind('wl_seat', 4)
        self.bind('zwp_virtual_keyboard_manager_v1', 5)
        self.send(5, 0, struct.pack('=II', 4, 6))
        keymap = subprocess.run(['xkbcli', 'compile-keymap', '--layout', 'us'], check=True,
                                stdout=subprocess.PIPE).stdout + b'\0'
        with os.fdopen(os.memfd_create('keymap'), 'wb') as file:
            file.write(keymap)
            file.flush()
            self.send(6, 0, struct.pack('=II', 1, len(keymap)), file.fileno())
        self.bind('zwlr_virtual_pointer_manager_v1', 7)
        self.send(7, 0, struct.pack('=II', 4, 8))

    @staticmethod
    def now():
        return int(time.monotonic() * 1000) & 0xffffffff

    def press(self, codes, hold):
        down = []
        try:
            for code in codes:
                down.append(code)
                self.send(6, 1, struct.pack('=III', self.now(), code, 1))
                time.sleep(hold)
        finally:
            before = signal.pthread_sigmask(signal.SIG_BLOCK, {signal.SIGALRM, signal.SIGUSR1})
            for code in reversed(down):
                self.send(6, 1, struct.pack('=III', self.now(), code, 0))
            signal.pthread_sigmask(signal.SIG_SETMASK, before)
        self.used = time.monotonic()
        time.sleep(hold)

    def chord(self, chord):
        self.press(chord_codes(chord), 0.012)

    def text(self, text):
        for codes in [character_codes(character) for character in text]:
            self.press(codes, 0.004)

    def move(self, x, y):
        self.at = x, y
        self.send(8, 1, struct.pack('=IIIII', self.now(), round(x), round(y), *self.size))
        self.send(8, 4)
        self.used = time.monotonic()

    def click(self, x, y):
        self.move(x, y)
        time.sleep(0.03)
        try:
            self.button(1)
            time.sleep(0.03)
        finally:
            self.button(0)

    def drag(self, x, y, to_x, to_y):
        self.move(x, y)
        time.sleep(0.03)
        try:
            self.button(1)
            for step in range(1, DRAG_STEPS + 1):
                time.sleep(0.016)
                self.move(x + (to_x - x) * step / DRAG_STEPS, y + (to_y - y) * step / DRAG_STEPS)
            time.sleep(0.05)
        finally:
            self.button(0)

    def button(self, down):
        self.send(8, 2, struct.pack('=III', self.now(), LEFT_BUTTON, down))
        self.send(8, 4)
        self.used = time.monotonic()

    def scroll(self, x, y, notches):
        self.move(x, y)
        for _ in range(abs(notches)):
            self.send(8, 3, struct.pack('=IIi', self.now(), 0, 15 * 256 * (1 if notches > 0 else -1)))
            self.send(8, 4)
            self.used = time.monotonic()
            time.sleep(0.016)
