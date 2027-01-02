#!/usr/bin/env python3
"""Measure input to a visible matching reply in an isolated GPUI drawer and local Lever."""
import argparse
from contextlib import closing, contextmanager
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile
import time

import guest
from interaction_report import distribution
import quiet
from scenarios import project_search, project_timing


def binary(package, args, release):
    command = ['cargo', *args, '--locked', '-p', package, '--message-format=json-render-diagnostics']
    if release:
        command.append('--release')
    output = subprocess.check_output(guest.capacity.command('build', *command), text=True)
    return next(item['executable'] for line in output.splitlines() if (item := json.loads(line)).get('executable')
                and item['target']['name'] == package)


@contextmanager
def service(lever, root, env):
    surface = env['CROWBAR_LEVER_SOCKET']
    uid = str(os.getuid())
    cmd = [lever, '--state', root / 'state', '--surface-socket', surface, '--shell-uid', uid,
           '--person-socket', root / 'person/person', '--person-uid', uid, '--settings', root / 'settings.json']

    def request(payload):
        client = [sys.executable, '-c', guest.FRAMED_CLIENT, surface, json.dumps(payload), '5', '1']
        return json.loads(subprocess.check_output(client, env=env))

    with subprocess.Popen(cmd, env=env) as child:
        try:
            deadline = time.monotonic() + 10
            log = root / 'state/lever.log'
            while child.poll() is None and time.monotonic() < deadline:
                if log.exists():
                    text = log.read_text().partition(f'start: process {child.pid},')[2]
                    if f'listening: {surface},' in text:
                        break
                time.sleep(.02)
            else:
                raise RuntimeError('Lever did not open the fixture')
            status = request({'op': 'status'})
            if status.get('settings_error'):
                raise RuntimeError(f"Lever refused its settings: {status['settings_error']}")
            if status['reply'] != 'status' or status['harness_started']:
                raise RuntimeError('expected an idle Lever')
            yield request
        finally:
            child.terminate()
            child.wait(timeout=10)
    if ' harness: started ' in log.read_text():
        raise AssertionError('search started a harness')


def measure(lever, shell, size, root, wait_quiet=0):
    surface = root / 'surface/search-fixture'
    surface.parent.mkdir()
    (root / 'run').mkdir(mode=0o700)
    (root / 'settings.json').write_text('{"version":8,"instances":[]}')
    env = {'HOME': str(root), 'XDG_RUNTIME_DIR': str(root / 'run'), 'XDG_CONFIG_HOME': str(root / 'config'),
           'XDG_DATA_HOME': str(root / 'data'), 'XDG_CACHE_HOME': str(root / 'cache'),
           'XDG_STATE_HOME': str(root / 'user-state'), 'PATH': os.defpath,
           'CROWBAR_LEVER_SOCKET': str(surface), 'CROWBAR_BIN': ''}
    with service(lever, root, env):
        database = subprocess.check_output([sys.executable, '-c', guest.OPEN_LEVER_STORE, root / 'state'],
                                           env=env, text=True).removesuffix('\n')
    history = size == 'history'
    folders, rows = project_timing.fixture('large' if history else size, root)
    script = project_search.seed_script(database, folders, rows, history=history)
    subprocess.run([sys.executable, '-c', script], env=env, check=True)
    with closing(sqlite3.connect(database)) as db:
        text_bytes = db.execute("""SELECT sum(length(CAST(message AS BLOB)) + length(CAST(answer AS BLOB)))
                                   FROM turns""").fetchone()[0]
    with service(lever, root, env) as request:
        projects = project_timing.register_projects(request, folders)
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            threads = request({'op': 'list'})['threads']
            if all(t.get('project') for t in threads):
                break
        project_search.verify(threads, rows, projects, history=history)
        quiet.wait_until_quiet(wait_quiet)
        with quiet.Watch() as watch:
            result = subprocess.check_output([shell, '--ignored', '--nocapture',
                                              'projects::search::timing::input_to_visible_passage'],
                                             env=env, text=True, timeout=90)
        data = json.loads(next(line.removeprefix('SEARCH_SAMPLES ') for line in result.splitlines()
                               if line.startswith('SEARCH_SAMPLES ')))
    return dict(data, text_bytes=text_bytes, host_pressure=watch.summary())


def summarize(size, data):
    history = size == 'history'
    projects, threads = project_timing.SIZES['large' if history else size]
    turns = project_timing.LONG_TURNS + (threads - 1) * (project_search.HISTORY_TURNS if history else 1)
    if (data['projects'], data['threads'], data['turns']) != (projects, threads, turns) or data['text_bytes'] <= 0:
        raise ValueError('unexpected fixture size')
    metrics = {}
    for scope in ('global', 'scoped', 'no_match'):
        values = data[scope + '_us']
        if len(values) != 20 or any(type(v) is not int or v <= 0 for v in values):
            raise ValueError('expected 20 positive integer samples per scope')
        metrics[scope + '_ms'] = distribution(v / 1000 for v in values)
    return metrics


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--release', action='store_true', help='build optimized binaries')
    parser.add_argument('--output', type=Path, help='also save the raw microsecond samples')
    quiet.add_argument(parser)
    args = parser.parse_args()
    lever = binary('crowbar-lever', ['build', '--bin', 'crowbar-lever'], args.release)
    shell = binary('crowbaros-shell', ['test', '--no-run', '--all-features'], args.release)
    report = {'revision': subprocess.check_output(['git', 'rev-parse', 'HEAD'], text=True).strip(),
              'dirty': bool(subprocess.check_output(['git', 'status', '--porcelain'])),
              'profile': 'release' if args.release else 'debug', 'target': 'GPUI'}
    for size in ('small', 'large', 'history'):
        with tempfile.TemporaryDirectory() as directory:
            data = measure(lever, shell, size, Path(directory), args.wait_quiet)
        report[size] = dict(data, metrics=summarize(size, data))
        print(size, report[size]['metrics'])
        print(f"Host pressure: {quiet.describe(data['host_pressure'])}")
    if args.output:
        args.output.write_text(json.dumps(report, indent=2) + '\n')


if __name__ == '__main__':
    main()
