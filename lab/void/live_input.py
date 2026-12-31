"""A keyboard and a pointer on a private wlroots display, for the live session."""
import array
import os
import signal
import socket
import struct
import subprocess
import time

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


class Input:
    def __init__(self, path):
        self.size = 1, 1
        self.at = 0, 0
        self.buffer = b''
        self.sock = socket.socket(socket.AF_UNIX)
        self.sock.connect(str(path))
        self.send(1, 1, struct.pack('<I', 2))
        self.send(1, 0, struct.pack('<I', 3))
        found = {}
        while True:
            sender, event, body = self.read()
            if sender == 2 and event == 0:
                name, length = struct.unpack_from('<II', body)
                found[body[8:8 + length - 1].decode()] = name
            elif sender == 3:
                break
        self.bind(found, 'wl_seat', 4)
        self.bind(found, 'zwp_virtual_keyboard_manager_v1', 5)
        self.send(5, 0, struct.pack('<II', 4, 6))
        keymap = subprocess.run(['xkbcli', 'compile-keymap', '--layout', 'us'], check=True,
                                stdout=subprocess.PIPE).stdout + b'\0'
        with os.fdopen(os.memfd_create('keymap'), 'wb') as file:
            file.write(keymap)
            file.flush()
            self.send(6, 0, struct.pack('<II', 1, len(keymap)), file.fileno())
        self.bind(found, 'zwlr_virtual_pointer_manager_v1', 7)
        self.send(7, 0, struct.pack('<II', 4, 8))

    def bind(self, found, name, new_id):
        raw = name.encode() + b'\0'
        raw += b'\0' * (-len(raw) % 4)
        self.send(2, 0, struct.pack('<II', found[name], len(name) + 1) + raw + struct.pack('<II', 1, new_id))

    def send(self, target, request, body, fd=None):
        message = struct.pack('<II', target, (len(body) + 8) << 16 | request) + body
        extra = [] if fd is None else [(socket.SOL_SOCKET, socket.SCM_RIGHTS, array.array('i', [fd]))]
        self.sock.sendmsg([message], extra)

    def read(self):
        while len(self.buffer) < 8 or len(self.buffer) < struct.unpack_from('<I', self.buffer, 4)[0] >> 16:
            data = self.sock.recv(65536)
            if not data:
                raise ConnectionError('The private display closed')
            self.buffer += data
        sender, word = struct.unpack_from('<II', self.buffer)
        size = word >> 16
        body, self.buffer = self.buffer[8:size], self.buffer[size:]
        return sender, word & 0xffff, body

    @staticmethod
    def now():
        return int(time.monotonic() * 1000) & 0xffffffff

    def press(self, codes, hold):
        down = []
        try:
            for code in codes:
                down.append(code)
                self.send(6, 1, struct.pack('<III', self.now(), code, 1))
                time.sleep(hold)
        finally:
            before = signal.pthread_sigmask(signal.SIG_BLOCK, {signal.SIGALRM, signal.SIGUSR1})
            for code in reversed(down):
                self.send(6, 1, struct.pack('<III', self.now(), code, 0))
            signal.pthread_sigmask(signal.SIG_SETMASK, before)
        time.sleep(hold)

    def chord(self, chord):
        self.press(chord_codes(chord), 0.012)

    def text(self, text):
        for codes in [character_codes(character) for character in text]:
            self.press(codes, 0.004)

    def move(self, x, y):
        self.at = x, y
        self.send(8, 1, struct.pack('<IIIII', self.now(), round(x), round(y), *self.size))
        self.send(8, 4, b'')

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
        self.send(8, 2, struct.pack('<III', self.now(), LEFT_BUTTON, down))
        self.send(8, 4, b'')

    def scroll(self, x, y, notches):
        self.move(x, y)
        for _ in range(abs(notches)):
            self.send(8, 3, struct.pack('<IIi', self.now(), 0, 15 * 256 * (1 if notches > 0 else -1)))
            self.send(8, 4, b'')
            time.sleep(0.016)
