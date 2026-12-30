import json
from pathlib import Path

START = 'Try three endings for the guide and show each in Editor.'
READY = 'All three endings are ready. The original guide is unchanged.'
ORIGINAL = 'The ferry leaves at noon.\nBring a coat.\n'
TICKETS = 'Buy tickets at the pier.'
ENDINGS = {
    'Quiet': 'In the harbor, only the gulls are awake.',
    'Inviting': 'Meet us by the blue boat.',
    'Practical': TICKETS,
}
REVISE = 'Mention the tide'
REVISED = 'At low tide, only the gulls are awake.'
EDITOR = 'com.crowbaros.Editor'


def respond(root, owner, sid, text, rpc):
    rpc('initialize', {})
    tools = {t['name'] for t in rpc('tools/list', {})['tools']}

    def call(name, **arguments):
        if name not in tools:
            raise AssertionError(f'Missing {name}')
        result = rpc('tools/call', dict(name=name, arguments=arguments,
                                        _meta=dict(sessionId=sid, threadId=sid)))
        if result.get('isError'):
            raise AssertionError(f'{name} failed')
        return json.loads(result['content'][0]['text'])

    if text == START:
        assignments = [dict(instance='fixture', model='fixture', effort='high', access='parent',
                            purpose=label, brief=ending,
                            files=['chapter.txt', 'tickets.txt'] if ending == TICKETS else ['chapter.txt'])
                       for label, ending in ENDINGS.items()]
        receipt = call('delegate', key='endings', purpose='Try three endings', report='group',
                       alternatives=True, assignments=assignments)
        if receipt['thread'] != owner or len({t['child'] for t in receipt['tasks']}) != 3:
            raise AssertionError('Expected three attached children')
        (root / 'endings').write_text(json.dumps(receipt))
        return 'I asked three threads to try an ending each.'
    if text in ENDINGS.values() or text == REVISE:
        folder = Path((root / f'{sid}.cwd').read_text())
        page = folder / 'chapter.txt'
        expected = ORIGINAL + (ENDINGS['Quiet'] + '\n' if text == REVISE else '')
        if folder.parent.name != 'copies' or not folder.name.startswith('c-') or page.read_text() != expected:
            raise AssertionError('This is not the expected draft in its own copy')
        ending = REVISED if text == REVISE else text
        page.write_text(ORIGINAL + ending + '\n')
        if ending == TICKETS:
            (folder / 'tickets.txt').write_text(TICKETS + '\n')
        if text != REVISE and not call('apps_start', id=EDITOR + '.desktop', files=[str(page)])['started']:
            raise AssertionError('Editor did not open the draft')
        return ending
    if text.startswith('Results for turn '):
        return READY
    return 'The guide ends with a reminder to bring a coat.'
