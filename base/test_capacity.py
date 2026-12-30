import contextlib
from dataclasses import replace
import io
import itertools
import json
import os
from pathlib import Path
import random
import select
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from unittest import mock

import capacity
from capacity import GIB, GUEST_MEMORY, Limits, decide
import owned

SCRIPT = Path(capacity.__file__)
ROOMY = Limits(8, 200 * GIB, 0.0)


def active(kind='build', jobs=8, memory=0, used=0, place='/other'):
    return {'kind': kind, 'jobs': jobs, 'memory': memory, 'used': used, 'place': place, 'name': 'other'}


class Decide(unittest.TestCase):
    def test_a_lone_build_uses_every_processor(self):
        self.assertEqual(decide('build', '/a', None, ROOMY, []).jobs, 8)

    def test_a_second_build_gets_a_share_and_a_third_waits(self):
        second = decide('build', '/a', None, ROOMY, [active()])
        self.assertEqual(second.jobs, 2)
        third = decide('build', '/a', None, ROOMY, [active(), active(jobs=2)])
        self.assertIsNone(third.jobs)
        self.assertIn('processors', third.reason)

    def test_an_explicit_job_count_is_never_changed(self):
        limited = Limits(4, 200 * GIB, 0.0)
        self.assertIsNone(decide('build', '/a', 4, limited, [active(jobs=4)]).jobs)
        self.assertEqual(decide('build', '/a', 64, Limits(8, 900 * GIB, 0.0), []).jobs, 64)
        self.assertIsNone(decide('build', '/a', 3, ROOMY, [active()]).jobs)
        tight = decide('build', '/a', 8, Limits(8, 4 * GIB, 0.0), [])
        self.assertEqual((tight.jobs, tight.outside), (None, True))

    def test_little_memory_lowers_the_jobs_of_a_lone_build(self):
        answer = decide('proof', '/a', None, Limits(8, 4 * GIB, 0.0), [])
        self.assertEqual(answer.jobs, 2)
        self.assertEqual(decide('build', '/a', None, Limits(12, 67 * GIB // 10, None), []).jobs, 6)

    def test_one_job_can_start_beside_a_build_when_a_quarter_would_not_fit(self):
        running = [active(jobs=1, memory=3 * GIB, used=GIB)]
        tight = Limits(12, 5 * GIB, None)
        self.assertEqual(decide('build', '/a', None, tight, running).jobs, 1)
        self.assertIsNone(decide('build', '/a', 2, tight, running).jobs)
        self.assertEqual(decide('build', '/a', 2, tight, running, memory=3 * GIB).jobs, 2)

    def test_a_running_guest_does_not_stop_a_build_from_using_fewer_jobs(self):
        guest = active('guest', 0, GUEST_MEMORY, GUEST_MEMORY)
        self.assertEqual(decide('proof', '/a', None, Limits(32, 10 * GIB, 0.0), [guest]).jobs, 6)

    def test_missing_readings_leave_only_processors_shared(self):
        self.assertEqual(decide('build', '/a', None, Limits(8, None, None), []).jobs, 8)
        self.assertEqual(decide('build', '/a', None, Limits(8, None, None), [active(jobs=9)]).jobs, 1)
        self.assertIsNone(decide('build', '/a', None, Limits(8, None, None), [active(jobs=10)]).jobs)

    def test_a_stalling_machine_starts_nothing_new(self):
        answer = decide('build', '/a', None, Limits(8, 200 * GIB, 40.0), [active(jobs=1)])
        self.assertIn('stalling', answer.reason)

    def test_a_guest_starts_beside_a_full_build_but_not_beside_its_own_checkouts_guest(self):
        self.assertEqual(decide('guest', '/a', None, ROOMY, [active(jobs=10)]).jobs, 0)
        self.assertEqual(decide('guest', '/a', None, ROOMY, [active('guest', 0, place='/b')]).jobs, 0)
        self.assertIsNone(decide('guest', '/a', None, ROOMY, [active('guest', 0, place='/a')]).jobs)

    def test_builds_stay_within_the_processors_and_memory_and_guests_use_the_remainder(self):
        choose = random.Random(1908)
        for _ in range(3000):
            host = choose.randint(1, 64)
            free = choose.randint(0, 200) * GIB
            running, promised = [], 0
            for _ in range(choose.randint(1, 12)):
                kind = choose.choice(('build', 'test', 'proof'))
                explicit = choose.choice((None, None, choose.randint(1, 80)))
                answer = decide(kind, '/a', explicit, Limits(host, free, None), running)
                if answer.jobs is None:
                    self.assertTrue(answer.reason)
                    self.assertEqual(answer.outside, not running)
                    continue
                self.assertEqual(answer.jobs, explicit or answer.jobs)
                self.assertGreaterEqual(answer.jobs, 1)
                running.append(active(kind, answer.jobs, answer.memory))
                promised += answer.memory
                if len(running) > 1:
                    self.assertLessEqual(sum(entry['jobs'] for entry in running),
                                         max(host, running[0]['jobs']) + capacity.share(host))
                self.assertLessEqual(promised, free)
            guest = decide('guest', '/a', None, Limits(host, free, None), running)
            self.assertEqual(guest.jobs == 0, free - promised >= GUEST_MEMORY)

    def test_a_build_starts_on_processors_the_running_ones_leave_idle(self):
        full = [active(jobs=8), active(jobs=2)]
        self.assertIsNone(decide('build', '/a', None, replace(ROOMY, cpus_idle=1.9), full).jobs)
        self.assertEqual(decide('build', '/a', None, replace(ROOMY, cpus_idle=5.9), full).jobs, 5)
        self.assertEqual(decide('build', '/a', None, replace(ROOMY, cpus_idle=6), [active(jobs=9)]).jobs, 6)
        self.assertIsNone(decide('build', '/a', 6, replace(ROOMY, cpus_idle=5.9), full).jobs)
        self.assertEqual(decide('build', '/a', 5, replace(ROOMY, cpus_idle=5.9), full).jobs, 5)

    def test_idle_processors_only_add_room_within_the_memory_and_the_most_jobs(self):
        choose = random.Random(2174)
        for _ in range(5000):
            cpus = choose.randint(1, 64)
            limits = Limits(cpus, choose.randint(0, 200) * GIB, choose.choice((None, 0.0, 20.0)))
            running = [active(jobs=choose.randint(1, 64), memory=choose.randint(0, 40) * GIB, used=choose.randint(0, 40) * GIB)
                       for _ in range(choose.randint(0, 6))]
            kind, explicit = choose.choice(('build', 'test', 'proof')), choose.choice((None, choose.randint(1, 80)))
            idle = choose.uniform(0, cpus)
            before = decide(kind, '/a', explicit, limits, running)
            after = decide(kind, '/a', explicit, replace(limits, cpus_idle=idle), running)
            self.assertGreaterEqual(after.jobs or 0, before.jobs or 0)
            if idle < capacity.share(cpus):
                self.assertEqual(after, before)
            if after != before and after.jobs is not None:
                self.assertLessEqual(after.jobs, idle)
                self.assertLessEqual(after.jobs + sum(entry['jobs'] for entry in running), capacity.MOST_JOBS * cpus)
                self.assertLessEqual(after.memory + sum(max(0, entry['memory'] - entry['used']) for entry in running),
                                     limits.memory_free)

    def test_automatic_jobs_are_the_largest_count_that_fits_beside_running_work(self):
        choose = random.Random(2035)
        for _ in range(2000):
            cpus = choose.randint(1, 64)
            free = choose.choice((None, choose.randrange(64 * GIB)))
            kind = choose.choice(('build', 'test', 'proof'))
            need = capacity.NEEDS[kind]
            running = [active(jobs=choose.randint(1, cpus), memory=choose.randrange(12 * GIB),
                              used=choose.randrange(12 * GIB)) for _ in range(choose.randrange(4))]
            if choose.choice((True, False)):
                running.append(active('guest', 0, GUEST_MEMORY, choose.randrange(6 * GIB)))
            jobs = sum(entry['jobs'] for entry in running)
            promised = sum(max(0, entry['memory'] - entry['used']) for entry in running)
            possible = [n for n in range(1, cpus + 1)
                        if n + jobs <= cpus + max(1, cpus // 4)
                        and (free is None or promised + need.fixed + n * need.each <= free)]
            answer = decide(kind, '/a', None, Limits(cpus, free, None), running)
            self.assertEqual(answer.jobs, max(possible, default=None))


class Readings(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.proc, self.cgroup = self.root / 'proc', self.root / 'cgroup'
        (self.proc / 'self').mkdir(parents=True)
        (self.proc / 'pressure').mkdir()
        self.leaf = self.cgroup / 'user/work'
        self.leaf.mkdir(parents=True)

    def read(self):
        return capacity.read_limits(self.proc, self.cgroup, affinity=16)

    def test_the_smallest_limit_of_the_machine_and_every_group_counts(self):
        (self.proc / 'meminfo').write_text(f'MemTotal: 1 kB\nMemAvailable: {50 << 20} kB\n')
        (self.proc / 'pressure/memory').write_text('some avg10=9.00 total=1\nfull avg10=2.50 avg60=0 total=1\n')
        (self.proc / 'self/cgroup').write_text('0::/user/work\n')
        (self.leaf / 'cpu.max').write_text('max 100000\n')
        (self.leaf.parent / 'cpu.max').write_text('450000 100000\n')
        (self.leaf / 'memory.max').write_text(f'{10 * GIB}\n')
        (self.leaf / 'memory.current').write_text(f'{6 * GIB}\n')
        (self.leaf / 'memory.stat').write_text(f'anon 1\ninactive_file {GIB}\n')
        self.assertEqual(self.read(), Limits(4, 5 * GIB, 2.5))

    def test_an_idle_lever_group_can_reclaim_its_active_file_cache(self):
        (self.proc / 'meminfo').write_text(f'MemAvailable: {11 << 20} kB\n')
        outside = capacity.read_limits(self.proc, self.cgroup, affinity=12)
        (self.proc / 'self/cgroup').write_text('0::/user/work\n')
        (self.leaf / 'memory.max').write_text('max\n')
        (self.leaf.parent / 'memory.high').write_text(str(12 * GIB))
        (self.leaf.parent / 'memory.max').write_text(str(16 * GIB - GIB // 2))
        (self.leaf.parent / 'memory.current').write_text(str(6 * GIB))
        (self.leaf.parent / 'memory.stat').write_text(
            f'anon {GIB}\nfile {5 * GIB}\nactive_file {4 * GIB}\ninactive_file {GIB}\n')
        inside = capacity.read_limits(self.proc, self.cgroup, affinity=12)
        self.assertEqual(inside, outside)
        self.assertEqual(inside.memory_free, 11 * GIB)
        for limits in (outside, inside):
            self.assertEqual(decide('build', '/a', None, limits, []).jobs, 12)

    def test_only_clean_file_pages_on_the_file_lists_count_as_available(self):
        (self.proc / 'self/cgroup').write_text('0::/user/work\n')
        (self.leaf / 'memory.high').write_text(str(12 * GIB))
        (self.leaf / 'memory.current').write_text(str(13 * GIB))
        (self.leaf / 'memory.stat').write_text(
            f'file {10 * GIB}\nshmem {5 * GIB}\ninactive_file {2 * GIB}\nactive_file {2 * GIB}\n'
            f'file_dirty {GIB}\nfile_writeback {GIB // 2}\nunevictable {GIB}\n')
        self.assertEqual(self.read().memory_free, GIB + GIB // 2)
        (self.leaf / 'memory.stat').write_text(f'file {10 * GIB}\nshmem {9 * GIB}\nactive_file {9 * GIB}\n')
        self.assertEqual(self.read().memory_free, 0)
        (self.leaf / 'memory.stat').write_text(
            f'anon {9 * GIB}\nkernel {GIB}\nfile {10 * GIB}\nactive_file {9 * GIB}\n')
        self.assertEqual(self.read().memory_free, 2 * GIB)

    def test_cache_cannot_raise_free_memory_above_the_machine_or_either_group_limit(self):
        choose = random.Random(2035)
        (self.proc / 'self/cgroup').write_text('0::/user/work\n')
        for _ in range(100):
            host, high, hard, used, active, inactive = (choose.randrange(1 << 24) for _ in range(6))
            (self.proc / 'meminfo').write_text(f'MemAvailable: {host} kB\n')
            (self.leaf / 'memory.high').write_text(str(high << 10))
            (self.leaf / 'memory.max').write_text(str(hard << 10))
            (self.leaf / 'memory.current').write_text(str(used << 10))
            (self.leaf / 'memory.stat').write_text(f'active_file {active << 10}\ninactive_file {inactive << 10}\n')
            charged = max(0, used - active - inactive)
            self.assertEqual(self.read().memory_free, min(host, max(0, min(high, hard) - charged)) << 10)

    def test_a_bad_cache_counter_leaves_the_other_readings_intact(self):
        (self.proc / 'self/cgroup').write_text('0::/user/work\n')
        (self.leaf / 'memory.high').write_text(str(8 * GIB))
        (self.leaf / 'memory.current').write_text(str(5 * GIB))
        (self.leaf / 'memory.stat').write_text(f'inactive_file bad\nfile_dirty -1\nactive_file {GIB}\n')
        self.assertEqual(self.read().memory_free, 4 * GIB)
        (self.leaf / 'memory.stat').write_text('inactive_file \nactive_file -20\n')
        self.assertEqual(self.read().memory_free, 3 * GIB)
        (self.leaf / 'memory.current').write_text('-1')
        self.assertIsNone(self.read().memory_free)
        (self.leaf / 'memory.current').unlink()
        self.assertIsNone(self.read().memory_free)

    def test_mapped_files_do_not_also_count_as_memory_used_by_a_build(self):
        pages = 4 * GIB // os.sysconf('SC_PAGE_SIZE')
        for pid, parent in ((10, 1), (11, 10), (12, 1)):
            folder = self.proc / str(pid)
            folder.mkdir()
            (folder / 'stat').write_text(f'{pid} (build) S {parent} ' + '0 ' * 17 + f'100 0 {pages}\n')
            (folder / 'status').write_text(
                f'VmRSS: {4 << 20} kB\nRssAnon: {1 << 19} kB\nRssFile: {7 << 19} kB\n')
        used = capacity._tree_bytes(capacity.processes(self.proc), [10, 11])
        self.assertEqual(used, GIB)
        running = [active(jobs=3, memory=5 * GIB, used=used)]
        self.assertIsNone(decide('build', '/a', None, Limits(12, 6 * GIB, None), running).jobs)

    def test_forked_processes_share_credit_for_anonymous_pages(self):
        for pid, parent in ((20, 1), (21, 20)):
            folder = self.proc / str(pid)
            folder.mkdir()
            (folder / 'stat').write_text(f'{pid} (build) S {parent} ' + '0 ' * 17 + '100 0 0\n')
            (folder / 'status').write_text('RssAnon: 65536 kB\n')
            (folder / 'smaps_rollup').write_text('Pss_Anon: 32768 kB\n')
        table = capacity.processes(self.proc)
        used = capacity._tree_bytes(table, [20])
        self.assertEqual(used, 64 << 20)
        running = [active(jobs=1, memory=GIB, used=used)]
        tight = Limits(12, 15 * GIB // 4 - (96 << 20), 0.0)
        self.assertIsNone(decide('build', '/a', None, tight, running).jobs)
        (self.proc / '21/smaps_rollup').write_text('Pss_Anon: 0 kB\n')
        self.assertEqual(capacity._tree_bytes(table, [20]), 32 << 20)

    def test_missing_and_malformed_readings_are_unknown(self):
        self.assertEqual(self.read(), Limits(16, None, None))
        (self.proc / 'meminfo').write_text('MemAvailable:\n')
        (self.proc / 'pressure/memory').write_text('full nothing\n')
        (self.proc / 'self/cgroup').write_text('0::/user/work\n')
        (self.leaf / 'cpu.max').write_text('odd\n')
        self.assertEqual(self.read(), Limits(16, None, None))
        (self.proc / 'meminfo').write_text('MemAvailable: -1 kB\n')
        self.assertEqual(self.read(), Limits(16, None, None))


class Idleness(unittest.TestCase):
    def readings(self, *each):
        readings = iter(each)
        return capacity.Idle(lambda: next(readings))

    def test_idle_processors_are_an_average_over_a_whole_window(self):
        idle = self.readings(*({'all': (8, worked)} for worked in (0, 4, 6, 6, 30)))
        self.assertEqual([idle(now, ['a']) for now in (10, 12, 13, 16, 19)], [None, None, 6, 8, 0])

    def test_new_work_starts_the_window_again_and_finished_work_does_not(self):
        idle = self.readings(*({'all': (8, 0.0)} for _ in range(6)))
        work = (['a', 'b'], ['a', 'b'], ['b'], ['b', 'c'], ['b', 'c'], ['c'])
        self.assertEqual([idle(3 * n, now) for n, now in enumerate(work)], [None, 8, 8, None, 8, 8])

    def test_the_tightest_bound_counts_and_changed_bounds_start_over(self):
        idle = self.readings({'all': (8, 0.0), 'group': (4, 0.0)}, {'all': (8, 3.0), 'group': (4, 9.0)}, None,
                             {'all': (8, 9.0)}, {'fewer': (7, 1.0)}, {'fewer': (7, 22.0)}, {'fewer': (6, 22.0)})
        self.assertEqual([idle(3 * n, []) for n in range(7)], [None, 1, None, None, None, 0, None])

    def test_busy_time_is_read_for_the_processors_this_process_may_use(self):
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        proc, group = root / 'proc', root / 'cgroup/user'
        (proc / 'self').mkdir(parents=True)
        group.mkdir(parents=True)
        (proc / 'self/cgroup').write_text('0::/user\n')
        tick = os.sysconf('SC_CLK_TCK')
        rows = [f'cpu{n} {tick} 0 {tick} {50 * tick} {tick} 0 0 0 {tick} 0' for n in range(4)]
        (proc / 'stat').write_text('\n'.join(['cpu 9 9 9 9 9 9 9 9 9 9', *rows, 'intr 5']))

        def read(affinity):
            return capacity.read_busy(proc, root / 'cgroup', affinity)

        self.assertEqual(read({0, 2}), {frozenset({0, 2}): (2, 6.0)})
        (group / 'cpu.max').write_text('300000 100000\n')
        self.assertIsNone(read({0, 2}))
        (group / 'cpu.stat').write_text('usage_usec 2500000\nuser_usec 1\n')
        self.assertEqual(read({0, 2}), {frozenset({0, 2}): (2, 6.0), group: (3, 2.5)})
        self.assertIsNone(read({0, 9}))
        (proc / 'stat').write_text('cpu0 1 x\n')
        self.assertIsNone(read({0}))

    def test_this_machine_can_be_read(self):
        processors = frozenset(os.sched_getaffinity(0))
        self.assertEqual(capacity.read_busy()[processors][0], len(processors))


class Room(unittest.TestCase):
    def setUp(self):
        self.addCleanup(signal.signal, signal.SIGINT, signal.signal(signal.SIGINT, signal.default_int_handler))
        self.folder = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.enterContext(mock.patch.dict(os.environ))
        for name in (capacity.HELD, 'GITHUB_ACTIONS', 'CROWBAR_CAPACITY', *capacity.JOB_SETTINGS):
            os.environ.pop(name, None)
        self.said = self.enterContext(contextlib.redirect_stderr(io.StringIO()))

    def reserve(self, kind='build', limits=ROOMY, **options):
        return capacity.reserve(kind, folder=self.folder, limits=lambda: limits, **options)

    def live(self):
        ledger = capacity.Ledger(self.folder)
        with ledger.gate():
            return ledger.entries()

    def until(self, ready):
        deadline = time.monotonic() + 20
        while not ready():
            self.assertLess(time.monotonic(), deadline)
            time.sleep(0.01)

    def queued(self, count):
        self.until(lambda: len(self.live()) == count)

    def start(self, *options, code='import time; time.sleep(60)', command=None):
        env = dict(os.environ, CROWBAR_CAPACITY_DIR=str(self.folder), PYTHONUNBUFFERED='1')
        self.folder.chmod(0o700)
        child = subprocess.Popen([sys.executable, SCRIPT, 'run', '--jobs', '1', '--memory', '0.001', *options, '--',
                                  *(command or [sys.executable, '-c', code])], env=env, stdin=subprocess.PIPE,
                                 stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        self.addCleanup(child.communicate)
        self.addCleanup(child.kill)
        return child


class Shared(Room):
    def test_requests_start_in_order_and_room_comes_back(self):
        first = self.reserve(jobs=8)
        order = []

        def ask(name, jobs):
            with self.reserve(jobs=jobs, place=f'/{name}'):
                order.append(name)

        with mock.patch.object(capacity, 'POLL', 0.01):
            threads = []
            for number, (name, jobs) in enumerate((('large', 8), ('small', 1))):
                threads.append(threading.Thread(target=ask, args=(name, jobs)))
                threads[-1].start()
                self.queued(number + 2)
            time.sleep(0.1)
            self.assertEqual(order, [])
            first.release()
            for thread in threads:
                thread.join(20)
        self.assertEqual(order[0], 'large')
        self.assertEqual(sorted(order), ['large', 'small'])
        self.assertEqual(self.live(), [])
        self.assertIn('waiting', self.said.getvalue())

    def test_waiting_builds_start_one_window_apart_while_processors_are_idle(self):
        now, started = [100.0], []

        def advance(_):
            now[0] += 0.5

        options = {'idle': capacity.Idle(lambda: {'all': (8, 0.0)}), 'clock': lambda: now[0], 'sleep': advance}
        with contextlib.ExitStack() as running:
            for number in range(4):
                space = running.enter_context(self.reserve(place=f'/{number}', wait=60, **options))
                started.append((now[0], space.jobs))
            with self.assertRaisesRegex(capacity.GaveUp, 'processors'):
                self.reserve(place='/last', wait=6, **options)
        self.assertEqual(started, [(100, 8), (100, 2), (103, 8), (106, 6)])

    def test_a_start_by_a_checkout_that_measures_nothing_also_starts_the_window_again(self):
        now, unmeasured = [100.0], []

        def advance(_):
            now[0] += 0.5
            if now[0] == 102.5:
                unmeasured.append(self.enterContext(self.reserve('guest')))

        with self.reserve(jobs=10), self.reserve(place='/a', wait=60, idle=capacity.Idle(lambda: {'all': (8, 0.0)}),
                                                 clock=lambda: now[0], sleep=advance):
            self.assertEqual(now[0], 105.5)
        self.assertEqual(len(unmeasured), 1)

    def test_builds_wait_as_long_as_the_processors_are_busy(self):
        now = [100.0]
        with self.reserve(jobs=10), self.assertRaisesRegex(capacity.GaveUp, 'processors'):
            self.reserve(wait=6, idle=capacity.Idle(lambda: {'all': (8, 7 * now[0])}), clock=lambda: now[0],
                         sleep=lambda _: now.__setitem__(0, now[0] + 0.5))

    def test_giving_up_and_cancelling_leave_nothing_reserved(self):
        with self.reserve(jobs=8):
            with self.assertRaisesRegex(capacity.GaveUp, 'processors'):
                self.reserve(jobs=8, wait=0)
            with self.assertRaises(KeyboardInterrupt):
                self.reserve(jobs=8, sleep=mock.Mock(side_effect=KeyboardInterrupt))
            self.assertEqual(len(self.live()), 1)
        self.assertEqual(self.live(), [])

    def test_only_outside_work_delays_the_first_request_for_at_most_a_minute(self):
        for kind, jobs, expected in (('build', None, 1), ('build', 4, 4), ('guest', None, None)):
            now = [0]
            with self.subTest(kind=kind, jobs=jobs), self.reserve(
                    kind, jobs=jobs, limits=Limits(8, 0, 0.0), clock=lambda: now[0],
                    sleep=lambda _: now.__setitem__(0, now[0] + 10)) as space:
                self.assertEqual(now[0], capacity.OUTSIDE_GRACE)
                self.assertEqual(space.jobs, expected)
                need = capacity.NEEDS[kind]
                self.assertEqual(self.live()[0]['memory'], need.fixed + need.each * (expected or 0))
        self.assertIn('starting anyway', self.said.getvalue())

    def test_work_inside_a_reservation_shares_it(self):
        with self.reserve(jobs=8) as space:
            os.environ[capacity.HELD] = space.id
            self.assertEqual(self.reserve('proof').jobs, 8)
            self.assertEqual(len(self.live()), 1)
        self.assertEqual(self.reserve('proof', jobs=3).jobs, 3)

    def test_a_blocked_guest_does_not_hold_up_builds(self):
        with self.reserve('guest', place='/a'):
            blocked = threading.Thread(target=lambda: self.reserve('guest', place='/a').release())
            blocked.start()
            self.until(lambda: any('already runs' in entry['reason'] for entry in self.live()))
            with self.reserve(wait=0) as space:
                self.assertEqual(space.jobs, 8)
        blocked.join(20)
        self.assertEqual(self.live(), [])

    def test_even_a_build_already_in_line_leaves_the_next_opening_for_a_guest(self):
        ledger = capacity.Ledger(self.folder)
        holder = self.enterContext(self.reserve(jobs=8))
        pending = None

        def advance(delay):
            nonlocal pending
            self.assertEqual(delay, capacity.POLL)
            if pending is None:
                request = dict(self.live()[0], kind='guest', place='/b', name='b', active=False,
                               jobs=0, memory=GUEST_MEMORY)
                path, file = ledger.add(request)
                pending = self.enterContext(capacity.Reservation(None, ledger, path, file))
                holder.release()
            else:
                build, _ = self.live()
                self.assertIn('guest in b', build['reason'])
                pending.release()

        with self.reserve(jobs=8, sleep=advance):
            self.assertEqual(len(self.live()), 1)
        self.assertEqual(self.live(), [])

    def test_a_guest_arriving_between_builds_waits_for_only_the_next_build(self):
        ledger = capacity.Ledger(self.folder)
        running = self.enterContext(self.reserve(jobs=8))
        template = dict(self.live()[0], active=False, jobs=0, memory=0)

        def queue(kind, place):
            path, file = ledger.add(dict(template, kind=kind, place=place, name=place))
            return self.enterContext(capacity.Reservation(None, ledger, path, file))

        first = queue('build', 'first')
        queue('build', 'second')
        running.release()
        queue('guest', 'guest')
        self.assertEqual(capacity._first_in_line(self.live())['name'], 'first')
        first.release()
        self.assertEqual(capacity._first_in_line(self.live())['name'], 'guest')

    def test_a_guest_starts_on_the_first_poll_with_room_and_later_work_cannot_take_it(self):
        tight = Limits(12, 11 * GIB, 0.0)
        now = [0]
        holder = self.enterContext(self.reserve(limits=tight, place='/running'))

        def advance(delay):
            now[0] += delay if now[0] else capacity.OUTSIDE_GRACE
            if now[0] >= capacity.OUTSIDE_GRACE + 2 * capacity.POLL:
                holder.release()
            with self.assertRaisesRegex(capacity.GaveUp, 'guest'):
                self.reserve(limits=tight, wait=0)
            with self.assertRaisesRegex(capacity.GaveUp, 'guest in b'):
                self.reserve('guest', place='/c', limits=tight, wait=0)

        with self.reserve('guest', place='/b', limits=tight, clock=lambda: now[0], sleep=advance,
                          wait=capacity.OUTSIDE_GRACE + 5):
            self.assertEqual(now[0], capacity.OUTSIDE_GRACE + 2 * capacity.POLL)
            self.assertEqual(self.live()[0]['memory'], GUEST_MEMORY)
        self.assertIn('build in running', self.said.getvalue())

    def test_a_guest_regains_its_place_as_soon_as_its_checkout_is_free(self):
        running = self.enterContext(self.reserve('guest', place='/a'))

        def advance(delay):
            running.release()
            with self.assertRaisesRegex(capacity.GaveUp, 'guest in a'):
                self.reserve(wait=0)

        with self.reserve('guest', place='/a', sleep=advance, wait=5):
            self.assertEqual(len(self.live()), 1)

    def test_new_guests_cannot_keep_passing_a_build_after_the_running_builds_end(self):
        tight = Limits(12, 11 * GIB, 0.0)
        guest = self.enterContext(self.reserve('guest', place='/a', memory=10 * GIB))

        def advance(delay):
            guest.release()
            with self.assertRaisesRegex(capacity.GaveUp, 'build in b'):
                self.reserve('guest', place='/c', limits=tight, wait=0)

        with self.reserve(place='/b', limits=tight, sleep=advance, wait=5) as build:
            self.assertEqual(build.jobs, 12)

    def test_status_and_waits_report_only_real_reservations(self):
        output = io.StringIO()
        with mock.patch.object(capacity, 'state_folder', return_value=self.folder), \
                mock.patch.object(capacity, 'read_limits', return_value=ROOMY), contextlib.redirect_stdout(output):
            capacity.show_status()
        self.assertNotIn('guest', output.getvalue())
        self.assertIn('nothing is reserved', output.getvalue())
        with self.assertRaises(capacity.GaveUp) as stopped:
            self.reserve(limits=Limits(12, 2 * GIB, None), wait=0)
        self.assertNotIn('guest', str(stopped.exception))
        self.assertIn('2.0 GiB is free', str(stopped.exception))

    def test_a_guest_inside_a_reservation_does_not_wait_for_its_parent(self):
        tight = Limits(8, GUEST_MEMORY, 0.0)
        with self.reserve(memory=50 * GIB) as space:
            os.environ[capacity.HELD] = space.id
            with self.reserve('guest', limits=tight, wait=0) as guest:
                self.assertIsNone(guest.jobs)

    def test_a_guest_inside_a_reservation_is_not_held_up_by_one_waiting_for_that_reservation(self):
        ledger = capacity.Ledger(self.folder)
        with self.reserve(memory=50 * GIB) as space:
            path, file = ledger.add({'kind': 'guest', 'place': '/b', 'name': 'b', 'owner': os.getpid(), 'children': [],
                                     'active': False, 'blocks': True, 'jobs': 0, 'memory': 0, 'reason': 'waiting'})
            self.addCleanup(file.close)
            with self.assertRaises(capacity.GaveUp):
                self.reserve('guest', wait=0)
            os.environ[capacity.HELD] = space.id
            self.reserve('guest', limits=Limits(8, GUEST_MEMORY, 0.0), wait=0).release()
            path.unlink()

    def test_guests_inside_two_reservations_do_not_wait_for_each_other_for_ever(self):
        now = [0]
        with self.reserve(jobs=1, memory=50 * GIB), self.reserve(jobs=1, memory=50 * GIB) as space:
            os.environ[capacity.HELD] = space.id
            self.reserve('guest', limits=Limits(8, 9 * GIB, 0.0), clock=lambda: now[0],
                         sleep=lambda _: now.__setitem__(0, now[0] + 10)).release()
        self.assertEqual(now[0], capacity.OUTSIDE_GRACE)

    def test_other_files_in_the_folder_are_left_alone(self):
        notes = [self.folder / name for name in ('results.json', '2026-12-notes.request')]
        for note in notes:
            note.write_text('[]')
        with self.reserve():
            self.assertEqual(len(self.live()), 1)
        self.assertEqual([note.read_text() for note in notes], ['[]', '[]'])

    def test_an_ignored_child_signal_does_not_hang_the_wrapper(self):
        before = signal.signal(signal.SIGCHLD, signal.SIG_IGN)
        try:
            child = self.start(code='pass')
        finally:
            signal.signal(signal.SIGCHLD, before)
        child.communicate(timeout=60)
        self.assertEqual(child.returncode, 0)

    def test_a_wait_ends_on_time(self):
        now = [0]
        with self.reserve(jobs=8), self.assertRaises(capacity.GaveUp):
            self.reserve(jobs=8, wait=0.1, clock=lambda: now[0], sleep=lambda time: now.__setitem__(0, now[0] + time))
        self.assertAlmostEqual(now[0], 0.1)

    def test_an_explicit_count_replaces_cargos_setting(self):
        os.environ['CARGO_BUILD_JOBS'] = '16'
        with self.reserve(jobs=1) as space:
            self.assertEqual(space.environment()['CARGO_BUILD_JOBS'], '1')

    def test_a_command_that_inherits_the_lock_keeps_the_room(self):
        code = ('import capacity, os, subprocess, sys\n'
                'space = capacity.reserve("proof", jobs=1, memory=1)\n'
                'child = subprocess.Popen(["sleep", "60"], pass_fds=space.lock)\n'
                'print(child.pid, flush=True)\n'
                'os.kill(os.getpid(), 9)\n')
        self.folder.chmod(0o700)
        env = dict(os.environ, CROWBAR_CAPACITY_DIR=str(self.folder), PYTHONPATH=str(SCRIPT.parent))
        with subprocess.Popen([sys.executable, '-c', code], env=env, stdout=subprocess.PIPE, text=True) as owner:
            pid = int(owner.stdout.readline())
            owner.wait(timeout=60)
            self.assertEqual(len(self.live()), 1)
            os.kill(pid, signal.SIGKILL)
        self.until(lambda: not self.live())

    def test_an_ignored_hang_up_stays_ignored(self):
        before = signal.signal(signal.SIGHUP, signal.SIG_IGN)
        try:
            child = self.start(code='import signal; print(signal.getsignal(signal.SIGHUP) == signal.SIG_IGN); input()')
        finally:
            signal.signal(signal.SIGHUP, before)
        self.assertEqual(child.stdout.readline(), 'True\n')
        child.send_signal(signal.SIGHUP)
        child.communicate('\n', timeout=60)
        self.assertEqual(child.returncode, 0)

    def test_an_interrupt_sent_to_the_owner_reaches_the_command(self):
        child = self.start(code='import time; print("up"); time.sleep(60)')
        self.assertEqual(child.stdout.readline(), 'up\n')
        child.send_signal(signal.SIGINT)
        child.communicate(timeout=60)
        self.assertEqual(child.returncode, 128 + signal.SIGINT)

    def test_an_interrupt_between_commands_prevents_the_next_start(self):
        code = ('import capacity, os, signal, sys\n'
                'os.register_at_fork(before=lambda: print("starting", flush=True))\n'
                'def commands():\n'
                '    yield ["true"]\n'
                '    os.kill(os.getpid(), signal.SIGINT)\n'
                '    yield ["true"]\n'
                'sys.exit(capacity.run_all(commands(), "test"))\n')
        env = dict(os.environ, CROWBAR_CAPACITY="off", PYTHONPATH=str(SCRIPT.parent))
        done = subprocess.run([sys.executable, "-c", code], env=env, capture_output=True, text=True, timeout=60)
        self.assertEqual(done.stdout.splitlines(), ["starting"], done.stderr)
        self.assertEqual(done.returncode, 128 + signal.SIGINT)

    def test_a_command_that_does_not_exist_says_so(self):
        child = self.start()
        child.kill()
        env = dict(os.environ, CROWBAR_CAPACITY_DIR=str(self.folder))
        done = subprocess.run([sys.executable, SCRIPT, 'run', '--', '/no/such/program'], env=env,
                              capture_output=True, text=True, timeout=60)
        self.assertEqual(done.returncode, 127)
        self.assertIn('cannot run', done.stderr)

    def test_success_and_failure_keep_the_commands_exit_code_and_its_settings(self):
        done = self.start(code='import os; print(os.environ["CARGO_BUILD_JOBS"], os.environ["CROWBAR_CAPACITY_HELD"])')
        self.assertTrue(done.communicate(timeout=60)[0].startswith('1 0'))
        self.assertEqual(done.returncode, 0)
        failed = self.start(code='raise SystemExit(7)')
        failed.communicate(timeout=60)
        self.assertEqual(failed.returncode, 7)
        self.assertEqual(self.live(), [])

    def test_stopping_the_owner_stops_its_command_and_gives_the_room_back(self):
        child = self.start(code='import time; print("up"); time.sleep(60)')
        self.assertEqual(child.stdout.readline(), 'up\n')
        child.send_signal(signal.SIGTERM)
        child.communicate(timeout=60)
        self.assertEqual(child.returncode, 128 + signal.SIGTERM)
        self.assertEqual(self.live(), [])

    def test_a_killed_owner_keeps_room_only_while_its_command_runs(self):
        child = self.start(code='import os, time; print(os.getpid()); time.sleep(60)')
        pid = int(child.stdout.readline())
        self.until(lambda: self.live()[0]['children'])
        child.kill()
        child.wait(timeout=60)
        self.assertEqual(len(self.live()), 1)
        os.kill(pid, signal.SIGKILL)
        self.until(lambda: not self.live())

    def test_a_shared_or_linked_folder_is_refused(self):
        shared, link = self.folder / 'shared', self.folder / 'link'
        shared.mkdir()
        shared.chmod(0o777)
        link.symlink_to(shared)
        for folder in (shared, link):
            with mock.patch.dict(os.environ, CROWBAR_CAPACITY_DIR=str(folder)), self.assertRaises(PermissionError):
                capacity.state_folder()

    def test_damaged_and_abandoned_requests_are_swept(self):
        (self.folder / '000000000001-1.request').write_text('{')
        (self.folder / '000000000002-1.request').write_text(json.dumps({'owner': os.getpid(), 'children': []}))
        self.assertEqual(self.live(), [])
        self.assertEqual(list(self.folder.glob('*.request')), [])


PROGRAM = """
import os, signal, sys, time

def tell(name):
    os.write(1, f"{name} {os.getpid()}\\n".encode())

def work(name):
    tell(name)
    end = time.monotonic() + 60
    while time.monotonic() < end:
        pass
    os._exit(0)

"""
HANGS = {
    'waits': 'tell("command"); time.sleep(60)',
    'spins in a child in another session': """
if os.fork() == 0:
    os.setsid()
    work("child")
work("command")
""",
    'forked twice and lost the first child': """
if os.fork() == 0:
    os.setsid()
    if os.fork() == 0:
        work("child")
    os._exit(0)
os.wait()
tell("command")
time.sleep(60)
""",
    'moved into a group it made below': """
own = "/sys/fs/cgroup" + open("/proc/self/cgroup").read().split("::")[1].strip()
os.mkdir(own + "/below")
with open(own + "/below/cgroup.procs", "w") as members:
    members.write("0")
if os.fork() == 0:
    work("child")
tell("command")
time.sleep(60)
""",
    'ignores being asked to stop': """
for number in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
    signal.signal(number, signal.SIG_IGN)
if os.fork() == 0:
    work("child")
tell("command")
time.sleep(60)
""",
}
LEAVES = """
if os.fork() == 0:
    os.setsid()
    work("child")
time.sleep(0.5)
os._exit(int(sys.argv[1]))
"""
CARGO_TESTS = """
#[test]
fn finds_the_defect() { panic!("the defect") }

#[test]
fn hangs() {
    println!("\\nchild {}", std::process::id());
    std::thread::sleep(std::time::Duration::from_secs(60));
}
"""


def can_own():
    try:
        with owned.group(next(capacity._cgroups(Path('/proc'), Path('/sys/fs/cgroup')), None)):
            return True
    except owned.NotOwned:
        return False


@unittest.skipUnless(can_own() or os.environ.get('GITHUB_ACTIONS') == 'true', 'needs a control group of this user')
class Deadlines(Room):
    def program(self, code, *args):
        return [sys.executable, '-c', PROGRAM + code, *args]

    def follow(self, child, count):
        """Hold on to the next `count` processes the command names, so that a reused PID cannot stand in for one."""
        found = []
        while len(found) < count:
            line = child.stdout.readline()
            self.assertTrue(line, 'the command ended early')
            if line.split()[:1] in (['command'], ['child']):
                found.append(os.pidfd_open(int(line.split()[1])))
                self.addCleanup(os.close, found[-1])
        return found

    def finish(self, child, status, held):
        """What the command and the runner said, once it ended in time with `status` and nothing in `held` runs."""
        self.assertEqual(child.wait(timeout=capacity.GRACE + 15), status)
        self.assertEqual(len(select.select(held, [], [], 0)[0]), len(held))
        output, said = child.communicate(timeout=1)
        self.assertRegex(said, r'remaining: 0; processor time: \d+\.\d\d s')
        self.assertNotIn('Could not remove', said)
        self.assertNotIn(child.pid, [entry['owner'] for entry in self.live()])
        return output, said

    def test_a_command_that_ends_keeps_its_status_and_leaves_nothing(self):
        for status in (0, 7, 101):
            with self.subTest(status=status):
                child = self.start('--deadline', '30', command=self.program(LEAVES, str(status)))
                _, said = self.finish(child, status, self.follow(child, 1))
                self.assertIn(f'ended with status {status}; processes killed: 1,', said)
                self.assertNotIn('timed out', said)
                self.assertGreater(float(said.split('processor time: ')[1].split()[0]), 0.1)

    def test_a_deadline_ends_every_process_and_no_other_of_the_same_name(self):
        other = subprocess.Popen(self.program(HANGS['waits']), stdout=subprocess.PIPE)
        self.addCleanup(other.communicate)
        self.addCleanup(other.kill)
        children = {name: self.start('--deadline', '3', command=self.program(code)) for name, code in HANGS.items()}
        held = {name: self.follow(child, 1 if name == 'waits' else 2) for name, child in children.items()}
        for name, child in children.items():
            with self.subTest(name):
                _, said = self.finish(child, capacity.TIMED_OUT, held[name])
                self.assertIn('timed out after 3 s', said)
        self.assertIsNone(other.poll())

    def test_stopping_the_runner_ends_every_process(self):
        self.addCleanup(signal.signal, signal.SIGHUP, signal.signal(signal.SIGHUP, signal.SIG_DFL))
        numbers = [signal.SIGHUP, signal.SIGINT, *[signal.SIGTERM] * (len(HANGS) - 2)]
        children = [(name, number, self.start('--deadline', '60', command=self.program(code)))
                    for number, (name, code) in zip(numbers, HANGS.items())]
        stopped = []
        for name, number, child in children:
            stopped.append((name, number, child, self.follow(child, 1 if name == 'waits' else 2)))
            child.send_signal(number)
        for name, number, child, held in stopped:
            with self.subTest(name):
                _, said = self.finish(child, 128 + number, held)
                self.assertNotIn('timed out', said)

    def test_a_command_that_ends_after_the_deadline_timed_out_however_late_that_is_seen(self):
        for late, status in ((False, 101), (True, capacity.TIMED_OUT)):
            deadline = capacity.Deadline(60, None)
            deadline.ends -= 61 * late
            self.assertEqual(deadline.result(101), status)

    def test_a_signal_seen_after_the_deadline_is_not_trusted(self):
        deadline = capacity.Deadline(60, None)

        def suspended(signals, seconds):
            deadline.ends = time.monotonic()
            return mock.Mock(si_signo=signal.SIGSYS)
        with mock.patch.object(signal, 'sigtimedwait', suspended):
            self.assertIsNone(deadline.next_signal({signal.SIGCHLD}))

    def test_a_deadline_longer_than_a_week_is_refused(self):
        self.finish(self.start('--deadline', '604800', command=['true']), 0, [])
        child = self.start('--deadline', '604801', command=['true'])
        self.assertIn('at most 604800, a week', child.communicate(timeout=30)[1])
        self.assertEqual(child.returncode, 2)

    def test_a_result_survives_a_late_signal_and_a_closed_pipe(self):
        code = ('import capacity, os, owned, signal, sys\n'
                'empty = owned.Group.empty\n'
                'def stopped(group, say):\n'
                '    os.kill(os.getpid(), signal.SIGTERM)\n'
                '    return empty(group, say)\n'
                'if sys.argv[1] == "signal":\n'
                '    owned.Group.empty = stopped\n'
                'release = capacity.Reservation.release\n'
                'def interrupted(room):\n'
                '    os.kill(os.getpid(), signal.SIGTERM)\n'
                '    release(room)\n'
                'if sys.argv[1] == "release":\n'
                '    capacity.Reservation.release = interrupted\n'
                'sys.exit(capacity.run(["sh", "-c", sys.argv[2]], "build", seconds=float(sys.argv[3])))\n')
        self.folder.chmod(0o700)
        env = dict(os.environ, CROWBAR_CAPACITY_DIR=str(self.folder), PYTHONPATH=str(SCRIPT.parent))
        ends = [('exec sleep 30', '0.5', capacity.TIMED_OUT), ('exit 101', '30', 101), ('exit 0', '30', 0)]
        for case, (command, seconds, status) in itertools.product(('signal', 'release', 'pipe'), ends):
            with self.subTest(case, status=status):
                child = subprocess.Popen([sys.executable, '-c', code, case, command, seconds], env=env,
                                         stderr=subprocess.PIPE)
                self.addCleanup(child.stderr.close)
                if case == 'pipe':
                    child.stderr.close()
                self.assertEqual(child.wait(timeout=capacity.GRACE + 15), status)

    def test_a_process_killed_twice_counts_once(self):
        code = ("import os, signal, sys, time\nsignal.signal(signal.SIGTERM, signal.SIG_IGN)\n"
                "for _ in range(3):\n    if not os.fork():\n        break\nprint('up', flush=True)\ntime.sleep(60)\n")
        child = self.start('--deadline', '1', command=[sys.executable, '-c', code])
        _, said = child.communicate(timeout=capacity.GRACE + 25)
        self.assertEqual(child.returncode, capacity.TIMED_OUT)
        self.assertIn('processes killed: 4, remaining: 0', said)

    def test_a_command_that_cannot_join_its_group_is_not_left_behind(self):
        group = mock.Mock()
        group.add.side_effect = owned.NotOwned('refused')
        with self.assertRaises(owned.NotOwned):
            capacity._start(['true'], dict(os.environ), mock.Mock(), set(), group)
        with self.assertRaises(ChildProcessError):
            os.waitpid(-1, os.WNOHANG)

    def test_the_clock_starts_once_there_is_room(self):
        with self.reserve(jobs=10_000, limits=Limits(10_000, None, None)):
            child = self.start('--deadline', '1', command=['true'])
            self.queued(2)
            time.sleep(1.5)
        self.assertIn('ended with status 0', self.finish(child, 0, [])[1])

    def test_the_room_and_the_scratch_folder_stay_until_every_process_is_gone(self):
        code = ('import capacity, owned, os, pathlib, sys\n'
                'folder = pathlib.Path(os.environ["CROWBAR_CAPACITY_DIR"])\n'
                'empty, populated, slow = owned.Group.empty, owned.Group.populated, [True] * 3\n'
                'owned.Group.populated = lambda group: slow.pop() if slow else populated(group)\n'
                'def watched(group, say):\n'
                '    empty(group, say)\n'
                '    scratch = list(pathlib.Path(os.environ["CROWBAR_SCRATCH"]).glob("cb-*"))\n'
                '    print(len(group.killed), slow, group.populated(), len(list(folder.glob("*.request"))), len(scratch), flush=True)\n'
                'owned.Group.empty = watched\n'
                'sys.exit(capacity.run(sys.argv[1:], "test", 1, 1, scratch_bytes=1, seconds=30))\n')
        self.folder.chmod(0o700)
        space = Path(self.enterContext(tempfile.TemporaryDirectory(dir='/tmp')))
        env = dict(os.environ, CROWBAR_CAPACITY_DIR=str(self.folder), CROWBAR_SCRATCH=str(space),
                   PYTHONPATH=str(SCRIPT.parent))
        done = subprocess.run([sys.executable, '-c', code, *self.program(LEAVES, '0')], env=env,
                              capture_output=True, text=True, timeout=60)
        self.assertEqual(done.stdout.splitlines()[-1], '1 [] False 1 1', done.stderr)
        self.assertEqual((self.live(), list(space.iterdir())), ([], []))

    @unittest.skipUnless(shutil.which('cargo'), 'needs Cargo to build a local test package')
    def test_cargo_tells_a_found_defect_from_a_hang_and_leaves_no_test_running(self):
        root = Path(self.enterContext(tempfile.TemporaryDirectory(dir='/tmp')))
        (root / 'src').mkdir()
        (root / 'Cargo.toml').write_text('[package]\nname = "control"\nversion = "0.1.0"\nedition = "2021"\n')
        (root / 'src/lib.rs').write_text(CARGO_TESTS)
        os.environ.update(CARGO_NET_OFFLINE='true', CARGO_TARGET_DIR=str(root / 'target'),
                          CARGO_BUILD_BUILD_DIR=str(root / 'target'))
        test = ['cargo', 'test', '--manifest-path', str(root / 'Cargo.toml'), '--lib']
        subprocess.run([*test, '--no-run'], check=True, capture_output=True, timeout=120)
        failed = self.start('--deadline', '60', command=[*test, 'finds_the_defect'])
        self.finish(failed, 101, [])
        hung = self.start('--deadline', '5', command=[*test, 'hangs', '--', '--nocapture'])
        self.finish(hung, capacity.TIMED_OUT, self.follow(hung, 1))
        stopped = self.start('--deadline', '60', command=[*test, 'hangs', '--', '--nocapture'])
        held = self.follow(stopped, 1)
        stopped.terminate()
        self.finish(stopped, 128 + signal.SIGTERM, held)


class Refused(Room):
    def test_a_command_never_starts_where_the_kernel_cannot_vouch_for_its_processes(self):
        code = ('import capacity, pathlib, sys\n'
                'capacity._cgroups = lambda *_: iter(map(pathlib.Path, sys.argv[1:2]))\n'
                'sys.exit(capacity.main(["run", *sys.argv[3:], "--", "touch", sys.argv[2]]))\n')
        plain, marker = self.folder / 'plain', self.folder / 'marker'
        plain.mkdir()
        self.folder.chmod(0o700)
        env = dict(os.environ, CROWBAR_CAPACITY_DIR=str(self.folder), PYTHONPATH=str(SCRIPT.parent))

        def run(parent, *options):
            return subprocess.run([sys.executable, '-c', code, parent, marker, *options], env=env,
                                  capture_output=True, text=True, timeout=60)
        for parent in (plain, self.folder / 'missing'):
            done = run(parent, '--deadline', '5')
            self.assertEqual(done.returncode, capacity.GAVE_UP, done.stderr)
            self.assertIn('not started, since --deadline', done.stderr)
            self.assertFalse(marker.exists())
            self.assertEqual(list(plain.iterdir()), [])
        self.assertEqual(run(plain).returncode, 0)
        self.assertTrue(marker.exists())
        with self.assertRaises(owned.NotOwned), owned.group(None):
            pass


class Commands(unittest.TestCase):
    def test_the_kind_comes_from_the_command(self):
        for words, kind in ((['cargo', 'build'], 'build'), (['cargo', 'clippy'], 'build'),
                            (['cargo', '+1.101.0', 'test'], 'test'), (['cargo', 'nextest', 'run'], 'test'),
                            (['cargo', 'kani'], 'proof'), (['python3', '.github/workflows/verify.py'], 'proof')):
            self.assertEqual(capacity.infer_kind(words), kind, words)

    def test_explicit_job_counts_are_found(self):
        for words, environ, jobs in ((['cargo', 'build', '-j', '3'], {}, 3), (['cargo', 'build', '-j3'], {}, 3),
                                     (['cargo', 'build', '--jobs=3'], {'CARGO_BUILD_JOBS': '9'}, 3),
                                     (['cargo', 'test', '--', '-j', '3'], {}, None),
                                     (['python3', '.github/workflows/verify.py', '-j', '4'], {}, 4),
                                     (['python3', '-u', 'verify.py', '-j', '4'], {'CARGO_BUILD_JOBS': '1'}, 4),
                                     (['make'], {'CARGO_BUILD_JOBS': '9'}, 9), (['make', '-j3'], {}, None)):
            self.assertEqual(capacity.explicit_jobs(words, environ), jobs, words)

    def test_nothing_is_reserved_on_a_hosted_runner_or_when_turned_off(self):
        for name, value in (('GITHUB_ACTIONS', 'true'), ('CROWBAR_CAPACITY', 'off')):
            with mock.patch.dict(os.environ, {name: value}), mock.patch.object(capacity, 'Ledger') as ledger:
                self.assertIsNone(capacity.reserve('proof').jobs)
            ledger.assert_not_called()


if __name__ == '__main__':
    unittest.main()
