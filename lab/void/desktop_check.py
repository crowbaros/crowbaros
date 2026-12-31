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
place. `--only` takes several scenarios, separated by commas, and boots each
in a run of its own from one fresh build.
"""
import argparse
from contextlib import closing, contextmanager
import json
from pathlib import Path
import signal
import sys

if (here := str(Path(__file__).resolve().parent)) not in sys.path:
    sys.path.insert(0, here)

import batch
import desktop_session
import guest
from scenarios import machine_activity, project_capacity, project_search, visual_work
from scenarios import agent_recordings, agent_surface, agent_threads, apps, compact_notifications, date_time, default_apps, documents, drawer, fulcrum, launcher_entries, lever_settings, notifications, portal, recording, screenshot, shell, snapshots, text_size, time_format
from scenarios import alternatives, archive_windows, assignment_recovery, delegate_copies, task_messages, task_workspace
from scenarios import drafts, file_links, forks, group_stop, launcher_agent, linked_goals, linked_projects, paired_threads, project_archive, project_desktop, project_history, project_launch, project_moves, project_organization, project_preferences, selective_undo, side, thread_links, turn_changes, viewer_actions, viewer_originals, windows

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


def unlock_desktop(session):
    session.qmp = session.guest.qmp()
    session.ready()
    session.wait('the session starts locked', lambda: session.snapshot().get('locked'))
    session.unlock()
    session.wait('the session unlocks', lambda: not session.snapshot().get('locked'))


def check_programs(session, built, programs, label):
    paths = ' '.join('/usr/local/bin/' + name for name in programs)
    digests = session.run('sha256sum ' + paths).splitlines()
    session.check(label, all(f'{built[name]}  /usr/local/bin/{name}' in digests for name in programs))


def run_appearance(session, built):
    unlock_desktop(session)
    check_programs(session, built, ('crowbaros-studio-settings', 'crowbaros-shell', 'crowbar-compositor',
                                    'crowbar-launcher', 'crowbar'),
                   'Studio Settings, shell, Fulcrum, launcher service and crowbar match the build')
    settings = apps.launch_settings(session, 'Dark', shortcut=True)
    apps.appearance_choices(session, settings, review=True)


def run_windows(session, built):
    unlock_desktop(session)
    check_programs(session, built, ('crowbaros-studio-settings', 'crowbaros-shell', 'crowbar-compositor',
                                    'crowbar-launcher', 'crowbar', 'crowbaros-editor', 'crowbaros-files'),
                   'Studio Settings, shell, Fulcrum, launcher, actions, Editor and Files match the build')
    windows.run(session)


def run_drawer(session, built, scenario=drawer):
    unlock_desktop(session)
    check_programs(session, built, ('crowbaros-shell', 'crowbar-compositor', 'crowbar-lever', 'crowbar-agent', 'crowbar-launcher'),
                   'Shell, Fulcrum, Lever, the terminal client and the launcher service match the build')
    scenario.run(session)


def run_machine_activity(session, built):
    run_drawer(session, built, machine_activity)


def run_launcher_agent(session, built):
    run_drawer(session, built, launcher_agent)


def run_drafts(session, built):
    run_drawer(session, built, drafts)


def run_assignment_recovery(session, built):
    run_drawer(session, built, assignment_recovery)


def run_delegate_copies(session, built):
    run_drawer(session, built, delegate_copies)


def run_forks(session, built):
    run_drawer(session, built, forks)


def run_group_stop(session, built):
    run_drawer(session, built, group_stop)


def run_task_messages(session, built):
    run_drawer(session, built, task_messages)


def run_task_workspace(session, built, scenario=task_workspace):
    unlock_desktop(session)
    check_programs(session, built, ('crowbaros-shell', 'crowbar-compositor', 'crowbar-lever', 'crowbar-agent',
                                    'crowbar-launcher', 'crowbar', 'crowbaros-files', 'crowbaros-editor'),
                   'Shell, Fulcrum, Lever, the terminal client, launcher, actions, Files and Editor match the build')
    scenario.run(session)


def run_alternatives(session, built):
    run_task_workspace(session, built, alternatives)


def run_project_history(session, built):
    run_drawer(session, built, project_history)


def run_project_preferences(session, built):
    unlock_desktop(session)
    check_programs(session, built, ('crowbaros-shell', 'crowbar-compositor', 'crowbar-lever', 'crowbaros-lever-settings',
                                    'crowbar-launcher'),
                   'Shell, Fulcrum, Lever, Lever Settings and the launcher service match the build')
    project_preferences.run(session)


def run_linked_goals(session, built):
    run_drawer(session, built, linked_goals)


def run_linked_projects(session, built):
    run_drawer(session, built, linked_projects)


def run_paired_threads(session, built):
    run_drawer(session, built, paired_threads)


def run_project_launch(session, built):
    run_drawer(session, built, project_launch)


def run_project_moves(session, built):
    run_drawer(session, built, project_moves)


def run_project_archive(session, built):
    run_drawer(session, built, project_archive)


def run_archive_windows(session, built):
    unlock_desktop(session)
    check_programs(session, built, ('crowbaros-shell', 'crowbar-compositor', 'crowbar-lever', 'crowbar-agent',
                                    'crowbaros-editor'),
                   'Shell, Fulcrum, Lever, the terminal client and Editor match the build')
    archive_windows.run(session)


def run_side(session, built):
    run_drawer(session, built, side)


def run_project_organization(session, built):
    run_drawer(session, built, project_organization)


def run_project_search(session, built):
    run_drawer(session, built, project_search)


def run_file_links(session, built):
    unlock_desktop(session)
    check_programs(session, built, ('crowbaros-shell', 'crowbar-compositor', 'crowbar-lever', 'crowbar-agent',
                                    'crowbar-launcher', 'crowbaros-files', 'crowbaros-editor'),
                   'The drawer, launcher, Files and Editor match the build')
    file_links.run(session)


def run_thread_links(session, built):
    run_drawer(session, built, thread_links)


def run_selective_undo(session, built):
    run_drawer(session, built, selective_undo)


def run_turn_changes(session, built):
    run_drawer(session, built, turn_changes)


def run_visual_work(session, built):
    run_drawer(session, built, visual_work)


def run_project_capacity(session, built):
    run_drawer(session, built, project_capacity)


def run_project_desktop(session, built):
    unlock_desktop(session)
    check_programs(session, built, ('crowbaros-shell', 'crowbar-compositor', 'crowbar-lever', 'crowbar-agent',
                                    'crowbar-launcher', 'crowbar', 'crowbaros-files', 'crowbaros-editor',
                                    'crowbaros-viewer'),
                   'The project desktop, Agent, launcher, actions and document apps match the build')
    project_desktop.run(session)


def run_editor(session, built):
    unlock_desktop(session)
    check_programs(session, built, ('crowbaros-editor', 'crowbaros-shell', 'crowbar-compositor'),
                   'Editor, shell and Fulcrum match the build')
    documents.editor(session)


def run_screenshot(session, built):
    unlock_desktop(session)
    check_programs(session, built, ('crowbaros-shell', 'crowbar-compositor', 'crowbaros-calc', 'crowbar-launcher'),
                   'Shell, Fulcrum, Calculator and the launcher match the build')
    for theme in ('dark', 'light'):
        notifications.use_theme(session, theme)
        screenshot.captures(session, theme)


def run_recording(session, built):
    unlock_desktop(session)
    check_programs(session, built, ('crowbar-recorder', 'crowbaros-shell', 'crowbar-compositor', 'crowbar',
                                    'crowbar-launcher'),
                   'The recorder, shell, Fulcrum, crowbar and the launcher match the build')
    for theme in ('dark', 'light'):
        notifications.use_theme(session, theme)
        _, mark = recording.records(session, theme)
    agent_recordings.run(session)
    recording.endings(session, mark)


def run_viewer(session, built):
    unlock_desktop(session)
    check_programs(session, built, ('crowbaros-viewer', 'crowbaros-shell', 'crowbar-compositor'),
                   'Viewer, shell and Fulcrum match the build')
    documents.viewer(session)


def run_viewer_actions(session, built, scenario=viewer_actions):
    unlock_desktop(session)
    check_programs(session, built, ('crowbaros-viewer', 'crowbaros-shell', 'crowbar-compositor',
                                    'crowbar-lever', 'crowbar-launcher', 'crowbar'),
                   'Viewer, shell, Fulcrum, Lever, launcher and crowbar match the build')
    scenario.run(session)


def run_viewer_originals(session, built):
    run_viewer_actions(session, built, viewer_originals)


def run_notifications(session, built, *, profile=None, case=None):
    unlock_desktop(session)
    programs = ('crowbaros-shell', 'crowbar-compositor', 'crowbar-notify', 'crowbar-probe')
    check_programs(session, built, programs, compact_notifications.BUILD_CHECK)
    if profile == 'compact':
        cases = compact_notifications.compact(session, case)
        compact_notifications.recording(session.work, cases)
        return cases
    for theme in ('dark', 'light'):
        notifications.notification_cards(session, theme)


def run_portal(session, built):
    """Unlock, and run the portal's scenario alone (`--only portal`)."""
    unlock_desktop(session)
    portal.portal(session)


def run_text_size(session, built):
    """Unlock, and run the text size scenario alone (`--only text-size`)."""
    unlock_desktop(session)
    check_programs(session, built, ('crowbaros-shell', 'crowbar-compositor', 'crowbar-launcher',
                                    'crowbaros-studio-settings', 'crowbar-portal', 'crowbar'),
                   'The shell, Fulcrum, launcher service, Studio Settings, portal and crowbar match the build')
    text_size.text_size(session)


def run_time_format(session, built):
    """Unlock, and run the time format scenario alone (`--only time-format`)."""
    unlock_desktop(session)
    check_programs(session, built, ('crowbaros-shell', 'crowbar-launcher', 'crowbar'),
                   'The shell, launcher service and crowbar match the build')
    time_format.time_format(session)


def run_launcher_entries(session, built):
    unlock_desktop(session)
    check_programs(session, built, ('crowbaros-shell', 'crowbar-compositor', 'crowbar-launcher',
                                    'crowbaros-studio-settings', 'crowbaros-lever-settings'),
                   'The shell, Fulcrum, launcher service and both Settings apps match the build')
    launcher_entries.launcher_entries(session)


def run_date_time(session, built):
    """Unlock, and change the time zone as a person and as a thread (`--only date-time`)."""
    unlock_desktop(session)
    check_programs(session, built, ('crowbaros-shell', 'crowbaros-studio-settings', 'crowbar-launcher',
                                    'crowbar-helpers', 'crowbar', 'crowbar-notify', 'crowbar-zone-suggestions'),
                   'The shell, Studio Settings, launcher, helpers, crowbar, notify and zone suggestions match the build')
    date_time.date_time(session)


def run_default_apps(session, built):
    """Unlock and check package transactions and media playback."""
    unlock_desktop(session)
    default_apps.packages(session)
    default_apps.playback(session)


def run_lever_settings_install(session, built):
    """Unlock and install Claude Code from Lever Settings (`--only lever-settings-install`)."""
    unlock_desktop(session)
    lever_settings.install_claude_code(session)


def run_snapshots(session, built):
    """Verify snapshot confirmation and the next boot on a disposable disk."""
    snapshots.rollback(session)


ONLY = {'appearance': run_appearance, 'archive-windows': run_archive_windows,
        'date-time': run_date_time, 'default-apps': run_default_apps, 'delegate-copies': run_delegate_copies,
        'drawer': run_drawer,
        'assignment-recovery': run_assignment_recovery, 'task-messages': run_task_messages,
        'task-workspace': run_task_workspace, 'alternatives': run_alternatives,
        'drafts': run_drafts, 'editor': run_editor, 'file-links': run_file_links, 'forks': run_forks, 'group-stop': run_group_stop,
        'portal': run_portal, 'launcher': run_launcher_entries, 'launcher-agent': run_launcher_agent,
        'machine-activity': run_machine_activity, 'project-capacity': run_project_capacity,
        'project-archive': run_project_archive, 'project-desktop': run_project_desktop, 'project-history': run_project_history,
        'linked-projects': run_linked_projects, 'linked-goals': run_linked_goals, 'paired-threads': run_paired_threads,
        'project-launch': run_project_launch, 'project-moves': run_project_moves,
        'project-organization': run_project_organization,
        'project-search': run_project_search,
        'lever-settings-install': run_lever_settings_install, 'snapshots': run_snapshots,
        'project-preferences': run_project_preferences,
        'notifications': run_notifications, 'recording': run_recording, 'screenshot': run_screenshot, 'side': run_side,
        'text-size': run_text_size, 'time-format': run_time_format, 'thread-links': run_thread_links,
        'turn-changes': run_turn_changes, 'selective-undo': run_selective_undo, 'viewer': run_viewer, 'viewer-actions': run_viewer_actions,
        'viewer-originals': run_viewer_originals, 'visual-work': run_visual_work, 'windows': run_windows}


def routes(text):
    """The scenarios `--only` names, in order."""
    names = text.split(',')
    for name in names:
        if name not in ONLY:
            raise argparse.ArgumentTypeError(f"invalid choice: {name!r} (choose from {', '.join(sorted(ONLY))})")
    if len(set(names)) != len(names):
        raise argparse.ArgumentTypeError('name each scenario once')
    return names


def terminate(signum, _frame):
    raise SystemExit(128 + signum)


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    guest.add_arguments(parser)
    parser.add_argument('--only', type=routes, default=[], metavar='SCENARIO[,SCENARIO...]',
                        help="run these scenarios in place of Base's boot checks and the rest. Several share "
                             f"one fresh build, and each boots its own copy. Choose from {', '.join(sorted(ONLY))}")
    parser.add_argument('--profile', choices=['compact'],
                        help='exercise notifications at 640 × 400 from 100%% through 300%%')
    parser.add_argument('--case', choices=compact_notifications.CASES, metavar='THEME-PERCENT',
                        help='run just one compact notification case, for example dark-300')
    args = parser.parse_args()
    if args.case and args.profile != 'compact':
        parser.error('--case requires --profile compact')
    if args.profile and args.only != ['notifications']:
        parser.error('--profile compact requires --only notifications')
    if len(args.only) > 1:
        if not args.build:
            parser.error('several scenarios need a fresh build. Use --no-build with one')
        return run_batch(args.only)
    run = ONLY[args.only[0]] if args.only else run_suite

    def scenario(session, built):
        vm = session.guest
        if args.profile:
            session.log(f'Notification profile {args.profile} at {vm.revision} (dirty={vm.dirty})')
            cases = run(session, built, profile=args.profile, case=args.case)
            evidence = {'revision': vm.revision, 'dirty': vm.dirty, 'built': args.build,
                        'profile': args.profile, 'cases': cases}
            name = 'measurements.json' if args.build else 'measurements-not-evidence.json'
            (vm.work / name).write_text(json.dumps(evidence, indent=2) + '\n')
        else:
            run(session, built)

    return run_guest(args.build, scenario)


def run_batch(names):
    return stoppable(True, lambda: batch.run(names, lambda name, shared: run_check(True, ONLY[name], shared)))


def run_guest(build, scenario):
    return stoppable(build, lambda: run_check(build, scenario))


def stoppable(build, work):
    void_base.preflight(vm=True, build=build)
    previous = signal.signal(signal.SIGTERM, terminate)
    try:
        return work()
    finally:
        signal.signal(signal.SIGTERM, previous)


def run_check(build, scenario, shared=None):
    vm = guest.Guest.create(guest.ROOT / '.lab/void-desktop-checks', 'crowbaros-desktop-check')
    session = desktop_session.DesktopSession(vm)
    session.log(f'Evidence and new guest disk: {vm.work}')
    terminated = False
    try:
        build_log = vm.work / 'build.log'
        if shared:
            shared.attach(vm)
            session.log(f'Shared build {shared.image_sha256}, made once for this batch; its log is {shared.log}')
        elif build:
            session.log(f"Building the image with Base's build; its output goes to {build_log}")
        else:
            session.log(guest.NOT_EVIDENCE)
        built = shared.programs if shared else guest.build_base(build_log, build=build)
        if shared:
            vm.start(before_boot=shared.check)
        else:
            vm.start()
        vm.wait_ssh()
        scenario(session, built)
    except BaseException as error:
        # Catch BaseException (including Ctrl-C) so an aborted run records failure and keeps its disk.
        terminated = incomplete(session, error)
        if isinstance(error, batch.StaleBuild) or not isinstance(error, Exception):
            raise
    finally:
        try:
            if vm.running() and not terminated:
                session.diagnostics()
        except BaseException as error:
            incomplete(session, error)
            raise
        finally:
            with interruptions_held() as came:
                failed = finish(vm, session, build, came)
    return int(failed != 0)


def incomplete(session, error):
    """Record that `error` ended the run, and return whether it was SIGTERM."""
    terminated = isinstance(error, SystemExit) and error.code == 128 + signal.SIGTERM
    fail(session, 'SIGTERM' if terminated else repr(error))
    return terminated


def fail(session, reason):
    if all(row['passed'] for row in session.results):
        session.results.append({'name': 'smoke run completed', 'passed': False, 'detail': reason})
    session.log(f'FAIL: {reason}')


@contextmanager
def interruptions_held():
    """Hold SIGINT and SIGTERM back until the block ends, then act on the first
    that came. One that is ignored stays ignored. Yields the list of those that came."""
    came = []
    previous = {number: signal.signal(number, lambda number, _frame: came.append(number))
                for number in (signal.SIGINT, signal.SIGTERM) if signal.getsignal(number) != signal.SIG_IGN}
    try:
        yield came
    finally:
        for number, handler in previous.items():
            signal.signal(number, handler)
        if came:
            signal.raise_signal(came[0])


def finish(vm, session, build, came):
    """Stop the guest, write the results, let go of the run and return how many
    checks failed. Every wait in it has a limit."""
    with closing(vm), closing(session):
        try:
            if vm.running():
                vm.stop()
        finally:
            if vm.running():
                fail(session, 'The guest did not stop, so its disk is kept.')
            results = vm.work / ('results.json' if build else 'results-not-evidence.json')
            if not came:
                session.write_results(results)
            if came:
                fail(session, signal.Signals(came[0]).name)
                session.write_results(results)
        failed = len(session.failed())
        if not build:
            session.log(guest.NOT_EVIDENCE)
        if not failed and not came:
            vm.discard_disk()
        session.log(session.summary(not_evidence=not build))
        session.log(f'{"Evidence" if build else "Not evidence"}: {vm.work}')
    return failed


if __name__ == '__main__':
    raise SystemExit(main())
