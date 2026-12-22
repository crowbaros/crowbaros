"""A USB camera that is a program: `usb_camera.py NAME PORT [FRAMES] [--plain]`.

The kernel's `vhci-hcd` takes one end of a socket pair for a USB device, and
this answers at the other end, so `uvcvideo` and udev treat it as a camera
that is plugged in. It gives the JPEG files in the folder FRAMES, 1280 by 720,
or with `--plain` has uncompressed frames of 640 by 480 alone, in one color.
It prints `on` and `off` as the camera is opened and let go of. Killing it
unplugs it. Run it as root in a guest."""
from pathlib import Path
import socket
import struct
import subprocess
import sys
import threading
import time

INTERVAL = 333_333
PAYLOAD = 32_768
CLOCK = 48_000_000
PLAIN = (640, 480)
COMPRESSED = (1280, 720)
YUY2 = bytes.fromhex('5955593200001000800000aa00389b71')
VHCI = '/sys/devices/platform/vhci_hcd.0/attach'
HIGH_SPEED = 3
STALLED, UNLINKED = -32, -104


def frame_descriptor(kind, size):
    width, height = size
    return struct.pack('<BBBBBHHIIIIBI', 30, 0x24, kind, 1, 0, width, height, width * height * 16,
                       width * height * 480, width * height * 2, INTERVAL, 1, INTERVAL)


def formats(plain):
    """The camera's video formats, each with its descriptor."""
    color = bytes([6, 0x24, 0x0d, 1, 1, 4])
    found = []
    if not plain:
        found.append(('mjpeg', bytes([11, 0x24, 6, 1, 1, 1, 1, 0, 0, 0, 0]) + frame_descriptor(7, COMPRESSED) + color))
    found.append(('plain', bytes([27, 0x24, 4, len(found) + 1, 1]) + YUY2 + bytes([16, 1, 0, 0, 0, 0])
                  + frame_descriptor(5, PLAIN) + color))
    return found


def configuration(offered):
    """A video control interface, and a streaming one with a bulk endpoint."""
    terminal = struct.pack('<BBBBHBBHHHB', 18, 0x24, 2, 1, 0x0201, 0, 0, 0, 0, 0, 3) + bytes(3)
    output = struct.pack('<BBBBHBBB', 9, 0x24, 3, 3, 0x0101, 0, 1, 0)
    control = struct.pack('<BBBHHIBB', 13, 0x24, 1, 0x0110, 13 + len(terminal) + len(output), CLOCK, 1, 1)
    described = b''.join(descriptor for _, descriptor in offered)
    head = 13 + len(offered)
    streaming = struct.pack('<BBBBHBBBBBBB', head, 0x24, 1, len(offered), head + len(described),
                            0x81, 0, 3, 0, 0, 0, 1) + bytes(len(offered))
    body = (bytes([8, 0x0b, 0, 2, 0x0e, 3, 0, 2, 9, 4, 0, 0, 0, 0x0e, 1, 0, 2]) + control + terminal + output
            + bytes([9, 4, 1, 0, 1, 0x0e, 2, 0, 0]) + streaming + described
            + struct.pack('<BBBBHB', 7, 5, 0x81, 2, 512, 0))
    return struct.pack('<BBHBBBBB', 9, 2, 9 + len(body), 2, 1, 0, 0x80, 250) + body


def text(words):
    encoded = words.encode('utf-16le')
    return bytes([2 + len(encoded), 3]) + encoded


class Camera:
    def __init__(self, name, port, frames, plain):
        self.formats = formats(plain)
        self.pictures = {'mjpeg': frames, 'plain': [bytes([180, 60, 180, 200]) * (PLAIN[0] * PLAIN[1] // 2)]}
        self.device = struct.pack('<BBHBBBBHHHBBBB', 18, 1, 0x0200, 0xef, 2, 1, 64, 0x1d6b, 0x0104 + port,
                                  0x0100, 1, 2, 3, 1)
        self.configuration = configuration(self.formats)
        self.strings = [bytes([4, 3, 9, 4]), text('Lab'), text(name), text(f'camera{port}')]
        self.chosen = 1
        self.streaming = False
        self.waiting = []
        self.wants = threading.Condition()
        self.sending = threading.Lock()
        self.kernel, theirs = socket.socketpair()
        with open(VHCI, 'w') as attach:
            attach.write(f'{port} {theirs.fileno()} {port + 1} {HIGH_SPEED}')
        theirs.close()

    def say(self, words):
        print(f'{time.monotonic():.3f} {words}', flush=True)

    def answer(self, sequence, data=b'', status=0, length=None):
        length = len(data) if length is None else length
        with self.sending:
            self.kernel.sendall(struct.pack('>5I', 3, sequence, 0, 0, 0)
                                + struct.pack('>iiiii8x', status, length, 0, 0, 0) + data)

    def read(self, count):
        data = b''
        while len(data) < count:
            more = self.kernel.recv(count - len(data))
            if not more:
                sys.exit()
            data += more
        return data

    def stream(self):
        """Give a frame each thirtieth of a second while the kernel asks for them."""
        number = due = 0
        while True:
            with self.wants:
                self.wants.wait_for(lambda: self.waiting)
            pictures = self.pictures[self.formats[self.chosen - 1][0]]
            picture = pictures[number % len(pictures)]
            number += 1
            due = max(due + 1 / 30, time.monotonic() - .03)
            time.sleep(max(0, due - time.monotonic()))
            step = PAYLOAD - 2
            parts = [picture[at:at + step] for at in range(0, len(picture), step)]
            left = memoryview(b''.join(
                bytes([2, 0x80 | number % 2 | (2 if index == len(parts) - 1 else 0)]) + part
                for index, part in enumerate(parts)))
            while left:
                with self.wants:
                    if not self.wants.wait_for(lambda: self.waiting, .5):
                        break
                    sequence, room = self.waiting.pop(0)
                self.answer(sequence, bytes(left[:room]))
                left = left[room:]

    def settings(self, chosen):
        size = COMPRESSED if self.formats[chosen - 1][0] == 'mjpeg' else PLAIN
        return struct.pack('<HBBIHHHHHIIIBBBB', 1, chosen, 1, INTERVAL, 0, 0, 0, 0, 0, size[0] * size[1] * 2,
                           PAYLOAD, CLOCK, 3, 1, 1, 1)

    def control(self, setup, sent):
        """The answer to a control request, or None to refuse it."""
        kind, request, value, index, _ = struct.unpack('<BBHHH', setup)
        if (kind, request) == (0x80, 6):
            which, number = value >> 8, value & 255
            if which == 3:
                return self.strings[number] if number < len(self.strings) else None
            return {1: self.device, 2: self.configuration}.get(which)
        if (kind, request) == (0x80, 0):
            return bytes(2)
        if kind == 0xa1:
            if index & 255 != 1:
                return None
            fixed = {0x86: b'\x03', 0x85: struct.pack('<H', 34)}
            return fixed.get(request) or self.settings(self.chosen if request == 0x81 else 1)
        if kind == 0x21 and index & 255 == 1 and sent:
            self.chosen = max(1, min(len(self.formats), sent[2]))
        return b''

    def unlink(self, sequence, target):
        with self.wants:
            found = [asked for asked in self.waiting if asked[0] == target]
            self.waiting = [asked for asked in self.waiting if asked[0] != target]
            if found and not self.waiting and self.streaming:
                self.streaming = False
                self.say('off')
        with self.sending:
            self.kernel.sendall(struct.pack('>5I', 4, sequence, 0, 0, 0)
                                + struct.pack('>i24x', UNLINKED if found else 0))

    def serve(self):
        threading.Thread(target=self.stream, daemon=True).start()
        while True:
            command, sequence, _, reads, endpoint = struct.unpack('>5I', self.read(20))
            rest = self.read(28)
            if command == 2:
                self.unlink(sequence, struct.unpack('>I', rest[:4])[0])
                continue
            length = struct.unpack('>i', rest[4:8])[0]
            sent = self.read(length) if not reads and length > 0 else b''
            if endpoint:
                with self.wants:
                    self.waiting.append((sequence, length))
                    self.wants.notify()
                    if not self.streaming:
                        self.streaming = True
                        self.say('on')
                continue
            answer = self.control(rest[20:28], sent)
            if answer is None:
                self.answer(sequence, status=STALLED)
            elif reads:
                self.answer(sequence, answer[:length])
            else:
                self.answer(sequence, length=length)


def main():
    words = [word for word in sys.argv[1:] if word != '--plain']
    plain = '--plain' in sys.argv or len(words) < 3
    frames = [] if plain else [path.read_bytes() for path in sorted(Path(words[2]).glob('*.jpg'))]
    subprocess.run(['modprobe', '-a', 'vhci-hcd', 'uvcvideo'], check=True)
    Camera(words[0], int(words[1]), frames, plain).serve()


if __name__ == '__main__':
    main()
