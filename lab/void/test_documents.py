import base64
from contextlib import nullcontext
from pathlib import Path
import struct
import unittest
from unittest.mock import Mock, call, patch

import desktop_check
from desktop_session import CANVAS, DesktopSession
import guest
from scenarios import documents


class DocumentChecks(unittest.TestCase):
    def setUp(self):
        self.session = Mock()
        self.session.work = Path('run')
        self.session.person.return_value = ('person', '/home/person')
        self.session.backup_config.return_value = nullcontext('/tmp/with space')
        self.session.check.side_effect = lambda name, passed, *_: self.assertTrue(passed, name)
        self.session.wait.side_effect = self.wait

    def wait(self, name, probe, **kwargs):
        value = probe()
        self.assertTrue(value, name)
        return value

    def run_check(self, app):
        programs = ['crowbaros-' + app, 'crowbaros-shell', 'crowbar-compositor']
        built = {name: 'digest-' + name for name in programs}
        digests = '\n'.join(f'{built[name]}  /usr/local/bin/{name}' for name in programs)
        run = self.session.run.side_effect
        self.session.run.side_effect = lambda cmd: digests if cmd.startswith('sha256sum ') else run(cmd)
        with patch.object(desktop_check, 'unlock_desktop') as unlock, patch.object(documents, 'frame') as capture:
            capture.side_effect = [[bytes([v]) * 2000] for v in (0, 255, 0, 255, 128, 0, 255)]
            desktop_check.ONLY[app](self.session, built)
        unlock.assert_called_once_with(self.session)
        self.session.run.assert_any_call('sha256sum ' + ' '.join('/usr/local/bin/' + name for name in programs))
        return [c.args[4] for c in capture.call_args_list]

    def test_frame_ignores_the_dock_and_waits_out_a_stale_or_partial_document(self):
        dark = bytes(1280 * 3)
        white = bytes([255]) * len(dark)
        old = [dark] * 960
        stale = [dark] * 900 + [white] * 60
        partial = [dark] * 180 + [white] * 780
        ready = [dark] * 200 + [white] * 760
        frames = [stale, stale, partial, ready, ready]
        self.session.snapshot.return_value = self.editor_window()

        def wait(name, probe, **kwargs):
            for _ in frames[:-1]:
                self.assertFalse(probe(), name)
            result = probe()
            self.assertTrue(result, name)
            return result

        self.session.wait.side_effect = wait
        with patch.object(guest, 'png_pixels', side_effect=[(1280, 960, rows) for rows in frames]):
            documents.frame(self.session, 'Editor', 'notes.md', 'one', '03-edited', lambda body: True,
                            [row[64 * 3:940 * 3] for row in old[80:670]])

    def test_wrong_document_or_lost_focus_fails(self):
        for key, wrong in [('address', 'two'), ('class', 'other'), ('title', 'other.md — Editor')]:
            window = self.editor_window()
            window['active'][key] = wrong
            self.session.snapshot.return_value = window
            self.session.wait.side_effect = None
            with self.subTest(key=key), self.assertRaisesRegex(AssertionError, 'keyboard focus'):
                documents.frame(self.session, 'Editor', 'notes.md', 'one', '01-open', lambda body: True)

    def editor_window(self):
        return {'active': {'address': 'one', 'title': 'notes.md — Editor', 'class': 'com.crowbaros.Editor'}}

    def editor(self, *, early=False, stale=False, crlf=False):
        saved = documents.NOTE.replace('draft', 'ready')
        original = documents.NOTE.replace('\n', '\r\n') if crlf else documents.NOTE
        reads = iter([saved if early else original, saved, saved])

        def read(cmd):
            note = next(reads)
            if cmd.startswith('cat '):
                return note.replace('\r\n', '\n')
            self.assertEqual(cmd, "base64 '/tmp/with space/notes.md'")
            return base64.encodebytes(note.encode()).decode()

        self.session.run.side_effect = read
        self.session.clipboard.return_value = (documents.NOTE if stale else saved).encode()
        self.session.snapshot.side_effect = [self.editor_window(), {'clients': []}] * 2
        return self.run_check('editor')

    def test_a_blank_editor_cannot_pass_as_a_reopened_note(self):
        canvas = bytes(CANVAS['dark']) * 876
        background = bytes([40]) * len(canvas)
        body = [background] * 80 + [canvas] * 510
        self.assertFalse(documents.note_visible(body))
        body[150] = bytes([220]) * 600 + canvas[600:]
        self.assertTrue(documents.note_visible(body))

    def test_edit_cancel_close_preview_save_and_reopen(self):
        self.assertEqual(self.editor(), ['01-open', '02-replace', '03-edited', '04-discard', '05-preview',
                                         '06-saved', '07-reopened'])
        self.assertEqual(self.session.key.call_args_list, [
            call('ctrl', 'h'), call('ctrl', 'w'), call('ctrl', 'shift', 'p'), call('ctrl', 'shift', 'p'),
            call('ctrl', 's'), call('ctrl', 'w'), call('ctrl', 'a'), call('ctrl', 'c'), call('ctrl', 'w')])
        self.assertEqual(self.session.type.call_args_list, [call('draft'), call('ready')])
        self.assertEqual(self.session.tap.call_args_list, [call('ret'), call('ret'), call('esc')])
        self.assertEqual([c.args[0] for c in self.session.as_app.call_args_list],
                         ["xdg-open '/tmp/with space/notes.md'"] * 2)

    def test_unsaved_edit_must_not_reach_disk(self):
        with self.assertRaisesRegex(AssertionError, 'untouched'):
            self.editor(early=True)

    def test_a_line_ending_change_before_save_is_detected(self):
        with self.assertRaisesRegex(AssertionError, 'untouched'):
            self.editor(crlf=True)

    def test_reopening_must_show_the_saved_text(self):
        with self.assertRaisesRegex(AssertionError, 'reopened buffer'):
            self.editor(stale=True)

    def viewer(self, *, page=12, size=(200, 320), missing_thumbnails=(), second_page=1,
               media_owners=(False, False)):
        def window(filename):
            return {'active': {'class': 'com.crowbaros.Viewer', 'address': 'one', 'title': filename + ' — Viewer'}}

        self.session.snapshot.side_effect = [window('sample.png'), window('sibling.png'), {'clients': []},
                                             window('sample.pdf'), {'clients': []}]
        log = ['VIEWER search matches=24', 'VIEWER search match=1 page=1 offset=27', 'VIEWER page=12']

        def tap(key):
            if key == 'f3':
                log.append(f'VIEWER search match=2 page={second_page} offset=54')

        self.session.tap.side_effect = tap
        log.extend(f'VIEWER thumbnail page={i}' for i in range(1, 13) if i not in missing_thumbnails)
        owners = iter(media_owners)

        def read(cmd):
            if 'org.freedesktop.DBus.NameHasOwner' in cmd:
                self.assertIn(documents.default_apps.MPRIS, cmd)
                return 'boolean ' + str(next(owners)).lower()
            return '\n'.join(log)

        self.session.run.side_effect = read
        png = b'\x89PNG\r\n\x1a\n' + bytes(8) + struct.pack('!2I', *size)
        text = f'CrowbarOS Viewer - page {page}\nCrowbarOS makes room to read.'.encode()
        self.session.clipboard.side_effect = [png, text]
        with (patch.object(documents, 'viewer_quotes') as quotes,
              patch.object(documents, 'viewer_reading') as reading,
              patch.object(documents, 'viewer_signing') as signing,
              patch.object(documents, 'viewer_quiet') as quiet,
              patch.object(documents, 'viewer_folder') as folder,
              patch.object(documents, 'viewer_media') as media,
              patch.object(documents, 'viewer_proofing') as proofing,
              patch.object(documents, 'media_library') as library,
              patch.object(documents, 'match_highlights', return_value=True)):
            checks = self.run_check('viewer')
        quotes.assert_called_once_with(self.session, '/tmp/with space')
        reading.assert_called_once_with(self.session, '/tmp/with space')
        signing.assert_called_once_with(self.session, '/tmp/with space')
        quiet.assert_called_once_with(self.session, '/tmp/with space')
        folder.assert_called_once_with(self.session, '/tmp/with space')
        media.assert_called_once_with(self.session, '/tmp/with space')
        proofing.assert_called_once_with(self.session, '/tmp/with space')
        self.assertEqual(library.call_args_list, [call(self.session, False)] * 2)
        return checks

    def test_the_marked_wallpaper_needs_the_redaction_and_the_original_band(self):
        stripe = bytes((221, 163, 74)) * 1800
        mark = bytes(20 * 17 * 3)
        self.assertTrue(documents.redacted_preview(stripe + mark))
        for incomplete in (b'', stripe, mark, stripe + bytes(12)):
            self.assertFalse(documents.redacted_preview(incomplete))

    def test_the_theme_preview_needs_both_bands_of_the_wallpaper(self):
        stripe = bytes((221, 163, 74)) * 416
        sky = bytes((74, 163, 221)) * 2274
        self.assertTrue(documents.landscape_preview(stripe + sky))
        for incomplete in (b'', stripe, sky, stripe + sky[:30], stripe[:30] + sky):
            self.assertFalse(documents.landscape_preview(incomplete))

    def test_media_probe_checks_color_in_matching_rgb_channels(self):
        for channel in range(3):
            data = bytes(250 if i == channel else 2 for i in range(3)) * 320
            for target in range(3):
                self.assertEqual(documents.frame_color(data, target), len(data) if target == channel else 0)
        self.assertEqual(documents.frame_color(bytes((255, 255, 255)) * 320, 2), 0)

    def test_subtitle_check_requires_the_blue_chapter_and_distinguishes_lettering_from_noise(self):
        blue = bytes((0, 0, 254)) * 5000
        lettering = bytes((149, 151, 157)) * 500
        for pixels, shown, hidden in ((blue + lettering, True, False), (blue, False, True),
                                      (blue + lettering[:30], False, False), (b'', False, False),
                                      (lettering, False, False), (bytes(len(blue)), False, False)):
            self.assertEqual(documents.blue_chapter(pixels, captioned=True), shown)
            self.assertEqual(documents.blue_chapter(pixels, captioned=False), hidden)

    def test_timeline_focus_requires_dashes_above_and_below_the_chapter_ticks(self):
        track = bytes((60, 80, 90))
        tick = bytes((163, 234, 244))
        dash = (track * 3 + tick * 3) * 133 + track * 2
        plain = (track * 198 + tick * 2) * 4
        self.assertTrue(documents.timeline_has_focus(dash * 2 + plain * 8 + dash * 2))
        for missing in (b'', plain * 12, dash * 12, dash * 2 + plain * 10, plain * 10 + dash * 2):
            self.assertFalse(documents.timeline_has_focus(missing))

    def test_media_probe_requires_one_player_and_no_playback_library_for_pictures(self):
        for expected in (False, True):
            for actual in ([expected], [not expected], [], [expected, expected]):
                self.session.python.return_value = str(actual)
                if actual == [expected]:
                    documents.media_library(self.session, expected)
                else:
                    with self.assertRaises(AssertionError):
                        documents.media_library(self.session, expected)

    def test_stripe_measurement_is_pixel_aligned_and_ignores_isolated_gold(self):
        gold = bytes((221, 163, 74))
        for padding in (0, 1, 31, 455):
            row = bytes(padding * 3) + gold * 43 + bytes(6) + gold
            self.assertEqual(documents.gold_band([row] * 301), (64 + padding, 43))
            self.assertIsNone(documents.gold_band([bytes(1) + row] * 301))
        self.assertIsNone(documents.gold_band([(gold + bytes(3)) * 45] * 301))

    def test_a_portrait_preview_must_fit_above_its_caption_without_cropping(self):
        blue = (74, 163, 221)
        row = bytes(blue) * 80
        blank = bytes(len(row))
        self.assertTrue(documents.portrait_fits([row] * 128 + [blank] * 20, blue, 129))
        self.assertFalse(documents.portrait_fits([row] * 128, blue, 120))
        self.assertFalse(documents.portrait_fits([row] * 70, blue, 129))
        self.assertFalse(documents.portrait_fits([blank] * 128, blue, 129))

    def test_comparison_needs_both_renderings_in_order(self):
        gold, blue = (221, 163, 74), (74, 163, 221)
        for left, right in ((gold, blue), (blue, gold), (blue, blue), (gold, gold)):
            pair = bytes(left) * 430 + bytes(80 * 3) + bytes(right) * 366
            self.assertEqual(documents.preview_pair([pair] * 590, gold, blue), (left, right) == (gold, blue))

    def test_pdf_highlights_must_move_in_the_page_not_just_the_controls(self):
        plain = bytes(876 * 3)
        panel = bytes(540 * 3) + bytes([255]) * 336 * 3
        updated = bytes(204 * 3) + bytes([255]) * 65 * 3 + bytes(607 * 3)
        before = [plain] * 590
        after = [updated] * 70 + [panel] * 520
        self.assertFalse(documents.match_highlights(before, after))
        active = bytes(204 * 3) + bytes((175, 237, 245)) * 65 + bytes(607 * 3)
        inactive = bytes(204 * 3) + bytes((215, 246, 250)) * 65 + bytes(607 * 3)
        before[340:352], before[386:398] = [active] * 12, [inactive] * 12
        after[340:352], after[386:398] = [inactive] * 12, [inactive] * 12
        self.assertFalse(documents.match_highlights(before, after))
        after[386:398] = [active] * 12
        self.assertTrue(documents.match_highlights(before, after))
        self.assertFalse(documents.match_highlights(after, before))

    def test_heading_selection_requires_subtle_tint_on_exactly_the_first_three_words(self):
        blue = bytes((38, 64, 97))
        tint = bytes((51, 104, 128))
        base = [blue * 876] * 590

        def selected(start, end):
            return [blue * (220 + start) + tint * (end - start) + blue * (656 - end)] * 590

        for start, end in ((0, 0), (18, 80), (18, 153), (45, 126)):
            self.assertFalse(documents.heading_selected(base, selected(start, end), (284, 190, 1)))
        self.assertTrue(documents.heading_selected(base, selected(16, 130), (284, 190, 1)))

    def test_filled_pdf_requires_ink_in_all_three_locations_above_the_heading(self):
        white = bytes([255]) * (876 * 3)
        heading = white[:222 * 3] + bytes((38, 64, 97)) * 620 + white[842 * 3:]
        body = [white] * 190 + [heading] * 180 + [white] * 220
        entry = bytearray(white)
        for x in (70, 180, 279):
            self.assertFalse(documents.filled_page(body))
            start = 3 * (222 + round(x * 1.8))
            entry[start:start + 36] = bytes(36)
            body[110:120] = [bytes(entry)] * 10
        self.assertTrue(documents.filled_page(body))

    def test_pdf_drag_tracks_the_large_heading_and_ignores_the_rail(self):
        blue = bytes((38, 64, 97))
        background = blue * 90 + bytes((876 - 90) * 3)
        heading = bytes(218 * 3) + blue * 624 + bytes(34 * 3)
        self.assertEqual(documents.heading_bounds([background] * 110 + [heading] * 180), (282, 190, 1.8))
        with self.assertRaises(AssertionError):
            documents.heading_bounds([background] * 200)

    def test_lightbox_counts_the_two_images_and_the_page_below_the_toolbar(self):
        gold, blue, page = (bytes(rgb) for rgb in ((221, 163, 74), (74, 163, 221), (38, 64, 97)))
        toolbar = [gold + blue + page] * 80
        self.assertEqual(documents.proofing_colors(toolbar), (0, 0, 0))
        pair = toolbar + [gold * 50 + blue * 30] * 40
        self.assertEqual(documents.proofing_colors(pair), (2000, 1200, 0))
        self.assertEqual(documents.proofing_colors(pair + [page * 15] * 60), (2000, 1200, 900))

    def test_viewer_opens_both_formats_and_copies_the_rotation_and_last_page(self):
        self.assertEqual(self.viewer(), ['01-image', '02-rotated', '03-sibling', '04-pdf', '05-first-match',
                                         '06-next-match', '07-last-page'])
        self.assertEqual([c.args[0] for c in self.session.as_app.call_args_list],
                         ["xdg-open '/tmp/with space/sample.png'", "xdg-open '/tmp/with space/sample.pdf'"])
        self.assertEqual(self.session.key.call_args_list, [
            call('ctrl', 'r'), call('ctrl', 'i'), call('ctrl', 'c'), call('ctrl', 'i'), call('ctrl', 'q'),
            call('ctrl', 't'), call('ctrl', 'f'), call('ctrl', 'g'), call('ctrl', 'shift', 'c'), call('ctrl', 'q')])
        self.assertEqual(self.session.tap.call_args_list,
                         [call('right'), call('esc'), call('ret'), call('esc'), call('f3'), call('ret')])
        self.assertEqual(self.session.type.call_args_list, [call('CrowbarOS'), call('12')])
        self.assertEqual(self.session.clipboard.call_args_list, [call('image/png'), call('text/plain;charset=utf-8')])

    def test_quote_detects_a_zoomed_preview_cropped_by_the_frame(self):
        gold = bytes((221, 163, 74))

        def preview(width):
            return (bytes((400 - width) * 3) + gold * width) * 142

        self.assertTrue(documents.visual_quote.whole_picture(preview(78), gold))
        self.assertFalse(documents.visual_quote.whole_picture(preview(134), gold))
        self.assertFalse(documents.visual_quote.whole_picture(preview(0), gold))

    def test_reading_the_clipboard_can_refocus_outside_the_selected_page(self):
        self.session.python.return_value = base64.b64encode(b'A quiet place').decode('ascii')
        self.session.snapshot.return_value = {'active': {'class': 'com.crowbaros.Viewer'}}
        focus = (380, 96)
        value = DesktopSession.clipboard(self.session, 'text/plain;charset=utf-8', refocus=focus)
        self.assertEqual(value, b'A quiet place')
        self.session.click.assert_called_once_with(*focus)

    def test_viewer_refuses_an_active_player_for_a_picture_or_pdf(self):
        for name, owners in [('Images', (True, False)), ('PDFs', (False, True))]:
            with self.subTest(name=name), self.assertRaisesRegex(AssertionError, name + ' leave media controls free'):
                self.viewer(media_owners=owners)

    def test_viewer_requires_the_rotated_dimensions_on_the_clipboard(self):
        with self.assertRaisesRegex(AssertionError, 'rotated PNG'):
            self.viewer(size=(320, 200))

    def test_viewer_requires_a_second_match_on_the_same_page(self):
        with self.assertRaisesRegex(AssertionError, 'F3'):
            self.viewer(second_page=2)

    def test_viewer_waits_for_the_whole_last_thumbnail_group(self):
        for missing in [(7, 8, 9, 10), (12,)]:
            with self.subTest(missing=missing), self.assertRaisesRegex(AssertionError, 'thumbnails starting at page 9'):
                self.viewer(missing_thumbnails=missing)

    def test_viewer_rejects_a_copy_from_page_one(self):
        with self.assertRaisesRegex(AssertionError, 'last page'):
            self.viewer(page=1)

    def test_colored_region_distinguishes_the_same_pixels_after_rotation(self):
        target = (221, 163, 74)
        for width, height in [(110, 200), (200, 110)]:
            row = bytes(target) * width + bytes((300 - width) * 3)
            body = [bytes(900)] * 29 + [row] * height
            w, h = documents.color_size(body, target)
            self.assertAlmostEqual(w, width, delta=8)
            self.assertAlmostEqual(h, height, delta=8)
