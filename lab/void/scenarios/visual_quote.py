"""Exercise Quote without sending a message or creating a draft."""

from desktop_session import frames_differ


def opening(session, name, invoke):
    frame = 'first frame shown: layer crowbaros-global-quote '
    before = session.count(frame)
    invoke()
    session.wait('Quote receives the selection', lambda: session.count(frame) > before)
    return session.region(name, 440, 244, 400, 330)


def dismiss(session, name, card):
    session.key('esc')
    session.wait('Escape dismisses Quote', lambda: frames_differ(
        [card], [session.region(name + '-dismissed', 440, 244, 400, 330)], channels=6000))


def review_capture(session, name, invoke):
    card = opening(session, name, invoke)
    dismiss(session, name, card)


def whole_picture(card, gold):
    stride = 400 * 3
    widths = [card[i:i + stride].count(gold) for i in range(0, len(card), stride)]
    height = sum(w >= 12 for w in widths)
    return height > 80 and abs(max(widths) / height - 110 / 200) < 0.05


def offer(session, name):
    bare = opening(session, name + '-path', lambda: session.key('ctrl', 'shift', 'a'))
    gold = bytes((221, 163, 74))

    def gold_in_card(card):
        return card[:400 * 230 * 3].count(gold)

    session.check('bare Ask Agent leaves the picture in Viewer', gold_in_card(bare) < 10)

    def preview(stage, attached):
        card = session.region(name + stage, 440, 244, 400, 330)
        if (gold_in_card(card) > 200) == attached:
            return card

    session.key('ctrl', 'i')
    attached = session.wait('Quote previews the visible picture after consent', lambda: preview('-attached', True))
    session.check('Quote fits the entire picture at its original aspect ratio', whole_picture(attached, gold))
    session.key('ctrl', 'i')
    removed = session.wait('Quote removes the picture', lambda: preview('-removed', False))
    session.check('removing the attachment restores the path-only preview',
                  frames_differ([bare], [attached], channels=5000)
                  and not frames_differ([bare], [removed], channels=1000))
    dismiss(session, name, removed)
