"""Exercise the Base snapshot helper and boot the selected system in this guest."""
import json
import shlex
import uuid


def rollback(session):
    person, home = session.person()
    name = 'lab-' + uuid.uuid4().hex[:12]
    helper = '/usr/local/bin/crowbar-snapshots'
    marker = f'/var/lib/{name}'
    files = f'{home}/{name}'
    as_person = f'chpst -u {person}:{person} '
    list_cmd = as_person + '/usr/local/bin/crowbar snapshots list --json'

    def wait_root_helper():
        session.wait('the root helper socket is ready',
                     lambda: session.guest.ssh('test -S /run/crowbar-root-helper/socket', check=False).returncode == 0,
                     timeout=30)

    wait_root_helper()

    def confirmed(verb, answer):
        # A real controlling terminal, as in Studio Settings' Foot window.
        return f"printf '%s\\n' {shlex.quote(answer)} | script -qec '{helper} {verb} {name}' /dev/null"

    # Overlay /home only in this private test mount namespace.
    hidden_home = f"mount -t tmpfs tmpfs /home && {helper} list"
    refused = session.guest.ssh("unshare --mount --propagation private sh -ec " + shlex.quote(hidden_home), check=False)
    session.check('the helper refuses an unexpected home mount',
                  refused.returncode != 0 and 'Cannot verify the permanent home' in refused.stderr)
    session.run(f"echo captured > {marker}")
    session.run(as_person + 'sh -ec ' + shlex.quote(
        f'mkdir {files}; echo before > {files}/edited; touch {files}/removed'))
    session.check('declining snapshot creation leaves the inventory unchanged',
                  session.guest.ssh(confirmed('create', ''), check=False).returncode == 3
                  and name not in [s['label'] for s in json.loads(session.run(list_cmd))['snapshots']])
    session.run(confirmed('create', 'yes'))
    entries = json.loads(session.run(list_cmd))['snapshots']
    session.check('the person lists the named read-only snapshot with its creation time',
                  any(s['label'] == name and s['created'] for s in entries))
    session.run(f'echo later > {marker}')
    session.run(as_person + 'sh -ec ' + shlex.quote(
        f'echo personal > {files}/edited; rm {files}/removed; echo new > {files}/added'))
    session.check('declining rollback leaves the boot selection unchanged',
                  session.guest.ssh(confirmed('rollback', ''), check=False).returncode == 3
                  and json.loads(session.run(list_cmd))['pending'] is None)
    session.run(confirmed('rollback', 'yes'))
    session.check('rollback is staged and the running system keeps its changes',
                  json.loads(session.run(list_cmd))['pending'] == name
                  and session.run(f'cat {marker}').strip() == 'later')
    boot = session.run('cat /proc/sys/kernel/random/boot_id').strip()
    session.run("nohup sh -c 'sleep 1; /usr/bin/reboot' >/dev/null 2>&1 &")
    session.wait('the selected system boots',
                 lambda: (r := session.guest.ssh('cat /proc/sys/kernel/random/boot_id', check=False,
                                                  timeout=6)).returncode == 0 and r.stdout.strip() != boot,
                 timeout=180)
    wait_root_helper()
    session.check('the system file is restored from the snapshot',
                  session.run(f'cat {marker}').strip() == 'captured')
    session.check('home edits, additions and deletions survive rollback',
                  session.guest.ssh(as_person + 'sh -ec ' + shlex.quote(
                      f'test "$(cat {files}/edited)" = personal && test "$(cat {files}/added)" = new '
                      f'&& test ! -e {files}/removed'), check=False).returncode == 0)
    listed = json.loads(session.run(list_cmd))
    session.check('the restored root sees the original inventory and completed boot selection',
                  listed['pending'] is None and any(s['label'] == name for s in listed['snapshots']))
