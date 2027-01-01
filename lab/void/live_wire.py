"""The little of the Wayland protocol a live session speaks for itself."""
import array
import socket
import struct


class Arguments:
    """The arguments of one message, read in order."""

    def __init__(self, data):
        self.data = data
        self.at = 0

    def number(self, signed=False):
        value, = struct.unpack_from('=i' if signed else '=I', self.data, self.at)
        self.at += 4
        return value

    def text(self):
        length = self.number()
        text = self.data[self.at:self.at + max(0, length - 1)].decode(errors='replace')
        self.at += (length + 3) // 4 * 4
        return text


class Connection:
    """A client that has read which globals the display offers. Its own objects start at 4."""

    def __init__(self, path):
        self.buffer = b''
        self.sock = socket.socket(socket.AF_UNIX)
        self.sock.connect(str(path))
        self.send(1, 1, struct.pack('=I', 2))
        self.send(1, 0, struct.pack('=I', 3))
        self.offered = {}
        while True:
            sender, event, body = self.read()
            if sender == 2 and event == 0:
                given = Arguments(body)
                name = given.number()
                self.offered[given.text()] = name
            elif sender == 3:
                return

    def bind(self, interface, new_id, version=1):
        raw = interface.encode() + b'\0'
        raw += b'\0' * (-len(raw) % 4)
        self.send(2, 0, struct.pack('=II', self.offered[interface], len(interface) + 1) + raw
                  + struct.pack('=II', version, new_id))

    def send(self, target, request, body=b'', descriptor=None):
        message = struct.pack('=II', target, (len(body) + 8) << 16 | request) + body
        extra = [] if descriptor is None else [
            (socket.SOL_SOCKET, socket.SCM_RIGHTS, array.array('i', [descriptor]))]
        self.sock.sendmsg([message], extra)

    def read(self):
        while len(self.buffer) < 8 or len(self.buffer) < struct.unpack_from('=I', self.buffer, 4)[0] >> 16:
            data = self.sock.recv(65536)
            if not data:
                raise ConnectionError('The display closed')
            self.buffer += data
        sender, word = struct.unpack_from('=II', self.buffer)
        size = word >> 16
        body, self.buffer = self.buffer[8:size], self.buffer[size:]
        return sender, word & 0xffff, body
