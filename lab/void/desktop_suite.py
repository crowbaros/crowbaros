"""The desktop check's scenarios, by name, in the order the suite runs them.

`SCENARIOS` is the one registry: the suite runs `SUITE`, its scenarios in
order on one boot, and `desktop_check.py --only <name>` runs any one of them
alone. Each scenario has a short, stable name, says what it checks, and
names the setup steps it needs when it runs alone (`SETUP`). In the suite,
an earlier scenario leaves the desktop as the next one needs it, so the suite
runs no setup steps. Every check a scenario records names it, in
`results.json`.
"""
from dataclasses import dataclass
import itertools
import re
import time
from typing import Callable

import guest
from scenarios import (agent_surface, agent_threads, apps, default_apps, fulcrum, launcher_entries, lever_settings,
                       notifications, portal, screenshot, shell, snapshots)
from guest import Unsupported
from scorecard import SCENARIO_SKIPPED

SETTINGS_CLASS = 'com.crowbaros.StudioSettings'
# The dock's entries on the first display: Applications, Files, Chromium,
# Terminal, and Settings.
DOCK_Y = 935
TERMINAL_X = 680
SETTINGS_X = 720
# Two points in the middle of the first display, for moving the pointer
# between so that Fulcrum draws.
STILL_POINTS = ((640, 480), (660, 500))


def unlocked(session, state):
    """The lock screen the session starts behind, and the person's password
    typed into it."""
    session.wait('the session starts locked', lambda: session.snapshot().get('locked'))
    session.unlock()
    session.wait('the session unlocks', lambda: not session.snapshot().get('locked'))


def light(session, state):
    """The Light appearance saved in the person's preferences, as the suite
    leaves it from Studio Settings on, and the shell following it. What was
    saved is handed on as `saved`."""
    notifications.use_theme(session, 'light')
    state['saved'] = session.preferences()


def from_the_dock(session, x, app_class, name):
    """Opens an app from its dock entry, and waits for its window to take the
    keyboard."""
    session.click(x, DOCK_Y)
    window = session.wait(f'{name} opens from the dock',
                          lambda: next((c for c in session.snapshot()['clients'] if c['class'] == app_class), None))
    session.wait(f'{name} takes the keyboard', lambda: session.snapshot()['active']['address'] == window['address'])
    return window


def terminal(session, state):
    """A Terminal opened from the dock, as the compositor's restart opens it
    in the suite. Its window is handed on as `terminal`."""
    state['terminal'] = from_the_dock(session, TERMINAL_X, 'foot', 'Terminal')


def settings(session, state):
    """Studio Settings opened from the dock, as the suite leaves it open, and
    drawn: Fulcrum has reported its commits. Fulcrum reports only as
    something commits or it draws a frame, and no sooner than five seconds
    after its last report, so a window that opens just after a report and
    then keeps still would go unreported. Each look moves the pointer first,
    which makes Fulcrum draw."""
    from_the_dock(session, SETTINGS_X, SETTINGS_CLASS, 'Studio Settings')
    looks = itertools.count()

    def reported():
        session.point(*STILL_POINTS[next(looks) % len(STILL_POINTS)])
        return re.search(
            re.escape(SETTINGS_CLASS) + r': [1-9]',
            session.run("grep 'commits so far' /var/log/crowbar-compositor.log | tail -1 || true"))

    session.wait('Fulcrum reports what Studio Settings drew', reported)


def second_display(session, state):
    """A second display plugged in to the right of the first, as the Agent's
    surface scenario leaves it. A target that cannot plug one in runs the
    scenario on one display, and the log says why."""
    connected = session.count('output connected name=Virtual-2')
    try:
        session.plug_display(1, 1024, 768)
    except Unsupported as reason:
        session.log(f'SETUP: no second display: {reason}')
        return
    session.wait('the second display comes up', lambda: session.count('output connected name=Virtual-2') > connected)
    session.displays({'op': 'configure_output', 'name': 'Virtual-2', 'x': 1280, 'y': 0})
    session.wait('the second display is to the right of the first', lambda: any(
        o['name'] == 'Virtual-2' and o['x'] == 1280 for o in session.displays({'op': 'outputs'})['outputs']))
    # The shell's layers come up on the new display.
    time.sleep(2)


# What a scenario run alone may need set up first, in the order the steps run.
SETUP = {
    'unlocked': unlocked,
    'light': light,
    'terminal': terminal,
    'settings': settings,
    'second-display': second_display,
}


@dataclass(frozen=True)
class Scenario:
    """One scenario: its name, what it checks, how it runs, and the setup steps
    it needs when it runs alone. `run(session, state)` reads what an earlier
    scenario or a setup step handed on from `state`, and puts there what it
    hands on itself. `leaves` names the setup steps that stand in for it when
    the suite skips it: what it leaves that a scenario after it counts on."""

    name: str
    about: str
    run: Callable
    needs: tuple = ('unlocked',)
    in_suite: bool = True
    leaves: tuple = ()
    # Why only the VM can run it, for a scenario that needs what QEMU alone
    # does; empty for one that runs on real hardware too.
    vm_only: str = ''


def _compositor_restart(session, state):
    state['terminal'] = fulcrum.compositor_restart(session)


def _settings_appearance(session, state):
    _, state['saved'] = apps.studio_settings_appearance_flow(session, state['terminal'])


def _default_apps(session, state):
    default_apps.packages(session)
    default_apps.playback(session)


def _lever_settings_install(session, state):
    # Its controls were measured inside Lever Settings' window, which Fulcrum
    # centres: on a display of another size the window is elsewhere, or
    # smaller, and a point placed on the display misses them. Until they are
    # found from the window's tree, the scenario is skipped there.
    first = session.layout()[0]
    if (first['width'], first['height']) != (guest.LAB_WIDTH, guest.LAB_HEIGHT):
        session.skip(SCENARIO_SKIPPED,
                     f"its controls were measured in Lever Settings' window on the lab's {guest.LAB_WIDTH} by "
                     f"{guest.LAB_HEIGHT} display, and this display is {first['width']} by {first['height']}")
        return
    lever_settings.install_claude_code(session)


SCENARIOS = (
    Scenario('boot-lock', "The session starts locked, Base's boot checks pass, and only the password unlocks it",
             lambda session, state: shell.boot_lock_and_base_checks(session, state['built']), needs=(),
             leaves=('unlocked',)),
    Scenario('default-apps', 'Packages installs, updates, and removes; Files plays audio and video',
             _default_apps),
    Scenario('apps-dark', 'Editor, Monitor, Viewer, Packages, Calculator, Theme Studio, and the pickers, in Dark',
             lambda session, state: apps.run_theme_apps(session, 'dark')),
    Scenario('screenshot-dark', 'The screenshot overlay saves and copies a region, a window, and a display, in Dark',
             lambda session, state: screenshot.captures(session, 'dark')),
    Scenario('notifications-dark', 'Notification cards show, dismiss, and drop while locked, in Dark',
             lambda session, state: notifications.notification_cards(session, 'dark')),
    Scenario('popovers-and-locks', 'The launcher, Quick Settings, the Calendar, and every way to lock',
             lambda session, state: shell.launcher_popovers_and_locks(session)),
    Scenario('compositor-restart', "The compositor's service restarts, and the desktop comes back locked",
             _compositor_restart, leaves=('terminal',)),
    Scenario('settings-appearance', 'Studio Settings previews, saves, and undoes an appearance; the bar keeps up',
             _settings_appearance, needs=('unlocked', 'terminal'), leaves=('settings', 'light')),
    Scenario('identities', "Each process runs as its own account and inherits nothing it shouldn't",
             lambda session, state: fulcrum.identities(session), needs=('unlocked', 'terminal', 'settings')),
    Scenario('socket-refusals', "Trusted sockets and the person's own socket refuse anyone else",
             lambda session, state: fulcrum.socket_refusals(session)),
    Scenario('display-bridge', 'The display bridge applies and restores outputs, input, and power',
             lambda session, state: fulcrum.display_bridge(session)),
    Scenario('between-apps', 'Copy and paste, the primary selection, and drag and drop, between apps',
             lambda session, state: fulcrum.between_apps(session)),
    Scenario('shell-restart', 'The shell restarts, and the apps keep running',
             lambda session, state: shell.shell_restart_check(session), needs=('unlocked', 'terminal')),
    Scenario('rendering-idle', 'Fulcrum records what it draws, and a still desktop draws nothing',
             lambda session, state: fulcrum.rendering_and_idle(session), needs=('unlocked', 'settings')),
    Scenario('display-unplugged', 'The only display is unplugged and plugged in again',
             lambda session, state: fulcrum.display_unplugged(session), needs=('unlocked', 'terminal'),
             vm_only="it unplugs the display by forcing QEMU's connector off and raising QEMU's hotplug "
                     'event, which a real display has no way to do from software'),
    Scenario('reboot-persistence', 'What the person saved survives a reboot; the popovers and OSD, in Light',
             lambda session, state: shell.reboot_persistence_and_light_popovers(session, state['saved']),
             needs=('unlocked', 'light')),
    Scenario('apps-light', 'Editor, Monitor, Viewer, Packages, Calculator, Theme Studio, and the pickers, in Light',
             lambda session, state: apps.run_theme_apps(session, 'light'), needs=('unlocked', 'light')),
    Scenario('screenshot-light', 'The screenshot overlay saves and copies a region, a window, and a display, in Light',
             lambda session, state: screenshot.captures(session, 'light'), needs=('unlocked', 'light')),
    Scenario('notifications-light', 'Notification cards show, dismiss, and drop while locked, in Light',
             lambda session, state: notifications.notification_cards(session, 'light'), needs=('unlocked', 'light')),
    Scenario('settings-pages', "Every page of Studio Settings loads what it shows, in Light and in Dark",
             lambda session, state: apps.studio_settings_pages_flow(session, state['built']),
             needs=('unlocked', 'light')),
    Scenario('files-archive', 'Files makes a zip and a tar.zst archive and extracts each',
             lambda session, state: apps.files_archive_roundtrip(session)),
    Scenario('files-transfers', 'Files moves a cut from another app, and drags files between its windows',
             lambda session, state: apps.files_transfers(session)),
    Scenario('files-and-browser', 'Files and Chromium are the defaults, and open from the dock',
             lambda session, state: apps.files_and_browser_defaults(session)),
    Scenario('agent-surface', "Super+Space brings the Agent's surface up and puts it away, on one display or two",
             lambda session, state: agent_surface.agent_surface(session), needs=('unlocked', 'light'),
             leaves=('second-display',)),
    Scenario('lever-idle', "The drawer reaches Lever, idle with OpenCode configured and not started",
             lambda session, state: agent_surface.agent_reached_lever_idle(session)),
    Scenario('agent-threads', 'Threads in the drawer, on Lever and OpenCode, against the stub Model',
             lambda session, state: agent_threads.agent_drawer_thread(session),
             needs=('unlocked', 'terminal', 'settings', 'second-display')),
    Scenario('snapshots', 'A snapshot is taken, a rollback staged, and the selected system boots',
             lambda session, state: snapshots.rollback(session)),
    Scenario('portal', "The portal's appearance and file picker, for an app that asks",
             lambda session, state: portal.portal(session), in_suite=False),
    Scenario('launcher', "The person's own launcher entry, with its icon, in Dark and in Light",
             lambda session, state: launcher_entries.launcher_entries(session), in_suite=False),
    Scenario('lever-settings-install', 'Claude Code installs from Lever Settings; the guest needs the network',
             _lever_settings_install, in_suite=False),
)
SUITE = tuple(scenario for scenario in SCENARIOS if scenario.in_suite)
BY_NAME = {scenario.name: scenario for scenario in SCENARIOS}


# Checks that hold the VM's own devices to be there or not, by name, each with
# why a real machine skips it: its devices are its own.
VM_DEVICES = {
    'Settings Network page loads Ethernet and calm Wi-Fi unavailable state':
        "it expects the VM's one Ethernet card and no Wi-Fi",
    'Settings Bluetooth page shows calm unavailable state without adapter':
        "it expects the VM's lack of a Bluetooth adapter",
}


# Captures that may show a real machine's network or what it is, by a word in
# their name, each with why a real machine skips it: they would put the
# machine's addresses and network names in the run's directory.
SHOWS_THE_MACHINE = {
    'quick-settings': "Quick Settings may show the machine's network",
    'settings-network': "the Network page may show the machine's addresses and network names",
    'settings-bluetooth': "the Bluetooth page may show the machine's adapter and devices",
    'settings-sound': "the Sound page names the machine's audio devices",
    'settings-about': 'the About page shows what the machine is',
    'settings-displays': "the Displays page shows each monitor's maker, model, and serial",
    'osd-light': 'Quick Settings is still open behind the OSD',
}


def start(session):
    """The target's keyboard, pointer, and captures, and the shell ready."""
    session.connect()
    session.ready()


def vm_only():
    """Each scenario only the VM can run, with the reason: what a target
    that is not the VM skips."""
    return {scenario.name: scenario.vm_only for scenario in SCENARIOS if scenario.vm_only}


def skipped(session, name, reason):
    """A scenario the target cannot run: it begins, records the one skipped
    check that says why, and runs nothing."""
    session.begin_scenario(name)
    session.skip(SCENARIO_SKIPPED, reason)


def checked(skip):
    """The scenarios a target skips, each with its reason, refused before
    the guest is touched if a name is unknown or a reason empty."""
    skip = skip or {}
    for name, reason in skip.items():
        if name not in BY_NAME:
            raise KeyError(name)
        if not reason:
            raise ValueError(f'a skip of {name!r} needs its reason')
    return skip


def run_suite(session, built, skip=None):
    """Run Base's boot checks and every desktop scenario in order, on one
    boot. A failed check ends the run. `skip` names the scenarios the target
    cannot run, each with the reason, and they are recorded as skipped. The
    setup steps a skipped scenario `leaves` run in its place, so the scenarios
    after it find the desktop, and what it hands on, as they count on."""
    skip = checked(skip)
    for name in skip:
        if not BY_NAME[name].in_suite:
            raise KeyError(name)
    start(session)
    state = {'built': built}
    for scenario in SUITE:
        if scenario.name in skip:
            skipped(session, scenario.name, skip[scenario.name])
            for step in scenario.leaves:
                SETUP[step](session, state)
            continue
        session.begin_scenario(scenario.name)
        scenario.run(session, state)


def run_alone(session, built, name, skip=None):
    """Run one scenario alone: what it needs set up, then its checks. When
    `skip` names it, with the reason, it is recorded as skipped."""
    scenario = BY_NAME[name]
    skip = checked(skip)
    if name in skip:
        skipped(session, name, skip[name])
        return
    start(session)
    state = {'built': built}
    session.begin_scenario(name)
    for step in scenario.needs:
        session.log(f'SETUP: {step}')
        SETUP[step](session, state)
    scenario.run(session, state)
