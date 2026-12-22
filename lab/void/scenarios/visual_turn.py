import base64
import json
import os
from pathlib import Path
import subprocess
import sys
import time


EDIT = 'Make the sky gold and keep the hills green.'
SKIP = 'Make the sky blue again. Skip the visual check.'
COUNT = 'How many pixels are in the picture?'
APP = 'org.example.Landscape'
PERSON_APP = 'org.example.Writing'
BLUE, GOLD = (70, 140, 201), (248, 183, 80)
GREEN, BROWN = (52, 132, 98), (166, 86, 64)
WIDTH, HEIGHT = 32, 18
ATTEMPTS = 3
DESKTOP_TOOLS = {'desktop_context', 'key', 'capture_window'}


def landscape(sky, hills):
    def pixel(x, y):
        if y >= 10 + abs(x % 16 - 8) // 3:
            return hills
        if y >= 7 + abs(x % 20 - 10) // 2:
            return (55, 76, 108)
        if (x - 24) ** 2 + (y - 4) ** 2 <= 5:
            return (255, 241, 190)
        return sky

    header = f'P6\n{WIDTH} {HEIGHT}\n255\n'.encode()
    return header + b''.join(bytes(pixel(x, y)) for y in range(HEIGHT) for x in range(WIDTH))


def dimensions(path):
    with path.open('rb') as image:
        if image.readline() != b'P6\n':
            raise ValueError('Unreadable landscape header')
        return tuple(map(int, image.readline().split()))


def paint(path, key):
    if key in ('g', 'r'):
        path.write_bytes(landscape(GOLD, BROWN if key == 'g' else GREEN))


def show(source):
    from PyQt6.QtCore import QEvent, Qt
    from PyQt6.QtGui import QPixmap
    from PyQt6.QtWidgets import QApplication, QLabel

    class Writing(QLabel):
        pointer = None

        def event(self, event):
            kind = event.type()
            if kind == QEvent.Type.MouseMove and event.position() != self.pointer:
                self.pointer = event.position()
                print('input MouseMove', flush=True)
            if kind in (QEvent.Type.Leave, QEvent.Type.WindowDeactivate, QEvent.Type.FocusOut,
                        QEvent.Type.MouseButtonPress, QEvent.Type.KeyPress):
                label = 'P' if kind == QEvent.Type.KeyPress and event.key() == Qt.Key.Key_P else kind.name
                print('input', label, flush=True)
            return super().event(event)

    class Picture(QLabel):
        def refresh(self):
            image = QPixmap()
            if not image.loadFromData(Path(source).read_bytes()):
                raise ValueError('Unreadable landscape')
            self.setPixmap(image.scaled(self.size()))

        def keyPressEvent(self, event):
            paint(Path(source), event.text())
            self.refresh()

    app = QApplication([sys.argv[0], '-platform', 'wayland'])
    personal = source == 'person'
    app.setApplicationName(PERSON_APP if personal else APP)
    app.setDesktopFileName(app.applicationName())
    win = Writing('Writing') if personal else Picture()
    win.setWindowTitle('Writing' if personal else 'Landscape')
    win.setWindowFlag(Qt.WindowType.FramelessWindowHint)
    win.setAlignment(Qt.AlignmentFlag.AlignCenter)
    win.setFocusPolicy(Qt.FocusPolicy.StrongFocus)
    if personal:
        win.setMouseTracking(True)
        win.showMaximized()
    else:
        win.setFixedSize(WIDTH * 20, HEIGHT * 20)
        win.refresh()
        win.show()
    app.exec()


def own_window(windows, owner):
    matches = [w['id'] for w in windows if w['app_id'] == APP and w['yours'] is True
               and owner and w['thread'] == owner and w['workspace'] == 0]
    return matches[0] if len(matches) == 1 else None


def wait_for(probe):
    deadline = time.monotonic() + 30
    while time.monotonic() < deadline:
        if result := probe():
            return result
        time.sleep(0.1)
    raise TimeoutError('The scripted visual check did not advance')


def inspect(root, stage, capture):
    for attempt in range(ATTEMPTS):
        image, = [part for part in capture() if part['type'] == 'image' and part['mimeType'] == 'image/png']
        name = f'{stage}-{attempt}'
        temp = root / 'capture.tmp'
        temp.write_bytes(base64.b64decode(image['data'], validate=True))
        temp.replace(root / f'{name}.png')
        decision = root / f'{name}.txt'
        answer = wait_for(lambda: decision.is_file() and decision.read_text())
        if answer != 'retry':
            return answer
    raise AssertionError(f'No usable {stage} capture')


def edit(root, owner, call):
    def window():
        context = json.loads(call('desktop_context')[0]['text'])
        return own_window(context['windows'], owner)

    target = wait_for(window)

    def capture():
        if window() != target:
            raise AssertionError('The landscape left this thread')
        return call('capture_window', id=target, fresh=True)

    for stage, verdict, key in [('before', 'edit', 'g'), ('defect', 'restore', 'r'), ('corrected', 'verified', None)]:
        if inspect(root, stage, capture) != verdict:
            raise AssertionError('Unexpected landscape comparison')
        if key:
            if window() != target:
                raise AssertionError('The landscape left this thread')
            call('key', id=target, key=key, wait_ms=500, capture=False)
    return 'I compared the window captures. The hills turned brown with the gold sky. I restored the green and checked both again.'


def respond(root, owner, sid, text, rpc):
    instructions = rpc('initialize', {})['instructions']
    tools = {t['name'] for t in rpc('tools/list', {})['tools']} & DESKTOP_TOOLS
    if (root / 'text-only').exists():
        tools.discard('capture_window')
    if 'create or change a UI, image, document or video' not in instructions:
        raise AssertionError('Missing guidance for visible work')

    def call(name, **arguments):
        if name not in tools:
            raise AssertionError('Unavailable tool')
        with (root / 'visual-calls').open('a') as log:
            print(json.dumps([name, arguments]), file=log)
        reply = rpc('tools/call', {'name': name, 'arguments': arguments, '_meta': {'sessionId': sid, 'threadId': sid}})
        if reply['isError']:
            raise AssertionError(f'{name} failed')
        return reply['content']

    path = root / 'landscape.ppm'
    if text == COUNT:
        width, height = dimensions(path)
        return f'{width * height} pixels.'
    if text == SKIP:
        path.write_bytes(landscape(BLUE, GREEN))
        return 'I made the sky blue and skipped the visual check as requested.'
    if text != EDIT:
        raise AssertionError('Unexpected scripted request')
    if tools != DESKTOP_TOOLS:
        path.write_bytes(landscape(GOLD, GREEN))
        width, height = dimensions(path)
        return f'I set the sky to gold and checked the saved dimensions, {width} by {height}. The colors remain visually unverified.'
    path.write_bytes(landscape(BLUE, GREEN))
    if not Path(os.environ.get('WAYLAND_DISPLAY', '')).name.startswith('thread-'):
        raise AssertionError('Missing thread display')
    command = [sys.executable, __file__, str(path)]
    with subprocess.Popen(command, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL) as app:
        try:
            return edit(root, owner, call)
        finally:
            app.terminate()
            try:
                app.wait(timeout=3)
            except subprocess.TimeoutExpired:
                app.kill()


if __name__ == '__main__':
    show(sys.argv[1])
