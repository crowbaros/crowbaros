"""Install Claude Code from Lever Settings, as a person would (#632).

The window opens from the launcher, shows Claude Code off and not installed,
names where the download comes from in a confirm, shows the install going on,
and once it ends shows Claude Code on and offering Sign in. The install is the
real `vendor-apps install` action for the `claude-code` recipe, so the guest
needs the network. Captures of each step are in the run's directory, as
`lever-settings-install-*.png`.
"""
import re
import time

import guest

void_base = guest.void_base

APP_ID = 'com.crowbaros.LeverSettings'
# The lab display is 1280 by 960. Fulcrum centres Lever Settings' 980 by 720
# window below the bar, so its top left corner lands here. These points are on
# the lab's canvas: another target places them on its own display, keeping
# each one's distance from the middle (#619), so on a display of another size
# they hold only while the window keeps its size there.
ORIGIN = (150, 108)
# Where controls sit in the window, from its top left corner.
CLAUDE_CODE_ROW = (290, 208)
INSTALL = (907, 192)
CONFIRM_INSTALL = (928, 694)


def claude_code_line(session):
    """Lever's line for the claude-code instance, as `crowbar-agent harnesses` prints it."""
    person, home = session.person()
    out = session.run(f'chpst -u {person} env HOME={home} XDG_RUNTIME_DIR=/run/user/{void_base.PERSON_UID} '
                      'crowbar-agent harnesses')
    return next((line for line in out.splitlines() if line.startswith('claude-code')), '')


def version_in(line):
    """The version Lever probed, from its line for an instance, or `None`."""
    match = re.search(r'\(v([^;)\s]+)', line)
    return match[1] if match else None


def install_claude_code(session):
    """Press Install on Claude Code in Lever Settings and see it through."""
    s = session
    # Claude Code is this run's harness even if the install never ends; its
    # version is known once it does.
    s.note_harness('claude-code', None, 'not installed: the run ended before the install did')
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

    def click(at):
        s.click(ORIGIN[0] + at[0], ORIGIN[1] + at[1])
        time.sleep(0.8)

    click(CLAUDE_CODE_ROW)
    s.capture('lever-settings-install-1-before')
    click(INSTALL)
    time.sleep(1.5)
    s.capture('lever-settings-install-2-confirm')
    click(CONFIRM_INSTALL)
    time.sleep(2)
    s.capture('lever-settings-install-3-during')

    s.wait('the install puts the program in place',
           lambda: s.guest.ssh(f'test -x {program}', check=False).returncode == 0, timeout=600)
    after = s.wait('Lever looks again and finds Claude Code on and installed',
                   lambda: (line := claude_code_line(s)) and '  off' not in line
                   and 'not-installed' not in line and line, timeout=60)
    s.note_harness('claude-code', version_in(after), "Lever's line for the instance after the install")
    time.sleep(3)
    s.capture('lever-settings-install-4-after')
    s.check('after the install, Claude Code is on and waits for its sign-in',
            'not-signed-in' in after, after)
    s.check('the install raised no ask', s.count('root helper connected') == asks)
    s.key('esc')
