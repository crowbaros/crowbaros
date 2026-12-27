import json

START = 'Open a draft and find the source files in separate threads.'
DRAFT = 'Open Editor for the draft.'
SOURCES = 'Open Files for the sources.'
READY = 'Editor and Files are ready. You can visit either workspace or bring a window here.'


def respond(root, owner, sid, text, rpc):
    rpc('initialize', {})
    tools = {t['name'] for t in rpc('tools/list', {})['tools']}

    def call(name, **arguments):
        if name not in tools:
            raise AssertionError(f'Missing {name}')
        answer = rpc('tools/call', {'name': name, 'arguments': arguments,
                                    '_meta': {'sessionId': sid, 'threadId': sid}})
        if answer.get('isError'):
            raise AssertionError(f'{name} failed')
        return json.loads(answer['content'][0]['text'])

    if text == START:
        target = dict(instance='fixture', model='fixture', effort='high', access='parent')
        receipt = call('delegate', key='chapter', purpose='Prepare the chapter', report='group',
                       assignments=[dict(target, purpose='Draft', brief=DRAFT),
                                    dict(target, purpose='Sources', brief=SOURCES)])
        if (receipt['thread'] != owner or len(receipt['tasks']) != 2
                or not all(t.get('child') for t in receipt['tasks'])):
            raise AssertionError('Expected two attached children')
        (root / 'chapter-tasks').write_text(json.dumps(receipt['tasks']))
        return 'I asked one thread to open Editor and the other to open Files.'
    if text in (DRAFT, SOURCES):
        app = 'Editor' if text == DRAFT else 'Files'
        if not call('apps_start', id='com.crowbaros.' + app + '.desktop')['started']:
            raise AssertionError(f'{app} did not start')
        return app + ' is open.'
    if text.startswith('Results for turn '):
        return READY
    return 'I have the outline. I’ll keep the notes and the draft separate.'
