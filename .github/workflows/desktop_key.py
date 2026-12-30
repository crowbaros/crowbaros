import hashlib
import json
import subprocess
import sys


def desktop_key(revision):
    config = json.loads(subprocess.check_output(['git', 'show', f'{revision}:base/config.json']))
    keys = ('rust_sha256', 'build_packages', 'void_repository', 'xbps_static_sha256')
    inputs = {key: config[key] for key in keys}
    digest = hashlib.sha256(json.dumps(inputs, sort_keys=True).encode())
    libraries = subprocess.check_output([
        'git', 'ls-tree', '-d', '-z', '--name-only', revision, '--', 'libs/',
    ], text=True).split('\0')
    digest.update(subprocess.check_output([
        'git', 'ls-tree', '-z', revision, '--', '.cargo/config.toml', 'Cargo.lock', 'compositor/Cargo.lock',
        'base/host/build.sh', 'base/host/fontconfig.sh', '.github/workflows/cache/zstdmt',
        'third_party/gpui/packaging', 'third_party/gpui/patches', 'compositor/protocols/crowbar-app-tree-v1.xml',
        *(f'{library}/src' for library in libraries if library),
    ]))
    return digest.hexdigest()


if __name__ == '__main__':
    print(desktop_key(sys.argv[1]))
