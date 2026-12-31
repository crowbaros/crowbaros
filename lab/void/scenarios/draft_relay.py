import json
import os
from pathlib import Path
import select
import socket
import struct
import sys
import threading
import time


def frame(peer):
    header = peer.recv(4, socket.MSG_WAITALL)
    if len(header) != 4:
        raise EOFError
    size, = struct.unpack('>I', header)
    data = peer.recv(size, socket.MSG_WAITALL)
    if len(data) != size:
        raise EOFError
    return header + data, json.loads(data)


def record(root, event):
    with (root / 'events').open('a') as stream:
        print(json.dumps(event), file=stream)


def interrupt(root, when, key, thread):
    result = {'when': when, 'key': key, 'thread': thread}
    (root / 'result').write_text(json.dumps(result))
    (root / 'result').replace(root / 'paused')


def forward(root, drawer, lever):
    attempt = None
    moving = None
    while True:
        for source in select.select([drawer, lever], [], [])[0]:
            packet, data = frame(source)
            if source is drawer:
                if (data.get('op') == 'inspect-activity' and data['query']['action'] == 'preview'
                        and (root / 'cut').exists() and (root / 'cut').read_text().strip() == 'activity'):
                    (root / 'cut').unlink()
                    interrupt(root, 'activity', None, data['query']['thread'])
                    return
                if data.get('op') == 'resolve-draft':
                    record(root, {'op': 'resolve-draft', 'key': data['key']})
                if data.get('op') == 'move-to-project':
                    record(root, {'op': 'move-to-project', 'thread': data['thread']})
                    if (root / 'cut').exists() and (root / 'cut').read_text().strip() == 'move':
                        (root / 'cut').unlink()
                        moving = data['thread']
                if data.get('op') == 'send':
                    key = data.get('draft_key')
                    record(root, {'op': 'send', 'key': key})
                    if key and (root / 'cut').exists():
                        when = (root / 'cut').read_text().strip()
                        (root / 'cut').unlink()
                        if when == 'unsent':
                            interrupt(root, when, key, None)
                            return
                        attempt = when, key
                lever.sendall(packet)
            elif moving and data.get('reply') == 'project-saved':
                interrupt(root, 'move', None, moving)
                return
            elif attempt and data.get('reply') == 'sent':
                when, key = attempt
                if when == 'after':
                    drawer.sendall(packet)
                interrupt(root, when, key, data['thread'])
                return
            else:
                drawer.sendall(packet)


def connection(root, upstream, peer):
    with peer, socket.socket(socket.AF_UNIX) as lever:
        try:
            lever.connect(upstream)
            forward(root, peer, lever)
        except (EOFError, ConnectionError):
            pass


def run(root, upstream):
    (root / 'pid').write_text(str(os.getpid()))
    with socket.socket(socket.AF_UNIX) as server:
        server.bind(str(root / 'socket'))
        server.listen()
        (root / 'ready').touch()
        while True:
            peer, _ = server.accept()
            while (root / 'paused').exists():
                time.sleep(0.05)
            threading.Thread(target=connection, args=(root, upstream, peer), daemon=True).start()


if __name__ == '__main__':
    run(Path(sys.argv[1]), sys.argv[2])
