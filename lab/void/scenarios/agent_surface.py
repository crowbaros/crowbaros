"""Agent surface scenarios: Super+Space summon gesture, focus handoff,
fullscreen stacking, lock preservation, dual-display summon, and idle Lever."""
import json
import time

from desktop_session import AGENT_TERMINAL_SETUP, CANVAS, DRAWER_POINT, drawer_reached_lever_idle, like
from guest import Unsupported


def drawer_place(display):
    """Where Fulcrum logs the drawer on `display`, as the desktop lays it out:
    on its right, its full height and a third of its width. On the VM's first
    display, `output=Virtual-1 at=853,0 size=427x960`."""
    third = round(display['width'] / 3)
    return (f"output={display['name']} at={display['x'] + display['width'] - third},{display['y']} "
            f"size={third}x{display['height']}")


def agent_surface(session):
    """The summon gesture, Super+Space, and the Agent's surface (#294): a
    drawer on the right of the display the pointer is on. It runs after the
    single-display checks since it plugs a second display in."""
    shown = 'agent surface shown output='
    opened, away, back = (f'SHELL agent-surface {what}' for what in ('up=true', 'up=false', 'keyboard=true'))
    shell = lambda text: session.shell_log().count(text)
    active = lambda: session.snapshot()['active']['address']
    preferences = session.preferences()
    ground = (0x11, 0x11, 0x11) if preferences['studio'] else CANVAS[preferences['theme']]
    drawn = lambda name, head=0, point=DRAWER_POINT: like(session.pixel(name, *point, head=head), ground)
    session.run('pkill -x chromium; true')
    session.wait('Chromium closes',
                 lambda: not any('chromium' in c['class'].lower() for c in session.snapshot()['clients']))
    session.click(680, 935)  # Terminal dock entry.
    terminal = session.wait("Terminal launched for the Agent's surface",
                            lambda: next((c for c in session.snapshot()['clients'] if c['class'] == 'foot'), None))
    session.wait('Terminal has the keyboard', lambda: active() == terminal['address'])

    first = session.layout()[0]
    drawer = drawer_place(first)

    def summon(waits_for, output=first['name'], keyboard=False):
        """Super+Space, once the shell has done what the gesture asks.
        Fulcrum logs the display it named and where the keyboard was."""
        told = f'summon output={output} keyboard={str(keyboard).lower()}'
        gestures, before = session.count(told), shell(waits_for)
        session.key('meta_l', 'spc')
        session.wait(f'Super+Space: {waits_for}', lambda: shell(waits_for) > before)
        return session.count(told) == gestures + 1

    # Up: on the right of the only display, its full height, a third of
    # its width, with the keyboard.
    session.check("nothing of the Agent's surface shows before it is summoned",
                  not drawn('10-before-summon') and not shell(opened))
    shows = session.count(shown)
    told = summon(opened)
    session.wait("the Agent's surface shows", lambda: session.count(shown) > shows)
    session.wait("the Agent's surface takes the keyboard", lambda: not active())
    placed = session.run(f"grep -e '{shown}' /var/log/crowbar-compositor.log | tail -1").strip()
    session.check("Super+Space brings the Agent's surface up on the right of the display the pointer is on, "
                  'its full height and a third of its width',
                  told and drawer in placed and drawn('11-agent-surface'), placed)
    session.check('summoning takes the keyboard from the window that had it', not active())
    session.key('esc')
    time.sleep(1)
    session.check("Escape does not put the Agent's surface away", not shell(away) and drawn('11-after-escape'))
    session.still("a still desktop with the Agent's surface up commits nothing and draws nothing")

    # A click on a window gives it the keyboard, and the drawer stays.
    session.click(150, 300)
    clicked = session.wait('the clicked window takes the keyboard', active)
    session.check("a click on a window gives it the keyboard and leaves the Agent's surface up",
                  not shell(away) and drawn('11-window-clicked'))
    told = summon(back)
    session.wait("the keyboard returns to the Agent's surface", lambda: not active())
    session.check("with the keyboard in a window, Super+Space returns it to the Agent's surface",
                  told and not shell(away))
    told = summon(away, keyboard=True)
    session.wait('the window that had the keyboard has it back', lambda: active() == clicked)
    session.check("summoning gave the Agent's surface the keyboard: with it there, Super+Space puts the surface "
                  'away, and the window that had the keyboard has it back',
                  told and active() == clicked and not drawn('12-put-away'))

    # Over a fullscreen window, which covers the bar: its frame shows at
    # the display's top edge, where the bar's ground was.
    session.click(680, 935)
    session.wait('Terminal has the keyboard', lambda: active() == terminal['address'])
    # A themed terminal can have the drawer's exact ground. Give this
    # visual probe a distinct background before testing their stacking.
    session.type(AGENT_TERMINAL_SETUP)
    session.key('ret')
    session.check('the bar shows above a window that is not fullscreen', drawn('13-before-fullscreen', point=(300, 1)))
    session.key('meta_l', 'f')
    session.wait('Terminal goes fullscreen', lambda: not drawn('13-fullscreen', point=(300, 1)))
    session.check("a fullscreen window covers where the Agent's surface comes up", not drawn('13-fullscreen'))
    shows = session.count(shown)
    summon(opened)
    session.wait("the Agent's surface shows over the fullscreen window", lambda: session.count(shown) > shows)
    session.wait("the Agent's surface takes the keyboard", lambda: not active())
    session.check("the Agent's surface comes up over a fullscreen window, which stays fullscreen",
                  drawn('14-over-fullscreen') and not drawn('14-over-fullscreen', point=(300, 1)))
    # The close control, at the right of the drawer's header.
    closes = shell(away)
    session.click(1253, 24)
    session.wait("the close control puts the Agent's surface away", lambda: shell(away) > closes)
    session.wait('Terminal has the keyboard back', lambda: active() == terminal['address'])
    session.check("the close control puts the Agent's surface away, and the window that had the keyboard has it back",
                  not drawn('15-closed-by-its-control'))
    session.key('meta_l', 'f')
    session.wait('Terminal leaves fullscreen', lambda: drawn('15-after-fullscreen', point=(300, 1)))

    # Super tapped alone is still the launcher's.
    launcher, surfaces = shell('SHELL launcher open=true'), shell(opened)
    session.key('meta_l')
    session.wait('Super opens the launcher', lambda: shell('SHELL launcher open=true') > launcher)
    session.check("Super tapped alone still opens the launcher, and not the Agent's surface", shell(opened) == surfaces)
    closed = shell('SHELL launcher open=false')
    session.key('meta_l')
    session.wait('Super closes the launcher', lambda: shell('SHELL launcher open=false') > closed)

    # Locked, the gesture does nothing, and the drawer is as it was after:
    # up with the keyboard, and then put away.
    summon(opened)
    session.wait("the Agent's surface takes the keyboard", lambda: not active())
    for name, up in (('up', True), ('put away', False)):
        gestures = session.count('summon output=')
        logged = [shell(text) for text in (opened, away, back)]
        session.key('meta_l', 'l')
        session.wait('Super+L locks', lambda: session.snapshot().get('locked'))
        session.key('meta_l', 'spc')
        time.sleep(1.5)
        session.capture(f'16-locked-with-the-surface-{name.replace(" ", "-")}')
        session.check(f"Super+Space does nothing while the desktop is locked, with the Agent's surface {name}",
                      session.snapshot()['locked'] and session.count('summon output=') == gestures
                      and [shell(text) for text in (opened, away, back)] == logged)
        session.unlock()
        session.wait('the password unlocks', lambda: not session.snapshot().get('locked'))
        time.sleep(1)
        session.check(f"after unlock the Agent's surface is {name}, as it was",
                      [shell(text) for text in (opened, away, back)] == logged
                      and drawn(f'16-unlocked-with-the-surface-{name.replace(" ", "-")}') == up
                      and bool(active()) != up)
        if up:
            told = summon(away, keyboard=True)
            session.wait('Terminal has the keyboard back', lambda: active() == terminal['address'])
            session.check("after unlock the Agent's surface still has the keyboard, and gives it back", told)

    # A second display, to the right of the first: the drawer comes up
    # on whichever the pointer is on. QEMU's tablet covers both.
    connected = session.count('output connected name=Virtual-2')
    try:
        session.plug_display(1, 1024, 768)
    except Unsupported as reason:
        # The checks that follow, each recorded as skipped, and why.
        for name in ['the second display is to the right of the first',
                     *(f"with two displays, Super+Space brings the Agent's surface up on {output}, "
                       'where the pointer is' for output in ('Virtual-2', 'Virtual-1'))]:
            session.skip(name, f'no second display: {reason}')
        return
    session.wait('the second display comes up',
                 lambda: session.count('output connected name=Virtual-2') > connected)
    session.displays({'op': 'configure_output', 'name': 'Virtual-2', 'x': 1280, 'y': 0})
    layout = {o['name']: (o['x'], o['y'], o['width'], o['height'], o['scale'])
              for o in session.displays({'op': 'outputs'})['outputs']}
    session.check('the second display is to the right of the first',
                  layout == {'Virtual-1': (0, 0, 1280, 960, 120), 'Virtual-2': (1280, 0, 1024, 768, 120)}, str(layout))
    time.sleep(2)
    for output, (x, y), head, place, width, point in (
            ('Virtual-2', (1280 + 500, 300), 1, 'at=1963,0 size=341x768', 341, (1024 - 30, 600)),
            ('Virtual-1', (600, 400), 0, 'at=853,0 size=427x960', 427, DRAWER_POINT)):
        session.point_at(x, y)
        # The empty output and drawer may share the theme's canvas.
        # Compare the header's content against the pre-summon display.
        region = ((1280 if head == 0 else 1024) - width + 16, 12, 180, 130)
        baseline = session.region(f'17-before-{output}', *region, head=head)
        shows = session.count(shown)
        told = summon(opened, output=output)
        session.wait(f"the Agent's surface shows on {output}", lambda: session.count(shown) > shows)
        session.wait("the Agent's surface takes the keyboard", lambda: not active())
        placed = session.run(f"grep -e '{shown}' /var/log/crowbar-compositor.log | tail -1").strip()
        asked = f'SHELL agent-surface up=true output={output} width={width}'
        session.check(f"with two displays, Super+Space brings the Agent's surface up on {output}, where the pointer is",
                      told and f'output={output} {place}' in placed and asked in session.shell_log()
                      and drawn(f'17-summoned-on-{output}', head, point)
                      and session.region(f'17-content-on-{output}', *region, head=head) != baseline, placed)
        session.capture(f'17-other-display-while-on-{output}', 1 - head)
        summon(away, output=output, keyboard=True)
        session.wait("the Agent's surface is put away",
                     lambda: session.region(f'17-put-away-on-{output}', *region, head=head) == baseline)


def agent_reached_lever_idle(session):
    """With Lever running from boot (ADR 0036) configured with OpenCode,
    summoning the Agent's drawer shows that the shell reached Lever and
    that an idle Lever has started no OpenCode."""
    session.key('meta_l', 'spc')
    view = session.wait('drawer opens connected to idle Lever',
                        lambda: (v := session.agent_view()) and drawer_reached_lever_idle(v) and v)
    time.sleep(0.5)
    session.capture('18-drawer-lever-idle')
    session.check('the drawer shows the Agent is reachable, Lever is idle with OpenCode configured, and first summon offers Lever Settings',
                  drawer_reached_lever_idle(view)
                  and view['state'].get('models_chosen') is False
                  and any(c['id'] == 'open-lever-settings' for c in view.get('controls', []))
                  and not any(c['id'] == 'send' for c in view.get('controls', []))
                  and 'SHELL agent-socket connected=true' in session.shell_log(),
                  json.dumps(view))
    session.key('meta_l', 'spc')
    session.wait('drawer closes after Lever status check',
                 lambda: not session.agent_view()['drawer_up'])
