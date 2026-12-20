"""Synthetic large Viewer inputs and peak memory in the disposable guest."""
import errno
import hashlib
import json
import os
from pathlib import Path
import random
import struct
import sys
import time
import zlib


def picture(path, width, height, noisy):
    with path.open('wb') as out:
        def chunk(kind, payload):
            out.write(struct.pack('>I', len(payload)) + kind + payload + struct.pack('>I', zlib.crc32(kind + payload)))

        out.write(b'\x89PNG\r\n\x1a\n')
        chunk(b'IHDR', struct.pack('>2I5B', width, height, 8, 2, 0, 0, 0))
        rng = random.Random(445615)
        encoder = zlib.compressobj(1)
        block = bytes((30, 87, 116)) * (width // 2) + bytes((230, 161, 62)) * (width - width // 2)
        for y in range(height):
            row = rng.randbytes(width * 3) if noisy and y < height // 3 else block
            if noisy:
                colors = (bytes((230, 15, 50)), bytes((10, 200, 85)))
                marker = (colors[y % 2] + colors[1 - y % 2]) * 200
                for left, top in ((120, 120), (1000, 120), (4800, 4800), (5520, 4800)):
                    if top <= y < top + 400:
                        row = row[:left * 3] + marker + row[(left + 400) * 3:]
            if payload := encoder.compress(b'\0' + row):
                chunk(b'IDAT', payload)
        chunk(b'IDAT', encoder.flush())
        chunk(b'IEND', b'')


def scanned_page(path, side=8192):
    drawing = b'q 2048 0 0 2048 0 0 cm /Scan Do Q\n'
    with path.open('wb') as out:
        offsets = []

        def start():
            offsets.append(out.tell())
            out.write(f'{len(offsets)} 0 obj\n'.encode())

        out.write(b'%PDF-1.4\n')
        for obj in (b'<< /Type /Catalog /Pages 2 0 R >>',
                    b'<< /Type /Pages /Kids [3 0 R] /Count 1 >>',
                    (b'<< /Type /Page /Parent 2 0 R /MediaBox [0 0 2048 2048] '
                     b'/Resources << /XObject << /Scan 5 0 R >> >> /Contents 4 0 R >>'),
                    f'<< /Length {len(drawing)} >>\nstream\n'.encode() + drawing + b'endstream'):
            start()
            out.write(obj + b'\nendobj\n')
        start()
        out.write((f'<< /Type /XObject /Subtype /Image /Width {side} /Height {side} '
                   f'/ColorSpace /DeviceGray /BitsPerComponent 8 /Length {side * side} >>\nstream\n').encode())
        for y in range(side):
            if y < side // 2:
                out.write((bytes((229, 38)) if y % 2 else bytes((38, 229))) * (side // 2))
            else:
                out.write(bytes((198,)) * (side // 2) + bytes((77,)) * (side // 2))
        out.write(b'\nendstream\nendobj\n')
        xref = out.tell()
        out.write(b'xref\n0 6\n0000000000 65535 f \n')
        for offset in offsets:
            out.write(f'{offset:010} 00000 n \n'.encode())
        out.write(f'trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n'.encode())


def animation(path):
    size = struct.pack('<HH', 128, 96)
    frames = []
    for color in (0, 1):
        code = 4 | color << 3
        bits = sum(code << (6 * n) for n in range(4)).to_bytes(3, 'little')
        pixels = bits * (128 * 96 // 4) + b'\x05'
        chunks = [pixels[i:i + 255] for i in range(0, len(pixels), 255)]
        frames.append(b'!\xf9\x04\x04\x08\0\0\0,\0\0\0\0' + size + b'\0\x02'
                      + b''.join(bytes([len(chunk)]) + chunk for chunk in chunks) + b'\0')
    with path.open('wb') as out:
        out.write(b'GIF89a' + size + b'\x80\0\0' + bytes((30, 87, 116, 230, 161, 62)))
        for n in range(2100):
            out.write(frames[(n // 12) % 2])
        out.write(b';')


def create(root):
    (root / 'Photos').mkdir()
    picture(root / 'Photos/poster.png', 10000, 10000, True)
    picture(root / 'Photos/strip.png', 40960, 4096, False)
    scanned_page(root / 'scan.pdf')
    animation(root / 'loop.gif')
    with (root / 'Clips/Colors.mp4').open('r+b') as movie:
        start = movie.seek(0, os.SEEK_END)
        movie.write(struct.pack('>I4sQ', 1, b'free', 256 << 30))
        movie.truncate(start + (256 << 30))


def fingerprint(path):
    info = path.stat()
    digest = hashlib.sha256()
    with path.open('rb') as source:
        remaining = info.st_size
        if path.suffix == '.mp4':
            remaining = os.lseek(source.fileno(), 0, os.SEEK_HOLE)
            source.seek(0)
            try:
                os.lseek(source.fileno(), remaining, os.SEEK_DATA)
            except OSError as error:
                if error.errno != errno.ENXIO:
                    raise
            else:
                raise ValueError('Expected one trailing hole in the movie')
            source.seek(0)
        while remaining:
            data = source.read(min(remaining, 1 << 20))
            if not data:
                raise ValueError('The fixture was truncated')
            digest.update(data)
            remaining -= len(data)
    return info.st_size, info.st_blocks, digest.hexdigest()


def sources(root):
    return {name: fingerprint(root / name)
            for name in ('Photos/poster.png', 'Photos/strip.png', 'scan.pdf', 'loop.gif', 'Clips/Colors.mp4')}


def tree_rss(table):
    group = {pid for pid, (name, _, _) in table.items() if name == 'crowbaros-viewe'}
    while children := {pid for pid, (_, parent, _) in table.items() if parent in group} - group:
        group |= children
    return sum(table[pid][2] for pid in group)


def temporary_kib():
    usage = os.statvfs('/tmp')
    return (usage.f_blocks - usage.f_bfree) * usage.f_frsize // 1024


def record(peaks, name, resident, growth):
    temporary = max(0, growth)
    for key, value in [('resident', resident), ('temporary', temporary), ('combined', resident + temporary)]:
        phases = peaks.setdefault(key, {})
        phases[name] = max(phases.get(name, 0), value)


def sample(root):
    phase = root / 'phase'
    baseline = temporary_kib()
    peaks = {}
    deadline = time.monotonic() + 900
    while time.monotonic() < deadline and phase.exists():
        name = phase.read_text().strip()
        if name == 'done':
            (root / 'peaks.json').write_text(json.dumps(peaks))
            return
        processes = {}
        for path in Path('/proc').glob('[0-9]*/status'):
            try:
                fields = dict(line.split(':', 1) for line in path.read_text(errors='replace').splitlines())
                processes[int(path.parent.name)] = (fields['Name'].strip(), int(fields['PPid']),
                                                     int(fields.get('VmRSS', '0').split()[0]))
            except (OSError, KeyError, ValueError):
                continue
        if name:
            record(peaks, name, tree_rss(processes), temporary_kib() - baseline)
        time.sleep(0.04)


if __name__ == '__main__':
    directory = Path(sys.argv[2])
    if sys.argv[1] == 'sample':
        sample(directory)
    else:
        if sys.argv[1] == 'create':
            create(directory)
        print(json.dumps(sources(directory)))
