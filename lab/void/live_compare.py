"""Says where the pictures of two sessions differ, and puts each pair side by side."""
from pathlib import Path

import live_picture

NEAR = 12
MARGIN = 4
GAP = 12
OUTLINE = b'\xff\x3d\xa6'
BETWEEN = b'\xff\xff\xff'


def changed_columns(old, new):
    """The first and last pixel in which two rows differ."""
    pixels = [at for at in range(0, len(old), 3) if old[at:at + 3] != new[at:at + 3]]
    return pixels[0] // 3, pixels[-1] // 3


def areas(before, after):
    """The left, top, right and bottom of each part of a picture that differs. Rows close together are one part."""
    found = []
    for y, (old, new) in enumerate(zip(before, after)):
        if old == new:
            continue
        left, right = changed_columns(old, new)
        if found and y - found[-1][3] <= NEAR:
            found[-1] = min(found[-1][0], left), found[-1][1], max(found[-1][2], right), y
        else:
            found.append((left, y, right, y))
    return found


def outlined(rows, parts):
    """The picture with a line around each part."""
    drawn = [bytearray(row) for row in rows]
    width, height = len(rows[0]) // 3, len(rows)
    for left, top, right, bottom in parts:
        left, top = max(0, left - MARGIN), max(0, top - MARGIN)
        right, bottom = min(width - 1, right + MARGIN), min(height - 1, bottom + MARGIN)
        for y in (top, bottom):
            drawn[y][left * 3:(right + 1) * 3] = OUTLINE * (right - left + 1)
        for y in range(top, bottom + 1):
            for x in (left, right):
                drawn[y][x * 3:x * 3 + 3] = OUTLINE
    return [bytes(row) for row in drawn]


def side_by_side(before, after):
    height = max(len(before), len(after))
    columns = [rows + [BETWEEN * (len(rows[0]) // 3)] * (height - len(rows)) for rows in (before, after)]
    return [old + BETWEEN * GAP + new for old, new in zip(*columns)]


def compare(before, after, into):
    """Lines that say how each picture of the folder `before` differs from the one of that name in `after`."""
    names = [{path.name for path in folder.glob('[0-9]*.png')} for folder in (before, after)]
    lines, same, places = [], 0, {}
    for name in sorted(names[0] & names[1]):
        old, new = (live_picture.png_rows((folder / name).read_bytes()) for folder in (before, after))
        alike = len(old) == len(new) and len(old[0]) == len(new[0])
        parts = areas(old, new) if alike else []
        if alike and not parts:
            same += 1
            continue
        into.mkdir(parents=True, exist_ok=True)
        path = Path(into) / name
        path.write_bytes(live_picture.png(side_by_side(outlined(old, parts), outlined(new, parts))))
        where = '; '.join(f'x {left} to {right}, y {top} to {bottom}' for left, top, right, bottom in parts) if alike else (
            f'{len(old[0]) // 3}x{len(old)} before, {len(new[0]) // 3}x{len(new)} after')
        places.setdefault(where, []).append(name)
    if places:
        lines.append(f'Each pair is in {into}, with what differs outlined')
    lines += [f"  {where}: {' '.join(found)}" for where, found in places.items()]
    for folder, mine, others in ((before, *names), (after, *reversed(names))):
        lines += [f'{name} is only in {folder}' for name in sorted(mine - others)]
    return [f'{same} of {len(names[0] | names[1])} pictures are the same', *lines]
