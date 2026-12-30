"""CI's scripts, tested on small repositories and against the real Cargo
workspace: `.github/workflows/classify.py` (which decides which jobs and
packages a change needs), `ci.yml` / `compositor.yml` structure, and the boot
job's step that gives the files its cached build was made from an old time."""
from contextlib import chdir, redirect_stdout
import hashlib
import io
import itertools
import json
import os
import random
import re
import runpy
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time
import tomllib
import unittest
from unittest.mock import patch

import check_python
import check_shell
import classify
from desktop_key import desktop_key
import lever_tests
import prune_builds
import verify

# Isolate git from host/system config so tests match CI runner defaults.
GIT_ENV = {'GIT_CONFIG_GLOBAL': os.devnull, 'GIT_CONFIG_SYSTEM': os.devnull,
           'GIT_AUTHOR_NAME': 'A test', 'GIT_AUTHOR_EMAIL': 'test@example.org',
           'GIT_COMMITTER_NAME': 'A test', 'GIT_COMMITTER_EMAIL': 'test@example.org'}

WORKFLOW_DIR = Path(__file__).resolve().parent
WORKFLOW = WORKFLOW_DIR / 'ci.yml'
COMPOSITOR_WORKFLOW = WORKFLOW_DIR / 'compositor.yml'
HARNESSES_WORKFLOW = WORKFLOW_DIR / 'harnesses.yml'
CLASSIFY = WORKFLOW_DIR / 'classify.py'
VERIFY = WORKFLOW_DIR / 'verify.py'
REPO_ROOT = WORKFLOW_DIR.parents[1]
INTERFACE_LEGS = ['Lint', 'Apps', 'Shell', 'Viewer', 'Desktop']
MEDIA_TOOLS = {
    'poppler-utils': {'pdfinfo', 'pdftoppm', 'pdftocairo', 'pdftotext'},
    'qpdf': {'qpdf'},
    'ffmpeg': {'ffmpeg', 'ffprobe'},
    'libvips-tools': {'vips', 'vipsheader'},
    'libheif-examples': {'heif-dec', 'heif-convert'},
    'libheif-plugin-libde265': {'heif-dec', 'heif-convert'},
    'libheif-plugin-dav1d': {'heif-dec', 'heif-convert'},
    'libjxl-tools': {'djxl'},
    'libmpv2': {'libmpv.so.2'},
}


def ci_sources(workflow):
    """The patterns a workflow gives the checkouts that build CrowbarOS."""
    lines = re.search(r'\n  CI_SOURCES: \|\n((?:(?: {4}.*)?\n)+)', workflow.read_text())[1]
    return ''.join(line[4:] or '\n' for line in lines.splitlines(keepends=True)).rstrip('\n') + '\n'


def step_script(name, workflow=WORKFLOW):
    """The `run` script of the step with this name."""
    lines = workflow.read_text().splitlines()
    step = next(i for i, line in enumerate(lines) if line.strip() == f'- name: {name}')
    run = next(i for i in range(step, len(lines)) if lines[i].strip() == 'run: |')
    indent = len(lines[run]) - len(lines[run].lstrip()) + 2
    script = []
    for line in lines[run + 1:]:
        if line.strip() and len(line) - len(line.lstrip()) < indent:
            break
        script.append(line[indent:])
    return '\n'.join(script)


class Changes(unittest.TestCase):
    """Runs `.github/workflows/classify.py` against a temporary git repo seeded
    with the real repository's Cargo.toml workspace manifests."""

    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.repo = Path(temporary.name) / 'repo'
        self.repo.mkdir()
        self.output = Path(temporary.name) / 'output'
        self.env = {'PATH': os.environ['PATH'], 'HOME': temporary.name, 'LC_ALL': 'C.UTF-8', **GIT_ENV}
        self.git('init', '-q', '-b', 'main')

        # Copy live workspace Cargo manifests so tests verify the exact dependency graph.
        root_toml = REPO_ROOT / 'Cargo.toml'
        shutil.copy2(root_toml, self.repo / 'Cargo.toml')
        members = tomllib.loads(root_toml.read_text())['workspace']['members']
        for member in members:
            dst = self.repo / member / 'Cargo.toml'
            dst.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(REPO_ROOT / member / 'Cargo.toml', dst)
        (self.repo / '.github/workflows').mkdir(parents=True, exist_ok=True)
        shutil.copy2(CLASSIFY, self.repo / '.github/workflows/classify.py')
        shutil.copy2(VERIFY, self.repo / '.github/workflows/verify.py')

        self.first = self.commit({
            'README.md': 'CrowbarOS\n',
            'docs/VISION.md': 'The vision\n',
            'base/void_base.py': 'print("Base")\n' * 20,
            'compositor/src/main.rs': 'fn main() {}\n' * 20,
            'lever/src/main.rs': 'fn main() {}\n' * 20,
            'libs/crowbar-actions/cli/src/main.rs': 'fn main() {}\n' * 20,
            'lab/void/guest.py': 'print("the guest")\n' * 20,
        })

    def git(self, *args):
        return subprocess.run(['git', *args], cwd=self.repo, env=self.env, check=True,
                              capture_output=True, text=True).stdout.strip()

    def commit(self, files=(), moves=()):
        """Commits these files' contents and these moves, and returns the commit."""
        for path, text in dict(files).items():
            (self.repo / path).parent.mkdir(parents=True, exist_ok=True)
            (self.repo / path).write_text(text)
        for old, new in moves:
            (self.repo / new).parent.mkdir(parents=True, exist_ok=True)
            self.git('mv', old, new)
        self.git('add', '-A')
        self.git('commit', '-q', '-m', 'a change')
        return self.git('rev-parse', 'HEAD')

    def needs(self, *, cli=False, **event):
        """What classify.py reports for a pull request, push, or weekly schedule."""
        self.output.write_text('')
        env = dict(
            self.env,
            GITHUB_OUTPUT=str(self.output),
            EVENT=event.get('event', 'pull_request' if 'head' in event else 'push'),
            PR_BASE=event.get('base', ''),
            PR_HEAD=event.get('head', ''),
            PASSED=event.get('before', ''),
            AFTER=event.get('after', ''),
        )
        if cli:
            self.log = subprocess.run(
                [sys.executable, '.github/workflows/classify.py'],
                cwd=self.repo, env=env, check=True, capture_output=True, text=True,
            ).stdout
        else:
            env['CLASSIFY_REPO'] = str(self.repo)
            with patch.dict(os.environ, env, clear=True), redirect_stdout(io.StringIO()) as log:
                classify.main()
            self.log = log.getvalue()
        outputs = dict(line.split('=', 1) for line in self.output.read_text().splitlines())
        self.interface_legs = [leg['suite'] for leg in json.loads(outputs.pop('interface_legs'))]
        self.rust_legs = json.loads(outputs.pop('rust_legs'))
        self.sandbox_only = outputs.pop('sandbox_only')
        return outputs

    def test_docs_alone_need_no_job(self):
        head = self.commit({
            'docs/VISION.md': 'The vision, amended\n',
            'README.md': 'CrowbarOS, again\n',
            'lever/client/README.md': 'The terminal client docs\n',
            'hone/README.md': 'Hone setup\n',
        })
        self.assertEqual(self.needs(cli=True, base=self.first, head=head), {
            'code': 'false', 'lab_scripts': 'false', 'compositor': 'false',
            'boot': 'false', 'rust_packages': '', 'interface_packages': '', 'saved_appearance': 'false',
            'spelling_desktop': 'false', 'verify_packages': '', 'hone': 'false',
        })

    def test_no_merge_is_left_out_whichever_runs_pass_fail_or_are_replaced(self):
        commits = [self.commit({f'merges/{n}': 'merged\n'}) for n in range(12)]
        for seed in range(40):
            pick = random.Random(seed)
            passed, covered = [], set()
            for n, head in enumerate(commits):
                outcome = pick.choice(['passed', 'failed', 'replaced'])
                if outcome == 'replaced':
                    continue
                listed = pick.sample(passed, len(passed)) + ['0' * 40]
                paths, full = classify.changed_files(self.repo, {
                    'EVENT': 'push', 'AFTER': head, 'PASSED': ' '.join(listed)})
                self.assertEqual(full, not passed)
                if outcome == 'passed':
                    passed.append(head)
                    covered.update(paths)
                    self.assertLessEqual({f'merges/{one}'.encode() for one in range(n + 1)}, covered,
                                         f'seed {seed}, merge {n}')

    def test_a_run_is_compared_with_the_newest_earlier_commit_that_passed(self):
        older, newer, head, later = [self.commit({'docs/VISION.md': f'{n}\n'}) for n in range(4)]
        for passed, expected in [([older, newer], newer), ([newer, older], newer), ([later, head, older], older),
                                 ([later, head], None), ([], None)]:
            with self.subTest(passed=passed):
                self.assertEqual(classify.last_passed(self.repo, {'AFTER': head, 'PASSED': ' '.join(passed)}), expected)

    def test_a_pass_from_before_the_rule_covered_one_merge_and_does_not_count(self):
        rule = (self.repo / '.github/workflows/classify.py').read_text()
        old = self.commit({'.github/workflows/classify.py': 'print("one merge")\n'})
        first = self.commit({'.github/workflows/classify.py': rule})
        second = self.commit({'docs/VISION.md': 'Later\n'})
        for head, passed, expected in [(first, [old], None), (second, [old], None), (second, [old, first], first)]:
            with self.subTest(head=head, passed=passed):
                self.assertEqual(classify.last_passed(self.repo, {'AFTER': head, 'PASSED': ' '.join(passed)}), expected)

    def test_only_mains_own_passing_runs_are_listed_and_without_a_list_everything_runs(self):
        script = step_script('List the commits main passed on')
        runs = [{'event': 'push', 'head_sha': 'a1'}, {'event': 'pull_request', 'head_sha': 'b2'},
                {'event': 'schedule', 'head_sha': 'c3'}]
        for stub, commits in [('jq -r "$4" <<<"$REPLY"', 'a1 c3'), ('return 1', '')]:
            with self.subTest(stub=stub):
                self.output.write_text('')
                result = subprocess.run(
                    ['bash', '-e', '-c', f'gh() {{ [ "$1 $2 $3" = "api $RUNS --jq" ]; {stub}; }}\n{script}'],
                    env=dict(self.env, GITHUB_OUTPUT=str(self.output), RUNS='runs',
                             REPLY=json.dumps({'workflow_runs': runs})), check=True, capture_output=True, text=True)
                self.assertEqual(self.output.read_text(), f'commits={commits}\n')
                self.assertEqual('::warning::' in result.stdout, not commits)
        job = WORKFLOW.read_text().split('  changes:\n', 1)[1].split('  workflow:\n', 1)[0]
        self.assertIn("        if: github.event_name == 'push'\n        env:\n          GH_TOKEN:", job)
        self.assertIn('runs?branch=main&status=success&per_page=100\n', job)
        self.assertIn('          PASSED: ${{ steps.passed.outputs.commits }}\n', job)
        self.assertIn('    permissions:\n      actions: read\n      contents: read\n', job)
        self.assertEqual(job.count('github.token'), 1)

    def test_a_run_fails_when_the_newest_merges_run_was_cancelled(self):
        script = step_script('The newest merge still has a run')
        stub = 'gh() { case "$2" in */main) echo "$TIP" ;; *head_sha=$TIP*) jq -r "$4" <<<"$RUNS" ;; *) return 1 ;; esac; }'
        for tip, runs, passes in [('here', [{'conclusion': 'cancelled'}], True), ('later', [{'conclusion': None}], True),
                                  ('later', [{'conclusion': 'success'}], True), ('later', [], True),
                                  ('later', [{'conclusion': 'cancelled'}], False)]:
            with self.subTest(tip=tip, runs=runs):
                ran = subprocess.run(['bash', '-e', '-c', f'{stub}\n{script}'], capture_output=True, text=True, env=dict(
                    self.env, TIP=tip, REPO='repos/x', GITHUB_SHA='here', RUNS=json.dumps({'workflow_runs': runs})))
                self.assertEqual(ran.returncode == 0, passes, ran.stderr)
                self.assertEqual('::error::' in ran.stdout, not passes)
        gate = WORKFLOW.read_text().split('  gate:\n', 1)[1]
        self.assertIn("The newest merge still has a run\n        if: github.event_name == 'push'\n", gate)
        self.assertNotIn('uses:', gate)

    def test_merges_wait_for_one_run_of_main_and_nothing_else_can_replace_it(self):
        head = WORKFLOW.read_text().split('\njobs:\n', 1)[0]
        self.assertIn('  group: ci-${{ github.event.pull_request.number || '
                      'github.run_attempt == 1 && github.event_name || github.run_id }}\n', head)
        self.assertIn("  cancel-in-progress: ${{ github.event_name == 'pull_request' }}\n", head)
        self.assertNotIn('queue:', head)

    def test_the_saved_appearance_journey_runs_for_its_participants_and_inputs(self):
        driver = 'libs/crowbar-theme/tests/fixtures/saved-appearance/journey.py'
        journey = runpy.run_path(str(REPO_ROOT / driver))
        peers = {package for package, _ in journey['PEERS'].values()}
        self.assertEqual(classify.APPEARANCE_PARTICIPANTS, peers.union(journey['COMMANDS']))
        dirs = {name: path for path, name in classify.load_workspace_graph(REPO_ROOT)[0].items()}
        sources = [f'{dirs[name]}/src/main.rs' for name in sorted(classify.APPEARANCE_PARTICIPANTS)]
        before = self.first
        for path in [*sources, driver, 'libs/crowbar-actions/src/appearance/themes.rs',
                     'apps/shell/assets/nightwatch.png']:
            with self.subTest(path=path):
                head = self.commit({path: 'a change'})
                needs = self.needs(base=before, head=head)
                self.assertEqual(needs['saved_appearance'], 'true')
                before = head
        for path in ['apps/calc/src/main.rs', 'lever/src/main.rs', 'README.md']:
            with self.subTest(path=path):
                head = self.commit({path: 'an unrelated change'})
                self.assertEqual(self.needs(base=before, head=head)['saved_appearance'], 'false')
                before = head
        workflow = WORKFLOW.read_text()
        self.assertIn("if: needs.changes.outputs.interface_legs != '[]'", workflow)
        self.assertIn("if: matrix.suite == 'Desktop' && needs.changes.outputs.saved_appearance == 'true'", workflow)
        self.assertIn(f'python3 {driver} --interface-packages', step_script('Check saved appearance'))

    def test_desktop_spelling_runs_for_its_participants_and_inputs(self):
        driver = 'libs/crowbar-spelling/tests/fixtures/desktop.py'
        peers = {package for package, _ in runpy.run_path(str(REPO_ROOT / driver))['PEERS'].values()}
        self.assertEqual(classify.SPELLING_PARTICIPANTS, peers)
        dirs = {name: path for path, name in classify.load_workspace_graph(REPO_ROOT)[0].items()}
        sources = [f'{dirs[name]}/src/main.rs' for name in sorted(peers)]
        inputs = [driver, 'libs/crowbar-actions/src/spelling.rs', 'libs/crowbar-ui/src/spelling/field.rs',
                  'base/desktop/spelling/SHA256SUMS']
        before = self.first
        for path in [*sources, *inputs, 'apps/calc/src/main.rs', 'lever/src/main.rs', 'README.md']:
            with self.subTest(path=path):
                head = self.commit({path: 'a change'})
                needs = self.needs(base=before, head=head)
                expected = 'true' if path in sources or path in inputs else 'false'
                self.assertEqual(needs['spelling_desktop'], expected)
                before = head
        workflow = WORKFLOW.read_text()
        self.assertIn("spelling_desktop: ${{ steps.classify.outputs.spelling_desktop }}", workflow)
        self.assertIn("if: matrix.suite == 'Desktop' && needs.changes.outputs.spelling_desktop == 'true'", workflow)
        self.assertIn(f'python3 {driver} --interface-packages', step_script('Check desktop spelling'))

    def test_the_root_license_runs_the_theme_notice_checks_and_their_dependents(self):
        _, rev_deps, gpui = classify.load_workspace_graph(REPO_ROOT)
        affected = classify.transitive_dependents({'crowbar-theme'}, rev_deps)
        head = self.commit({'LICENSE': 'Updated notice\n'})
        self.assertEqual(self.needs(base=self.first, head=head), {
            'code': 'true', 'lab_scripts': 'false', 'compositor': 'false', 'boot': 'false',
            'rust_packages': ' '.join(sorted(affected - gpui)),
            'interface_packages': ' '.join(sorted(affected & gpui)), 'saved_appearance': 'true',
            'spelling_desktop': 'true', 'verify_packages': '', 'hone': 'false',
        })

    def test_shipped_skill_markdown_runs_lab_scripts_and_boot(self):
        head = self.commit({
            'base/desktop/skills/crowbaros/SKILL.md': '---\nname: crowbaros\n---\n',
        })
        self.assertEqual(self.needs(base=self.first, head=head), {
            'code': 'true', 'lab_scripts': 'true', 'compositor': 'false',
            'boot': 'true', 'rust_packages': '', 'interface_packages': '', 'saved_appearance': 'false',
            'spelling_desktop': 'false', 'verify_packages': '', 'hone': 'false',
        })

    def test_a_lab_script_runs_lab_scripts_alone(self):
        head = self.commit({'lab/void/guest.py': 'print("another guest")\n'})
        self.assertEqual(self.needs(base=self.first, head=head), {
            'code': 'true', 'lab_scripts': 'true', 'compositor': 'false',
            'boot': 'false', 'rust_packages': '', 'interface_packages': '', 'saved_appearance': 'false',
            'spelling_desktop': 'false', 'verify_packages': '', 'hone': 'false',
        })

    def test_hone_runs_its_own_checks_without_the_desktop_or_a_guest(self):
        before = self.first
        for path in ('hone/rescore.py', 'hone/test_rescore.py', 'hone/experiment.toml',
                     'hone/h0a/test_cases.py', 'hone/h0a/verify.py',
                     'hone/pyproject.toml', 'hone/uv.lock'):
            with self.subTest(path=path):
                head = self.commit({path: 'changed'})
                needs = self.needs(base=before, head=head)
                self.assertEqual(needs['hone'], 'true')
                self.assertEqual(needs['lab_scripts'], 'true' if path.endswith('.py') else 'false')
                for key in ('boot', 'compositor', 'saved_appearance', 'spelling_desktop'):
                    self.assertEqual(needs[key], 'false')
                for key in ('rust_packages', 'interface_packages', 'verify_packages'):
                    self.assertEqual(needs[key], '')
                before = head
        head = self.commit({'lever/src/main.rs': 'a change', 'hone/experiment.toml': 'another change'})
        needs = self.needs(before=before, after=head)
        self.assertEqual(needs['hone'], 'true')
        self.assertEqual(needs['rust_packages'], 'crowbar-lever')

    def test_only_the_hone_job_installs_its_locked_dependencies(self):
        workflow = WORKFLOW.read_text()
        self.assertIn('hone: ${{ steps.classify.outputs.hone }}', workflow)
        job = workflow.split('  hone:\n', 1)[1].split('  guardrails:\n', 1)[0]
        self.assertIn("if: needs.changes.outputs.hone == 'true'", job)
        cases = 'python3 -m unittest hone.h0a.test_cases'
        self.assertIn(cases, job)
        self.assertLess(job.index(cases), job.index('pip --isolated'))
        self.assertNotIn('hone.h0a.verify', workflow)
        self.assertIn('sync --project hone --locked --no-build --no-python-downloads', job)
        self.assertIn('hone/.venv/bin/python -EsB hone/offline.py --test', job)
        self.assertNotIn('sync --project hone', workflow.replace(job, ''))
        self.assertNotIn('hone/.venv/', workflow.replace(job, ''))

    def test_a_python_fixture_in_a_crate_runs_its_suite_and_the_python_checks(self):
        path = 'lever/tests/suite/driver with spaces.py'
        head = self.commit({path: 'pass\n'})
        needs = self.needs(base=self.first, head=head)
        self.assertEqual(needs['lab_scripts'], 'true')
        self.assertIn('crowbar-lever', needs['rust_packages'].split())

        self.commit({'docs/evidence/record.py': 'historical record\n'})
        self.assertEqual(set(check_python.sources(self.repo)), {
            '.github/workflows/classify.py', '.github/workflows/verify.py',
            'base/void_base.py', 'lab/void/guest.py', path,
        })

    def test_compositor_core_skips_unrelated_rust_and_interface_jobs(self):
        head = self.commit({'compositor/src/main.rs': 'fn main() { loop {} }\n'})
        self.assertEqual(self.needs(base=self.first, head=head), {
            'code': 'true', 'lab_scripts': 'false', 'compositor': 'true',
            'boot': 'true', 'rust_packages': '', 'interface_packages': '', 'saved_appearance': 'false',
            'spelling_desktop': 'false', 'verify_packages': '', 'hone': 'false',
        })

    def test_compositor_wire_and_protocols_run_dependent_rust_and_interface_crates(self):
        for path in ('compositor/wire/src/lib.rs', 'compositor/protocols/crowbar-windows-v1.xml'):
            with self.subTest(path=path):
                head = self.commit({path: '// updated\n'})
                needs = self.needs(base=self.first, head=head)
                self.assertEqual(needs['compositor'], 'true')
                self.assertEqual(needs['boot'], 'true')
                self.assertIn('crowbar-lever', needs['rust_packages'].split())
                self.assertNotIn('crowbar-agent', needs['rust_packages'].split())
                self.assertIn('crowbar-actions', needs['rust_packages'].split())
                self.assertIn('crowbaros-shell', needs['interface_packages'].split())

    def test_the_app_tree_protocol_builds_both_ends(self):
        _, _, gpui = classify.load_workspace_graph(REPO_ROOT)
        head = self.commit({'compositor/protocols/crowbar-app-tree-v1.xml': '<protocol/>\n'})
        needs = self.needs(base=self.first, head=head)
        self.assertEqual(needs['compositor'], 'true')
        self.assertIn('crowbar-lever', needs['rust_packages'].split())
        self.assertEqual(needs['interface_packages'].split(), sorted(gpui))

    def test_a_single_gpui_app_runs_interface_and_guardrails_without_the_compositor(self):
        for path, pkg in (
            ('apps/calc/src/main.rs', 'crowbaros-calc'),
            ('apps/editor/src/main.rs', 'crowbaros-editor'),
            ('apps/files/src/main.rs', 'crowbaros-files'),
            ('apps/viewer/src/main.rs', 'crowbaros-viewer'),
            ('apps/theme-studio/src/main.rs', 'crowbaros-theme-studio'),
            ('apps/transfer/src/main.rs', 'crowbaros-transfer'),
            ('apps/lever-settings/src/main.rs', 'crowbaros-lever-settings'),
        ):
            with self.subTest(path=path):
                before = self.git('rev-parse', 'HEAD')
                head = self.commit({path: 'fn main() {}\n'})
                needs = self.needs(base=before, head=head)
                self.assertEqual(needs['code'], 'true')
                self.assertEqual(needs['lab_scripts'], 'false')
                self.assertEqual(needs['compositor'], 'false')
                self.assertEqual(needs['boot'], 'true')
                self.assertEqual(needs['rust_packages'].split(), [])
                self.assertEqual(needs['interface_packages'].split(), [pkg])

    def test_the_parity_rules_run_in_guardrails_on_every_change_to_an_app_or_the_launcher(self):
        parity_rs = (REPO_ROOT / 'xtask/src/parity.rs').read_text()
        self.assertIn('.filter(|member| member.starts_with("apps/"))', parity_rs)
        self.assertIn('const LAUNCHER_SOURCE: &str = "base/launcher/src";', parity_rs)
        self.assertFalse((REPO_ROOT / 'libs/crowbar-actions/tests/suite/parity.rs').exists())
        self.assertIn(
            "  guardrails:\n    name: Guardrails\n    needs: changes\n    if: needs.changes.outputs.code == 'true'\n",
            WORKFLOW.read_text())
        self.assertIn('cargo test --locked -p xtask --all-features',
                      step_script('Check formatting, bans, unused deps, and layering'))
        dir_to_pkg, _, _ = classify.load_workspace_graph(REPO_ROOT)
        scanned_dirs = sorted(d for d in dir_to_pkg if d.startswith('apps/'))
        self.assertGreater(len(scanned_dirs), 4)
        for app_dir in scanned_dirs:
            with self.subTest(app_dir=app_dir):
                before = self.git('rev-parse', 'HEAD')
                head = self.commit({f'{app_dir}/src/main.rs': 'fn main() {}\n'})
                needs = self.needs(base=before, head=head)
                self.assertEqual(needs['code'], 'true')
                self.assertEqual(needs['rust_packages'].split(), [])
                self.assertEqual(needs['interface_packages'].split(), [dir_to_pkg[app_dir]])
        before = self.git('rev-parse', 'HEAD')
        head = self.commit({'base/launcher/src/person_state.rs': '\n'})
        needs = self.needs(base=before, head=head)
        self.assertEqual(needs['code'], 'true')
        self.assertEqual(needs['rust_packages'].split(), ['crowbar-launcher'])
        before = self.git('rev-parse', 'HEAD')
        head = self.commit({'libs/crowbar-actions/src/describe/mod.rs': '\n'})
        needs = self.needs(base=before, head=head)
        self.assertEqual(needs['code'], 'true')
        self.assertIn('crowbar-actions', needs['rust_packages'].split())

    def test_a_file_a_crate_embeds_from_outside_itself_runs_that_crate(self):
        dir_to_pkg, rev_deps, _ = classify.load_workspace_graph(REPO_ROOT)
        members = sorted(dir_to_pkg, key=len, reverse=True)
        embed = re.compile(r'include_(?:str|bytes)!\(\s*"([^"]+)"')
        embed_from_manifest = re.compile(
            r'include_(?:str|bytes)!\(\s*concat!\(\s*env!\(\s*"CARGO_MANIFEST_DIR"\s*\)\s*,\s*"([^"]+)"')
        embedded = {}
        unreached = []
        for member in members:
            for source in (REPO_ROOT / member).rglob('*.rs'):
                relative = source.relative_to(REPO_ROOT).as_posix()
                if 'target' in Path(relative).parts or 'gpui-source' in Path(relative).parts:
                    continue
                if next(m for m in members if relative.startswith(f'{m}/')) != member:
                    continue
                text = source.read_text()
                targets = [os.path.normpath(os.path.join(os.path.dirname(relative), path))
                           for path in embed.findall(text)]
                targets += [os.path.normpath(member + path) for path in embed_from_manifest.findall(text)]
                for target in targets:
                    owner = next((m for m in members if target.startswith(f'{m}/')), None)
                    if owner is not None:
                        runs_with_owner = classify.transitive_dependents({dir_to_pkg[owner]}, rev_deps)
                        if dir_to_pkg[member] not in runs_with_owner:
                            unreached.append(f'{relative} embeds {target}')
                        continue
                    if target.startswith(classify.CONTRACTS.decode()):
                        continue
                    embedded.setdefault(target.encode(), set()).add(dir_to_pkg[member])
        self.assertEqual(unreached, [], 'a crate embeds a file of a crate it does not depend on, '
                                        'so a change to that file would not run the crate that reads it')
        self.assertEqual({k: set(v) for k, v in classify.EMBEDDED_READERS.items()}, embedded)
        for path, readers in classify.EMBEDDED_READERS.items():
            with self.subTest(path=path):
                before = self.git('rev-parse', 'HEAD')
                head = self.commit({path.decode(): 'changed\n'})
                needs = self.needs(base=before, head=head)
                selected = set(needs['rust_packages'].split()) | set(needs['interface_packages'].split())
                self.assertLessEqual(set(readers), selected)

    def test_the_portals_settings_run_the_test_at_each_end(self):
        for path, ends in {
            'base/checks/portal_settings.json': ('true', True),
            'base/portal/src/settings.rs': ('false', True),
            'libs/crowbar-theme/src/generators.rs': ('false', True),
            'base/boot_checks.py': ('true', False),
        }.items():
            with self.subTest(path=path):
                before = self.git('rev-parse', 'HEAD')
                head = self.commit({path: 'changed\n'})
                needs = self.needs(base=before, head=head)
                self.assertEqual((needs['lab_scripts'], 'crowbar-portal' in needs['rust_packages'].split()), ends)

    def test_a_shell_wallpaper_runs_the_theme_validator_and_shell(self):
        head = self.commit({'apps/shell/assets/wallpaper.png': 'artwork\n'})
        needs = self.needs(base=self.first, head=head)
        self.assertIn('crowbar-theme', needs['rust_packages'].split())
        self.assertIn('crowbaros-shell', needs['interface_packages'].split())

    def test_ci_checkout_keeps_sources_and_the_artwork_and_documents_they_read(self):
        files = subprocess.check_output(['git', 'ls-files', '-z'], cwd=REPO_ROOT)
        index = subprocess.check_output(['git', 'ls-files', '-t', '-z'], cwd=REPO_ROOT).split(b'\0')
        absent = {entry[2:] for entry in index if entry.startswith(b'S ')}
        required = set(classify.DOCS_TESTS_READ) | set(classify.EMBEDDED_READERS)
        directories = (*classify.TEST_READ_PREFIXES, b'compositor/', b'lever/',
                       b'docs/branding/crowbaros-brand-kit/wallpapers/')
        for workflow in (WORKFLOW, COMPOSITOR_WORKFLOW, HARNESSES_WORKFLOW):
            with self.subTest(workflow=workflow.name):
                rules = self.repo / workflow.name
                rules.write_text(ci_sources(workflow))
                kept = subprocess.run(['git', 'sparse-checkout', 'check-rules', '-z', '--no-cone', '--rules-file', rules],
                                      cwd=REPO_ROOT, input=files, check=True, capture_output=True).stdout
                skipped = set(files.split(b'\0')) - set(kept.split(b'\0'))
                self.assertTrue(skipped)
                if absent or os.environ.get('GITHUB_ACTIONS') == 'true':
                    self.assertEqual(skipped, absent)
                self.assertEqual(skipped & required, set())
                self.assertEqual({path for path in skipped
                                  if not classify.is_doc(path) or path.startswith(directories)}, set())

    def test_a_pattern_after_a_blank_line_is_read_too(self):
        rules = self.repo / 'rules.yml'
        rules.write_text('env:\n  CI_SOURCES: |\n    /*\n\n    !/lever/README.md\n\njobs:\n')
        self.assertEqual(ci_sources(rules), '/*\n\n!/lever/README.md\n')

    def test_every_checkout_leaves_out_the_same_unused_files(self):
        sources = ['sparse-checkout-cone-mode: false', 'sparse-checkout: ${{ env.CI_SOURCES }}']
        narrower = {(WORKFLOW, 'hone'): ['sparse-checkout: hone'],
                    (HARNESSES_WORKFLOW, 'report'): ['sparse-checkout: .github/workflows']}
        for workflow in (WORKFLOW, COMPOSITOR_WORKFLOW, HARNESSES_WORKFLOW):
            self.assertEqual(ci_sources(workflow), ci_sources(WORKFLOW), workflow.name)
            jobs = re.split(r'\n  ([\w-]+):\n', workflow.read_text().partition('\njobs:')[2])
            for job, text in zip(jobs[1::2], jobs[2::2]):
                for step in text.split('\n      - ')[1:]:
                    if 'uses: actions/checkout@' in step:
                        with self.subTest(workflow=workflow.name, job=job):
                            chosen = [line.strip() for line in step.splitlines() if 'sparse-checkout' in line]
                            self.assertEqual(chosen, narrower.get((workflow, job), sources))

    def test_an_icon_credit_alone_checks_the_catalog(self):
        head = self.commit({'libs/crowbar-ui/assets/icons/README.md': 'missing credit\n'})
        needs = self.needs(base=self.first, head=head)
        self.assertIn('crowbar-ui', needs['interface_packages'].split())

    def test_a_desktop_icon_checks_the_shared_artwork(self):
        head = self.commit({'base/desktop/icons/com.crowbaros.Files.svg': 'icon'})
        needs = self.needs(base=self.first, head=head)
        self.assertIn('crowbar-ui', needs['interface_packages'].split())

    def test_a_cursor_mask_checks_the_preview_and_the_renderer(self):
        head = self.commit({'compositor/assets/cursors/arrow.mask': 'mask'})
        needs = self.needs(base=self.first, head=head)
        self.assertEqual(needs['compositor'], 'true')
        self.assertIn('crowbar-ui', needs['interface_packages'].split())

    def test_a_frame_mask_checks_both_the_renderer_and_the_icon_source(self):
        head = self.commit({'compositor/assets/icons/folder.alpha': 'mask'})
        needs = self.needs(base=self.first, head=head)
        self.assertEqual(needs['compositor'], 'true')
        self.assertIn('crowbar-ui', needs['interface_packages'].split())

    def test_a_directory_a_crates_tests_read_runs_that_crate(self):
        dir_to_pkg, _, gpui_pkgs = classify.load_workspace_graph(REPO_ROOT)
        pkg_to_dir = {pkg: d for d, pkg in dir_to_pkg.items()}
        for prefix, readers in classify.TEST_READ_PREFIXES.items():
            directory = prefix.decode().rstrip('/')
            self.assertTrue((REPO_ROOT / directory).is_dir(), directory)
            for reader in readers:
                with self.subTest(prefix=prefix, reader=reader):
                    named = any(
                        directory in source.read_text()
                        for source in (REPO_ROOT / pkg_to_dir[reader]).rglob('*.rs')
                    )
                    self.assertTrue(named, f'{reader} no longer reads {directory}')
                    before = self.git('rev-parse', 'HEAD')
                    head = self.commit({f'{directory}/{reader}/theme.json': '{}\n'})
                    needs = self.needs(base=before, head=head)
                    group = 'interface_packages' if reader in gpui_pkgs else 'rust_packages'
                    self.assertIn(reader, needs[group].split())

    def test_a_document_a_crates_tests_read_runs_that_crate(self):
        dir_to_pkg, _, gpui_pkgs = classify.load_workspace_graph(REPO_ROOT)
        pkg_to_dir = {pkg: d for d, pkg in dir_to_pkg.items()}
        for path, readers in classify.DOCS_TESTS_READ.items():
            name = Path(path.decode()).name
            for reader in readers:
                with self.subTest(path=path, reader=reader):
                    named = any(
                        name in source.read_text()
                        for source in (REPO_ROOT / pkg_to_dir[reader] / 'tests').rglob('*.rs')
                    )
                    self.assertTrue(named, f'no test of {reader} reads {name}')
                    before = self.git('rev-parse', 'HEAD')
                    head = self.commit({path.decode(): 'changed\n'})
                    needs = self.needs(base=before, head=head)
                    self.assertEqual(needs['code'], 'true')
                    group = 'interface_packages' if reader in gpui_pkgs else 'rust_packages'
                    self.assertIn(reader, needs[group].split())
        before = self.git('rev-parse', 'HEAD')
        head = self.commit({'lever/client/README.md': 'changed\n'})
        self.assertEqual(self.needs(base=before, head=head)['code'], 'false')

    def test_a_source_a_python_unit_test_reads_runs_the_lab_scripts(self):
        read = set()
        scripts = [path for folder in ('base', 'lab/void', 'lab/void/scenarios')
                   for path in sorted((REPO_ROOT / folder).glob('*.py'))]
        for script in scripts:
            for name in re.findall(r"""['"]([A-Za-z0-9_./-]+\.rs)['"]""", script.read_text()):
                for path in (name, f'base/{name}'):
                    if (REPO_ROOT / path).is_file():
                        read.add(path.encode())
        self.assertEqual(classify.SCRIPT_TEST_SOURCES, read)
        for path in sorted(read):
            with self.subTest(path=path):
                before = self.git('rev-parse', 'HEAD')
                head = self.commit({path.decode(): '// changed\n'})
                self.assertEqual(self.needs(base=before, head=head)['lab_scripts'], 'true')

    def test_a_members_manifest_runs_the_lab_scripts_which_read_it(self):
        before = self.git('rev-parse', 'HEAD')
        head = self.commit({'lever/client/Cargo.toml': '[package]\nname = "crowbar-agent"\n'})
        self.assertEqual(self.needs(base=before, head=head)['lab_scripts'], 'true')

    def test_what_makes_a_program_of_either_workspace_runs_the_lab_scripts_which_list_them(self):
        for path in ('compositor/Cargo.toml', 'compositor/codegen/Cargo.toml', 'lever/src/bin/another.rs',
                     'compositor/probe/src/bin/another/main.rs'):
            with self.subTest(path=path):
                before = self.git('rev-parse', 'HEAD')
                head = self.commit({path: '\n'})
                self.assertEqual(self.needs(base=before, head=head)['lab_scripts'], 'true')

    def test_a_dependency_for_one_target_alone_still_counts(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / 'Cargo.toml').write_text('[workspace]\nmembers = ["a", "b"]\n')
            for name, deps in (('a', ''), ('b', '[target."cfg(target_os = \\"linux\\")".dependencies]\na = { path = "../a" }\n')):
                (root / name).mkdir()
                (root / name / 'Cargo.toml').write_text(f'[package]\nname = "{name}"\n{deps}')
            _, rev_deps, _ = classify.load_workspace_graph(root)
            self.assertEqual(rev_deps['a'], {'b'})

    def test_a_crate_that_takes_itself_for_its_own_tests_is_not_its_own_dependent(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / 'Cargo.toml').write_text('[workspace]\nmembers = ["a"]\n')
            (root / 'a').mkdir()
            (root / 'a' / 'Cargo.toml').write_text(
                '[package]\nname = "a"\n[features]\ntest-support = []\n'
                '[dev-dependencies]\na = { path = ".", features = ["test-support"] }\n'
            )
            _, rev_deps, _ = classify.load_workspace_graph(root)
            self.assertEqual(rev_deps['a'], set())

    def test_a_workspace_member_written_as_a_pattern_is_every_crate_it_matches(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / 'Cargo.toml').write_text('[workspace]\nmembers = ["apps/*", "lib"]\n')
            for folder, name, deps in (
                ('apps/one', 'one', 'lib = { path = "../../lib" }\n'),
                ('apps/two', 'two', ''),
                ('lib', 'lib', ''),
            ):
                (root / folder).mkdir(parents=True)
                (root / folder / 'Cargo.toml').write_text(f'[package]\nname = "{name}"\n[dependencies]\n{deps}')
            dir_to_pkg, rev_deps, _ = classify.load_workspace_graph(root)
            self.assertEqual(dir_to_pkg, {'apps/one': 'one', 'apps/two': 'two', 'lib': 'lib'})
            self.assertEqual(rev_deps['lib'], {'one'})

    def test_a_dependency_taken_from_the_workspace_table_keeps_its_package_name(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / 'Cargo.toml').write_text(
                '[workspace]\nmembers = ["app", "lib"]\n'
                '[workspace.dependencies]\ngpui = { package = "gpui-pre", version = "=0.3.15" }\nserde = "1"\n'
            )
            for name, deps in (('app', 'gpui = { workspace = true }\n'), ('lib', 'serde = { workspace = true }\n')):
                (root / name).mkdir()
                (root / name / 'Cargo.toml').write_text(f'[package]\nname = "{name}"\n[dependencies]\n{deps}')
            _, _, gpui_pkgs = classify.load_workspace_graph(root)
            self.assertEqual(gpui_pkgs, {'app'})

    def test_the_stub_model_base_installs_runs_the_boot_check(self):
        before = self.git('rev-parse', 'HEAD')
        head = self.commit({'lab/void/stub_model.py': 'pass\n'})
        needs = self.needs(base=before, head=head, event='push')
        self.assertEqual(needs['lab_scripts'], 'true')
        self.assertEqual(needs['boot'], 'true')

    def test_each_contract_runs_every_crate_that_reads_it(self):
        contracts = sorted(
            f'{classify.CONTRACTS.decode()}{entry.name}/'
            for entry in (REPO_ROOT / classify.CONTRACTS.decode()).iterdir() if entry.is_dir()
        )
        self.assertEqual(sorted(contract.decode() for contract in classify.CONTRACT_READERS), contracts)

        dir_to_pkg, _, gpui_pkgs = classify.load_workspace_graph(REPO_ROOT)
        members = sorted(dir_to_pkg, key=len, reverse=True)
        readers = {contract: set() for contract in contracts}
        for member in members:
            for source in (REPO_ROOT / member).rglob('*.rs'):
                relative = source.relative_to(REPO_ROOT).as_posix()
                if 'target' in Path(relative).parts or next(m for m in members if relative.startswith(f'{m}/')) != member:
                    continue
                text = source.read_text()
                for contract in contracts:
                    if contract in text:
                        readers[contract].add(dir_to_pkg[member])

        head = self.first
        for contract in contracts:
            with self.subTest(contract=contract):
                self.assertEqual(sorted(classify.CONTRACT_READERS[contract.encode()]), sorted(readers[contract]))
                before, head = head, self.commit({f'{contract}changed': 'changed\n'})
                needs = self.needs(base=before, head=head)
                self.assertEqual(needs['code'], 'true')
                self.assertEqual(needs['lab_scripts'], 'false')
                self.assertEqual(needs['compositor'], 'true')
                self.assertEqual(needs['boot'], 'true')
                self.assertEqual(needs['rust_packages'].split(), sorted(readers[contract] - gpui_pkgs))
                self.assertEqual(needs['interface_packages'].split(), sorted(readers[contract] & gpui_pkgs))

        self.assertEqual(readers[f'{classify.CONTRACTS.decode()}shell-control/'],
                         {'crowbar-actions', 'crowbar-protocol', 'crowbar-theme', 'crowbaros-shell'})
        self.assertEqual(readers[f'{classify.CONTRACTS.decode()}settings-bridge/'],
                         {'crowbar-actions', 'crowbar-protocol', 'crowbaros-shell'})
        elsewhere = self.commit({f'{classify.CONTRACTS.decode()}other/message.json': '{}\n'})
        needs = self.needs(base=head, head=elsewhere)
        self.assertEqual(needs['compositor'], 'true')
        self.assertEqual(needs['rust_packages'], '')
        self.assertEqual(needs['interface_packages'], '')
        self.assertEqual(needs['lab_scripts'], 'true')

    def test_fulcrums_workspace_manifest_runs_what_builds_on_its_wire(self):
        _, rev_deps, _ = classify.load_workspace_graph(REPO_ROOT)
        before = self.git('rev-parse', 'HEAD')
        head = self.commit({'compositor/Cargo.toml': '[workspace]\n'})
        needs = self.needs(base=before, head=head)
        self.assertEqual(needs['compositor'], 'true')
        self.assertTrue(rev_deps['fulcrum-wire'])
        for dependent in rev_deps['fulcrum-wire']:
            self.assertIn(dependent, needs['rust_packages'].split() + needs['interface_packages'].split())

    def test_lever_runs_lever_alone_without_its_client_or_gpui_apps(self):
        head = self.commit({'lever/src/main.rs': 'fn main() { loop {} }\n'})
        needs = self.needs(base=self.first, head=head)
        self.assertEqual(needs['code'], 'true')
        self.assertEqual(needs['lab_scripts'], 'false')
        self.assertEqual(needs['compositor'], 'false')
        self.assertEqual(needs['boot'], 'true')
        self.assertEqual(needs['rust_packages'].split(), ['crowbar-lever'])
        self.assertEqual(needs['interface_packages'], '')

    def test_levers_client_runs_itself_and_lever_whose_tests_start_it(self):
        lever = tomllib.loads((REPO_ROOT / 'lever/Cargo.toml').read_text())
        self.assertEqual(lever['dev-dependencies']['crowbar-agent'], {'path': 'client'})
        self.assertNotIn('crowbar-agent', lever['dependencies'])
        client = tomllib.loads((REPO_ROOT / 'lever/client/Cargo.toml').read_text())
        for section in ('dependencies', 'dev-dependencies', 'build-dependencies'):
            self.assertNotIn('crowbar-lever', client.get(section, {}))
        _, rev_deps, _ = classify.load_workspace_graph(REPO_ROOT)
        self.assertEqual(rev_deps['crowbar-agent'], {'crowbar-lever'})
        self.assertEqual(rev_deps['crowbar-lever'], set())

        head = self.commit({'lever/client/src/lib.rs': 'pub fn run() {}\n'})
        needs = self.needs(base=self.first, head=head)
        self.assertEqual(needs['code'], 'true')
        self.assertEqual(needs['lab_scripts'], 'false')
        self.assertEqual(needs['compositor'], 'false')
        self.assertEqual(needs['boot'], 'true')
        self.assertEqual(needs['rust_packages'].split(), ['crowbar-agent', 'crowbar-lever'])
        self.assertEqual(needs['interface_packages'], '')

    def test_every_change_checks_the_workflow_beside_the_jobs_it_selects(self):
        workflow = WORKFLOW.read_text()
        changes, job = workflow.split('  changes:\n', 1)[1].split('  check:\n', 1)[0].split('  workflow:\n')
        self.assertIn('run: python3 .github/workflows/classify.py', changes)
        self.assertEqual(changes.count('    if:'), 1)
        self.assertIn("- name: List the commits main passed on\n        id: passed\n        if: github.event_name == 'push'\n",
                      changes)
        self.assertNotIn('    if:', job)
        for part in (changes, job):
            self.assertNotIn('needs:', part)
        gate = workflow.split('  gate:\n', 1)[1]
        self.assertRegex(gate, r'needs: \[changes, workflow, ')

    def test_the_workflow_job_runs_every_test_file_and_fails_when_any_does(self):
        tests = self.repo / '.github/workflows'
        case = 'import unittest\nclass Case(unittest.TestCase):\n    def test_it(self):\n        self.assertTrue({})\n'
        script = step_script('Check the workflow and its inputs')

        def run(**results):
            for name, passes in results.items():
                (tests / f'test_{name}.py').write_text(case.format(passes))
            return subprocess.run(['bash', '-e', '-c', script], cwd=self.repo, env=self.env, text=True,
                                  capture_output=True)

        passed = run(one=True, two=True, three=True)
        self.assertEqual(passed.returncode, 0, passed.stderr)
        self.assertEqual(passed.stderr.count('Ran 1 test'), 3)
        for broken in ('one', 'two', 'three'):
            with self.subTest(broken=broken):
                self.assertNotEqual(run(**{name: name != broken for name in ('one', 'two', 'three')}).returncode, 0)

    def test_the_guardrails_own_formatting_dependency_checks_and_the_xtask_suite(self):
        workflow = WORKFLOW.read_text()
        guardrails = step_script('Check formatting, bans, unused deps, and layering')
        self.assertEqual(guardrails.count('cargo fmt --all --check'), 2)
        self.assertEqual(workflow.count('cargo fmt --all --check'), 2)
        self.assertNotIn('cargo fmt', COMPOSITOR_WORKFLOW.read_text())
        self.assertIn('cargo deny check', guardrails.splitlines())
        self.assertIn('cargo deny --manifest-path compositor/Cargo.toml --config compositor/deny.toml check',
                      guardrails.splitlines())
        self.assertIn('cargo test --locked -p xtask --all-features', guardrails)

    def test_cargo_deny_can_match_zbus_against_crates_io_advisories(self):
        manifest = tomllib.loads((REPO_ROOT / 'Cargo.toml').read_text())
        self.assertNotIn('zbus', manifest['patch']['crates-io'])
        packages = tomllib.loads((REPO_ROOT / 'Cargo.lock').read_text())['package']
        sources = {p.get('source') for p in packages if p['name'] == 'zbus'}
        self.assertEqual(sources, {'registry+https://github.com/rust-lang/crates.io-index'})

    def test_rust_refreshes_sources_on_full_builds_without_widening_a_focused_run(self):
        full = 'crowbar-fs crowbar-lever xtask'

        def cache_prefix(compiler='stable', lock='lock', manifests='manifests'):
            self.output.write_text('')
            env = dict(self.env, GITHUB_OUTPUT=str(self.output), COMPILER=compiler, LOCK=lock, MANIFESTS=manifests)
            stub = 'rustup() { :; }\nrustc() { echo "$COMPILER"; }\n'
            subprocess.run(['bash', '-e', '-c', stub + step_script('Install Rust')], cwd=self.repo, env=env, check=True)
            return dict(line.split('=', 1) for line in self.output.read_text().splitlines())['prefix']

        prefix = cache_prefix()
        self.assertRegex(prefix, r'^ci-rust-lock-[a-f0-9]{16}-lever-manifests-$')
        exact, older = prefix + 'current', prefix + 'older'
        script = step_script('Select Rust packages')
        for event, restored, affected, save in [
            ('pull_request', '', 'crowbar-lever', False),
            ('pull_request', older, full, False),
            ('push', exact, 'crowbar-fs', False),
            ('push', older, 'crowbar-lever', False),
            ('push', older, 'xtask', False),
            ('push', older, full, True),
            ('push', '', 'xtask', True),
            ('push', cache_prefix(compiler='older') + 'current', 'crowbar-lever', True),
            ('push', cache_prefix(lock='older') + 'current', 'crowbar-lever', True),
            ('push', cache_prefix(manifests='older') + 'current', 'crowbar-lever', True),
            ('schedule', exact, full, False),
            ('schedule', older, full, True),
        ]:
            with self.subTest(event=event, restored=restored, affected=affected):
                env = dict(self.env, EVENT=event, AFFECTED=affected, RUST_PACKAGES_ALL=full, PREFIX=prefix,
                           RESTORED=restored, CACHE_HIT='true' if restored == exact else ('false' if restored else ''),
                           GITHUB_OUTPUT=str(self.output))
                self.output.write_text('')
                subprocess.run(['bash', '-e', '-c', script], cwd=self.repo, env=env, check=True)
                outputs = dict(line.split('=', 1) for line in self.output.read_text().splitlines())
                self.assertEqual(outputs['packages'], full if save else affected)
                self.assertEqual(outputs.get('save') == 'true', save)

    def test_the_rust_legs_together_test_every_package_but_xtask(self):
        job = WORKFLOW.read_text().split('  rust:\n', 1)[1].split('  shell:\n', 1)[0]
        self.assertIn('suite: ${{ fromJSON(needs.changes.outputs.rust_legs) }}', job)
        self.assertIn('fail-fast: false', job)
        for step, leg in [('Lint', 'Lint'), ('Test', 'Crates')]:
            self.assertIn(f"- name: {step}\n        if: matrix.suite == '{leg}'\n", job)
        for step, legs in (('Test Lever', 'Lever'), ('Test Lever on real Codex', 'Codex')):
            self.assertIn(f"- name: {step}\n        if: startsWith(matrix.suite, '{legs}')\n"
                          "        env:\n          SUITE: ${{ matrix.suite }}\n", job)
        self.assertIn('RUST_TEST_THREADS: "8"', job)
        cargo = """cargo() {
          if [[ "$1" == metadata ]]; then printf '%s' "$METADATA"; else printf '%s\\n' "$*"; fi
        }
        """
        documented = ['crowbar-agent', 'crowbar-fs', 'crowbar-lever', 'crowbar-lever-ui']
        packages = [{'name': name, 'targets': [{'name': name, 'kind': ['bin'], 'doctest': False}]}
                    for name in ['crowbar-launcher', 'crowbar-portal', 'xtask']]
        packages += [{'name': name, 'targets': [{'name': name, 'kind': ['lib'], 'doctest': True},
                                                {'name': 'suite', 'kind': ['test'], 'doctest': False}]}
                     for name in documented]
        metadata = json.dumps({'packages': packages})

        def ran(step, affected):
            result = subprocess.run(['bash', '-eo', 'pipefail', '-c', cargo + step_script(step)], cwd=REPO_ROOT,
                                    env=dict(os.environ, AFFECTED=affected, METADATA=metadata), check=True, text=True,
                                    capture_output=True)
            return result.stdout.splitlines()

        recipe = tomllib.loads((REPO_ROOT / 'libs/crowbar-actions/recipes/codex.toml').read_text())
        asset = recipe['assets']['x86_64']
        setup = (REPO_ROOT / 'lever/src/codex/setup.rs').read_text()
        oldest = '.'.join(re.search(r'min_version: Some\(\((\d+), (\d+), (\d+)\)\)', setup).groups())
        self.assertIn(f'          OLDEST_CODEX: {oldest} ', job)
        newest = json.loads((REPO_ROOT / '.github/workflows/harness_releases.json').read_text())['codex']
        self.assertRegex(newest['hash'], '^sha256:[0-9a-f]{64}$')
        newest = (newest['version'], newest['hash'].removeprefix('sha256:'))
        with tempfile.TemporaryDirectory() as temp, patch.dict(os.environ, RUNNER_TEMP=temp, OLDEST_CODEX='1.0.0 old'):
            cargo += 'sudo() { :; }\ncurl() { printf "%s\\n" "$4"; }\nsha256sum() { cat; }\n'
            cargo += 'tar() { echo unpacked; }\nsync() { echo flushed; }\n'
            for suite, (version, sha) in {'Codex oldest': ('1.0.0', 'old'), 'Codex newest': newest}.items():
                with self.subTest(suite=suite), patch.dict(os.environ, SUITE=suite):
                    self.assertEqual(ran('Test Lever on real Codex', ''), [
                        f'https://github.com/openai/codex/releases/download/rust-v{version}/{asset}',
                        f'{sha}  {temp}/codex-{version}.tar.gz',
                        'unpacked', 'flushed',
                        'test --locked --all-features -p crowbar-lever --test suite -- '
                        '--ignored --test-threads=1 real_codex'])
            with patch.dict(os.environ, SUITE='Codex'), self.assertRaises(subprocess.CalledProcessError):
                ran('Test Lever on real Codex', '')
        real = (REPO_ROOT / 'lever/tests/suite/codex/real_client.rs').read_text()
        names = re.findall(r'#\[test\]\n#\[ignore[^\n]*\]\nfn (\w+)', real)
        self.assertEqual(len(names), real.count('#[test]'))
        self.assertTrue(names)
        for name in names:
            self.assertTrue(name.startswith('real_codex'), name)
        for affected, tested in [
            ('xtask', []),
            ('crowbar-fs xtask', ['crowbar-fs']),
            ('crowbar-lever', []),
            ('crowbar-lever xtask', []),
            ('crowbar-agent crowbar-lever', ['crowbar-agent']),
            ('crowbar-lever-ui', ['crowbar-lever-ui']),
            ('crowbar-fs crowbar-lever xtask', ['crowbar-fs']),
            ('crowbar-launcher', ['crowbar-launcher']),
            ('crowbar-launcher crowbar-portal xtask', ['crowbar-launcher', 'crowbar-portal']),
            ('crowbar-agent crowbar-fs crowbar-launcher', ['crowbar-agent', 'crowbar-fs', 'crowbar-launcher']),
        ]:
            with self.subTest(affected=affected):
                expected = []
                if tested:
                    args = ''.join(f' -p {package}' for package in tested)
                    expected.append(f'nextest run --profile ci --locked --all-features{args} --test-threads 8')
                if args := ''.join(f' -p {package}' for package in tested if package in documented):
                    expected.append(f'test --locked --all-features{args} --doc')
                self.assertEqual(ran('Test', affected), expected)
                self.assertEqual(classify.sandbox_only({'rust_packages': affected}, 'pull_request'), not expected)

    def rust_steps(self, suite, event, packages):
        """The steps one leg of the Rust job runs, from their conditions in ci.yml."""
        job = WORKFLOW.read_text().split('  rust:\n', 1)[1].split('  shell:\n', 1)[0]
        values = {'matrix.suite': suite, 'github.event_name': event, 'steps.selection.outputs.packages': packages,
                  'steps.selection.outputs.save': 'false', 'needs.changes.outputs.sandbox_only': self.sandbox_only}

        def holds(condition):
            for name, value in values.items():
                condition = condition.replace(name, repr(value))
            condition = condition.replace('&&', 'and').replace('||', 'or')
            return eval(condition, {'__builtins__': {}, 'contains': lambda text, part: part in text,
                                    'startsWith': str.startswith})

        flag = re.search(r'\n      SANDBOX_ONLY: \$\{\{ (.*) \}\}\n', job)[1]
        values['env.SANDBOX_ONLY'] = 'true' if holds(flag) else 'false'
        steps = [step.partition('\n') for step in job.split('\n      - name: ')[1:]]
        conditions = [(name, re.search(r'^        if: (.*)$', body, re.M)) for name, _, body in steps]
        return [name for name, condition in conditions if condition is None or holds(condition[1])]

    def test_crates_sets_up_rust_unless_a_pull_request_leaves_it_only_the_sandbox_check(self):
        setup = ['Install Rust', 'Restore Cargo cache', 'Prepare GPUI', 'Align file times with cached build',
                 'Install nextest']
        alone = 'Test that a downloaded harness runs alone'
        workflow = WORKFLOW.read_text()
        self.assertIn('\n      sandbox_only: ${{ steps.classify.outputs.sandbox_only }}\n', workflow)
        self.assertEqual(workflow.count('test_harnesses.py Alone'), 1)
        self.assertIn(f"- name: {alone}\n        if: matrix.suite == 'Crates'\n"
                      '        run: python3 .github/workflows/test_harnesses.py Alone\n', workflow)
        sandbox = ['Checkout', 'Select Rust packages', 'Prepare tests of system copies and app links', alone, 'Test']
        lever, xtask = ({f'{crate}/src/main.rs': 'fn main() { loop {} }\n'} for crate in ('lever', 'xtask'))
        for name, files, light in [
            ('lever', lever, True),
            ('xtask', xtask, True),
            ('both', lever | xtask, True),
            ('a document Lever reads', {'lever/README.md': 'Lever\n'}, True),
            ('documents alone', {'docs/VISION.md': 'The vision, amended\n'}, False),
            ('no crate', {'compositor/src/main.rs': 'fn main() { loop {} }\n'}, False),
            ("Lever's client", {'lever/client/src/lib.rs': 'pub fn run() {}\n'}, False),
            ('mixed', lever | {'base/person/src/account.rs': 'pub fn run() {}\n'}, False),
            ('an unknown file', lever | {'unknown': 'new\n'}, False),
            ('the workflow', lever | {'.github/workflows/ci.yml': 'name: CI\n'}, False),
        ]:
            before = self.git('rev-parse', 'HEAD')
            head = self.commit(files)
            for event in ({'base': before, 'head': head}, {'before': before, 'after': head},
                          {'before': '0' * 40, 'after': head}, {'event': 'schedule', 'after': head}):
                with self.subTest(name, **event):
                    packages = self.needs(**event)['rust_packages']
                    self.assertEqual(self.sandbox_only, 'true' if light and 'head' in event else 'false')
                    kind = event.get('event', 'pull_request' if 'head' in event else 'push')
                    ran = {leg: self.rust_steps(leg, kind, packages) for leg in self.rust_legs}
                    self.assertEqual(sum(steps.count(alone) for steps in ran.values()), 1 if packages else 0)
                    for leg, steps in ran.items():
                        if leg == 'Crates' and self.sandbox_only == 'true':
                            self.assertEqual(steps, sandbox)
                        else:
                            needed = setup if leg == 'Crates' else setup[:-1]
                            self.assertEqual([step for step in steps if step in setup], needed)
            self.commit({path: 'as before\n' for path in files})

    def test_one_leg_tests_remote_access_whenever_lever_or_its_remote_service_changes(self):
        step = 'Test remote access to Lever'
        for affected in ('', 'xtask', 'crowbar-fs', 'crowbar-agent', 'crowbar-lever', 'crowbar-remote',
                         'crowbar-lever crowbar-remote', 'crowbar-fs crowbar-remote xtask'):
            with self.subTest(affected):
                wanted = bool({'crowbar-lever', 'crowbar-remote'} & set(affected.split()))
                self.sandbox_only = 'false'
                legs = classify.rust_legs({'rust_packages': affected})
                ran = {leg: self.rust_steps(leg, 'pull_request', affected) for leg in legs}
                self.assertEqual(sum(steps.count(step) for steps in ran.values()), wanted)
                if 'Remote' in legs:
                    self.assertEqual(ran['Remote'], [
                        'Checkout', 'Install Rust', 'Restore Cargo cache', 'Prepare GPUI',
                        'Align file times with cached build', 'Select Rust packages', step])
        for path in ('lever/src/main.rs', 'lever/remote/src/lib.rs', 'libs/crowbar-protocol/src/lib.rs'):
            graph = classify.load_workspace_graph(REPO_ROOT)
            crate = next(name for folder, name in sorted(graph[0].items(), reverse=True) if path.startswith(f'{folder}/'))
            affected = classify.transitive_dependents({crate}, graph[1])
            self.assertTrue({'crowbar-lever', 'crowbar-remote'} & affected, path)
        script = step_script(step)
        self.assertIn('-p crowbar-remote --lib real_lever -- --ignored ', script)
        for said, code, passes in [('ok. 2 passed; 0 failed', 0, True), ('ok. 0 passed; 0 failed', 0, False),
                                   ('FAILED. 1 passed; 1 failed', 101, False), ('', 101, False)]:
            with self.subTest(said=said), tempfile.TemporaryDirectory() as temp:
                cargo = f'cargo() {{ if [[ "$1" == test ]]; then echo "test result: {said};"; return {code}; fi; }}\n'
                result = subprocess.run(['bash', '-e', '-c', cargo + script], cwd=REPO_ROOT, capture_output=True,
                                        env=dict(os.environ, RUNNER_TEMP=temp))
                self.assertEqual(result.returncode == 0, passes, result.stderr)
        tests = REPO_ROOT / 'lever/remote/src/tests'
        rig = (tests / 'real.rs').read_text()
        variables = re.findall(r'program\("(\w+)"\)', rig)
        self.assertTrue(variables)
        for variable in variables:
            self.assertIn(f' {variable}="$PWD/target/debug/', script)
        for stub in set(re.findall(r'crowbar-stub-\w+', rig)):
            self.assertIn(f' --example {stub}', script)
        files = sorted((tests / 'real').rglob('*.rs'))
        self.assertEqual(sorted(re.findall(r'^mod (\w+);$', rig, re.M)), [path.stem for path in files])
        for path in files:
            text = path.read_text()
            names = re.findall(r'#\[test\]\n#\[ignore[^\n]*\]\nfn (real_lever\w*)\(', text)
            self.assertTrue(names, path)
            self.assertEqual(len(names), text.count('#[test]'), path)

    def test_a_job_that_fails_or_is_cancelled_fails_the_gate(self):
        job = WORKFLOW.read_text().split('  rust:\n', 1)[1].split('  shell:\n', 1)[0]
        self.assertNotIn('continue-on-error', job)
        self.assertIn('\n      CROWBAR_ISOLATION_TESTS: "1"\n', job)
        gate = WORKFLOW.read_text().split('    name: CI passed\n', 1)[1]
        self.assertRegex(gate, r'\n    needs: \[[^]]*\brust\b[^]]*\]\n')
        self.assertTrue(gate.startswith('    if: always()\n'))
        self.assertIn("RESULTS: ${{ join(needs.*.result, ' ') }}\n", gate)
        script = step_script('Every job the change needed passed')
        for results, passes in [('success success skipped', True), ('success failure skipped', False),
                                ('failure success', False), ('success cancelled', False)]:
            with self.subTest(results=results):
                gate = subprocess.run(['bash', '-e', '-c', script], env=dict(self.env, RESULTS=results),
                                      capture_output=True)
                self.assertEqual(gate.returncode == 0, passes)

    def test_the_interface_legs_together_test_every_target_of_what_changed(self):
        job = WORKFLOW.read_text().split('  shell:\n', 1)[1].split('  compositor:\n', 1)[0]
        self.assertIn('include: ${{ fromJSON(needs.changes.outputs.interface_legs) }}', job)
        self.assertIn("- name: Test Interface\n        if: matrix.suite == 'Apps' || matrix.suite == 'Shell'\n", job)
        self.assertIn('fail-fast: false', job)
        self.assertIn("- name: Test Viewer\n        if: matrix.suite == 'Viewer'\n", job)
        packages = ['crowbar-ui', 'crowbaros-shell', 'crowbaros-viewer']
        all_packages = [arg for name in packages for arg in ('-p', name)]
        shell, viewer = packages[1:]
        targets = [{'name': name, 'targets': [{'name': name.replace('-', '_') if kind == 'lib' else name,
                                               'kind': [kind], 'test': True}]}
                   for name, kind in zip(packages, ['lib', 'bin', 'bin'])]
        targets[0]['targets'] += [{'name': 'masks', 'kind': ['test'], 'test': True},
                                  {'name': 'drawn', 'kind': ['example'], 'test': True},
                                  {'name': 'demo', 'kind': ['example'], 'test': False}]
        targets[1]['targets'] += [{'name': 'shell', 'kind': ['lib'], 'test': True},
                                  {'name': 'masks', 'kind': ['test'], 'test': True}]
        targets.append({'name': 'crowbar-fs', 'targets': [{'name': 'other', 'kind': ['test'], 'test': True}]})
        cargo = """cargo() {
          if [[ "$1" == metadata ]]; then printf '%s' "$METADATA"; else printf '%s\\n' "$@"; fi
        }
        """

        def ran(step, affected, event='pull_request', suite=''):
            env = dict(os.environ, EVENT=event, AFFECTED=affected, INTERFACE_PACKAGES_ALL=' '.join(packages),
                       SUITE=suite, METADATA=json.dumps({'packages': targets}))
            return subprocess.run(['bash', '-eo', 'pipefail', '-c', cargo + step_script(step)], cwd=REPO_ROOT,
                                  env=env, text=True, check=True, capture_output=True).stdout.splitlines()

        def selected(suite, affected, event='pull_request'):
            argv = ran('Test Interface', affected, event, suite)
            prefix = ['test', '--locked', '--all-features', *all_packages]
            self.assertEqual(argv[:len(prefix)], prefix)
            return argv[len(prefix):]

        shells = ['--bin', shell, '--lib', '--test', 'masks']
        apps = ['--example', 'drawn', '--lib', '--test', 'masks']
        for affected in (shell, f'{shell} {viewer}', ' '.join(packages)):
            self.assertEqual(selected('Shell', affected), shells)
        self.assertEqual(selected('Apps', ' '.join(packages)), apps)
        for event in ('push', 'schedule'):
            for affected in (shell, ''):
                self.assertEqual(selected('Shell', affected, event), shells)
                self.assertEqual(selected('Apps', affected, event), apps)
        with self.assertRaises(subprocess.CalledProcessError):
            ran('Test Interface', viewer, suite='Apps')
        self.assertEqual(ran('Test Viewer', viewer), [
            'nextest', 'run', '--profile', 'ci', '--locked', '--all-features', *all_packages, '--bin', viewer])

    def test_a_test_that_hangs_is_stopped_and_named_long_before_its_job_ends(self):
        profile = tomllib.loads((REPO_ROOT / '.config/nextest.toml').read_text())['profile']['ci']
        limit = profile['slow-timeout']
        seconds = int(limit['period'].removesuffix('s')) * limit['terminate-after']
        minutes = map(int, re.findall(r'timeout-minutes: (\d+)', WORKFLOW.read_text()))
        self.assertLess(seconds, 60 * min(minute for minute in minutes if minute >= 15) / 4)
        self.assertFalse(profile['fail-fast'])
        runs = re.findall(r'cargo nextest run (.*)', WORKFLOW.read_text())
        self.assertEqual(len(runs), 2)
        for run in runs:
            self.assertTrue(run.startswith('--profile ci '), run)

    def test_the_classifier_starts_only_the_interface_legs_with_something_to_do(self):
        gpui = classify.load_workspace_graph(REPO_ROOT)[2]
        apart = {'Shell': {'crowbaros-shell'}, 'Viewer': {'crowbaros-viewer'}}
        apart['Apps'] = gpui - apart['Shell'] - apart['Viewer']
        pick = random.Random(20261224)
        for _ in range(300):
            packages = set(pick.sample(sorted(gpui), pick.randrange(len(gpui) + 1)))
            appearance, spelling = pick.random() < 0.5, pick.random() < 0.5
            outputs = {'interface_packages': ' '.join(sorted(packages)),
                       'saved_appearance': str(appearance).lower(), 'spelling_desktop': str(spelling).lower()}
            legs = classify.interface_legs(outputs, 'pull_request')
            self.assertEqual({leg for leg in legs if leg in apart}, {leg for leg, tests in apart.items() if tests & packages})
            self.assertEqual('Lint' in legs, bool(packages))
            self.assertEqual('Desktop' in legs, appearance or spelling)
            for event in ('push', 'schedule'):
                whole = ['Lint', 'Apps', 'Shell', 'Viewer', *(['Desktop'] if appearance or spelling else [])]
                self.assertEqual(classify.interface_legs(outputs, event),
                                 whole if packages or appearance or spelling else [])
        self.needs(base=self.first, head=self.commit({'README.md': 'x'}))
        self.assertEqual(self.interface_legs, [])
        self.needs(base=self.first, head=self.commit({'apps/files/src/main.rs': 'a change'}))
        self.assertEqual(self.interface_legs, ['Lint', 'Apps'])

    def test_main_caches_every_interface_build_the_legs_restore(self):
        job = WORKFLOW.read_text().split('  shell:\n', 1)[1].split('  compositor:\n', 1)[0]
        guard = ("if: matrix.suite == 'Lint' && github.event_name != 'pull_request' "
                 "&& steps.cache.outputs.cache-hit != 'true'\n")
        for name in ('Prepare the Interface cache', 'Save Cargo cache'):
            self.assertIn(f'- name: {name}\n        {guard}', job)
        self.assertLess(job.index('Prepare the Interface cache'), job.index('Save Cargo cache'))

    def test_depot_runs_only_our_own_pull_requests_and_only_while_it_is_on(self):
        legs = ['Lint', 'Apps', 'Shell', 'Viewer', 'Desktop']
        for switch in ('on', 'off', '', 'true', None):
            for event in ('pull_request', 'push', 'schedule', None):
                for repo in ('crowbaros/crowbaros', '', None):
                    for source in ('crowbaros/crowbaros', 'example/crowbaros', '', None):
                        env = {'EVENT': event, 'CI_DEPOT': switch, 'REPO': repo, 'PR_REPO': source}
                        env = {name: value for name, value in env.items() if value is not None}
                        ours = (switch, event, repo, source) == ('on', 'pull_request', *['crowbaros/crowbaros'] * 2)
                        with self.subTest(**env):
                            self.assertEqual(classify.with_runners(legs, env), [
                                {'suite': leg, 'runner': classify.DEPOT if ours and leg in ('Shell', 'Viewer') else classify.GITHUB}
                                for leg in legs])

    def test_only_interface_can_run_on_depot(self):
        workflow = WORKFLOW.read_text()
        interface = workflow.split('  shell:\n', 1)[1].split('  compositor:\n', 1)[0]
        self.assertIn('    runs-on: ${{ matrix.runner }}\n', interface)
        self.assertEqual(workflow.count('runs-on: ${{ matrix.runner }}'), 1)
        self.assertEqual(set(re.findall(r'runs-on: (.*)', workflow + COMPOSITOR_WORKFLOW.read_text())),
                         {'ubuntu-24.04', '${{ matrix.runner }}'})
        self.assertIn('PR_REPO: ${{ github.event.pull_request.head.repo.full_name }}\n', workflow)

    def test_transfer_engine_changes_run_the_service_without_the_desktop_apps(self):
        head = self.commit({'libs/crowbar-transfer/src/writer.rs': 'pub fn ok() {}\n'})
        needs = self.needs(base=self.first, head=head)
        self.assertEqual(needs['rust_packages'].split(), ['crowbar-transfer', 'crowbar-transfer-service'])
        self.assertEqual(needs['interface_packages'], '')
        self.assertEqual(needs['boot'], 'true')

    def test_shared_libs_propagate_to_their_dependents(self):
        head = self.commit({'libs/crowbar-theme/src/lib.rs': 'pub fn ok() {}\n'})
        needs = self.needs(base=self.first, head=head)
        self.assertIn('crowbar-theme', needs['rust_packages'].split())
        self.assertIn('crowbar-portal', needs['rust_packages'].split())
        self.assertIn('crowbar-ui', needs['interface_packages'].split())
        self.assertIn('crowbaros-shell', needs['interface_packages'].split())

        ipc = self.commit({'libs/crowbar-ipc/src/lib.rs': 'pub fn ok() {}\n'})
        needs = self.needs(base=head, head=ipc)
        self.assertIn('crowbar-ipc', needs['rust_packages'].split())
        self.assertIn('crowbar-lever', needs['rust_packages'].split())
        self.assertIn('crowbar-notify', needs['rust_packages'].split())
        self.assertIn('crowbaros-shell', needs['interface_packages'].split())

        calc = self.commit({'libs/crowbar-calc/src/lib.rs': 'pub fn ok() {}\n'})
        needs = self.needs(base=ipc, head=calc)
        self.assertEqual(needs['rust_packages'].split(), ['crowbar-calc'])
        self.assertEqual(needs['interface_packages'].split(), ['crowbaros-calc', 'crowbaros-shell'])

    def test_gpui_inputs_and_fontconfig_run_every_interface_crate(self):
        _, _, gpui = classify.load_workspace_graph(REPO_ROOT)
        for path in ('third_party/gpui/patches/new.patch', 'third_party/gpui/packaging/prepare-gpui.py',
                     'base/host/fontconfig.sh'):
            with self.subTest(path=path):
                before = self.git('rev-parse', 'HEAD')
                head = self.commit({path: 'changed\n'})
                needs = self.needs(base=before, head=head)
                self.assertEqual(needs['boot'], 'true')
                self.assertEqual(needs['lab_scripts'], 'true')
                self.assertEqual(needs['rust_packages'], '')
                self.assertEqual(needs['interface_packages'].split(), sorted(gpui))

    def test_base_scripts_run_lab_scripts_and_boot_only(self):
        head = self.commit({'base/host/image.sh': 'set -eu\n'})
        needs = self.needs(base=self.first, head=head)
        self.assertEqual(needs, {
            'code': 'true', 'lab_scripts': 'true', 'compositor': 'false',
            'boot': 'true', 'rust_packages': '', 'interface_packages': '', 'saved_appearance': 'false',
            'spelling_desktop': 'false', 'verify_packages': '', 'hone': 'false',
        })

    def test_the_installer_the_crowbar_command_and_a_recipe_each_run_what_builds_on_them(self):
        head = self.commit({'libs/crowbar-vendor-apps/src/lib.rs': '// changed\n'})
        needs = self.needs(base=self.first, head=head)
        self.assertEqual(needs['rust_packages'].split(), ['crowbar-cli', 'crowbar-vendor-apps'])
        self.assertEqual(needs['interface_packages'].split(), ['crowbaros-lever-settings', 'crowbaros-software'])
        self.assertEqual(needs['boot'], 'true')
        command = self.commit({'libs/crowbar-actions/cli/src/main.rs': 'fn main() { }\n'})
        needs = self.needs(base=head, head=command)
        self.assertEqual(needs['rust_packages'].split(), ['crowbar-cli'])
        self.assertEqual(needs['interface_packages'], '')
        self.assertEqual(needs['boot'], 'true')
        recipe = self.commit({'libs/crowbar-actions/recipes/codex.toml': 'format = "tarball"\n'})
        recipe_packages = self.needs(base=command, head=recipe)['rust_packages'].split()
        for package in ('crowbar-actions', 'crowbar-cli', 'crowbar-vendor-apps'):
            self.assertIn(package, recipe_packages)
        readme = self.commit({'libs/crowbar-actions/README.md': 'The README\n'})
        self.assertEqual(self.needs(base=recipe, head=readme)['code'], 'false')

    def test_a_change_to_ci_or_the_workspace_lock_runs_lab_scripts_workspace_and_boot(self):
        for path, hone in (('Cargo.lock', 'false'),
                           ('.github/workflows/ci.yml', 'true'), ('.github/workflows/classify.py', 'true'),
                           ('.github/workflows/cache/zstdmt', 'false'),
                           ('.github/workflows/prune_builds.py', 'false')):
            with self.subTest(path=path):
                before = self.git('rev-parse', 'HEAD')
                head = self.commit({path: 'changed'})
                needs = self.needs(base=before, head=head)
                self.assertEqual(needs['code'], 'true')
                self.assertEqual(needs['lab_scripts'], 'true')
                self.assertEqual(needs['hone'], hone)
                self.assertEqual(needs['boot'], 'true')
                self.assertIn('crowbar-notify', needs['rust_packages'].split())
                self.assertIn('crowbar-lever', needs['rust_packages'].split())
                self.assertIn('crowbaros-shell', needs['interface_packages'].split())

    def test_accepting_a_codex_release_tests_lever_on_it(self):
        for name in ('harness_releases.json', 'harnesses.py'):
            with self.subTest(name=name):
                before = self.git('rev-parse', 'HEAD')
                needs = self.needs(base=before, head=self.commit({f'.github/workflows/{name}': 'changed'}))
                self.assertEqual(needs['rust_packages'].split(), ['crowbar-lever'])
                self.assertEqual(needs['lab_scripts'], 'true')
                self.assertEqual(needs['boot'], 'false')

    def test_the_base_cache_scripts_select_the_boot_that_uses_them(self):
        for name in ('desktop_key.py', 'void_cache.py'):
            before = self.git('rev-parse', 'HEAD')
            head = self.commit({f'.github/workflows/{name}': 'print("build")\n'})
            needs = self.needs(before=before, after=head)
            self.assertEqual(needs['lab_scripts'], 'true')
            self.assertEqual(needs['boot'], 'true')

    def test_the_void_apps_job_is_checked_without_building_anything(self):
        for name in ('void_apps.py', 'test_void_apps.py', 'void-apps.yml'):
            with self.subTest(name=name):
                before = self.git('rev-parse', 'HEAD')
                needs = self.needs(base=before, head=self.commit({f'.github/workflows/{name}': 'changed'}))
                self.assertEqual((needs['lab_scripts'], needs['boot'], needs['compositor']), ('true', 'false', 'false'))
                self.assertEqual((needs['rust_packages'], needs['interface_packages']), ('', ''))

    def test_guardrail_config_and_manifest_changes_trigger_expected_jobs(self):
        for path in ('.cargo/config.toml', 'rustfmt.toml', 'clippy.toml'):
            with self.subTest(path=path):
                before = self.git('rev-parse', 'HEAD')
                head = self.commit({path: '# updated\n'})
                needs = self.needs(base=before, head=head)
                self.assertEqual(needs['code'], 'true')
                self.assertEqual(needs['compositor'], 'true')
                self.assertIn('xtask', needs['rust_packages'].split())
                self.assertIn('crowbaros-shell', needs['interface_packages'].split())

        before = self.git('rev-parse', 'HEAD')
        deny_head = self.commit({'deny.toml': '[advisories]\n'})
        needs = self.needs(base=before, head=deny_head)
        self.assertEqual(needs['code'], 'true')
        self.assertEqual(needs['compositor'], 'false')
        self.assertEqual(needs['boot'], 'false')
        self.assertEqual(needs['rust_packages'].split(), ['xtask'])
        self.assertEqual(needs['interface_packages'], '')

        calc_manifest = (REPO_ROOT / 'apps/calc/Cargo.toml').read_text() + '\n# touched\n'
        manifest_head = self.commit({'apps/calc/Cargo.toml': calc_manifest})
        needs = self.needs(base=deny_head, head=manifest_head)
        self.assertEqual(needs['code'], 'true')
        self.assertEqual(needs['boot'], 'true')
        self.assertEqual(needs['rust_packages'].split(), ['xtask'])
        self.assertEqual(needs['interface_packages'].split(), ['crowbaros-calc'])

        xtask_head = self.commit({'xtask/src/lib.rs': 'pub fn check() {}\n'})
        needs = self.needs(base=manifest_head, head=xtask_head)
        self.assertEqual(needs['code'], 'true')
        self.assertEqual(needs['compositor'], 'false')
        self.assertEqual(needs['boot'], 'false')
        self.assertEqual(needs['rust_packages'].split(), ['xtask'])
        self.assertEqual(needs['interface_packages'], '')

    def test_workflow_lists_match_actual_workspace_members(self):
        dir_to_pkg, _, gpui_pkgs = classify.load_workspace_graph(REPO_ROOT)
        all_pkgs = set(dir_to_pkg.values())
        expected_rust = sorted(all_pkgs - gpui_pkgs)
        expected_iface = sorted(gpui_pkgs)
        text = WORKFLOW.read_text()
        self.assertIn(f'RUST_PACKAGES_ALL: "{" ".join(expected_rust)}"', text)
        self.assertIn(f'INTERFACE_PACKAGES_ALL: "{" ".join(expected_iface)}"', text)
        self.assertIn('needs: [changes, workflow, check, hone, guardrails, rust, shell, compositor, verify, boot]', text)
        self.assertIn('key: base-build-${{ steps.name.outputs.desktop }}\n          restore-keys: base-build-\n', text)

    def test_a_pull_request_never_boots(self):
        # Base boots only on main and weekly schedules.
        self.assertIn("    name: Base boots\n    needs: changes\n"
                      "    if: github.event_name != 'pull_request' && needs.changes.outputs.boot == 'true'\n",
                      WORKFLOW.read_text())

    def interface_installs(self, leg):
        """The Ubuntu packages the Interface job installs on a leg's runner."""
        installer = self.repo / '.github/workflows/apt_install.sh'
        installer.parent.mkdir(parents=True, exist_ok=True)
        installer.write_text('#!/bin/sh\nprintf "%s\\n" "$@"\n')
        installer.chmod(0o755)
        return set(subprocess.check_output(['bash', '-e', '-c', step_script('Install libraries')], cwd=self.repo,
                                           env=dict(self.env, SUITE=leg), text=True).splitlines())

    def test_every_interface_leg_installs_what_gpui_links(self):
        for leg in INTERFACE_LEGS:
            with self.subTest(leg=leg):
                self.assertLessEqual({'pkg-config', 'patch', 'libxkbcommon-dev', 'libxkbcommon-x11-dev', 'libwayland-dev',
                                      'libfontconfig-dev', 'libfreetype-dev'}, self.interface_installs(leg))
        step = WORKFLOW.read_text().split('- name: Install libraries\n', 1)[1].split('run: |', 1)[0]
        self.assertIn('SUITE: ${{ matrix.suite }}\n', step)

    def media_tools_named(self, added=None):
        """The media tools named in the code each Interface leg runs, with `added` code in a package.

        Desktop also runs one Viewer test, which is left out: Viewer's other code names every tool."""
        workflow = WORKFLOW.read_text()
        folders = {package: folder for folder, package in classify.load_workspace_graph(REPO_ROOT)[0].items()}
        packages, headless = (set(re.search(rf'{name}: "(.*)"', workflow)[1].split())
                              for name in ('INTERFACE_PACKAGES_ALL', 'HEADLESS_PACKAGES'))
        fixtures = [REPO_ROOT / 'libs/crowbar-theme/tests/fixtures/saved-appearance/journey.py',
                    REPO_ROOT / 'libs/crowbar-spelling/tests/fixtures/desktop.py']
        desktop = {name for path in fixtures for name in re.findall(r'"(crowbaros-[\w-]+)"', path.read_text())}
        self.assertLessEqual({'crowbaros-shell', 'crowbaros-editor'}, desktop)
        runs = {'Lint': headless, 'Apps': packages - {'crowbaros-shell', 'crowbaros-viewer'},
                'Shell': {'crowbaros-shell'}, 'Viewer': {'crowbaros-viewer'}, 'Desktop': desktop - {'crowbaros-viewer'}}
        tools = '|'.join(re.escape(tool) for tool in sorted(set().union(*MEDIA_TOOLS.values())))
        name = re.compile(rf'"(?:/[\w./-]*/)?({tools})"|\b(ffmpeg)::')
        named = {package: set() for package in packages}
        for package in packages:
            for code in [*(path.read_text() for path in (REPO_ROOT / folders[package]).rglob('*.rs')),
                         (added or {}).get(package, '')]:
                named[package].update(filter(None, itertools.chain(*name.findall(code))))
        return {leg: set().union(*(named[package] for package in crates)) for leg, crates in runs.items()}

    def test_a_media_tool_is_installed_on_the_legs_whose_code_names_it_and_no_other(self):
        named = self.media_tools_named()
        installed = {leg: self.interface_installs(leg) for leg in INTERFACE_LEGS}
        shared = set.intersection(*installed.values())
        self.assertEqual(set().union(*installed.values()) - shared, set(MEDIA_TOOLS))
        for package, programs in MEDIA_TOOLS.items():
            with self.subTest(package=package):
                users = {leg for leg in INTERFACE_LEGS if named[leg] & programs}
                self.assertTrue(users)
                self.assertEqual({leg for leg in INTERFACE_LEGS if package in installed[leg]}, users)

    def test_a_media_tool_is_seen_on_every_leg_that_would_run_it_however_it_is_started(self):
        for package, code, tool, legs in [
            ('crowbaros-monitor', 'command("/usr/bin/ffprobe", &[])', 'ffprobe', {'Lint', 'Apps'}),
            ('crowbaros-monitor', 'command("/bin/ffprobe", &["-version"])', 'ffprobe', {'Lint', 'Apps'}),
            ('crowbaros-theme-studio', 'Command::new("qpdf")', 'qpdf', {'Lint', 'Apps', 'Desktop'}),
            ('crowbaros-shell', 'spawn(\n    "pdfinfo",\n)', 'pdfinfo', {'Shell', 'Desktop'}),
            ('crowbaros-files', 'const THUMBNAILER: &str = "vips";', 'vips', {'Apps'}),
        ]:
            with self.subTest(package=package):
                named = self.media_tools_named({package: code})
                self.assertEqual({leg for leg in INTERFACE_LEGS if tool in named[leg]}, legs | {'Viewer'})

    def test_the_rust_job_installs_ffmpeg_before_it_tests_the_recorder(self):
        self.assertIn('ffmpeg', step_script('Install FFmpeg').split())
        text = WORKFLOW.read_text()
        rust = text[text.index('\n  rust:\n'):text.index('\n  shell:\n')]
        self.assertIn("      - name: Install FFmpeg\n"
                      "        if: matrix.suite == 'Crates' && contains(steps.selection.outputs.packages, 'crowbar-recorder')\n",
                      rust)
        self.assertLess(rust.index('- name: Install FFmpeg'), rust.index('- name: Test\n'))

    def test_rust_and_interface_jobs_lint_with_all_features_and_cache(self):
        text = WORKFLOW.read_text()
        self.assertEqual(text.count('--component clippy'), 2)
        self.assertIn('cargo clippy --locked --all-targets --all-features "${args[@]}" -- -D warnings', text)
        self.assertIn('cargo test --locked --all-features "${args[@]}"', text)
        key = next(line for line in text.splitlines() if 'key: ci-interface-' in line)
        self.assertIn("hashFiles('Cargo.lock'", key)
        self.assertIn("hashFiles('Cargo.toml', 'libs/crowbar-ui/Cargo.toml', 'libs/crowbar-ui/src/**/*.rs', "
                      "'libs/crowbar-protocol/src/**/*.rs', '.github/workflows/cache/zstdmt', '.github/workflows/prune_builds.py')", key)

    def prunes(self, cargo):
        """The environment of a step that prunes builds, where `cargo` is this shell script."""
        for path in ['.github/workflows/prune_builds.py', *prune_builds.DESKTOP_CHECKS]:
            (self.repo / path).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(REPO_ROOT / path, self.repo / path)
        tools = self.repo.parent / 'tools'
        tools.mkdir(exist_ok=True)
        (tools / 'cargo').write_text(f'#!/bin/sh\n{cargo}\n')
        (tools / 'cargo').chmod(0o755)
        return dict(self.env, PATH=f"{tools}:{self.env['PATH']}", RUST_PACKAGES_ALL='crowbar-fs crowbar-lever xtask',
                    INTERFACE_PACKAGES_ALL='crowbar-ui crowbaros-shell')

    def test_build_caches_compress_distant_repeats_and_restore_with_stock_unzstd(self):
        path = self.repo / 'path'
        (self.repo / 'target').mkdir()
        env = dict(self.prunes('true'), GITHUB_WORKSPACE=str(REPO_ROOT), GITHUB_PATH=str(path))
        for job in ('Rust', 'Interface', 'desktop build'):
            path.write_text('')
            subprocess.run(['bash', '-e', '-c', step_script(f'Prepare the {job} cache')], cwd=self.repo, env=env,
                           check=True)
            self.assertEqual(path.read_text().splitlines(), [str(WORKFLOW_DIR / 'cache')])
        block = hashlib.shake_256(b'build').digest(4 * 1024 * 1024)
        tools = dict(env, PATH=f"{WORKFLOW_DIR / 'cache'}:{env['PATH']}")
        packed = subprocess.check_output(['zstdmt', '-q', '-c'], input=block * 2, env=tools)
        self.assertLess(len(packed), len(block) * 1.1)
        self.assertEqual(subprocess.check_output(['unzstd', '-q', '-c'], input=packed, env=env), block * 2)

    def test_only_main_clears_incompatible_workspace_builds_before_rebuilding_interface(self):
        job = WORKFLOW.read_text().split('  shell:\n', 1)[1].split('  compositor:\n', 1)[0]
        guard = ("if: matrix.suite == 'Lint' && github.event_name != 'pull_request' "
                 "&& steps.cache.outputs.cache-hit != 'true' "
                 "&& steps.cache.outputs.cache-matched-key != '' && steps.align.outputs.reuse != 'true'")
        clean = 'run: cargo clean --workspace --locked'
        self.assertIn(f'{guard}\n        {clean}\n', job)
        self.assertIn('PRIMARY: ${{ steps.cache.outputs.cache-primary-key }}', job)
        self.assertIn('RESTORED: ${{ steps.cache.outputs.cache-matched-key }}', job)
        self.assertLess(job.index('Prepare GPUI'), job.index('id: align'))
        self.assertLess(job.index('id: align'), job.index(clean))
        self.assertLess(job.index(clean), job.index('- name: Lint'))

    def test_interface_tracks_fontconfig_without_watching_the_system_library_directory(self):
        step = 'Use the linker defaults for Fontconfig'
        script = step_script(step)
        env_file = self.repo / 'env'
        env = dict(self.env, RUNNER_TEMP=str(self.repo), GITHUB_ENV=str(env_file), GITHUB_OUTPUT=str(self.output),
                   PKG_CONFIG_LIBDIR=str(self.repo), PKG_CONFIG_SYSTEM_LIBRARY_PATH='/usr/lib')
        pc = self.repo / 'fontconfig.pc'

        def configure(version, directory):
            pc.write_text(f'Name: Fontconfig\nDescription: Fonts\nVersion: {version}\nLibs: -L{directory} -lfontconfig\n')
            env_file.write_text('')
            self.output.write_text('')
            subprocess.run(['bash', '-e', '-c', script], cwd=REPO_ROOT, env=env, check=True)
            tool = dict(line.split('=', 1) for line in env_file.read_text().splitlines())['PKG_CONFIG']
            key = dict(line.split('=', 1) for line in self.output.read_text().splitlines())['key']
            flags = subprocess.check_output([tool, '--libs', 'fontconfig'], text=True,
                                            env=dict(env, PKG_CONFIG_ALLOW_SYSTEM_LIBS='1'))
            return key, tool, flags.split()

        key, tool, flags = configure('1', '/usr/lib')
        self.assertEqual(flags, ['-lfontconfig'])
        self.assertEqual(configure('1', '/usr/lib'), (key, tool, flags))
        (self.repo / 'unrelated.pc').write_text(pc.read_text().replace('fontconfig', 'unrelated'))
        other = subprocess.check_output([tool, '--libs', 'unrelated'], text=True,
                                        env=dict(env, PKG_CONFIG_ALLOW_SYSTEM_LIBS='1'))
        self.assertEqual(other.split(), ['-L/usr/lib', '-lunrelated'])
        for version, directory, expected in [('2', '/usr/lib', flags), ('1', '/opt/fonts', ['-L/opt/fonts', *flags])]:
            other_key, other_tool, found = configure(version, directory)
            self.assertNotEqual(key, other_key)
            self.assertNotEqual(tool, other_tool)
            self.assertEqual(found, expected)
        job = WORKFLOW.read_text().split('  shell:\n', 1)[1].split('  compositor:\n', 1)[0]
        self.assertLess(job.index(step), job.index('Restore Cargo cache'))
        self.assertIn('id: fontconfig', job)
        self.assertIn('-${{ steps.fontconfig.outputs.key }}', job)

    def test_the_void_build_tracks_the_contents_of_the_font_libraries(self):
        script = (REPO_ROOT / 'base/host/build.sh').read_text()
        self.assertIn('PKG_CONFIG=$(sh /src/base/host/fontconfig.sh /tmp /usr/lib/libfontconfig.so /usr/lib/libfreetype.so)', script)
        self.assertIn('export PKG_CONFIG', script)
        font, freetype = self.repo / 'libfontconfig.so', self.repo / 'libfreetype.so'
        command = ['sh', REPO_ROOT / 'base/host/fontconfig.sh', self.repo, font, freetype]
        env = dict(self.env, PKG_CONFIG_LIBDIR=str(self.repo), PKG_CONFIG_SYSTEM_LIBRARY_PATH='/usr/lib64')
        (self.repo / 'fontconfig.pc').write_text(
            'Name: Fontconfig\nDescription: Fonts\nVersion: 1\nLibs: -L/usr/lib64 -lfontconfig -lfreetype\n')

        def tool():
            return subprocess.check_output(command, env=env, text=True).strip()

        font.write_bytes(b'fonts')
        freetype.write_bytes(b'letters')
        initial = tool()
        flags = subprocess.check_output([initial, '--libs', 'fontconfig'], text=True,
                                        env=dict(env, PKG_CONFIG_ALLOW_SYSTEM_LIBS='1'))
        self.assertEqual(flags.split(), ['-lfontconfig', '-lfreetype'])
        (self.repo / 'unrelated.so').touch()
        font.touch()
        self.assertEqual(tool(), initial)
        font.write_bytes(b'other fonts')
        changed = tool()
        self.assertNotEqual(changed, initial)
        freetype.write_bytes(b'other letters')
        self.assertNotEqual(tool(), changed)
        font.unlink()
        self.assertNotEqual(subprocess.run(command, env=env, capture_output=True).returncode, 0)

    def test_guardrails_reuse_only_the_same_checker_and_scan_current_sources(self):
        job = WORKFLOW.read_text().split('  guardrails:\n', 1)[1].split('  rust:\n', 1)[0]
        self.assertNotIn('restore-keys:', job)
        self.assertIn('key: ci-guardrails-${{ steps.rustc.outputs.key }}', job)
        self.assertEqual(job.count('          path: target\n'), 2)
        self.assertIn("- name: Align the guardrail sources\n        if: steps.cache.outputs.cache-hit == 'true'\n", job)
        self.assertIn("- name: Save the guardrail build\n"
                      "        if: github.event_name != 'pull_request' && steps.cache.outputs.cache-hit != 'true'\n", job)
        self.assertIn('key: ${{ steps.cache.outputs.cache-primary-key }}', job)
        self.assertLess(job.index('cargo test --locked -p xtask'), job.index('actions/cache/save@'))

        def key(compiler='stable'):
            self.output.write_text('')
            env = dict(self.env, GITHUB_OUTPUT=str(self.output), COMPILER=compiler)
            stub = 'rustup() { :; }\nrustc() { echo "$COMPILER"; }\n'
            subprocess.run(['bash', '-e', '-c', stub + step_script('Install Rust for Guardrails')],
                           cwd=self.repo, env=env, check=True)
            return self.output.read_text().strip()

        self.commit({'Cargo.lock': 'one', 'xtask/src/lib.rs': 'fn check() {}'})
        original = key()
        self.assertNotEqual(original, key('next'))
        self.commit({'lever/src/main.rs': 'fn run() {}'})
        self.assertEqual(original, key())
        checker = self.repo / 'xtask/src/lib.rs'
        source = self.repo / 'lever/src/main.rs'
        fresh = source.stat().st_mtime_ns
        subprocess.run(['bash', '-e', '-c', step_script('Align the guardrail sources')],
                       cwd=self.repo, env=self.env, check=True)
        self.assertLess(checker.stat().st_mtime_ns, fresh)
        self.assertEqual(source.stat().st_mtime_ns, fresh)
        self.commit(moves=[('xtask/src/lib.rs', 'xtask/src/main.rs')])
        self.assertNotEqual(original, key())
        for path in ('xtask/src/main.rs', 'xtask/Cargo.toml', 'Cargo.lock', 'Cargo.toml'):
            with self.subTest(path=path):
                before = key()
                self.commit({path: 'changed'})
                self.assertNotEqual(before, key())

    def test_the_main_cache_contains_the_lever_only_build_before_recording_its_revision(self):
        job = WORKFLOW.read_text().split('  rust:\n', 1)[1].split('  shell:\n', 1)[0]
        step = 'Prepare the Rust cache'
        guard = ("if: matrix.suite == 'Lint' && github.event_name != 'pull_request' "
                 "&& steps.selection.outputs.save == 'true'")
        for name in (step, 'Save Cargo cache'):
            self.assertIn(f'- name: {name}\n        {guard}\n', job)
        self.assertLess(job.index(step), job.index('Save Cargo cache'))
        self.assertEqual(job.count('AFFECTED: ${{ steps.selection.outputs.packages }}'), 2)
        lock = "${{ hashFiles('Cargo.lock') }}"
        self.assertIn(f'LOCK: {lock}', job)
        self.assertIn("MANIFESTS: ${{ hashFiles('.cargo/config.toml', 'Cargo.toml', 'lever/Cargo.toml') }}", job)
        prefix = '${{ steps.rustc.outputs.prefix }}'
        sources = ("${{ hashFiles('lever/src/**/*.rs', 'libs/*/src/**/*.rs', "
                   "'!libs/crowbar-ui/src/**/*.rs', '.github/workflows/cache/zstdmt', '.github/workflows/prune_builds.py') }}")
        self.assertIn(f'key: {prefix}{sources}\n', job)
        self.assertIn(f'restore-keys: |\n            {prefix}\n            ci-rust-{lock}-\n            ci-rust-\n', job)
        self.assertIn(f'PREFIX: {prefix}\n', job)
        self.assertIn('RESTORED: ${{ steps.cache.outputs.cache-matched-key }}', job)
        stamp = self.repo / 'target/.ci-built-sha'
        stamp.parent.mkdir()
        script = step_script(step)
        calls = self.repo.parent / 'calls'
        note = f'echo "$*" >> {calls}'
        for call in (1, 6, 7, 12):
            with self.subTest(failing_call=call):
                calls.write_text('')
                env = self.prunes(f'{note}\n[ "$(wc -l < {calls})" != {call} ]')
                failed = subprocess.run(['bash', '-e', '-c', script], cwd=self.repo, env=env, capture_output=True)
                self.assertNotEqual(failed.returncode, 0)
                self.assertFalse(stamp.exists())

        calls.write_text('')
        env = dict(self.prunes(note), GITHUB_WORKSPACE=str(self.repo), GITHUB_PATH=os.devnull)
        subprocess.run(['bash', '-e', '-c', script], cwd=self.repo, env=env, check=True, capture_output=True)
        json_output = '--message-format=json-render-diagnostics'
        every = '-p crowbar-fs -p crowbar-lever -p xtask'
        commands = [
            f'clippy --locked --all-targets --all-features {every} {json_output} -- -D warnings',
            f'clippy --locked {every} {json_output} -- -D warnings',
            f'test --locked --all-features -p crowbar-fs --no-run {json_output}',
            f'clippy --locked --all-targets --all-features -p crowbar-lever {json_output} -- -D warnings',
            f'clippy --locked -p crowbar-lever {json_output} -- -D warnings',
            f'test --locked --all-features -p crowbar-lever --no-run {json_output}',
        ]
        self.assertEqual(calls.read_text().splitlines(), commands * 2)
        self.assertEqual(stamp.read_text().strip(), self.git('rev-parse', 'HEAD'))

    def test_a_slow_package_mirror_gives_way_to_the_next_and_the_last_is_waited_for(self):
        script = WORKFLOW_DIR / 'apt_install.sh'
        with tempfile.TemporaryDirectory() as temp:
            temp = Path(temp)
            sources, asked = temp / 'sources', temp / 'asked'
            for name, body in {
                'sudo': 'case "$1" in rm) ;; *) exec "$@" ;; esac',
                'apt-get': f'at=$(sed -n "s/^URIs: //p" {sources})\necho "$at $*" >> {asked}\n'
                           'case " $* " in *" --download-only "*) case " $SLOW " in *" $at "*) exec sleep 9 ;; esac ;; esac',
            }.items():
                (temp / name).write_text(f'#!/bin/sh\n{body}\n')
                (temp / name).chmod(0o755)

            def install(*slow, **changes):
                sources.write_text('URIs: first\n')
                asked.write_text('')
                env = {**self.env, 'PATH': f"{temp}:{self.env['PATH']}", 'SOURCES': str(sources), 'LIMIT': '0.3',
                       'SLOW': ' '.join(slow), 'CI': 'true', **changes}
                result = subprocess.run([script, 'one', 'two'], env=env, text=True, capture_output=True)
                return result, [line.split() for line in asked.read_text().splitlines()]

            mirrors = ['first', 'http://archive.ubuntu.com/ubuntu', 'https://mirrors.edge.kernel.org/ubuntu']
            for slow in range(len(mirrors) + 1):
                with self.subTest(slow=slow):
                    result, calls = install(*mirrors[:slow])
                    self.assertEqual(result.returncode, 0, result.stderr)
                    used = mirrors[:slow + 1]
                    self.assertEqual([call[0] for call in calls if call[1] == 'update'], used)
                    self.assertEqual(calls[-1], [used[-1], *'install -y -q --no-install-recommends one two'.split()])
                    self.assertEqual(result.stdout.count('::warning'), slow)
            result, calls = install(CI='')
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(calls, [])

    def test_every_job_installs_packages_through_the_mirrors(self):
        for path in WORKFLOW_DIR.glob('*.yml'):
            self.assertNotIn('apt-get', path.read_text(), path.name)

    def test_pruning_keeps_every_build_the_commands_use_and_no_other(self):
        pick = random.Random(20261224)
        for _ in range(60):
            with tempfile.TemporaryDirectory() as temp:
                target = Path(temp) / 'debug'
                named, kept, gone = [], set(), set()
                for number in range(pick.randrange(1, 9)):
                    unit = target / f'build/crate-{pick.randrange(3)}/{number:016x}'
                    (unit / 'out/deep').mkdir(parents=True)
                    library, program = unit / 'out/deep/lib.rlib', unit / 'out/program'
                    for path in (library, program):
                        path.write_text('built')
                    use = pick.choice(['library', 'linked program', 'script output', 'nothing'])
                    if use == 'library':
                        named.append(str(library))
                    elif use == 'linked program':
                        os.link(program, target / f'program-{number}')
                        named.append(str(target / f'program-{number}'))
                    elif use == 'script output':
                        named.append(str(unit / 'out'))
                    (gone if use == 'nothing' else kept).add(unit)
                units = target / 'build'
                with redirect_stdout(io.StringIO()) as log:
                    counts = prune_builds.prune(units, [*named, str(target / 'absent')])
                left = set(units.glob('*/*'))
                if kept:
                    self.assertEqual((left, counts), (kept, (len(gone), len(kept))))
                else:
                    self.assertEqual((left, counts[0]), (gone, 0))
                    self.assertIn('::warning', log.getvalue())

    def test_the_pruned_interface_cache_holds_what_the_legs_and_desktop_checks_build(self):
        packages = ['crowbar-ui', 'crowbaros-calc', 'crowbaros-shell']
        commands = [' '.join(command) for command in prune_builds.interface(packages)]
        chosen = ' '.join(f'-p {name}' for name in packages)
        self.assertEqual(commands[:3], [
            f'cargo clippy --locked --all-targets --all-features {chosen} -- -D warnings',
            f'cargo clippy --locked {chosen} -- -D warnings',
            f'cargo test --locked --all-features {chosen} --no-run'])
        self.assertIn('HEADLESS_PACKAGES: "' + ' '.join(prune_builds.WITHOUT_GPUI) + '"', WORKFLOW.read_text())
        self.assertEqual([command.split()[1] for command in commands[5:]], ['test', 'build', 'test'])
        for command in commands[5:]:
            self.assertIn('--bin crowbaros-', command)
            self.assertIn('-p crowbar-ui', command)
            self.assertNotIn('--message-format', command)

    def test_what_ships_is_linted_without_the_features_a_test_turns_on(self):
        self.assertEqual(WORKFLOW.read_text().count('          cargo clippy --locked "${args[@]}" -- -D warnings\n'), 2)
        self.assertIn('        run: cargo clippy --locked -- -D warnings\n', COMPOSITOR_WORKFLOW.read_text())

    def test_the_void_package_cache_starts_again_each_week(self):
        text = WORKFLOW.read_text()
        before = time.strftime('%G-W%V', time.gmtime())
        with tempfile.TemporaryDirectory() as temporary:
            output = Path(temporary) / 'output'
            subprocess.run(['bash', '-e', '-c', step_script('Name the Void root and desktop build')], cwd=REPO_ROOT, check=True,
                           env={'PATH': os.environ['PATH'], 'GITHUB_OUTPUT': str(output)})
            named = dict(line.split('=', 1) for line in output.read_text().splitlines())
        after = time.strftime('%G-W%V', time.gmtime())
        self.assertIn(named['week'], {before, after})
        self.assertTrue(named['root'].endswith(f'-{named["week"]}'))
        with chdir(REPO_ROOT):
            self.assertEqual(named['desktop'], desktop_key('HEAD'))
        self.assertIn("key: base-packages-${{ steps.name.outputs.week }}-"
                      "${{ hashFiles('base/config.json', '.github/workflows/void_cache.py') }}\n", text)
        self.assertIn('restore-keys: base-packages-${{ steps.name.outputs.week }}-\n', text)
        self.assertEqual(text.count('base-packages-'), 3)

    def test_the_void_cache_keeps_build_and_lab_packages_and_standalone_downloads(self):
        job = WORKFLOW.read_text().split('  boot:\n', 1)[1].split('  prune:\n', 1)[0]
        step = 'Prepare the Void package cache'
        self.assertLess(job.index('Build, boot, and check Base'), job.index(step))
        self.assertLess(job.index(step), job.index('Save the Void packages'))
        self.assertIn(f"- name: {step}\n        if: steps.packages.outputs.cache-hit != 'true'\n", job)
        self.assertEqual(job.count('path: ~/.cache/crowbaros/void\n'), 2)
        cache = Path(self.env['HOME']) / '.cache/crowbaros/void'
        cache.mkdir(parents=True)
        staging = self.repo / 'temp'
        staging.mkdir()
        config = json.loads((REPO_ROOT / 'base/config.json').read_text())

        def download(tool):
            return config[tool + '_sha256'] + '-' + config[tool + '_url'].rsplit('/', 1)[1]

        query = f'xbps-static-{config["xbps_static_sha256"]}/usr/bin/xbps-query.static'
        archives = {download(tool) for tool in ('rust', 'opencode', 'xbps_static', 'void_apps')}
        archives.update({'packages/kernel-1_1.x86_64.xbps', 'packages/kernel-1_1.x86_64.xbps.sig2',
                         'packages/icons-3_1.noarch.xbps'})
        kept = {download('appimage_runtime'), download('opencode_license'), 'pin-en_US.dic', 'unrelated.tar.xz',
                'packages/kernel-1_2.x86_64.xbps', 'packages/shared-1_1.x86_64.xbps', 'packages/shared-1_1.x86_64.xbps.sig2',
                'packages/lab-9_1.noarch.xbps', 'packages/gcc-2_1.x86_64.xbps', 'rust-pin-toolchain/bin/rustc',
                'opencode-pin/opencode', 'void-apps-pin/apps.json', query}
        for name in archives | kept:
            (cache / name).parent.mkdir(parents=True, exist_ok=True)
            (cache / name).touch()
        tool = cache / query
        tool.chmod(0o755)

        def prepare(builder, *, check=True):
            tool.write_text('#!/bin/sh\n'
                            'case "$*" in\n'
                            '  "-r "*/rootfs" -l") printf "ii kernel-1_1 K\\nii shared-1_1 S\\nii icons-3_1 I\\n" ;;\n'
                            f'  "-r "*/buildroot" -l") {builder} ;;\n'
                            '  *) exit 1 ;;\n'
                            'esac\n')
            return subprocess.run(['bash', '-e', '-c', step_script(step)], cwd=REPO_ROOT, check=check,
                                  env=dict(self.env, RUNNER_TEMP=str(staging)), text=True, capture_output=True)

        for failure in ('exit 0', 'exit 1'):
            self.assertNotEqual(prepare(failure, check=False).returncode, 0)
            self.assertFalse(list(staging.iterdir()))
            self.assertEqual({str(p.relative_to(cache)) for p in cache.rglob('*') if p.is_file()}, archives | kept)
        (cache / 'packages/kernel-1_1.x86_64.xbps').write_bytes(b'kernel')
        for size in (6, 0):
            result = prepare('printf "ii gcc-2_1 G\\nii shared-1_1 S\\n"')
            self.assertIn(f'({size} bytes)', result.stdout)
            self.assertEqual({p.name for p in staging.iterdir()}, {Path(p).name for p in archives})
            self.assertEqual({str(p.relative_to(cache)) for p in cache.rglob('*') if p.is_file()}, kept)

    def run_prune(self, caches, env):
        env = dict(env)
        with tempfile.TemporaryDirectory() as temporary:
            bin_dir = Path(temporary) / 'bin'
            bin_dir.mkdir()
            (Path(temporary) / 'caches.json').write_text(json.dumps(caches))
            (Path(temporary) / 'deleted').write_text('')
            (Path(temporary) / 'tip').write_text(env.pop('TIP', 'abc'))
            fake = bin_dir / 'gh'
            fake.write_text(
                '#!/usr/bin/env python3\n'
                'import json, subprocess, sys\n'
                'here = sys.argv[0].rsplit("/bin/", 1)[0]\n'
                'args = sys.argv[1:]\n'
                'if args[:1] == ["api"]:\n'
                '    assert args[1] == "repos/o/r/git/ref/heads/main", args\n'
                '    tip = open(here + "/tip").read()\n'
                '    if not tip:\n'
                '        sys.exit(1)\n'
                '    sys.stdout.write(subprocess.run(["jq", "-r", args[args.index("--jq") + 1]],\n'
                '                     input=json.dumps({"object": {"sha": tip}}), capture_output=True, text=True,\n'
                '                     check=True).stdout)\n'
                '    sys.exit(0)\n'
                'if args[:2] == ["cache", "delete"]:\n'
                '    open(here + "/deleted", "a").write(args[2] + "\\n")\n'
                '    sys.exit(0)\n'
                'assert args[args.index("--ref") + 1] == "refs/heads/main", args\n'
                'key = args[args.index("--key") + 1]\n'
                'fields = args[args.index("--json") + 1].split(",")\n'
                'rows = [c for c in json.load(open(here + "/caches.json")) if c["key"].startswith(key)]\n'
                'if "--sort" in args:\n'
                '    rows.sort(key=lambda c: c["created_at"], reverse=True)\n'
                'rows = [{f: c["created_at" if f == "createdAt" else f] for f in fields} for c in rows]\n'
                'out = subprocess.run(["jq", "-r", args[args.index("--jq") + 1]], input=json.dumps(rows),\n'
                '                     capture_output=True, text=True, check=True).stdout\n'
                'sys.stdout.write(out)\n')
            fake.chmod(0o755)
            ran = subprocess.run(['bash', '-eo', 'pipefail', '-c', step_script("Delete main's builds that newer ones replace")],
                                 capture_output=True, text=True,
                                 env={'PATH': f'{bin_dir}:{os.environ["PATH"]}', 'GITHUB_SHA': 'abc',
                                      'GH_REPO': 'o/r', **env})
            deleted = sorted(int(line) for line in (Path(temporary) / 'deleted').read_text().split())
        return ran, deleted

    def test_the_prune_keeps_only_the_void_root_and_packages_the_boot_used(self):
        caches = [
            {'id': 1, 'key': 'base-packages-2026-W50-aaa', 'created_at': '2'},
            {'id': 2, 'key': 'base-packages-2026-W50-bbb', 'created_at': '3'},
            {'id': 3, 'key': 'base-packages-ccc', 'created_at': '1'},
            {'id': 4, 'key': 'base-root-ddd-2026-W50', 'created_at': '1'},
            {'id': 5, 'key': 'base-root-eee-2026-W50', 'created_at': '5'},
            {'id': 6, 'key': 'base-root-ddd-2026-W49', 'created_at': '9'},
            {'id': 7, 'key': 'base-build-x-1', 'created_at': '1'},
        ]
        keys = {'ROOT_KEY': 'base-root-ddd-2026-W50', 'PACKAGES_KEY': 'base-packages-2026-W50-aaa'}
        ran, deleted = self.run_prune(caches, keys)
        self.assertEqual(ran.returncode, 0, ran.stdout + ran.stderr)
        self.assertEqual(deleted, [2, 3, 5, 6])

        for unusable in ({'ROOT_KEY': '', 'PACKAGES_KEY': ''},
                         {'ROOT_KEY': 'base-root-', 'PACKAGES_KEY': 'base-root-ddd-2026-W50'},
                         {'ROOT_KEY': 'base-root-fff-2026-W50', 'PACKAGES_KEY': 'base-packages-2026-W50-zzz'}):
            ran, deleted = self.run_prune(caches, unusable)
            self.assertEqual(ran.returncode, 0, ran.stdout + ran.stderr)
            self.assertEqual(deleted, [], unusable)
        for tip in ('newer', ''):
            ran, deleted = self.run_prune(caches, {**keys, 'TIP': tip})
            self.assertEqual(ran.returncode, 0, ran.stdout + ran.stderr)
            self.assertEqual(deleted, [3], tip)
        text = WORKFLOW.read_text()
        self.assertIn('      root-key: ${{ steps.root.outputs.cache-primary-key }}\n', text)
        self.assertIn('      packages-key: ${{ steps.packages.outputs.cache-primary-key }}\n', text)
        self.assertIn('          ROOT_KEY: ${{ needs.boot.outputs.root-key }}\n', text)
        self.assertIn('          PACKAGES_KEY: ${{ needs.boot.outputs.packages-key }}\n', text)
        self.assertIn('      actions: write\n      contents: read\n', text)

    def test_prune_only_replaces_confirmed_rust_and_interface_builds_on_main(self):
        caches = [{'id': n, 'key': key, 'created_at': str(n)} for n, key in enumerate((
            'ci-rust-current', 'ci-rust-old', 'ci-interface-current', 'ci-interface-old',
            'ci-guardrails-old', 'ci-compositor-old', 'base-build-old', 'ci-rustic-other'))]
        keys = {'RUST_KEY': 'ci-rust-current', 'INTERFACE_KEY': 'ci-interface-current'}
        for available, expected in [
            (keys, [1, 3]),
            ({'RUST_KEY': 'ci-rust-current'}, [1]),
            ({**keys, 'RUST_KEY': 'ci-rust-missing'}, [3]),
            ({**keys, 'INTERFACE_KEY': 'ci-rust-current'}, [1]),
            ({'RUST_KEY': 'ci-rust-old', 'INTERFACE_KEY': 'ci-interface-old'}, [0, 2]),
            ({'RUST_KEY': 'ci-rust-old', 'INTERFACE_KEY': 'ci-interface-old', 'TIP': 'newer'}, [0, 2]),
            ({**keys, 'TIP': 'newer'}, []),
            ({**keys, 'TIP': ''}, []),
            ({}, []),
        ]:
            with self.subTest(available=available):
                ran, deleted = self.run_prune(caches, available)
                self.assertEqual(ran.returncode, 0, ran.stdout + ran.stderr)
                self.assertEqual(deleted, expected)

        text = WORKFLOW.read_text()
        job = text.split('  prune:\n', 1)[1].split('  gate:\n', 1)[0]
        self.assertIn('needs: [boot, rust, shell]', job)
        self.assertIn("if: github.event_name != 'pull_request' && !cancelled() && needs.boot.result == 'success'", job)
        self.assertNotIn('uses:', job)
        for name, kind in [('rust', 'RUST'), ('shell', 'INTERFACE')]:
            self.assertIn(f"{kind}_KEY: ${{{{ needs.{name}.result == 'success' && needs.{name}.outputs.cache-key || '' }}}}", job)
        self.assertEqual(text.count('cache-key: ${{ steps.cache.outputs.cache-primary-key }}'), 2)

    def test_prune_keeps_the_verified_build_even_when_a_newer_one_exists(self):
        builds = [{'id': 10 + n, 'key': f'base-build-x-{n}', 'created_at': str(n)} for n in range(3)]
        keys = {'BUILD_KEY': 'base-build-x-1', 'ROOT_KEY': '', 'PACKAGES_KEY': ''}
        ran, deleted = self.run_prune(builds, keys)
        self.assertEqual(ran.returncode, 0, ran.stdout + ran.stderr)
        self.assertEqual(deleted, [10, 12])
        for unusable in ({'BUILD_KEY': ''}, {'BUILD_KEY': 'base-build-'},
                         {'BUILD_KEY': 'base-build-x-missing'}):
            ran, deleted = self.run_prune(builds, {**keys, **unusable})
            self.assertEqual(ran.returncode, 0, ran.stdout + ran.stderr)
            self.assertEqual(deleted, [], unusable)
        for tip in ('newer', ''):
            ran, deleted = self.run_prune(builds, {**keys, 'TIP': tip})
            self.assertEqual(ran.returncode, 0, ran.stdout + ran.stderr)
            self.assertEqual(deleted, [10], tip)
        text = WORKFLOW.read_text()
        self.assertIn('BUILD_KEY: ${{ needs.boot.outputs.build-key }}', text)
        self.assertIn('build-key: ${{ steps.build.outputs.cache-primary-key }}', text)

    def test_a_failed_prune_still_reports_too_many_builds(self):
        builds = [{'id': n, 'key': f'base-build-x-{n}', 'created_at': str(n)} for n in range(5)]
        ran, deleted = self.run_prune(builds, {'BUILD_KEY': 'base-build-x-1'})
        self.assertNotEqual(ran.returncode, 0)
        self.assertEqual(deleted, [0, 2, 3, 4])

    def test_compositor_nested_test_runs_nested_module_only_and_caches(self):
        text = COMPOSITOR_WORKFLOW.read_text()
        self.assertIn('cargo clippy --all-targets --features nested --locked -- -D warnings', text)
        self.assertIn('cargo test --locked --features nested --test suite nested::', text)
        self.assertIn("ci-compositor-${{ hashFiles('compositor/Cargo.lock') }}", text)

    def test_compositor_tests_need_egl_and_the_log_counts_what_they_skip(self):
        text = COMPOSITOR_WORKFLOW.read_text()
        self.assertIn('    env:\n      FULCRUM_REQUIRE_EGL: "1"\n', text)
        self.assertIn('cargo test --locked 2>&1 | tee "$RUNNER_TEMP/test.log"', text)
        self.assertIn('nested:: 2>&1 | tee -a "$RUNNER_TEMP/test.log"', text)
        self.assertEqual(text.count('set -o pipefail'), 2)
        count = step_script('Count the skipped tests', COMPOSITOR_WORKFLOW)
        self.assertIn("count=$(grep -c 'skipped: ' \"$log\" || true)", count)
        self.assertIn('        if: ${{ !cancelled() }}\n', text)
        with tempfile.TemporaryDirectory() as temporary:
            env = {'PATH': os.environ['PATH'], 'RUNNER_TEMP': temporary,
                   'GITHUB_STEP_SUMMARY': str(Path(temporary) / 'summary')}
            ran = subprocess.run(['bash', '-eo', 'pipefail', '-c', count], env=env, capture_output=True,
                                 text=True, check=True)
            self.assertEqual(ran.stdout, 'No tests ran, so none were skipped.\n')
            (Path(temporary) / 'test.log').write_text('   Compiling fulcrum-sys\nerror: could not compile\n')
            ran = subprocess.run(['bash', '-eo', 'pipefail', '-c', count], env=env, capture_output=True,
                                 text=True, check=True)
            self.assertEqual(ran.stdout, 'No tests ran, so none were skipped.\n')
            (Path(temporary) / 'test.log').write_text(
                'test a ... ok\nskipped: no EGL (x)\nskipped: no render node\nskipped: no EGL (x)\n'
                'test result: ok. 1 passed\n')
            ran = subprocess.run(['bash', '-eo', 'pipefail', '-c', count], env=env, capture_output=True,
                                 text=True, check=True)
            self.assertIn('Skipped tests: 3\n', ran.stdout)
            self.assertIn('2 skipped: no EGL (x)', ran.stdout)
            self.assertIn('Skipped tests: 3\n\n~~~\n', (Path(temporary) / 'summary').read_text())
            (Path(temporary) / 'test.log').write_text('test a ... ok\ntest result: ok. 1 passed\n')
            ran = subprocess.run(['bash', '-eo', 'pipefail', '-c', count], env=env, capture_output=True,
                                 text=True, check=True)
            self.assertIn('Skipped tests: 0\n', ran.stdout)

    def test_a_shell_script_in_a_base_crate_runs_its_suite_and_the_shell_checks(self):
        before = self.first
        for name, script in [('a check.sh', 'true\n'), ('run', '#!/bin/sh\ntrue\n')]:
            with self.subTest(name=name):
                head = self.commit({f'base/helpers/tests/{name}': script})
                needs = self.needs(base=before, head=head)
                self.assertEqual(needs['lab_scripts'], 'true')
                self.assertIn('crowbar-helpers', needs['rust_packages'].split())
                before = head

    def test_the_shell_check_finds_tracked_base_scripts_by_name_or_interpreter(self):
        self.assertIn('python3 .github/workflows/check_shell.py',
                      step_script('Lab scripts compile and pass their tests').splitlines())
        (self.repo / 'base/link.sh').symlink_to('void_base.py')
        self.commit({
            'base/checks/a check.sh': 'true\n',
            'base/desktop/run': '#!/bin/sh -e\ntrue\n',
            'base/desktop/data': 'some data\n',
            'lab/other.sh': 'true\n',
        })
        (self.repo / 'base/untracked.sh').touch()
        self.assertEqual(check_shell.sources(self.repo), ['base/checks/a check.sh', 'base/desktop/run'])
        (self.repo / 'base/desktop/run').write_text('#!/bin/sh\nif true; then\n')
        check = '.github/workflows/check_shell.py'
        shutil.copy2(REPO_ROOT / check, self.repo / check)
        ran = subprocess.run([sys.executable, check], cwd=self.repo, env=self.env, capture_output=True, text=True)
        self.assertNotEqual(ran.returncode, 0)
        self.assertIn('base/desktop/run', ran.stderr)

    def test_code_moved_into_docs_is_still_a_change_to_the_code(self):
        head = self.commit(moves=[('base/void_base.py', 'docs/void_base.py')])
        needs = self.needs(base=self.first, head=head)
        self.assertEqual(needs['code'], 'true')
        self.assertEqual(needs['lab_scripts'], 'true')
        self.assertEqual(needs['boot'], 'true')

    def test_a_push_that_moves_code_into_docs_is_read_the_same(self):
        after = self.commit(moves=[('compositor/src/main.rs', 'compositor/docs/main.rs')])
        needs = self.needs(cli=True, before=self.first, after=after)
        self.assertEqual(needs['code'], 'true')
        self.assertEqual(needs['compositor'], 'true')
        self.assertEqual(needs['boot'], 'true')

    def test_a_file_git_would_name_in_quotes_is_read_by_its_path(self):
        for name in ('café.rs', 'a"quote".rs', 'back\\slash.rs', 'a tab\there.rs'):
            with self.subTest(name=name):
                before = self.git('rev-parse', 'HEAD')
                added = self.commit({f'compositor/src/{name}': 'fn main() {}\n' * 20})
                needs = self.needs(base=before, head=added)
                self.assertEqual(needs['code'], 'true')
                self.assertEqual(needs['compositor'], 'true')
                self.assertEqual(needs['boot'], 'true')
                moved = self.commit(moves=[(f'compositor/src/{name}', f'docs/{name}.md')])
                needs = self.needs(before=added, after=moved)
                self.assertEqual(needs['code'], 'true')
                self.assertEqual(needs['compositor'], 'true')
                self.assertEqual(needs['boot'], 'true')

    def test_a_file_whose_name_is_not_text_is_read_by_its_path(self):
        head = self.commit({os.fsdecode(b'base/half-a-letter-\xc2'): 'print("Base")\n'})
        needs = self.needs(cli=True, base=self.first, head=head)
        self.assertEqual(needs['code'], 'true')
        self.assertEqual(needs['boot'], 'true')
        self.assertIn('code: base/half-a-letter-?\n', self.log)

    def test_no_files_name_writes_what_the_runner_would_read_as_a_command(self):
        head = self.commit({
            'compositor/src/a\n::add-mask::true': 'fn main() {}\n',
            'compositor/src/b\n##[set-output name=code;]false': 'fn main() {}\n',
            '::add-mask::false': 'a file at the top, named as a command\n',
        })
        needs = self.needs(cli=True, base=self.first, head=head)
        self.assertEqual(needs['code'], 'true')
        self.assertEqual(needs['compositor'], 'true')
        self.assertEqual(needs['boot'], 'true')
        self.assertIn('code: compositor/src/a???add-mask??true\n', self.log)
        self.assertIn('code: ??add-mask??false\n', self.log)
        self.assertNotIn('::', self.log)
        self.assertNotIn('##[', self.log)

    def test_a_git_that_fails_fails_the_job(self):
        with self.assertRaises(subprocess.CalledProcessError):
            self.needs(cli=True, base=self.first, head='0' * 40)

    def test_a_push_with_no_commit_before_it_runs_every_job(self):
        needs = self.needs(cli=True, before='0' * 40, after=self.first)
        self.assertEqual(needs['hone'], 'true')
        self.assertEqual(needs['code'], 'true')
        self.assertEqual(needs['lab_scripts'], 'true')
        self.assertEqual(needs['compositor'], 'true')
        self.assertEqual(needs['boot'], 'true')
        self.assertEqual(needs['saved_appearance'], 'true')
        self.assertEqual(needs['spelling_desktop'], 'true')
        self.assertIn('crowbar-lever', needs['rust_packages'].split())
        self.assertIn('crowbaros-shell', needs['interface_packages'].split())

    def test_the_weeks_run_runs_every_job(self):
        head = self.commit({'docs/VISION.md': 'The vision, amended\n'})
        needs = self.needs(cli=True, event='schedule', after=head)
        self.assertEqual(needs['hone'], 'true')
        self.assertEqual(needs['code'], 'true')
        self.assertEqual(needs['lab_scripts'], 'true')
        self.assertEqual(needs['compositor'], 'true')
        self.assertEqual(needs['boot'], 'true')
        self.assertEqual(needs['saved_appearance'], 'true')
        self.assertEqual(needs['spelling_desktop'], 'true')
        self.assertIn('crowbar-lever', needs['rust_packages'].split())
        self.assertIn('crowbaros-shell', needs['interface_packages'].split())


OLD = 946684800
PREPARE = 'from pathlib import Path\nPath("third_party/gpui/gpui-source").mkdir(exist_ok=True)\n' \
          'Path("third_party/gpui/gpui-source/lib.rs").write_text("GPUI\\n")\n'


class SuiteTimes(unittest.TestCase):
    def test_a_failed_cargo_run_still_fails_and_reports_completed_suites(self):
        log = (
            '   \033[32mRunning\033[0m unittests src/main.rs (target/debug/deps/crowbaros_shell-0123456789abcdef)\n'
            'test result: ok. 5 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 1.25s\n'
            '     Running tests/suite/main.rs (target/debug/build/crowbar-cli/a1/out/suite-a1)\n'
            'test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.45s\n'
            '     Running unittests src/lib.rs (target/debug/build/crowbar-lever/b2/out/crowbar_lever-b2)\n'
            'test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.12s\n'
            '     Running unittests src/main.rs (target/debug/build/crowbar-lever/c3/out/crowbar_lever-c3)\n'
            'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s\n'
            '     Running tests/suite/main.rs (target/debug/build/crowbar-lever/d4/out/suite-d4)\n'
            'test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.01s\n'
            '     Running tests/check.rs (target/debug/deps/check-0123456789abcdef)\n'
            'untrusted output | <details>\n'
            'test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.40s\n'
        )
        with tempfile.TemporaryDirectory() as tmp:
            summary = Path(tmp) / 'summary'
            env = dict(os.environ, GITHUB_STEP_SUMMARY=str(summary), EVENT='pull_request', AFFECTED='crowbar-fs')
            env['METADATA'] = json.dumps({'packages': [{'name': 'crowbar-fs', 'targets': [{'doctest': True}]}]})
            cargo = """cargo() {
              case $1 in
                nextest) ;;
                metadata) printf '%s' "$METADATA" ;;
                *) cat; return 101 ;;
              esac
            }
            """
            script = cargo + step_script('Test')
            result = subprocess.run(['bash', '-e', '-c', script], cwd=REPO_ROOT, env=env, input=log,
                                    text=True, capture_output=True)
            self.assertEqual(result.returncode, 101, result.stderr)
            self.assertEqual(result.stdout, log)
            report = summary.read_text()
            self.assertIn('| check | 3.40 | 0 | 1 | 0 |', report)
            self.assertIn('| crowbaros_shell | 1.25 | 5 | 0 | 1 |', report)
            self.assertIn('| crowbar-cli / suite | 0.45 | 3 | 0 | 0 |', report)
            self.assertIn('| crowbar-lever / suite | 2.01 | 7 | 0 | 0 |', report)
            self.assertIn('| crowbar-lever / src/lib.rs | 0.12 | 2 | 0 | 0 |', report)
            self.assertIn('| crowbar-lever / src/main.rs | 0.01 | 1 | 0 | 0 |', report)
            self.assertLess(report.index('check'), report.index('crowbaros_shell'))
            self.assertNotIn('untrusted', report)

    def lever(self, *runs, suite='Lever 1 of 1'):
        """What the Lever step does when Cargo prints and returns each of `runs` in turn."""
        with tempfile.TemporaryDirectory() as tmp:
            tmp = Path(tmp)
            for number, (output, code) in enumerate(runs):
                (tmp / f'{number}.out').write_text(output)
                (tmp / f'{number}.code').write_text(str(code))
            cargo = tmp / 'cargo'
            cargo.write_text('#!/bin/sh\ncd "$(dirname "$0")"\nn=$(ls | grep -c "args$")\n'
                             'echo "$*" > "$n.args"\ncat "$n.out"\nexit "$(cat "$n.code")"\n')
            cargo.chmod(0o755)
            env = dict(os.environ, PATH=f"{tmp}:{os.environ['PATH']}", GITHUB_STEP_SUMMARY=str(tmp / 'summary'),
                       SUITE=suite)
            result = subprocess.run(['bash', '-e', '-c', step_script('Test Lever')], cwd=REPO_ROOT, env=env,
                                    text=True, capture_output=True)
            asked = [(tmp / f'{number}.args').read_text().strip() for number in range(len(runs))
                     if (tmp / f'{number}.args').exists()]
            return result, asked, (tmp / 'summary').read_text() if (tmp / 'summary').exists() else ''

    LEVER = 'test --locked --all-features -p crowbar-lever'
    LEVER_PROGRAMS = {('--lib',): 'unittests src/lib.rs', ('--test', 'in_process'): 'tests/in_process/main.rs',
                      ('--test', 'suite'): 'tests/suite/main.rs', None: 'unittests src/main.rs'}

    def lever_listing(self, tests):
        lines = []
        for target, path in self.LEVER_PROGRAMS.items():
            lines.append(f'     Running {path} (target/debug/deps/program-0a1b)')
            lines += [f'{name}: test' for of, name in tests if of == target]
            lines.append('')
        return '\n'.join(lines), 0

    COPY_ENDED = ('test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; '
                  '9 filtered out; finished in 0.33s')

    def lever_program(self, target, passed=(), failed=(), copies=False):
        lines = [f'     Running {self.LEVER_PROGRAMS[target]} (target/debug/deps/program-0a1b)',
                 f'running {len(passed) + len(failed)} tests']
        lines += [f'test {name} ... FAILED' for name in failed]
        for name in failed if copies else ():
            lines += [f'---- {name} stdout ----', 'running 1 test', f'test {name} ... FAILED', self.COPY_ENDED]
        word = 'FAILED' if failed else 'ok'
        lines.append(f'test result: {word}. {len(passed)} passed; {len(failed)} failed; 0 ignored; 0 measured; '
                     '0 filtered out; finished in 2.00s\n')
        return '\n'.join(lines), 101 if failed else 0

    def test_lever_shares_give_every_test_to_exactly_one_runner(self):
        pick = random.Random(20261224)
        for _ in range(300):
            tests = [(target, f'm{n}::t{n}') for target in self.LEVER_PROGRAMS for n in range(pick.randrange(12))]
            self.assertEqual(lever_tests.listed_tests(self.lever_listing(tests)[0]), tests)
            shares = pick.randrange(1, 6)
            given, total, sizes = [], 0, []
            for share in range(1, shares + 1):
                runs, count = lever_tests.share_of(tests, share, shares)
                total += count
                named = [run for run in runs if '--exact' in run]
                for run in named:
                    split = run.index('--no-fail-fast')
                    names = run[run.index('--exact') + 1:]
                    self.assertTrue(names)
                    given += [(tuple(run[:split]), name) for name in names]
                sizes.append(sum(len(run) - run.index('--exact') - 1 for run in named))
                rest = share == 1 and any(target is None for target, _ in tests)
                self.assertEqual([run[0] for run in runs if '--exact' not in run], ['--bins', '--doc'] if rest else [])
            self.assertEqual(sorted(given), sorted(test for test in tests if test[0]))
            self.assertEqual(total, len(tests))
            self.assertLessEqual(max(sizes) - min(sizes), 1)

    def test_the_rust_legs_name_every_lever_share_once(self):
        self.assertEqual(classify.rust_legs({'rust_packages': ''}), [])
        self.assertEqual(classify.rust_legs({'rust_packages': 'crowbar-fs xtask'}), ['Lint', 'Crates'])
        lint, first, *lever, oldest, newest = classify.rust_legs({'rust_packages': 'crowbar-fs crowbar-lever'})
        self.assertEqual((lint, first, oldest, newest), ('Lint', 'Crates', 'Codex oldest', 'Codex newest'))
        shares = [tuple(map(int, lever_tests.SHARE.fullmatch(leg).groups())) for leg in lever]
        self.assertEqual(shares, [(n, len(lever)) for n in range(1, len(lever) + 1)])

    def test_a_lever_test_that_failed_runs_again_on_its_own(self):
        lib, process, suite, rest = self.LEVER_PROGRAMS
        two_tests = self.lever_listing([(process, 'one::a'), (suite, 'two::b')])
        asked_first = [f'{self.LEVER} -- --list',
                       f'{self.LEVER} --test in_process --no-fail-fast -- --exact one::a',
                       f'{self.LEVER} --test suite --no-fail-fast -- --exact two::b']
        failed = [self.lever_program(process, failed=['one::a']), self.lever_program(suite, failed=['two::b'])]
        alone = self.lever_program(suite, passed=['it'])
        result, asked, summary = self.lever(two_tests, *failed, alone, alone)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(asked, [*asked_first, f'{self.LEVER} --test in_process -- --exact one::a',
                                 f'{self.LEVER} --test suite -- --exact two::b'])
        for name in ('one::a', 'two::b'):
            self.assertIn(f'- `{name}`', summary)
            self.assertIn(f'::warning title=Flaky test::{name} ', result.stdout)

        passed = [self.lever_program(process, ['one::a']), self.lever_program(suite, ['two::b'])]
        result, asked, summary = self.lever(two_tests, *passed)
        self.assertEqual((result.returncode, asked), (0, asked_first), result.stdout)
        self.assertNotIn('Flaky', summary)
        self.assertEqual(self.lever(two_tests, passed[1], suite='Lever 2 of 2')[1], [asked_first[0], asked_first[2]])

        names = [f'm::t{n}' for n in range(21)]
        for failing, again in ((lever_tests.RETRIES, True), (lever_tests.RETRIES + 1, False)):
            mine = names[::3]
            runs = [self.lever_listing([(suite, name) for name in names]),
                    self.lever_program(suite, passed=mine[failing:], failed=mine[:failing])]
            code = self.lever(*runs, *([alone] * failing), suite='Lever 1 of 3')[0].returncode
            self.assertEqual(code == 0, again, failing)

        library = self.lever_listing([(lib, 'three::c')])
        broken = self.lever_program(lib, failed=['three::c'])
        self.assertEqual(self.lever(library, broken, alone)[1][2], f'{self.LEVER} --lib -- --exact three::c')

        copied = self.lever_program(lib, failed=['three::c'], copies=True)
        result, asked, summary = self.lever(library, copied, alone)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(asked[1:], [f'{self.LEVER} --lib --no-fail-fast -- --exact three::c',
                                     f'{self.LEVER} --lib -- --exact three::c'])
        self.assertIn('- `three::c`', summary)

        many = [f'm::t{n}' for n in range(6)]
        for reason, runs in {
            'a copy fails twice': [library, copied, copied],
            'a copy died': [library, (copied[0].replace(self.COPY_ENDED, '', 1), 101)],
            'fails twice': [two_tests, *failed, alone, self.lever_program(suite, failed=['two::b'])],
            'matches no test': [library, broken, self.lever_program(lib)],
            'too many': [self.lever_listing([(suite, name) for name in many]), self.lever_program(suite, failed=many)],
            'does not build': [('error: could not compile `crowbar-lever`\n', 101)],
            'a program died': [library, (broken[0].split('test result')[0], 101)],
            'a program died as another passed': [two_tests, (failed[0][0].split('test')[0], 101), passed[1]],
            'a count that differs': [library, (broken[0].replace('1 failed', '2 failed'), 101)],
            'a program it cannot name': [self.lever_listing([(rest, 'four::d')]),
                                         self.lever_program(rest, failed=['four::d']), self.lever_program(rest)],
            'a test that did not run': [library, self.lever_program(lib)],
            'no tests listed': [self.lever_listing([])],
        }.items():
            with self.subTest(reason=reason):
                result, asked, summary = self.lever(*runs)
                self.assertNotEqual(result.returncode, 0, result.stdout)
                self.assertEqual(len(asked), len(runs))
                self.assertNotIn('Flaky', summary + result.stdout)

    def test_all_test_pipelines_propagate_failure(self):
        for workflow in [WORKFLOW, COMPOSITOR_WORKFLOW]:
            for step in workflow.read_text().split('      - name: '):
                if any('cargo test --locked' in line and '--no-run' not in line.split() for line in step.splitlines()):
                    self.assertIn('suite_times.py', step)
                    self.assertIn('set -o pipefail', step)


class CachedBuildTimes(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.origin = Path(temporary.name) / 'origin'
        self.env = {'PATH': os.environ['PATH'], 'HOME': temporary.name, 'LC_ALL': 'C.UTF-8', **GIT_ENV}
        self.origin.mkdir()
        self.git(self.origin, 'init', '-q', '-b', 'main')
        self.config = {'rust_sha256': 'pin', 'build_packages': ['gcc'], 'void_repository': 'mirror',
                       'xbps_static_sha256': 'installer'}
        self.built = self.commit({'.github/workflows/desktop_key.py': (WORKFLOW_DIR / 'desktop_key.py').read_text(),
                                  'base/config.json': json.dumps(self.config),
                                  'base/host/build.sh': 'cargo build',
                                  'Cargo.lock': 'workspace',
                                  'compositor/Cargo.lock': 'compositor',
                                  'compositor/src/main.rs': 'fn main() {}\n',
                                  'compositor/src/wire.rs': 'pub struct Wire;\n',
                                  'base/helpers/src/old.rs': 'pub fn old() {}\n',
                                  'third_party/gpui/packaging/prepare-gpui.py': PREPARE,
                                  'third_party/gpui/patches/still.patch': 'a patch\n'})

    def git(self, cwd, *args):
        return subprocess.run(['git', *args], cwd=cwd, env=self.env, check=True,
                              capture_output=True, text=True).stdout.strip()

    def commit(self, files=(), removed=()):
        for path, text in dict(files).items():
            (self.origin / path).parent.mkdir(parents=True, exist_ok=True)
            (self.origin / path).write_text(text)
        for path in removed:
            self.git(self.origin, 'rm', '-q', path)
        self.git(self.origin, 'add', '-A')
        self.git(self.origin, 'commit', '-q', '-m', 'a change')
        return self.git(self.origin, 'rev-parse', 'HEAD')

    def key(self, rev='HEAD'):
        with chdir(self.origin):
            return 'base-build-' + desktop_key(rev)

    def checkout(self):
        self.repo = Path(tempfile.mkdtemp(dir=self.origin.parent))
        self.git(self.origin.parent, 'clone', '-q', '--depth=1', f'file://{self.origin}', str(self.repo))
        self.output = self.repo / 'outputs'
        self.output.touch()

    def run_step(self, restored, stamp=None):
        self.checkout()
        if stamp is not None:
            path = self.repo / '.lab/base/target/.ci-built-sha'
            path.parent.mkdir(parents=True)
            path.write_text(stamp + '\n')
        return subprocess.run(
            ['bash', '-e', '-c', step_script('Give the files the cached build was made from an old time')],
            cwd=self.repo, env=dict(self.env, RESTORED=restored, GITHUB_OUTPUT=str(self.output)),
            check=True,
            capture_output=True, text=True).stdout

    def mtime(self, path):
        return int((self.repo / path).stat().st_mtime)

    def test_interface_reuses_workspace_builds_only_for_compatible_full_refreshes(self):
        full = 'crowbar-ui crowbaros-shell'
        prefix = 'ci-interface-lock-compiler-fontconfig-'
        source = 'libs/crowbar-ui/src/lib.rs'
        self.commit({source: 'fn draw() {}'})

        def reuse(restored=prefix + 'older', affected=full, appearance='true', stamp=self.built):
            self.checkout()
            subprocess.run([sys.executable, 'third_party/gpui/packaging/prepare-gpui.py'], cwd=self.repo, check=True)
            (self.repo / 'target').mkdir()
            (self.repo / 'target/.ci-built-sha').write_text(stamp)
            env = dict(self.env, PRIMARY=prefix + 'current', RESTORED=restored, INTERFACE_PACKAGES_ALL=full,
                       AFFECTED=affected, APPEARANCE=appearance, GITHUB_OUTPUT=str(self.output))
            subprocess.run(['bash', '-e', '-c', step_script('Align Interface sources with cached build')],
                           cwd=self.repo, env=env, capture_output=True, check=True)
            return self.output.read_text().strip()

        self.assertEqual(reuse(), 'reuse=true')
        self.assertEqual(self.mtime('Cargo.lock'), OLD)
        self.assertGreater(self.mtime(source), OLD)
        self.assertEqual(reuse(affected='crowbaros-shell'), '')
        self.assertEqual(reuse(appearance='false'), '')
        self.assertEqual(reuse(stamp=''), '')
        self.assertEqual(reuse(stamp='f' * 40), '')
        for part in ('lock', 'compiler', 'fontconfig'):
            with self.subTest(part=part):
                self.assertEqual(reuse(restored=prefix.replace(part, 'other') + 'older'), '')
        for path in ['Cargo.toml', 'libs/crowbar-ui/Cargo.toml', 'apps/shell/Cargo.toml',
                     'third_party/gpui/patches/still.patch']:
            with self.subTest(path=path):
                head = self.git(self.origin, 'rev-parse', 'HEAD')
                self.commit({path: 'new input'})
                self.assertEqual(reuse(stamp=head), '')

    def test_only_what_changed_since_the_cached_build_looks_new(self):
        self.commit({'compositor/src/main.rs': 'fn main() { loop {} }\n'},
                    removed=['base/helpers/src/old.rs'])
        restored = self.key(self.built)
        self.assertEqual(restored, self.key())
        out = self.run_step(restored, self.built)
        self.assertIn('Files changed since', out)
        self.assertEqual(self.mtime('compositor/src/wire.rs'), OLD)
        self.assertEqual(self.mtime('third_party/gpui/gpui-source/lib.rs'), OLD)
        self.assertGreater(self.mtime('compositor/src/main.rs'), OLD)
        self.assertFalse((self.repo / 'base/helpers/src/old.rs').exists())

    def test_the_desktop_cache_tracks_shared_sources_across_library_additions_edits_and_removals(self):
        source = 'libs/crowbar-ui/src/spelling/field.rs'
        built = self.commit({source: 'pub fn check() {}'})
        key = self.key()
        self.assertNotEqual(key, self.key(self.built))
        self.commit({'apps/editor/src/main.rs': 'fn main() {}',
                     'libs/crowbar-ui/tests/field.rs': 'fn test() {}',
                     'libs/crowbar-ui/README.md': 'Spelling'})
        self.assertEqual(key, self.key())
        self.commit({source: 'pub fn spell() {}'})
        changed = self.key()
        self.assertNotEqual(key, changed)
        self.run_step(key, built)
        self.assertGreater(self.mtime(source), OLD)
        self.assertEqual(self.mtime('compositor/src/wire.rs'), OLD)
        library = 'libs/crowbar-example/src/lib.rs'
        self.commit({library: 'pub fn example() {}'})
        self.assertNotEqual(self.key(), changed)
        self.commit(removed=[library])
        self.assertEqual(self.key(), changed)

    def test_spelling_data_leaves_the_desktop_build_and_its_older_archive_usable(self):
        self.commit({'base/config.json': json.dumps({**self.config, 'spelling_revision': 'next'})})
        self.assertEqual(self.key(self.built), self.key())
        restored = 'base-build-' + 'a' * 64 + '-' + self.built
        self.run_step(restored)
        self.assertEqual(self.mtime('compositor/src/wire.rs'), OLD)
        self.assertGreater(self.mtime('base/config.json'), OLD)

    def test_a_different_build_environment_or_recipe_names_a_different_archive(self):
        original = self.key()
        for key, change in [('rust_sha256', 'next'), ('build_packages', ['gcc', 'make']),
                            ('void_repository', 'other'), ('xbps_static_sha256', 'new')]:
            with self.subTest(key=key):
                self.commit({'base/config.json': json.dumps({**self.config, key: change})})
                self.assertNotEqual(self.key(), original)
        self.commit({'base/config.json': json.dumps(self.config)})
        for path in ['base/host/build.sh', 'base/host/fontconfig.sh', '.github/workflows/cache/zstdmt',
                     '.cargo/config.toml', 'Cargo.lock', 'compositor/Cargo.lock',
                     'compositor/protocols/crowbar-app-tree-v1.xml', 'third_party/gpui/packaging/prepare-gpui.py', 'third_party/gpui/patches/still.patch']:
            with self.subTest(path=path):
                before = self.key()
                self.commit({path: 'changed'})
                self.assertNotEqual(self.key(), before)

    def test_only_a_successful_boot_can_stamp_and_save_an_archive(self):
        job = WORKFLOW.read_text().split('  boot:\n', 1)[1].split('  prune:\n', 1)[0]
        boot = 'Build, boot, and check Base'
        guard = "if: steps.build.outputs.cache-hit != 'true'"
        prepare = 'Prepare the desktop build cache'
        self.assertIn(f"- name: {prepare}\n        {guard}\n", job)
        self.assertIn(f"- name: Save the desktop's build\n        {guard}\n", job)
        self.assertLess(job.index(boot), job.index(prepare))
        self.assertLess(job.index(prepare), job.index("Save the desktop's build"))
        self.assertIn('key: ${{ steps.build.outputs.cache-primary-key }}', job.split("Save the desktop's build")[1])
        stamp = self.origin / '.lab/base/target/.ci-built-sha'
        stamp.parent.mkdir(parents=True)
        script = step_script(boot)
        for status in (1, 0):
            stub = 'python3() { test "$*" = "base/void_base.py check" || return 2; return "$STATUS"; }\n'
            ran = subprocess.run(['bash', '-e', '-c', stub + script], cwd=self.origin,
                                 env=dict(self.env, STATUS=str(status)))
            self.assertEqual(ran.returncode, status)
            self.assertEqual(stamp.exists(), status == 0)
        self.assertEqual(stamp.read_text().strip(), self.built)

    def test_a_fallback_can_seed_the_build_without_replacing_the_primary_key(self):
        older = 'base-build-' + 'b' * 64
        self.assertNotEqual(older, self.key())
        self.run_step(older, self.built)
        self.assertEqual(self.mtime('compositor/src/wire.rs'), OLD)
        self.assertEqual(self.output.read_text(), '')
        self.commit({'Cargo.lock': 'a different lockfile'})
        self.run_step(self.key(self.built), self.built)
        self.assertEqual(self.mtime('compositor/src/wire.rs'), OLD)
        self.assertGreater(self.mtime('Cargo.lock'), OLD)

    def test_a_changed_patch_leaves_gpui_looking_new(self):
        self.commit({'third_party/gpui/patches/still.patch': 'another patch\n'})
        self.run_step(self.key(self.built), self.built)
        self.assertEqual(self.output.read_text(), '')
        self.assertGreater(self.mtime('third_party/gpui/gpui-source/lib.rs'), OLD)
        self.assertGreater(self.mtime('third_party/gpui/patches/still.patch'), OLD)
        self.assertEqual(self.mtime('compositor/src/main.rs'), OLD)

    def test_no_cache_or_an_unusable_revision_leaves_every_file_new(self):
        self.commit({'compositor/src/main.rs': 'fn main() { loop {} }\n'})
        key = self.key()
        for restored, stamp in [('', None), (key, None), (key, 'main'), (key, 'f' * 40)]:
            with self.subTest(restored=restored, stamp=stamp):
                out = self.run_step(restored, stamp)
                self.assertEqual(self.output.read_text(), '')
                self.assertIn('builds from the start', out)
                self.assertGreater(self.mtime('compositor/src/wire.rs'), OLD)


class FormalVerification(unittest.TestCase):
    def test_discovery_finds_verified_crates_and_ignores_comments(self):
        self.assertEqual(verify.discover_verified_packages(REPO_ROOT), {
            'crowbar-compositor': 'compositor/Cargo.toml',
            'crowbar-fs': 'Cargo.toml',
            'crowbar-markup': 'Cargo.toml',
            'crowbar-protocol': 'Cargo.toml',
            'crowbar-remote': 'Cargo.toml',
        })
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / 'Cargo.toml').write_text('[workspace]\nmembers = ["a", "b"]\n')
            for name, src in (
                ('a', '// #[kani::proof]\npub fn plain() {}\n'),
                ('b', '#[cfg(kani)]\nmod proofs {\n    #[kani::proof]\n    fn p() {}\n}\n'),
            ):
                (root / name / 'src').mkdir(parents=True)
                (root / name / 'Cargo.toml').write_text(f'[package]\nname = "{name}"\n')
                (root / name / 'src/lib.rs').write_text(src)
            self.assertEqual(verify.discover_verified_packages(root), {'b': 'Cargo.toml'})

    def test_classifier_scopes_verification_to_affected_verified_crates(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp) / 'repo'
            repo.mkdir()
            env = {'PATH': os.environ['PATH'], 'HOME': tmp, 'LC_ALL': 'C.UTF-8', **GIT_ENV}

            def git(*args):
                return subprocess.run(
                    ['git', *args], cwd=repo, env=env, check=True, capture_output=True, text=True,
                ).stdout.strip()

            def commit(files):
                for path, text in files.items():
                    (repo / path).parent.mkdir(parents=True, exist_ok=True)
                    (repo / path).write_text(text)
                git('add', '-A')
                git('commit', '-q', '-m', 'change')
                return git('rev-parse', 'HEAD')

            def run_classify(**event):
                outputs, _ = classify.classify(repo, {
                    'EVENT': event.get('event', 'pull_request'),
                    'PR_BASE': event.get('base', ''),
                    'PR_HEAD': event.get('head', ''),
                    'PASSED': event.get('before', ''),
                    'AFTER': event.get('after', ''),
                })
                return outputs

            git('init', '-q', '-b', 'main')
            base = commit({
                'Cargo.toml': '[workspace]\nmembers = ["ipc", "proto", "other"]\n',
                'ipc/Cargo.toml': '[package]\nname = "ipc"\n',
                'ipc/src/lib.rs': 'pub fn id() {}\n',
                'proto/Cargo.toml': '[package]\nname = "proto"\n[dependencies]\nipc = { path = "../ipc" }\n',
                'proto/src/lib.rs': '#[cfg(kani)]\nmod proofs { #[kani::proof] fn ok() {} }\n',
                'other/Cargo.toml': '[package]\nname = "other"\n',
                'other/src/lib.rs': 'pub fn other() {}\n',
                '.github/workflows/verify.py': '# runner\n',
            })

            unrelated = commit({'other/src/lib.rs': 'pub fn other() { let _ = 1; }\n'})
            self.assertEqual(run_classify(base=base, head=unrelated)['verify_packages'], '')

            direct = commit({'proto/src/lib.rs': '#[cfg(kani)]\nmod proofs { #[kani::proof] fn ok() { assert!(true); } }\n'})
            self.assertEqual(run_classify(base=unrelated, head=direct)['verify_packages'], 'proto')

            dep = commit({'ipc/src/lib.rs': 'pub fn id() -> u8 { 1 }\n'})
            self.assertEqual(run_classify(base=direct, head=dep)['verify_packages'], 'proto')

            runner = commit({'.github/workflows/verify.py': '# updated runner\n'})
            runner_needs = run_classify(base=dep, head=runner)
            self.assertEqual(runner_needs['verify_packages'], 'proto')
            self.assertEqual(runner_needs['lab_scripts'], 'true')
            self.assertEqual(runner_needs['rust_packages'], '')

            docs = commit({'README.md': 'docs only\n'})
            self.assertEqual(run_classify(base=runner, head=docs)['verify_packages'], '')
            self.assertEqual(run_classify(event='schedule', after=docs)['verify_packages'], 'proto')

    def test_verify_runner_fails_closed_on_failure_empty_incomplete_or_timeout(self):
        def fake_run(returncode, stdout, stderr=''):
            return subprocess.CompletedProcess(['cargo', 'kani'], returncode, stdout=stdout, stderr=stderr)

        with redirect_stdout(io.StringIO()), patch('verify.subprocess.run', return_value=fake_run(
            0, 'Complete - 8 successfully verified harnesses, 0 failures, 8 total.\n',
        )):
            ok, row, err = verify.verify_package(REPO_ROOT, 'crowbar-protocol', 'Cargo.toml', jobs=3, inherit=(9,))
            self.assertEqual(verify.subprocess.run.call_args.kwargs['pass_fds'], (9,))
            self.assertEqual(verify.subprocess.run.call_args.kwargs['env']['CARGO_BUILD_JOBS'], '3')
            self.assertTrue(ok)
            self.assertIsNone(err)
            self.assertEqual((row['passed'], row['failed'], row['total']), (8, 0, 8))

        for label, result in [
            ('nonzero exit', fake_run(1, 'Complete - 8 successfully verified harnesses, 0 failures, 8 total.\n')),
            ('no harnesses', fake_run(0, 'No proof harnesses (functions with #[kani::proof]) were found to verify.\n')),
            ('zero total', fake_run(0, 'Complete - 0 successfully verified harnesses, 0 failures, 0 total.\n')),
            ('failed harness', fake_run(0, 'Complete - 7 successfully verified harnesses, 1 failures, 8 total.\n')),
            ('incomplete', fake_run(0, 'Complete - 7 successfully verified harnesses, 0 failures, 8 total.\n')),
            ('truncated', fake_run(0, 'Checking harness foo...\n')),
        ]:
            with self.subTest(case=label), redirect_stdout(io.StringIO()), patch('verify.subprocess.run', return_value=result):
                ok, _, err = verify.verify_package(REPO_ROOT, 'crowbar-protocol', 'Cargo.toml')
                self.assertFalse(ok)
                self.assertIsNotNone(err)

        with redirect_stdout(io.StringIO()), patch(
            'verify.subprocess.run', side_effect=subprocess.TimeoutExpired(['cargo', 'kani'], 5),
        ):
            ok, _, err = verify.verify_package(REPO_ROOT, 'crowbar-protocol', 'Cargo.toml', package_timeout=5)
            self.assertFalse(ok)
            self.assertIn('timed out', err)

        with patch('verify.shutil.which', return_value=None):
            error = verify.check_kani_available()
            self.assertIn(verify.KANI_VERSION, error)
            self.assertIn('base/crowbar_dev.py setup kani', error)

        with patch('verify.shutil.which', return_value='/usr/bin/cargo-kani'), patch(
            'verify.subprocess.run', return_value=fake_run(0, 'Kani Rust Verifier 0.0.1 (cargo plugin)\n'),
        ):
            error = verify.check_kani_available()
            self.assertIn(verify.KANI_VERSION, error)
            self.assertIn('base/crowbar_dev.py setup kani', error)
            self.assertIsNone(verify.check_kani_available(allow_version_mismatch=True))

    def test_ci_verify_job_pins_kani_release_and_blocks_gate(self):
        text = WORKFLOW.read_text()
        self.assertIn('verify_packages: ${{ steps.classify.outputs.verify_packages }}', text)
        job = text.split('  verify:\n', 1)[1].split('  # Boot checks', 1)[0]
        self.assertIn("if: needs.changes.outputs.verify_packages != ''", job)
        self.assertIn(f'kani-verifier --version {verify.KANI_VERSION}', job)
        self.assertIn(verify.KANI_TOOLCHAIN, job)
        self.assertIn(verify.KANI_LINUX_X86_64_URL, job)
        self.assertIn(verify.KANI_LINUX_X86_64_SHA256, job)
        self.assertIn('python3 .github/workflows/verify.py "${args[@]}"', job)
        gate = text.split('  gate:\n', 1)[1]
        self.assertIn('verify', gate)


if __name__ == '__main__':
    unittest.main()
