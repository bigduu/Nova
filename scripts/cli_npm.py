"""Prepare the unified Nova npm package from an immutable release without running its code."""

import base64
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

from signed_release import MAX_BINARY, assemble, download, release_assets, tar_files

NAME = '@bigduu/nova'
REGISTRY = f'https://registry.npmjs.org/{NAME}'
FILES = ('package.json', 'README.md', 'LICENSE', 'bin/nova.js')
STABLE = re.compile(r'(?:0|[1-9][0-9]*)(?:\.(?:0|[1-9][0-9]*)){2}')


def release_files(version, commit):
    if not STABLE.fullmatch(version) or not re.fullmatch('[0-9a-f]{40}', commit):
        raise ValueError('Expected a stable version and full release commit')
    assets = release_assets(version, commit)
    files = {f'package/{name}': subprocess.check_output(
        ['git', 'show', f'{commit}:npm/{name}']) for name in FILES}
    meta = json.loads(files['package/package.json'])
    if (meta['name'] != NAME or meta['version'] != version
            or meta['repository']['url'] != 'git+https://github.com/bigduu/Nova.git'
            or meta['bin'] != {'nova': 'bin/nova.js'}
            or set(meta.get('scripts', {})) - {'test'}
            or any(key in meta for key in ('dependencies', 'optionalDependencies', 'peerDependencies'))
            or meta['publishConfig'] != {'access': 'public'}):
        raise ValueError('Unexpected Nova package identity or install contract')
    signed = assemble(version, assets)
    # The npm README describes both entry points. The original plugin README
    # remains intact in the signed inner bundle used by Bamboo.
    for path, data in signed.items():
        if path not in ('README.md', 'LICENSE'):
            files['package/' + path] = data
    if set(meta['files']) != {path.removeprefix('package/') for path in files} - {'package.json'}:
        raise ValueError('Unexpected npm file list')
    meta.pop('scripts', None)
    meta['bambooRelease'] = {
        'payload': signed['bamboo-release.json'].decode(),
        'signature': signed['bamboo-release.json.sig'].decode().strip(),
    }
    files['package/package.json'] = (json.dumps(meta, indent=2) + '\n').encode()
    return files


def check_package(data, files):
    if len(data) > MAX_BINARY or sum(map(len, files.values())) > 512 * 1024 * 1024:
        raise ValueError('Nova exceeds Bamboo npm archive limits')
    executables = {name for name in files if name.startswith('package/bin/')}
    actual = tar_files(data, set(files), MAX_BINARY, executables)
    for path, expected in files.items():
        if path == 'package/package.json':
            if json.loads(actual[path]) == json.loads(expected):
                continue
        if actual[path] != expected:
            raise ValueError(f'CLI archive differs from the release in {path}')


def pack(files):
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        for path, data in files.items():
            dest = root / path
            dest.parent.mkdir(parents=True, exist_ok=True)
            dest.write_bytes(data)
            if path.startswith('package/bin/'):
                dest.chmod(0o755)
        subprocess.run(['npm', 'pack', '--offline', '--ignore-scripts', '--silent', '--pack-destination', tmp],
                       cwd=root / 'package', check=True, timeout=180)
        archive, = root.glob('*.tgz')
        data = archive.read_bytes()
    check_package(data, files)
    return data


def registry():
    with tempfile.TemporaryDirectory() as tmp:
        out = Path(tmp) / 'packument'
        status = subprocess.check_output([
            'curl', '-q', '-sS', '--proto', '=https', '--max-time', '30', '--retry', '2',
            '-o', str(out), '-w', '%{http_code}', REGISTRY], text=True)
        if status == '404':
            return None
        if status != '200':
            raise ValueError(f'Unexpected registry status {status}')
        return json.loads(out.read_bytes())


def published(info, version, files, fetch=download):
    if info is None:
        return False
    if info['name'] != NAME:
        raise ValueError('Unexpected registry package')
    if version not in info['versions']:
        return False
    dist = info['versions'][version]['dist']
    url = f'{REGISTRY}/-/nova-{version}.tgz'
    if dist['tarball'] != url:
        raise ValueError('Unexpected CLI tarball URL')
    data = fetch(url)
    if dist['integrity'] != 'sha512-' + base64.b64encode(hashlib.sha512(data).digest()).decode():
        raise ValueError('CLI integrity mismatch')
    check_package(data, files)
    return True


def prepare(version, operation, commit):
    if operation not in ('verify', 'publish'):
        raise ValueError('Unsupported CLI operation')
    files = release_files(version, commit)
    data = pack(files)
    info = registry()
    if info is None and operation == 'publish':
        raise ValueError('Create @bigduu/nova and configure its npm trusted publisher first')
    missing = not published(info, version, files)
    if operation == 'publish' and not missing:
        latest = info.get('dist-tags', {}).get('latest', '')
        if (not STABLE.fullmatch(latest) or latest not in info['versions']
                or tuple(map(int, latest.split('.'))) < tuple(map(int, version.split('.')))):
            raise ValueError(f'{NAME}@{version} exists but latest={latest!r} is missing or stale. '
                             'Check registry propagation and dist-tags before retrying.')
    digest = hashlib.sha256(data).hexdigest()
    Path('cli.tgz').write_bytes(data)
    print(f'{NAME}@{version} sha256 {digest}, missing={missing}')
    if 'GITHUB_OUTPUT' in os.environ:
        with open(os.environ['GITHUB_OUTPUT'], 'a') as out:
            print(f'version={version}\nmissing={str(missing).lower()}\nsha256={digest}', file=out)


if __name__ == '__main__':
    prepare(*sys.argv[1:])
