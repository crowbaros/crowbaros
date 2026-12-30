from contextlib import closing, contextmanager
import json
import os
from pathlib import Path
import socket
import struct
import subprocess
import sys
import time


@contextmanager
def person(path):
    with closing(socket.socket(socket.AF_UNIX)) as peer:
        peer.settimeout(30)
        peer.connect(str(path))
        with peer.makefile('rb') as stream:
            def send(**message):
                payload = json.dumps(message).encode()
                peer.sendall(struct.pack('>I', len(payload)) + payload)

            def receive():
                while True:
                    size, = struct.unpack('>I', stream.read(4))
                    if size > 4 * 1024 * 1024:
                        raise ValueError('Oversized reply')
                    body = bytearray()
                    while len(body) < size:
                        chunk = stream.read(size - len(body))
                        if not chunk:
                            raise EOFError('Missing reply')
                        body.extend(chunk)
                    message = json.loads(body)
                    if 'event' not in message:
                        return message

            send(version=1)
            if receive().get('version') != 1:
                raise ValueError('Unexpected protocol version')
            yield send, receive


def pair(owner, visitor):
    with person(owner) as (offer, here), person(visitor) as (join, there):
        offer(op='fleet', action='offer', name='Writer', listen='127.0.0.1:0')
        available = here()
        if not available['address'].startswith('127.0.0.1:'):
            raise ValueError('Expected a loopback offer')
        offer(op='fleet', action='wait')
        join(op='fleet', action='join', name='Reader', address=available['address'], code=available['code'])
        left = here()['pair']
        right = there()['pair']
        if (left['local'] != right['peer'] or left['peer'] != right['local']
                or left['pairing'] != right['pairing'] or left['local']['id'] == left['peer']['id']):
            raise ValueError('The two reviews disagree')
        offer(op='fleet', action='confirm', pair=left)
        join(op='fleet', action='confirm', pair=right)
        if here().get('result') != 'paired' or there().get('result') != 'paired':
            raise ValueError('Both machines must confirm')
        return left


def wait_for(file, lever):
    deadline = time.monotonic() + 300
    while not file.exists():
        if lever.poll() is not None or time.monotonic() >= deadline:
            raise RuntimeError('The disposable owner stopped or timed out')
        time.sleep(0.1)


def reader(root, owner, metadata):
    folder = metadata['folder']
    (root / 'limited-tools').write_text('[]')
    with person(owner) as (send, receive):
        send(op='models', instance='fixture', cwd=folder)
        receive()
        send(op='send', project=metadata['project'], cwd=folder, instance='fixture',
             mode='unrestricted', text='Read the index')
        thread = receive()['thread']
        deadline = time.monotonic() + 30
        while time.monotonic() < deadline:
            send(op='resume', thread=thread)
            if receive()['turns'][0]['state'] == 'done':
                return thread
            time.sleep(0.1)
    raise RuntimeError('The offered thread did not finish opening')


@contextmanager
def accepting(owner, selected, metadata):
    if 'thread' not in metadata:
        yield metadata
        return
    with person(owner) as (send, receive):
        thread = metadata['thread']
        send(op='fleet', action='accept-tasks', pair=selected, thread=thread, listen='127.0.0.1:0')
        route = receive()
        if (not route['address'].startswith('127.0.0.1:') or route['thread'] != thread or route['pair'] != selected):
            raise ValueError('Expected the selected assignment route on loopback')
        send(op='fleet', action='wait')
        yield dict(metadata, task_address=route['address'])


def announce(root, name, data):
    (root / 'reply.tmp').write_text(json.dumps(data))
    (root / 'reply.tmp').rename(root / name)


def serve(root, visitor, route):
    folder = root / 'Stories'
    runtime = root / 'runtime'
    owner = runtime / 'crowbar-lever/person'
    for path in (folder, runtime):
        path.mkdir(mode=0o700)
    (root / 'full').touch()
    (root / 'workspace').write_text('example')
    uid = str(os.getuid())
    env = dict(PATH=os.environ['PATH'], HOME=str(root), XDG_RUNTIME_DIR=str(runtime),
               XDG_CONFIG_HOME=str(root / '.config'), XDG_DATA_HOME=str(root / '.local/share'))
    subprocess.run(['git', 'init', '-q', folder], env=env, check=True)
    subprocess.run(['git', '-C', folder, 'remote', 'add', 'origin', 'https://example.org/books/story.git'],
                   env=env, check=True)
    with subprocess.Popen(['crowbar-lever', '--state', root / 'state', '--settings', root / 'settings.json',
                           '--surface-socket', root / 'surface', '--shell-uid', uid,
                           '--person-socket', owner, '--person-uid', uid], env=env) as lever:
        try:
            wait_for(owner, lever)
            selected = pair(owner, visitor)
            with person(owner) as (send, receive):
                send(op='open-project', path=str(folder))
                project = receive()['project']
                if route == 'threads':
                    send(op='fleet', action='share-threads', pair=selected, listen='127.0.0.1:0', accept_moves=True)
                elif route == 'project':
                    send(op='fleet', action='share-project', project=project, pair=selected, listen='127.0.0.1:0')
                else:
                    raise ValueError('Expected a thread or project route')
                address = receive()['address']
                if not address.startswith('127.0.0.1:'):
                    raise ValueError('Expected a loopback route')
                send(op='fleet', action='wait')
                metadata = dict(address=address, project=project, machine=selected['local']['id'], folder=str(folder))
                if (root / 'tasks').exists():
                    metadata['thread'] = reader(root, owner, metadata)
                with accepting(owner, selected, metadata) as offered:
                    announce(root, 'ready', offered)
                    wait_for(root / 'disconnect', lever)
            (root / 'offline').touch()
            if 'thread' in metadata:
                wait_for(root / 'reconnect', lever)
                with accepting(owner, selected, metadata) as offered:
                    announce(root, 'returned', offered)
                    wait_for(root / 'disconnect-stop', lever)
                (root / 'stop-offline').touch()
                wait_for(root / 'follow-up', lever)
                with accepting(owner, selected, metadata) as offered:
                    announce(root, 'stop-ready', offered)
                    wait_for(root / 'finish', lever)
            else:
                wait_for(root / 'finish', lever)
        finally:
            lever.terminate()
            try:
                lever.wait(timeout=10)
            except subprocess.TimeoutExpired:
                lever.kill()
                lever.wait()
            (root / 'finished').touch()


if __name__ == '__main__':
    serve(Path(sys.argv[1]), sys.argv[2], sys.argv[3])
