import json
from pathlib import Path
import shutil
import subprocess
import sys


def installed_versions(query, root):
    rows = subprocess.check_output([query, '-r', root.resolve(), '-l'], text=True).splitlines()
    versions = {row.split()[1] for row in rows if row.startswith('ii ')}
    if not versions:
        raise SystemExit(f'No installed packages found in {root}')
    return versions


def prepare(lab, cache, staging):
    config = json.loads(Path('base/config.json').read_text())
    query = cache / f'xbps-static-{config["xbps_static_sha256"]}/usr/bin/xbps-query.static'
    root_only = installed_versions(query, lab / 'rootfs') - installed_versions(query, lab / 'buildroot')
    downloads = []
    for archive in (cache / 'packages').glob('*.xbps'):
        version = archive.name.rsplit('.', 2)[0]
        if version in root_only:
            downloads.append(archive)
            signature = archive.with_suffix('.xbps.sig2')
            if signature.exists():
                downloads.append(signature)
    for tool in ('rust', 'opencode', 'xbps_static', 'void_apps'):
        name = config[tool + '_url'].rsplit('/', 1)[1]
        archive = cache / f'{config[tool + "_sha256"]}-{name}'
        if archive.is_file():
            downloads.append(archive)
    size = sum(path.stat().st_size for path in downloads)
    for path in downloads:
        shutil.move(path, staging)
    print(f'Set aside {len(downloads)} files ({size} bytes) already installed in the root or tools.')


if __name__ == '__main__':
    prepare(*map(Path, sys.argv[1:]))
