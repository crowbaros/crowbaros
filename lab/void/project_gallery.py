#!/usr/bin/env python3

import argparse
from contextlib import contextmanager
from itertools import pairwise
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import time

from desktop_session import canvas_fraction, frames_differ
import guest


LAYOUTS = (('drawer', 360, 'default'), ('drawer', 760, 'large'), ('window', 1024, 'large'))
THEMES = ('dark', 'light')
TOOLS = ('sway', 'swaymsg', 'wtype', 'grim')
SWAY = """swaybg_command -
xwayland disable
output * mode 1280x960
default_border none
for_window [app_id="com.crowbaros.Agent"] floating enable, resize set width 1024 px height 760 px, move position center
seat * hide_cursor 300
"""


def build():
    command = ['cargo', 'build', '--locked', '-p', 'crowbaros-shell', '--features', 'gallery',
               '--message-format=json-render-diagnostics']
    result = subprocess.run(guest.capacity.command('build', *command), check=True, stdout=subprocess.PIPE, text=True)
    for row in result.stdout.splitlines():
        item = json.loads(row)
        if item.get('executable') and item['target']['name'] == 'crowbaros-shell':
            return item['executable']
    raise RuntimeError('Cargo did not report the shell binary')


@contextmanager
def process(args, env, log):
    with subprocess.Popen(args, env=env, stdout=log, stderr=subprocess.STDOUT) as child:
        try:
            yield child
        finally:
            child.terminate()
            try:
                child.wait(timeout=4)
            except subprocess.TimeoutExpired:
                child.kill()


def wait_for(child, label, probe):
    until = time.monotonic() + 10
    while time.monotonic() < until:
        if child.poll() is not None:
            raise RuntimeError(f'{child.args[0]} exited before {label}')
        result = probe()
        if result:
            return result
        time.sleep(0.1)
    raise TimeoutError(label)


@contextmanager
def display(log):
    with tempfile.TemporaryDirectory(prefix='drawer-') as tmp:
        root = Path(tmp)
        config = root / 'sway.conf'
        config.write_text(SWAY)
        env = dict(PATH=os.environ['PATH'], HOME=tmp, LC_ALL='C.UTF-8', XDG_RUNTIME_DIR=tmp,
                   DBUS_SESSION_BUS_ADDRESS='unix:path=' + tmp + '/no-bus',
                   WLR_RENDERER='pixman', WLR_BACKENDS='headless', WLR_HEADLESS_OUTPUTS='1',
                   WLR_LIBINPUT_NO_DEVICES='1', LIBGL_ALWAYS_SOFTWARE='1')
        with process(['sway', '-c', str(config)], env, log) as sway:
            def socket(pattern):
                return wait_for(sway, pattern, lambda: next((f for f in root.glob(pattern) if f.is_socket()), None))

            env['WAYLAND_DISPLAY'] = socket('wayland-*').name
            env['SWAYSOCK'] = str(socket('sway-ipc*'))
            yield env


def older_threads_visible(before, after, width):
    edge = width if width == 360 else 288
    controls = slice((edge - 25) * 3, (edge - 14) * 3)
    titles = slice(40 * 3, (edge - 80) * 3)

    def has_ink(line):
        return max(line) - min(line) >= 48

    def centers(rows):
        marks = []
        for y, row in enumerate(rows):
            if not has_ink(row[controls]):
                continue
            if not marks or marks[-1][-1] + 1 != y:
                marks.append([])
            marks[-1].append(y)
        return [band[len(band) // 2] for band in marks if 3 <= len(band) <= 12]

    old, new = centers(before), centers(after)
    if len(new) != len(old) + 3:
        return False
    scroll = old[-1] - new[-4] if old else 0
    if scroll < 0 or any(a - b not in (0, scroll) for a, b in zip(old, new[:-3], strict=True)):
        return False
    spacing = {b - a for a, b in pairwise(new[-4:])}
    if spacing not in ({30}, {46}):
        return False
    for center in new[-3:]:
        if center < 9 or center + 9 > len(after):
            return False
        label = [r[titles] for r in after[center - 9:center + 9]]
        reference = center + scroll if center + scroll + 9 <= len(before) else center
        previous = [r[titles] for r in before[reference - 9:reference + 9]]
        if sum(map(has_ink, label)) < 5 or not frames_differ(previous, label):
            return False
    return True


def changed_frame(ppm, width, height, theme, previous, *, channels=8000, older=False, team_menu=False):
    stride = width * 3
    header = f'P6\n{width} {height}\n255\n'.encode()
    if not ppm.startswith(header) or len(ppm) != len(header) + stride * height:
        raise ValueError('Expected a complete RGB image from grim')
    rows = [ppm[i:i + stride] for i in range(len(header), len(ppm), stride)]
    if previous is None:
        if team_menu:
            band = height // 10
            header, composer = rows[:band], rows[-band:]
            return rows if canvas_fraction(header, theme) > 0.2 and frames_differ(header, composer) else None
        return rows if canvas_fraction(rows, theme) > 0.2 else None
    if older:
        return rows if older_threads_visible(previous, rows, width) else None
    return rows if frames_differ(previous, rows, channels=channels) else None


@contextmanager
def gallery_scene(scene, binary, theme, place, width, text, env, log, directory, start, *, drawer_height=960):
    window = place == 'window'
    left, top, height = (128, 100, 760) if window else (1280 - width, 0, drawer_height)
    area = f'{left},{top} {width}x{height}'
    grab = ['grim', '-g', area]
    command = [binary, '--drawer-gallery', scene, '--theme', theme, '--width', str(width),
               '--place', place, '--text', text]

    def run(*args):
        return subprocess.run(args, env=env, check=True, stdout=subprocess.PIPE, stderr=log, timeout=8).stdout

    resize = not window and drawer_height != 960
    if resize:
        run('swaymsg', 'output', '*', 'mode', f'1280x{drawer_height}')
    with process(command, env, log) as gallery:
        previous = None

        def capture(number, name, *, channels=8000):
            nonlocal previous
            candidate = None

            def settled():
                nonlocal candidate
                pixels = changed_frame(run(*grab, '-t', 'ppm', '-'), width, height, theme, previous,
                                       channels=channels, older=name == 'older', team_menu=scene == 'team-manage')
                ready = pixels is not None and candidate == pixels
                candidate = pixels
                return pixels if ready else None

            previous = wait_for(gallery, f'{theme} {width} {name}', settled)
            if number is None:
                return
            path = directory / f'{start + number:02}-{theme}-{place}-{width}-{name}.png'
            run(*grab, str(path))
            print(path.name, flush=True)

        yield run, capture, left, top
    if resize:
        run('swaymsg', 'output', '*', 'mode', '1280x960')


def exercise(*args):
    with gallery_scene('project-list', *args) as (run, capture, left, top):
        capture(0, 'folded')
        run('swaymsg', 'seat', 'seat0', 'cursor', 'set', str(left + 62), str(top + 72))
        run('swaymsg', 'seat', 'seat0', 'cursor', 'press', 'button1')
        run('swaymsg', 'seat', 'seat0', 'cursor', 'release', 'button1')
        run('wtype', '-s', '200', '-M', 'ctrl', '-s', '80', '-k', 'l', '-m', 'ctrl', '-s', '250', '-k', 'Right')
        capture(1, 'expanded')
        run('wtype', '-s', '200', *(['-k', 'Down', '-s', '80'] * 6), '-k', 'Right')
        capture(2, 'details')
        run('wtype', '-s', '200', '-M', 'ctrl', '-M', 'shift', '-s', '80', '-k', 'l', '-m', 'shift', '-m', 'ctrl')
        capture(3, 'chooser')
        run('wtype', '-s', '200', '-k', 'Escape', '-s', '200', '-M', 'ctrl', '-s', '80', '-k', 'l', '-m', 'ctrl',
            '-s', '250', *(['-k', 'Down', '-s', '80'] * 4), '-k', 'Return', '-s', '200', '.')
        capture(4, 'draft')
        run('wtype', '-s', '200', '-M', 'ctrl', '-k', 'l', '-m', 'ctrl', '-s', '250',
            '-M', 'shift', '-k', 'F10', '-m', 'shift')
        capture(5, 'project-menu')
        run('wtype', '-s', '200', *(['-k', 'Down', '-s', '80'] * 5), '-k', 'Right')
        capture(6, 'icons')
        run('wtype', '-s', '200', '-k', 'Escape', '-s', '120', '-k', 'Escape', '-s', '120',
            '-k', 'Menu', '-s', '100', '-k', 'Return')
        capture(7, 'focused')
        run('wtype', '-s', '200', '-k', 'End')
        capture(None, 'show-more', channels=300)
        run('wtype', '-s', '200', '-k', 'Return')
        capture(8, 'older')
        run('wtype', '-s', '200', '-k', 'Home', '-s', '120', '-k', 'F2', '-s', '150',
            '-d', '45', 'Second edition', '-s', '300')
        capture(9, 'rename', channels=3500)


def generated_images(*args):
    with gallery_scene('generated-image', *args) as (run, capture, _, _):
        capture(0, 'inline')
        run('wtype', '-M', 'shift', *(['-s', '100', '-k', 'Tab'] * 3), '-m', 'shift')
        capture(1, 'files', channels=300)
        run('wtype', '-M', 'shift', '-s', '80', '-k', 'Tab', '-m', 'shift')
        capture(2, 'viewer', channels=300)
    with gallery_scene('generated-image-missing', *args) as (_, capture, _, _):
        capture(3, 'missing')


def viewed_images(*args):
    def back(run, times, *then):
        run('wtype', '-M', 'shift', *(['-s', '80', '-k', 'Tab'] * times), '-m', 'shift', *then)

    with gallery_scene('viewed-image', *args) as (run, capture, _, _):
        capture(0, 'one')
        back(run, 3)
        capture(1, 'thumbnail', channels=300)
        run('wtype', '-s', '100', '-k', 'Return', '-s', '800')
        capture(2, 'full-size')
        run('wtype', '-s', '100', '-k', 'Tab')
        capture(3, 'viewer', channels=100)
        run('wtype', '-s', '100', '-k', 'Return')
        capture(4, 'changed', channels=300)
    with gallery_scene('viewed-images', *args) as (run, capture, _, _):
        capture(5, 'many')
        back(run, 3, '-s', '100', '-k', 'Return', '-s', '800')
        capture(6, 'last')
        run('wtype', *(['-s', '80', '-k', 'Left'] * 13), '-s', '800')
        capture(7, 'third')
        run('wtype', '-s', '100', '-k', 'Escape')
        capture(8, 'back')
        back(run, 16, '-s', '100', '-k', 'Return')
        capture(9, 'unfolded')
    with gallery_scene('viewed-image-removed', *args) as (run, capture, _, _):
        capture(10, 'icon')
        back(run, 4, '-s', '100', '-k', 'Return')
        capture(11, 'removed')
        run('wtype', '-s', '100', '-k', 'Right')
        capture(12, 'unavailable', channels=300)
    with gallery_scene('viewed-images-subagent', *args) as (_, capture, _, _):
        capture(13, 'subagent')


def quoted_images(*args):
    dividers = {360: 0, 760: 1, 1024: 2}[args[3]]

    def reach_quote(run, capture, thumbnail, stop):
        capture(None, 'thread')
        run('wtype', '-M', 'shift', *(['-s', '80', '-k', 'Tab'] * thumbnail), '-m', 'shift',
            '-s', '100', '-k', 'Return', '-s', '800', *(['-s', '80', '-k', 'Tab'] * stop))

    with gallery_scene('viewed-images', *args) as (run, capture, _, _):
        reach_quote(run, capture, 3, 2)
        capture(0, 'quote')
        run('wtype', '-s', '100', '-k', 'Return')
        capture(1, 'staged')
    with gallery_scene('viewed-image-full', *args) as (run, capture, _, _):
        reach_quote(run, capture, 5, 2)
        capture(None, 'loaded')
        run('wtype', '-s', '800', '-k', 'Return')
        capture(2, 'limit', channels=300)
        run('wtype', '-s', '100', '-k', 'Escape')
        capture(3, 'unchanged')
    with gallery_scene('viewed-image-removed', *args) as (run, capture, _, _):
        reach_quote(run, capture, 4, 3)
        capture(4, 'removed')
    with gallery_scene('viewed-images-subagent', *args) as (run, capture, _, _):
        reach_quote(run, capture, dividers + 1, 3)
        capture(5, 'pane')
        run('wtype', '-s', '100', '-k', 'Return')
        capture(6, 'pane-staged')


def videos(*args):
    def back(run, times):
        run('wtype', '-M', 'shift', *(['-s', '80', '-k', 'Tab'] * times), '-m', 'shift')

    with gallery_scene('video', *args) as (run, capture, _, _):
        capture(0, 'still')
        back(run, 3)
        capture(1, 'still-focus', channels=300)
    with gallery_scene('video-no-still', *args) as (run, capture, _, _):
        capture(2, 'no-still')
        back(run, 4)
        capture(3, 'no-still-focus', channels=300)
    with gallery_scene('video-long-name', *args) as (_, capture, _, _):
        capture(4, 'long-name')
    with gallery_scene('video-failed', *args) as (_, capture, _, _):
        capture(5, 'failed')


def paired_tasks(*args):
    with gallery_scene('delegates-paired', *args) as (run, capture, _, _):
        capture(0, 'partial')
        run('wtype', '-s', '160', 'Check the second attempt')
        capture(1, 'parent-draft', channels=300)
        run('wtype', '-s', '160', '-M', 'shift', '-k', 'Tab', '-m', 'shift')
        capture(2, 'focus', channels=300)
    with gallery_scene('delegates-paired-stop', *args) as (_, capture, _, _):
        capture(3, 'stop-requested')
    with gallery_scene('delegate-paired-child', *args) as (_, capture, _, _):
        capture(4, 'destination')
    with gallery_scene('delegate-paired-ask', *args) as (_, capture, _, _):
        capture(5, 'handoff')
    with gallery_scene('delegate-paired-decision', *args) as (_, capture, _, _):
        capture(6, 'decision')


def teams(*args):
    with gallery_scene('role-picker', *args) as (run, capture, _, _):
        capture(0, 'role-and-file')
        run('wtype', '-s', '160', '-k', 'Return')
        capture(1, 'role-targets')
        run('wtype', '-s', '160', '-k', 'Down', '-s', '100', '-k', 'Return')
        capture(2, 'role-selected')
    with gallery_scene('team-picker', *args) as (run, capture, _, _):
        capture(3, 'team')
        run('wtype', '-s', '160', '-k', 'Return')
        capture(4, 'first-member')
        run('wtype', '-s', '160', '-k', 'Return')
        capture(5, 'second-member', channels=300)
        run('wtype', '-s', '160', '-k', 'Escape')
        capture(6, 'back-to-first', channels=300)
        run('wtype', '-s', '160', '-k', 'Return', '-s', '160', '-k', 'Down', '-s', '100', '-k', 'Return')
        capture(7, 'team-selected')
        run('wtype', '-s', '160', 'before merging')
        capture(8, 'draft', channels=300)
    with gallery_scene('team-manage', *args) as (run, capture, _, _):
        capture(9, 'current-team')
        run('wtype', '-s', '160', '-k', 'Down', '-s', '100', '-k', 'Return')
        capture(10, 'change-reviewer')
        run('wtype', '-s', '160', '-k', 'Escape')
        capture(11, 'back-to-team')
        run('wtype', '-s', '160', '-k', 'Down', '-s', '100', '-k', 'Return')
        capture(12, 'removed')
    with gallery_scene('team-return', *args) as (run, capture, _, _):
        capture(13, 'return-choice')
        run('wtype', '-s', '160', '-k', 'Return')
        capture(14, 'return-selected')


def system_copies(*args):
    for number, step in enumerate(('placement', 'selection', 'recovery', 'kept', 'child')):
        with gallery_scene(f'delegate-system-{step}', *args) as (_, capture, _, _):
            capture(number, step)


def open_delegate(*args):
    with gallery_scene('delegate-editing', *args) as (_, capture, _, _):
        capture(0, 'first-editor')
    with gallery_scene('delegate-test-editing', *args) as (_, capture, _, _):
        capture(1, 'second-editor')
    with gallery_scene('delegate-child', *args) as (_, capture, _, _):
        capture(2, 'files-only')
    with gallery_scene('delegate-mode', *args) as (run, capture, _, _):
        capture(3, 'finished')
        run('wtype', '-s', '160', '-k', 'Tab')
        capture(4, 'mode-focus', channels=300)
        run('wtype', '-s', '160', '-k', 'Return')
        capture(5, 'modes', channels=1800)
        run('wtype', '-M', 'shift', '-s', '100', '-k', 'Tab', '-m', 'shift')
        capture(6, 'stricter-focus', channels=300)
        run('wtype', '-s', '160', '-k', 'Return', '-s', '160', 'Check the count again')
        capture(7, 'draft', channels=1800)
    with gallery_scene('delegate-mode-refused', *args) as (_, capture, _, _):
        capture(8, 'refused')
    with gallery_scene('delegate-mode-independent', *args) as (run, capture, _, _):
        capture(None, 'independent')
        run('wtype', '-s', '160', '-k', 'Tab', '-s', '160', '-k', 'Return')
        capture(9, 'independent-modes', channels=1800)
    with gallery_scene('delegate-question-editing', *args) as (_, capture, _, _):
        capture(10, 'question')
    with gallery_scene('delegate-approval-editing', *args, drawer_height=700) as (_, capture, _, _):
        capture(11, 'approval')


def subagent_controls(*args):
    dividers = 2 if args[3] == 1024 else 0

    def previous(run, stops):
        run('wtype', '-M', 'shift', *(['-s', '100', '-k', 'Tab'] * stops), '-m', 'shift')

    with gallery_scene('subagent-workflow', *args) as (run, capture, _, _):
        capture(0, 'workflow')
        previous(run, 2)
        capture(1, 'reader-focus', channels=300)
        run('wtype', '-s', '160', '-k', 'Return')
        capture(2, 'reader')
        previous(run, dividers + 1)
        capture(3, 'stop-focus', channels=300)
        run('wtype', '-s', '160', '-k', 'Return')
        capture(4, 'stopped', channels=300)
        run('wtype', '-s', '160', '-k', 'Escape')
        capture(5, 'sibling')
    with gallery_scene('subagent-message', *args) as (run, capture, _, _):
        capture(6, 'message')
        previous(run, dividers + 2)
        capture(7, 'message-focus', channels=300)
        run('wtype', '-s', '160', 'Check the maps too.')
        capture(8, 'draft', channels=300)
        run('wtype', '-s', '160', '-k', 'Return')
        capture(9, 'sent', channels=300)
    with gallery_scene('subagent-read-only', *args) as (_, capture, _, _):
        capture(10, 'read-only')
    with gallery_scene('subagent-waiting', *args) as (_, capture, _, _):
        capture(11, 'waiting')


def delegates(*args):
    with gallery_scene('delegates-failed', *args) as (run, capture, _, _):
        capture(0, 'failed')
        run('wtype', '-M', 'shift', *(['-s', '100', '-k', 'Tab'] * 2), '-m', 'shift')
        capture(1, 'task-focus', channels=300)
        run('wtype', '-s', '160', '-k', 'Return')
        capture(2, 'failed-child')
        run('wtype', '-s', '160', '-k', 'Escape')
        capture(3, 'back')
        run('wtype', *(['-s', '100', '-k', 'Tab'] * 2), '-s', '160', 'Check this first')
        capture(4, 'parent-draft', channels=300)
    with gallery_scene('delegate-proof', *args) as (_, capture, _, _):
        capture(5, 'details')
    with gallery_scene('delegate-picker', *args) as (run, capture, _, _):
        capture(6, 'picker')
        run('wtype', '-s', '160', '-k', 'Down')
        capture(7, 'parent-access', channels=300)
        run('wtype', '-s', '160', '-k', 'Down')
        capture(8, 'less-access', channels=300)
        run('wtype', '-s', '160', '-k', 'Up', '-s', '100', '-k', 'Return')
        capture(9, 'selected')
        run('wtype', '-s', '160', 'before merging')
        capture(10, 'draft', channels=300)
    with gallery_scene('delegate-empty', *args) as (_, capture, _, _):
        capture(11, 'empty')
    with gallery_scene('delegates-interrupted', *args) as (_, capture, _, _):
        capture(12, 'interrupted')
    with gallery_scene('delegates-retrying', *args) as (_, capture, _, _):
        capture(13, 'retrying')
    with gallery_scene('delegates-retry-spent', *args) as (_, capture, _, _):
        capture(14, 'retry-spent')
    with gallery_scene('delegate-child-retrying', *args) as (_, capture, _, _):
        capture(15, 'child-retrying')
    with gallery_scene('delegates-nested', *args) as (_, capture, _, _):
        capture(16, 'nested')
    with gallery_scene('delegate-grandchild', *args) as (_, capture, _, _):
        capture(17, 'grandchild')
    with gallery_scene('delegates-project-queue', *args) as (_, capture, _, _):
        capture(18, 'project-queue')


def main(argv=None):
    parser = argparse.ArgumentParser()
    group = parser.add_mutually_exclusive_group()
    group.add_argument('--check-tools', action='store_true',
                       help='Check the host tools on PATH and exit without building or starting a display')
    group.add_argument('--teams', action='store_true',
                       help='Choose a saved role, team or returning teammate and edit the current team')
    group.add_argument('--subagent-controls', action='store_true',
                       help='Follow a workflow, stop one reader and write to a subagent with the keyboard')
    group.add_argument('--delegates', action='store_true',
                       help='Check what delegates did, their access, keyboard focus and evidence')
    group.add_argument('--system-copies', action='store_true',
                       help='Check delegated system copy placement, selection, recovery, retention and ownership')
    group.add_argument('--open-delegate', action='store_true',
                       help='Check overlapping edits, Stop and keyboard mode choices inside a delegate')
    group.add_argument('--paired-tasks', action='store_true',
                       help='Check paired assignments, partial results, Stop and the destination thread')
    group.add_argument('--generated-images', action='store_true', help='Check inline image cards and keyboard focus')
    group.add_argument('--viewed-images', action='store_true',
                       help='Check the pictures the Agent looked at, their full-size view and keyboard focus')
    group.add_argument('--quoted-images', action='store_true',
                       help='Check Quote in the full-size view, its limit and the reasons it is off')
    group.add_argument('--videos', action='store_true',
                       help='Check the videos a reply embeds, with and without a still, and keyboard focus')
    options = parser.parse_args(argv)
    missing = [tool for tool in TOOLS if not shutil.which(tool)]
    if missing:
        raise SystemExit(f"Missing on PATH: {', '.join(missing)}\n"
                         "On CrowbarOS run\n  base/crowbar_dev.py setup gallery\n"
                         "On Arch or Omarchy run\n  sudo pacman -S --needed sway wtype grim")
    if options.check_tools:
        print(f"Found on PATH: {', '.join(TOOLS)}")
        return

    layouts = LAYOUTS
    if options.teams:
        prefix, check, steps = 'teams', teams, 15
        layouts = (LAYOUTS[0], ('drawer', 360, 'large'))
    elif options.subagent_controls:
        prefix, check, steps = 'subagent-controls', subagent_controls, 12
        layouts = (LAYOUTS[0], ('drawer', 360, 'large'), LAYOUTS[-1])
    elif options.delegates:
        prefix, check, steps = 'delegates', delegates, 19
        layouts = (LAYOUTS[0], ('drawer', 360, 'large'), *LAYOUTS[1:])
    elif options.system_copies:
        prefix, check, steps = 'system-copies', system_copies, 5
        layouts = (LAYOUTS[0], ('drawer', 360, 'large'), LAYOUTS[1])
    elif options.open_delegate:
        prefix, check, steps = 'open-delegate', open_delegate, 12
        layouts = (LAYOUTS[0], ('drawer', 360, 'large'), *LAYOUTS[1:])
    elif options.paired_tasks:
        prefix, check, steps = 'paired-tasks', paired_tasks, 7
        layouts = (LAYOUTS[0], ('drawer', 360, 'large'), *LAYOUTS[1:])
    elif options.generated_images:
        prefix, check, steps = 'generated-images', generated_images, 4
    elif options.viewed_images:
        prefix, check, steps = 'viewed-images', viewed_images, 14
    elif options.quoted_images:
        prefix, check, steps = 'quoted-images', quoted_images, 7
    elif options.videos:
        prefix, check, steps = 'videos', videos, 6
    else:
        prefix, check, steps = 'project', exercise, 10

    binary = build()
    directory = Path('.lab') / time.strftime(f'{prefix}-gallery-%Y%m%d-%H%M%S')
    directory.mkdir(parents=True)
    print(directory.resolve(), flush=True)
    with (directory / 'gallery.log').open('w') as log, display(log) as env:
        start = 1
        for theme in THEMES:
            for place, width, text in layouts:
                check(binary, theme, place, width, text, env, log, directory, start)
                start += steps


if __name__ == '__main__':
    main()
