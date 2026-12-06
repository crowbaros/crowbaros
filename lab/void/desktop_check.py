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

With `--target hardware` it runs the same scenarios on a real machine named
at run time in `CROWBAR_HARDWARE`, whose disk holds a freshly written lab
build (`hardware.py`). It builds nothing, and skips the scenarios only the VM
can run, each with its reason.
"""
import argparse
import json
from pathlib import Path
import sys

HERE = Path(__file__).resolve().parent
if str(HERE) not in sys.path:
    sys.path.insert(0, str(HERE))

import desktop_session  # noqa: E402
import desktop_suite  # noqa: E402
from desktop_suite import BY_NAME, SCENARIOS, SUITE, run_alone, run_suite, vm_only  # noqa: E402
import guest  # noqa: E402
import hardware  # noqa: E402
import scorecard  # noqa: E402

void_base = guest.void_base

# The Model the Agent's scenarios answer with: the stub, so a score moves only
# when CrowbarOS does.
MODEL = 'stub'


def scorecard_of(session, vm, only, evidence, kind='vm'):
    """The run's scorecard, from its results and the files its diagnostics
    kept: Fulcrum's log gives the renderer and the timings. `kind` is the
    target: `vm`, or `hardware`."""
    log_path = vm.work / 'compositor.log'
    compositor_log = log_path.read_text(errors='replace') if log_path.exists() else ''
    harness = session.harness or {'name': 'opencode', 'version': void_base.CFG['opencode_version'],
                                  'how': scorecard.PINNED_HOW}
    return scorecard.card(
        session.results, expected=[only] if only else [s.name for s in SUITE], begun=session.evidence.begun,
        # On real hardware, the scenarios' checkout may have changes the disk's build has not.
        commit=vm.revision, dirty=vm.dirty or getattr(vm, 'checkout_dirty', False), evidence=evidence,
        target=scorecard.target(compositor_log, kind),
        only=only, model=MODEL, harness=harness, timings=scorecard.timings(compositor_log),
        shots=scorecard.shots(vm.work))


def scenario_list():
    """The scenarios `--only` takes, as `--help` lists them."""
    def rows(scenarios):
        return [f'  {s.name:<24} {s.about}' for s in scenarios]
    return '\n'.join([
        'Scenarios, in the order the suite runs them. `--only <name>` runs one alone,',
        'after what it needs set up:',
        *rows(s for s in SCENARIOS if s.in_suite),
        '',
        'Scenarios only `--only` runs:',
        *rows(s for s in SCENARIOS if not s.in_suite),
    ])


def parser():
    result = argparse.ArgumentParser(description=__doc__, epilog=scenario_list(),
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    guest.add_arguments(result)
    result.add_argument('--only', choices=list(BY_NAME), metavar='NAME',
                        help="run one scenario, listed below, in place of the whole suite")
    result.add_argument('--target', choices=('vm', 'hardware'), default='vm',
                        help="where the scenarios run: a fresh copy of Base's image in QEMU (the default), "
                             f"or the real machine {hardware.DESTINATION} names, whose disk holds a freshly "
                             "written lab build")
    return result


def skips(target, only):
    """The scenarios the target cannot run, each with its reason: none on
    the VM, and on real hardware those only the VM can run."""
    if target == 'vm':
        return {}
    return {name: reason for name, reason in vm_only().items()
            if only == name or (not only and BY_NAME[name].in_suite)}


def main():
    command = parser()
    args = command.parse_args()
    on_hardware = args.target == 'hardware'
    if on_hardware and not args.build:
        command.error('--no-build is for the VM: real hardware runs the lab build written to its disk')
    runs = guest.ROOT / '.lab/void-desktop-checks'
    if on_hardware:
        vm = hardware.Machine.create(runs)
    else:
        # What building and booting the image need, before the build spends its time.
        void_base.preflight(vm=True, build=True)
        vm = guest.Guest.create(runs, 'crowbaros-desktop-check')
    session = desktop_session.DesktopSession(vm)
    skip = skips(args.target, args.only)
    # Whether the run is evidence: not with --no-build, nor on a disk built
    # from another commit than the scenarios.
    evidence = args.build
    try:
        if on_hardware:
            session.log(f'Evidence: {vm.work}, on real hardware, from the checkout at {vm.checkout}'
                        + (' with changes that were not committed' if vm.checkout_dirty else ''))
            # The disk must be a fresh lab build before anything on it changes.
            vm.start()
            session.log(vm.describe())
            if vm.build['commit'] != vm.checkout:
                # The scenarios are this checkout's; the programs, the disk's.
                evidence = False
                session.log(f'NOT EVIDENCE: the disk holds the build of {vm.build["commit"]}, and the scenarios '
                            f'come from {vm.checkout}. Write a lab build of this checkout to the disk')
            built = vm.build['programs']
            session.skip_checks = dict(desktop_suite.VM_DEVICES)
            session.skip_captures = dict(desktop_suite.SHOWS_THE_MACHINE)
            for name, reason in skip.items():
                session.log(f'Skipped on real hardware: {name}: {reason}')
        else:
            session.log(f'Evidence and new guest disk: {vm.work}')
            build_log = vm.work / 'build.log'
            if args.build:
                session.log(f"Building the image with Base's build; its output goes to {build_log}")
            else:
                session.log(guest.NOT_EVIDENCE)
            built = guest.build_base(build_log, build=args.build)
            vm.start()
            vm.wait_ssh()
        if args.only:
            run_alone(session, built, args.only, skip=skip)
        else:
            run_suite(session, built, skip=skip)
    except BaseException as error:
        # Whatever stopped the run, a person's Ctrl-C included: a run that
        # did not reach its end did not pass, and keeps its disk.
        error_text = session.redact(repr(error))
        if not session.failed():
            session.results.append({'scenario': session.scenario, 'name': 'smoke run completed',
                                    'passed': False, 'detail': error_text})
        session.log(f'FAIL: {error_text}')
        if not isinstance(error, Exception):
            raise
    finally:
        if vm.running():
            try:
                session.diagnostics()
            except Exception as error:
                # The results are written whatever the diagnostics met.
                session.log(f'Could not keep the diagnostics: {session.redact(repr(error))}')
            vm.stop()
        elif on_hardware:
            # The machine stays up either way; this drops SSH's record of it.
            vm.stop()
        results_name = 'results.json' if evidence else 'results-not-evidence.json'
        session.write_results(vm.work / results_name)
        # Which scenario took each capture.
        (vm.work / 'shots.json').write_text(json.dumps(session.shots, indent=1) + '\n')
        card_path = vm.work / ('scorecard.json' if evidence else 'scorecard-not-evidence.json')
        try:
            scorecard.write(card_path, scorecard_of(session, vm, args.only, evidence=evidence,
                                                    kind=getattr(vm, 'kind', 'vm')))
            session.log(f'Scorecard: {card_path}')
        except Exception as error:
            # The results stand without it, and the run still ends as it should.
            session.log(f'Could not write the scorecard: {error!r}')
        failed = len(session.failed())
        if not args.build:
            session.log(guest.NOT_EVIDENCE)
        if on_hardware and vm.touched:
            session.log('The machine keeps its disk, which this run may have changed: write a fresh lab build '
                        'to it before the next run.')
        elif on_hardware:
            session.log('The run changed nothing on the machine.')
        elif not failed and not vm.discard_disk():
            session.log('The guest did not stop, so its disk is kept.')
        session.log(session.summary(not_evidence=not evidence))
        session.log(f'{"Evidence" if evidence else "Not evidence"}: {vm.work}')
        session.close()
    return int(failed != 0)


if __name__ == '__main__':
    raise SystemExit(main())
