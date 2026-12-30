import unittest
from unittest.mock import Mock, patch

import desktop_check
from scenarios import paired_threads


class PairedThreads(unittest.TestCase):
    def test_only_a_matching_build_reaches_the_disposable_pair(self):
        session = Mock()
        session.check.side_effect = lambda label, ok: self.assertTrue(ok, label)
        built = {name: 'digest-' + name for name in ('crowbaros-shell', 'crowbar-compositor', 'crowbar-lever',
                                                     'crowbar-agent', 'crowbar-launcher')}
        session.run.return_value = '\n'.join(f'{digest}  /usr/local/bin/{name}' for name, digest in built.items())
        with patch.object(desktop_check, 'unlock_desktop'), patch.object(paired_threads, 'run') as run:
            route = desktop_check.ONLY['paired-threads']
            route(session, built)
            for name in built:
                with self.assertRaises(AssertionError):
                    route(session, {**built, name: 'other'})
            run.assert_called_once_with(session)

    def test_no_pairing_when_the_guest_already_has_a_machine_identity_or_a_peer(self):
        for fleet in ({'local': {'id': 'existing'}}, {'pairs': [{'peer': 'existing'}]}):
            with (patch.object(paired_threads.side, 'scripted_codex'),
                  patch.object(paired_threads.drafts, 'open_drawer'),
                  patch.object(paired_threads.side, 'person', return_value=fleet),
                  patch.object(paired_threads.linked_projects, 'owner') as owner):
                with self.assertRaisesRegex(RuntimeError, 'disposable'):
                    paired_threads.run(Mock())
                owner.assert_not_called()

    def test_the_new_owner_must_have_the_conversation_once_and_no_granted_access(self):
        turn = dict(state='done', message=paired_threads.MESSAGE)
        saved = dict(thread='t-received', mode='choose-access', instance='fixture', turns=[turn])
        self.assertTrue(paired_threads.received(saved, 't-source'))
        for change in (dict(thread='t-source'), dict(mode='ask-first'), dict(project='project'),
                       dict(instance='other'), dict(turns=[]), dict(turns=[turn, turn]),
                       dict(turns=[dict(turn, state='working')]), dict(turns=[dict(turn, message='Other')])):
            self.assertFalse(paired_threads.received(saved | change, 't-source'))
