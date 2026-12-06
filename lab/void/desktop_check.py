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
from desktop_suite import BY_NAME, SCENARIOS, SUITE, run_alone, run_suite  # noqa: E402
import guest  # noqa: E402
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
        commit=vm.revision, dirty=vm.dirty, evidence=evidence, target=scorecard.target(compositor_log, kind),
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
    return result


def main():
    args = parser().parse_args()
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
        if args.only:
            run_alone(session, built, args.only)
        else:
            run_suite(session, built)
    except BaseException as error:
        # Whatever stopped the run, a person's Ctrl-C included: a run that
        # did not reach its end did not pass, and keeps its disk.
        error_text = repr(error)
        if not session.failed():
            session.results.append({'scenario': session.scenario, 'name': 'smoke run completed',
                                    'passed': False, 'detail': error_text})
        session.log(f'FAIL: {error_text}')
        if not isinstance(error, Exception):
            raise
    finally:
        if vm.running():
            session.diagnostics()
            vm.stop()
        results_name = 'results.json' if args.build else 'results-not-evidence.json'
        session.write_results(vm.work / results_name)
        card_path = vm.work / ('scorecard.json' if args.build else 'scorecard-not-evidence.json')
        try:
            scorecard.write(card_path, scorecard_of(session, vm, args.only, evidence=args.build))
            session.log(f'Scorecard: {card_path}')
        except Exception as error:
            # The results stand without it, and the run still ends as it should.
            session.log(f'Could not write the scorecard: {error!r}')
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
