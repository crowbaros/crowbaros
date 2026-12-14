"""Install Claude Code from Lever Settings, as a person would (#632).

The window opens from the launcher, shows Claude Code off and not installed,
names where the download comes from in a confirm, shows the install going on,
and once it ends shows Claude Code on and offering Sign in. The install is the
real `vendor-apps install` action for the `claude-code` recipe, so the guest
needs the network. Captures of each step are in the run's directory, as
`lever-settings-install-*.png`.
"""
import json
import time

import guest

void_base = guest.void_base

APP_ID = 'com.crowbaros.LeverSettings'
# Fulcrum centres 980x720 Lever Settings below the bar on the 1280x960 display.
ORIGIN = (150, 108)
INSTALL_CLICKS = guest.ROOT / 'apps/lever-settings/tests/install-clicks.json'


def claude_code_line(session):
    """Lever's line for the claude-code instance, as `crowbar-agent harnesses` prints it."""
    person, home = session.person()
    out = session.run(f'chpst -u {person} env HOME={home} XDG_RUNTIME_DIR=/run/user/{void_base.PERSON_UID} '
                      'crowbar-agent harnesses')
    return next((line for line in out.splitlines() if line.startswith('claude-code')), '')


def install_claude_code(session):
    """Press Install on Claude Code in Lever Settings and see it through."""
    s = session
    _, home = s.person()
    program = f'{home}/.local/bin/claude'
    s.check('Claude Code starts not installed', s.guest.ssh(f'test ! -e {program}', check=False).returncode == 0)
    before = claude_code_line(s)
    s.check('Lever reports Claude Code off before the install', '  off' in before, before)
    asks = s.count('root helper connected')

    s.key('meta_l')
    time.sleep(0.6)
    s.type('lever settings')
    s.key('ret')
    s.wait('Lever Settings opens', lambda: s.snapshot()['active'].get('class') == APP_ID, timeout=30)
    time.sleep(1.5)

    targets = json.loads(INSTALL_CLICKS.read_text())

    def click(control):
        x, y = targets[control]
        s.click(ORIGIN[0] + x, ORIGIN[1] + y)
        time.sleep(0.8)

    click('claude-code')
    s.capture('lever-settings-install-1-before')
    click('install')
    time.sleep(1.5)
    s.capture('lever-settings-install-2-confirm')
    click('confirm')
    time.sleep(2)
    s.capture('lever-settings-install-3-during')

    s.wait('the install puts the program in place',
           lambda: s.guest.ssh(f'test -x {program}', check=False).returncode == 0, timeout=600)
    after = s.wait('Lever looks again and finds Claude Code on and installed',
                   lambda: (line := claude_code_line(s)) and '  off' not in line
                   and 'not-installed' not in line and line, timeout=60)
    time.sleep(3)
    s.capture('lever-settings-install-4-after')
    s.check('after the install, Claude Code is on and waits for its sign-in',
            'not-signed-in' in after, after)
    s.check('the install raised no ask', s.count('root helper connected') == asks)
    s.key('esc')
