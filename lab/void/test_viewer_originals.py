from pathlib import Path
import tempfile
import unittest

from scenarios import viewer_originals, viewer_sources


class ViewerOriginals(unittest.TestCase):
    def test_the_budget_counts_viewers_and_all_descendants_once(self):
        processes = {
            11: ('crowbaros-viewe', 1, 14),
            12: ('vips', 11, 28),
            13: ('helper', 12, 17),
            14: ('crowbaros-viewe', 11, 9),
            15: ('crowbaros-viewe', 1, 3),
            16: ('ffmpeg', 1, 100),
            17: ('helper', 16, 2),
        }
        self.assertEqual(viewer_sources.tree_rss(processes), 71)
        self.assertEqual(viewer_sources.tree_rss({}), 0)

    def test_each_phase_counts_resident_memory_and_temporary_files_at_the_same_instant(self):
        peaks = {}
        viewer_sources.record(peaks, 'scan', 100, 20)
        viewer_sources.record(peaks, 'scan', 50, 60)
        viewer_sources.record(peaks, 'opening', 80, -15)
        self.assertEqual(peaks, {
            'resident': {'scan': 100, 'opening': 80},
            'temporary': {'scan': 60, 'opening': 0},
            'combined': {'scan': 120, 'opening': 80},
        })

    def test_a_missing_phase_or_a_single_peak_over_budget_fails_the_check(self):
        names = ['opening', 'zooming', 'panning', 'switching', 'scan', 'animation', 'seeking', 'sharing', 'marking', 'rotating']
        peaks = dict.fromkeys(names, viewer_originals.PEAK_KIB)
        self.assertTrue(viewer_originals.within_budget(peaks))
        for phase in names:
            absent = peaks.copy()
            del absent[phase]
            self.assertFalse(viewer_originals.within_budget(absent))
            for invalid in (0, viewer_originals.PEAK_KIB + 1):
                self.assertFalse(viewer_originals.within_budget({**peaks, phase: invalid}))

    def test_only_the_centered_attachment_counts_as_a_preview(self):
        blue, gold = viewer_originals.BLUE, viewer_originals.GOLD
        source_row = blue * 107 + gold * 293
        loading = bytes(400 * 300 * 3) + source_row * 30
        for half_width, min_rows in [(71, 80), (196, 32)]:
            sizes = dict(half_width=half_width, min_rows=min_rows)
            margin = bytes(3 * (200 - half_width))
            row = margin + blue * half_width + gold * half_width + margin
            self.assertTrue(viewer_originals.split_preview(row * min_rows, **sizes))
            self.assertFalse(viewer_originals.split_preview(row * (min_rows - 1), **sizes))
            self.assertFalse(viewer_originals.split_preview(loading, **sizes))
            self.assertFalse(viewer_originals.split_preview(source_row * 330, **sizes))

    def test_black_redaction_must_be_inside_the_poster_preview(self):
        blue, gold = viewer_originals.BLUE, viewer_originals.GOLD
        for pixel, expected in [(bytes(3), True), (blue, False), (bytes((1, 1, 1)), False)]:
            line = bytes(130 * 3) + blue * 50 + pixel * 40 + gold * 50 + bytes(130 * 3)
            self.assertEqual(viewer_originals.redacted_poster(line * 30), expected)
            self.assertFalse(viewer_originals.redacted_poster(line * 29))

    def test_sparse_movie_fingerprint_accounts_for_the_padding_and_the_video(self):
        with tempfile.TemporaryDirectory() as root:
            path = Path(root) / 'clip.mp4'
            with path.open('w+b') as out:
                out.write(b'clip')
                out.truncate(1 << 20)
                out.flush()
                first = viewer_sources.fingerprint(path)
                out.truncate(2 << 20)
                second = viewer_sources.fingerprint(path)
                self.assertNotEqual(first, second)
                out.seek(0)
                out.write(b'edit')
                out.flush()
                self.assertNotEqual(second[2], viewer_sources.fingerprint(path)[2])

    def test_one_pixel_checks_do_not_accept_a_scaled_overview(self):
        pair = bytes((230, 15, 50, 10, 200, 85))
        self.assertTrue(viewer_originals.checker([pair * 80] * 100))
        self.assertFalse(viewer_originals.checker([bytes((120, 108, 68)) * 160] * 100))

    def test_a_blurred_scan_does_not_count_as_visible_detail(self):
        blurred = bytes((134,) * 3) * 800
        self.assertFalse(viewer_originals.scan_detail([blurred] * 200))
        stripes = bytes((38,) * 3 + (229,) * 3) * 400
        self.assertFalse(viewer_originals.scan_detail([stripes] * 200))
        for dark, light in [(38, 229), (110, 157)]:
            even = bytes((dark,) * 3 + (light,) * 3) * 400
            odd = bytes((light,) * 3 + (dark,) * 3) * 400
            self.assertTrue(viewer_originals.scan_detail([even, odd] * 100))
