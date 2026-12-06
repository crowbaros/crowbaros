#!/usr/bin/env python3
"""The desktop check: Base's image, booted under UEFI, driven as a person would.

Run: lab/void/desktop_check.py
It builds the image with Base's one command, `base/void_base.py build
--lab-account`, which keeps its Void roots and Cargo target in .lab/base as a
cache. Every run then owns a new directory under .lab/void-desktop-checks,
with its own copy of the disk, firmware variables, SSH port, and Unix VNC and
QMP sockets. It boots that copy through the firmware and GRUB, as a person's
machine would, runs Base's boot checks and the desktop checks, and never
touches Base's own disk. Failure leaves logs, screenshots, and the disk in
place.
"""
import argparse
from pathlib import Path
import sys

HERE = Path(__file__).resolve().parent
if str(HERE) not in sys.path:
    sys.path.insert(0, str(HERE))

import desktop_session  # noqa: E402
import guest  # noqa: E402
from scenarios import agent_surface, agent_threads, apps, default_apps, fulcrum, launcher_entries, lever_settings, notifications, portal, screenshot, shell, snapshots  # noqa: E402

void_base = guest.void_base


def run_suite(session, built):
    """Run every Base boot check and desktop scenario in sequence."""
    session.qmp = session.guest.qmp()
    session.ready()
    shell.boot_lock_and_base_checks(session, built)
    default_apps.packages(session)
    default_apps.playback(session)
    apps.run_theme_apps(session, 'dark')
    screenshot.captures(session, 'dark')
    notifications.notification_cards(session, 'dark')
    shell.launcher_popovers_and_locks(session)
    terminal = fulcrum.compositor_restart(session)
    settings, saved = apps.studio_settings_appearance_flow(session, terminal)
    fulcrum.identities(session)
    fulcrum.socket_refusals(session)
    fulcrum.display_bridge(session)
    fulcrum.between_apps(session)
    shell.shell_restart_check(session)
    fulcrum.rendering_and_idle(session)
    fulcrum.display_unplugged(session)
    shell.reboot_persistence_and_light_popovers(session, saved)
    apps.run_theme_apps(session, 'light')
    screenshot.captures(session, 'light')
    notifications.notification_cards(session, 'light')
    apps.studio_settings_pages_flow(session, settings, built)
    apps.files_archive_roundtrip(session)
    apps.files_transfers(session)
    apps.files_and_browser_defaults(session)
    agent_surface.agent_surface(session)
    agent_surface.agent_reached_lever_idle(session)
    agent_threads.agent_drawer_thread(session)
    snapshots.rollback(session)


def run_portal(session, built):
    """Unlock, and run the portal's scenario alone (`--only portal`)."""
    session.qmp = session.guest.qmp()
    session.ready()
    session.wait('the session starts locked', lambda: session.snapshot().get('locked'))
    session.unlock()
    session.wait('the session unlocks', lambda: not session.snapshot().get('locked'))
    portal.portal(session)


def run_launcher_entries(session, built):
    """Unlock, and run the person's launcher entry alone (`--only launcher`)."""
    session.qmp = session.guest.qmp()
    session.ready()
    session.wait('the session starts locked', lambda: session.snapshot().get('locked'))
    session.unlock()
    session.wait('the session unlocks', lambda: not session.snapshot().get('locked'))
    launcher_entries.launcher_entries(session)


def run_default_apps(session, built):
    """Unlock and check package transactions and media playback."""
    session.qmp = session.guest.qmp()
    session.ready()
    session.wait('the session starts locked', lambda: session.snapshot().get('locked'))
    session.unlock()
    session.wait('the session unlocks', lambda: not session.snapshot().get('locked'))
    default_apps.packages(session)
    default_apps.playback(session)


def run_lever_settings_install(session, built):
    """Unlock and install Claude Code from Lever Settings (`--only lever-settings-install`)."""
    session.qmp = session.guest.qmp()
    session.ready()
    session.wait('the session starts locked', lambda: session.snapshot().get('locked'))
    session.unlock()
    session.wait('the session unlocks', lambda: not session.snapshot().get('locked'))
    lever_settings.install_claude_code(session)


def run_snapshots(session, built):
    """Verify snapshot confirmation and the next boot on a disposable disk."""
    snapshots.rollback(session)


# What `--only` may run in place of the whole suite.
ONLY = {'default-apps': run_default_apps, 'portal': run_portal, 'launcher': run_launcher_entries,
        'lever-settings-install': run_lever_settings_install, 'snapshots': run_snapshots}


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    guest.add_arguments(parser)
    parser.add_argument('--only', choices=sorted(ONLY),
                        help="run one scenario in place of Base's boot checks and the rest")
    args = parser.parse_args()
    # What building and booting the image need, before the build spends its time.
    void_base.preflight(vm=True, build=True)
    vm = guest.Guest.create(guest.ROOT / '.lab/void-desktop-checks', 'crowbaros-desktop-check')
    session = desktop_session.DesktopSession(vm)
    session.log(f'Evidence and new guest disk: {vm.work}')
    try:
        build_log = vm.work / 'build.log'
        if args.build:
            session.log(f"Building the image with Base's build; its output goes to {build_log}")
        else:
            session.log(guest.NOT_EVIDENCE)
        built = guest.build_base(build_log, build=args.build)
        vm.start()
        vm.wait_ssh()
        (ONLY[args.only] if args.only else run_suite)(session, built)
    except BaseException as error:
        # Whatever stopped the run, a person's Ctrl-C included: a run that
        # did not reach its end did not pass, and keeps its disk.
        error_text = repr(error)
        if all(row['passed'] for row in session.results):
            session.results.append({'name': 'smoke run completed', 'passed': False, 'detail': error_text})
        session.log(f'FAIL: {error_text}')
        if not isinstance(error, Exception):
            raise
    finally:
        if vm.running():
            session.diagnostics()
            vm.stop()
        results_name = 'results.json' if args.build else 'results-not-evidence.json'
        session.write_results(vm.work / results_name)
        failed = len(session.failed())
        if not args.build:
            session.log(guest.NOT_EVIDENCE)
        if not failed and not vm.discard_disk():
            session.log('The guest did not stop, so its disk is kept.')
        session.log(session.summary(not_evidence=not args.build))
        session.log(f'{"Evidence" if args.build else "Not evidence"}: {vm.work}')
        session.close()
    return int(failed != 0)


if __name__ == '__main__':
    raise SystemExit(main())
