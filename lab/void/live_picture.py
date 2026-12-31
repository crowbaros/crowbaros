"""Reads captured frames: how content moved between them, where a window is, and one sheet of many."""
from collections import Counter
from itertools import groupby, pairwise
import re
import struct
import zlib

FEWEST_ROWS = 12
BACKGROUND_REPEATS = 8
MOST_LINES = 14
SHEET_FRAMES = 8
SHEET_COLUMNS = 4
SHEET_WIDTH = 2100
SHEET_GAP = 8
THICKEST_FRAME = 3
ROUNDEST = 16
TITLEBAR = 30
SMALLEST_WINDOW = 200
STRIP = 100
SMALLEST_SPAN = 60


def ppm_rows(data):
    """The rows of a binary PPM image, as bytes."""
    header = re.match(rb'P6\s+(\d+)\s+(\d+)\s+255\s', data)
    if not header:
        raise ValueError('Expected a binary RGB image')
    width, height = int(header[1]), int(header[2])
    pixels = data[header.end():]
    if len(pixels) != width * height * 3:
        raise ValueError('The image is incomplete')
    return [pixels[row * width * 3:(row + 1) * width * 3] for row in range(height)]


def png(rows):
    """The rows as a PNG image."""
    def chunk(kind, data):
        return struct.pack('>I', len(data)) + kind + data + struct.pack('>I', zlib.crc32(kind + data))

    header = struct.pack('>IIBBBBB', len(rows[0]) // 3, len(rows), 8, 2, 0, 0, 0)
    return b'\x89PNG\r\n\x1a\n' + chunk(b'IHDR', header) + chunk(
        b'IDAT', zlib.compress(b''.join(b'\0' + row for row in rows), 1)) + chunk(b'IEND', b'')


def png_rows(data):
    """The rows of a PNG that `png` wrote."""
    width, height, depth, color = struct.unpack('>IIBB', data[16:26])
    start = data.index(b'IDAT') + 4
    length, = struct.unpack('>I', data[start - 8:start - 4])
    packed = zlib.decompress(data[start:start + length])
    line = width * 3 + 1
    if (depth, color, len(packed)) != (8, 2, line * height) or any(packed[::line]):
        raise ValueError('Expected a picture this session took')
    return [packed[y * line + 1:(y + 1) * line] for y in range(height)]


def moved_strip(before, after):
    """How many pixels the changed content moved down between two frames, or 0 if it did not move.

    Only rows that carry content are matched: one that repeats through the frame is background. A move counts when
    most of the rows that could still be in view arrived, and no other distance explains nearly as many.
    """
    repeats = Counter(before)
    changed = [y for y, (old, new) in enumerate(zip(before, after)) if old != new]
    content = [y for y in changed if repeats[before[y]] <= BACKGROUND_REPEATS]
    if len(content) < FEWEST_ROWS:
        return 0
    top, bottom = changed[0], changed[-1]
    places = {}
    for y in changed:
        places.setdefault(after[y], []).append(y)
    votes = Counter(there - y for y in content for there in places.get(before[y], ()) if there != y)
    if not votes:
        return 0
    shift, rows = min(votes.items(), key=lambda vote: (-vote[1], abs(vote[0]), vote[0]))
    rival = max((count for other, count in votes.items() if abs(other - shift) > 1), default=0)
    could = sum(top <= y + shift <= bottom for y in content)
    return shift if rows >= FEWEST_ROWS and rows * 2 >= could and rows * 2 >= rival * 3 else 0


def holds_content(rows):
    repeats = Counter(rows)
    return sum(repeats[row] <= BACKGROUND_REPEATS for row in rows) >= FEWEST_ROWS


def moves(before, after):
    """Each area whose content moved between two frames: how far down, and its left and right, widest first.

    What stands still beside it, as a sidebar or a scrollbar, shares its rows, so each strip is compared alone. An area
    ends where content stood still or moved another way, and goes on across what is empty.
    """
    width = len(before[0]) // 3
    count = max(1, width // STRIP)
    areas, joined = [], False
    for left, right in pairwise(at * width // count for at in range(count + 1)):
        old, new = ([row[left * 3:right * 3] for row in rows] for rows in (before, after))
        shift = moved_strip(old, new)
        if shift and joined and areas[-1][0] == shift:
            areas[-1] = shift, areas[-1][1], right
        elif shift:
            areas.append((shift, left, right))
        joined = bool(shift) or joined and not (old == new and holds_content(old))
    return sorted(areas, key=lambda area: (area[1] - area[2], abs(area[0])))


def report(frames):
    """Lines that say what changed and when content moved, from `(ms, rows)` frames."""
    lines, shifts = [], []
    for (_, before), (at, after) in pairwise(frames):
        changed = [y for y, (old, new) in enumerate(zip(before, after)) if old != new]
        found = moves(before, after)
        if found:
            shifts.append(found[0][0])
        said = [f"{'down' if shift > 0 else 'up'} {abs(shift)} px between x {left} and {right}"
                for shift, left, right in found]
        lines.append((bool(found), f'  {at:5} ms  rows {changed[0]} to {changed[-1]}' + (
            f", content moved {' and '.join(said)}" if said else '')))
    if len(lines) > MOST_LINES:
        left_out = sum(not moving for moving, _ in lines)
        lines = [(moving, line) for moving, line in lines if moving] + [
            (False, f'  and {left_out} changes that moved nothing')]
    back = sum(first == -second for first, second in pairwise(shifts))
    return [f'{len(frames) - 1} changes, {len(shifts)} of them moved content', *(line for _, line in lines),
            *([f'  Content moved and came straight back {back} times'] if back else [])]


def sheet(frames):
    """The rows of one picture with up to eight of the frames side by side, first to last, and their times."""
    if len(frames) > SHEET_FRAMES:
        frames = [frames[at * (len(frames) - 1) // (SHEET_FRAMES - 1)] for at in range(SHEET_FRAMES)]
    width, height = len(frames[0][1][0]), len(frames[0][1])
    gap = b'\xff' * (SHEET_GAP * 3)
    columns = min(SHEET_COLUMNS, len(frames), max(1, SHEET_WIDTH * 3 // (width + len(gap))))
    rows = []
    for at in range(0, len(frames), columns):
        group = [frame for _, frame in frames[at:at + columns]]
        blank = [b'\xff' * width] * height
        group += [blank] * (columns - len(group))
        rows += [gap.join(parts) for parts in zip(*group)]
        rows += [b'\xff' * len(rows[-1])] * SHEET_GAP
    return rows, [at for at, _ in frames]


def long_run(line, at):
    """The first and last place of the pixels around `at` that have its color, in a row or a column."""
    color = line[at]
    first = last = at
    while first and line[first - 1] == color:
        first -= 1
    while last + 1 < len(line) and line[last + 1] == color:
        last += 1
    return first, last


def lowered(rows, left, top, width, height, most, until=None):
    """How far below `top` a window's frame is in the picture, up to `most`, or None if its lines do not say.

    The line along its bottom decides, or the one along its top where something covers the bottom. Nothing from `until`
    to the right is looked at, where something else covers the window.
    """
    middle = slice((left + ROUNDEST) * 3, min(left + width - ROUNDEST, until or left + width) * 3)
    if middle.stop - middle.start < SMALLEST_SPAN * 3:
        return None

    def is_line(y):
        if not 0 <= y < len(rows):
            return False
        line = rows[y][middle]
        color = line[:3]
        return line == color * (len(line) // 3) and all(
            0 <= near < len(rows) and rows[near][middle][:3] != color for near in (y - THICKEST_FRAME, y + THICKEST_FRAME))

    for edge in (top + height - 1, top):
        for down in range(most + 1):
            if is_line(edge + down) and not is_line(edge + down + (1 if edge != top else -1)):
                return down
    return None


def window_place(rows):
    """The left, top, width and height of what a framed window holds, or None if no frame is in the picture.

    Fulcrum draws a thin frame of one color around a window, with round corners in some themes and the titlebar inside
    its top. An area of one color is no frame, since it goes on inside its edges.
    """
    width, height = len(rows[0]) // 3, len(rows)

    def pixel(x, y):
        return rows[y][x * 3:x * 3 + 3]

    for top in range(height - SMALLEST_WINDOW):
        x = 0
        for color, run in groupby(pixel(x, top) for x in range(width)):
            left, x = x, x + sum(1 for _ in run)
            middle = (left + x) // 2
            thick = next((deep for deep in range(1, THICKEST_FRAME + 1) if pixel(middle, top + deep) != color), None)
            if x - left < SMALLEST_WINDOW or not thick or top and pixel(middle, top - 1) == color:
                continue
            across = [pixel(at, top + SMALLEST_WINDOW // 2) for at in range(width)]
            sides = [next((at for at in places if 0 <= at < width and across[at] == color), None)
                     for places in (range(left - ROUNDEST, left + 1), range(x - 1 + ROUNDEST, x - 2, -1))]
            if None in sides:
                continue
            falls = [long_run([pixel(side, y) for y in range(height)], top + SMALLEST_WINDOW // 2) for side in sides]
            if any(first > top + ROUNDEST or last - first < SMALLEST_WINDOW // 2 for first, last in falls):
                continue
            if color in (across[sides[0] + thick], across[sides[1] - thick]):
                continue
            lowest = max(last for _, last in falls)
            bottom = next((y for y in range(min(height - 1, lowest + ROUNDEST), lowest - 1, -1)
                           if pixel(middle, y) == color != pixel(middle, y - thick)), None)
            if bottom is None:
                continue
            return (sides[0] + thick, top + thick + TITLEBAR, sides[1] - sides[0] + 1 - 2 * thick,
                    bottom - top + 1 - 2 * thick - TITLEBAR)
    return None
