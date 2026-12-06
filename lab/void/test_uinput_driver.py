"""Tests for the uinput driver that is the keyboard and pointer on real hardware."""
from pathlib import Path
import re
import struct
import unittest

import desktop_session
import uinput_driver as driver

HERE = Path(__file__).resolve().parent


def decoded(frames):
    return [driver.EVENT.unpack(frame)[2:] for frame in frames]


class Device(unittest.TestCase):
    def test_the_structures_are_the_kernels_sizes(self):
        # uinput_setup, uinput_abs_setup, and input_event on a 64-bit machine.
        self.assertEqual((driver.SETUP.size, driver.ABS_SETUP.size, driver.EVENT.size), (92, 28, 24))
        self.assertEqual(driver.UI_DEV_SETUP, 0x405c5503)
        self.assertEqual(driver.UI_ABS_SETUP, 0x401c5504)
        self.assertEqual((driver.UI_SET_EVBIT, driver.UI_SET_KEYBIT, driver.UI_SET_RELBIT, driver.UI_SET_ABSBIT),
                         (0x40045564, 0x40045565, 0x40045566, 0x40045567))
        self.assertEqual((driver.UI_DEV_CREATE, driver.UI_DEV_DESTROY), (0x5501, 0x5502))

    def test_the_device_is_a_whole_keyboard_and_an_absolute_pointer_made_last(self):
        calls = []
        driver.make(7, lambda fd, request, argument=0: calls.append((fd, request, argument)))
        self.assertEqual({fd for fd, _, _ in calls}, {7})
        self.assertEqual(calls[-1][1:], (driver.UI_DEV_CREATE, 0))
        self.assertEqual(calls[-2][1], driver.UI_DEV_SETUP)
        bits = lambda request: {argument for _, r, argument in calls if r == request}
        self.assertEqual(bits(driver.UI_SET_EVBIT), {driver.EV_KEY, driver.EV_REL, driver.EV_ABS, driver.EV_SYN})
        # udev counts a device a keyboard when it has the keys from Escape on.
        self.assertTrue(set(range(1, 256)) <= bits(driver.UI_SET_KEYBIT))
        self.assertTrue(set(driver.BUTTONS.values()) <= bits(driver.UI_SET_KEYBIT))
        self.assertEqual(bits(driver.UI_SET_RELBIT), {driver.REL_WHEEL})
        self.assertEqual(bits(driver.UI_SET_ABSBIT), {driver.ABS_X, driver.ABS_Y})
        axes = [driver.ABS_SETUP.unpack(argument) for _, r, argument in calls if r == driver.UI_ABS_SETUP]
        self.assertEqual(axes, [(axis, 0, 0, 0x7fff, 0, 0, 0) for axis in (driver.ABS_X, driver.ABS_Y)])
        bus, _, _, _, name, _ = driver.SETUP.unpack(calls[-2][2])
        self.assertEqual(bus, driver.BUS_VIRTUAL)
        self.assertEqual(name.rstrip(b'\0'), driver.NAME)


class Commands(unittest.TestCase):
    def test_a_pointer_lands_where_qemus_tablet_puts_the_same_fraction(self):
        # QEMU's tablet takes int(fraction * 0x7fff) on each axis.
        self.assertEqual(decoded(driver.events('pointer 0.53125 0.9739583333333334')),
                         [(driver.EV_ABS, driver.ABS_X, int(680 / 1280 * 0x7fff)),
                          (driver.EV_ABS, driver.ABS_Y, int(935 / 960 * 0x7fff)),
                          (driver.EV_SYN, driver.SYN_REPORT, 0)])

    def test_a_pointer_off_the_desktop_is_refused(self):
        for line in ('pointer 1.2 0.5', 'pointer -0.1 0', 'pointer 0.5'):
            with self.assertRaises(ValueError, msg=line):
                driver.events(line)

    def test_keys_buttons_and_the_wheel(self):
        self.assertEqual(decoded(driver.events('key meta_l 1')), [(driver.EV_KEY, 125, 1), (0, 0, 0)])
        self.assertEqual(decoded(driver.events('key ret 0')), [(driver.EV_KEY, 28, 0), (0, 0, 0)])
        self.assertEqual(decoded(driver.events('button left 1')), [(driver.EV_KEY, 0x110, 1), (0, 0, 0)])
        self.assertEqual(decoded(driver.events('wheel down')), [(driver.EV_REL, driver.REL_WHEEL, -1), (0, 0, 0)])
        self.assertEqual(decoded(driver.events('wheel up')), [(driver.EV_REL, driver.REL_WHEEL, 1), (0, 0, 0)])

    def test_what_is_not_a_command_is_refused(self):
        for line in ('', 'key nosuchkey 1', 'key a 2', 'button back 1', 'wheel left', 'type hello'):
            with self.assertRaises(ValueError, msg=line):
                driver.events(line)

    def test_each_command_is_answered_after_its_events_are_written(self):
        written, answers = [], []
        driver.serve(['key a 1\n', '\n', 'bogus\n', 'pointer 0 1\n'],
                     lambda frame: written.append(frame), lambda text: answers.append((text, len(written))))
        self.assertEqual([text.split()[0] for text, _ in answers], ['ok', 'error', 'ok'])
        self.assertEqual([count for _, count in answers], [2, 2, 5])


class Qcodes(unittest.TestCase):
    """Every key the desktop check presses is one the driver knows, as the
    Linux key QEMU makes of it."""

    def test_linux_keys_for_the_common_qcodes(self):
        expected = {'esc': 1, '1': 2, '0': 11, 'q': 16, 'a': 30, 'z': 44, 'm': 50, 'ret': 28, 'spc': 57,
                    'shift': 42, 'ctrl': 29, 'alt': 56, 'meta_l': 125, 'sysrq': 99, 'f1': 59, 'f3': 61,
                    'f10': 68, 'f11': 87, 'f12': 88, 'up': 103, 'down': 108, 'left': 105, 'right': 106,
                    'home': 102, 'end': 107, 'backspace': 14, 'tab': 15, 'dot': 52, 'equal': 13,
                    'bracket_right': 27, 'backslash': 43}
        self.assertEqual({name: driver.QCODES[name] for name in expected}, expected)

    def test_every_key_the_scenarios_press(self):
        sources = '\n'.join(path.read_text() for path in
                            [HERE / 'desktop_session.py', HERE / 'desktop_suite.py', *(HERE / 'scenarios').glob('*.py')])
        literal = re.compile(r"'([a-z0-9_]+)'")
        pressed = set()
        for call in re.findall(r'(?:\.key|opened|summon_with|press)\(([^)]*)\)', sources):
            pressed |= set(literal.findall(call))
        for text in ['abcdefghijklmnopqrstuvwxyz0123456789', ''.join(desktop_session.QMP_PUNCTUATION)]:
            for chord in desktop_session.qmp_keys_for_text(text):
                pressed |= set(chord)
        pressed -= {'theme', 'name'}  # words in those calls that are no key
        self.assertTrue({'meta_l', 'sysrq', 'ret', 'esc', 'f3'} <= pressed)
        self.assertEqual(sorted(pressed - set(driver.QCODES)), [])

    def test_the_driver_needs_only_the_standard_library(self):
        imports = re.findall(r'^import (\w+)|^from (\w+)', (HERE / 'uinput_driver.py').read_text(), re.M)
        self.assertEqual({a or b for a, b in imports}, {'fcntl', 'os', 'struct', 'sys', 'time'})


if __name__ == '__main__':
    unittest.main()
