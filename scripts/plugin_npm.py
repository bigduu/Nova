"""Verify and pack Nova's signed Bamboo plugin. Never execute a release file."""

import base64
import hashlib
import io
import json
import os
from pathlib import Path
import re
import stat
import subprocess
import sys
import tarfile
import tempfile
import zipfile


NAME = '@bigduu/nova-plugin'
HOME = 'https://github.com/bigduu/Nova'
REGISTRY = f'https://registry.npmjs.org/{NAME}'
TARGETS = {'macos': 'universal-apple-darwin.tar.gz', 'windows': 'x86_64-pc-windows-msvc.zip'}
LINUX_TARGETS = {'linux': 'x86_64-unknown-linux-gnu.tar.gz',
                 'linux-arm64': 'aarch64-unknown-linux-gnu.tar.gz'}
MAX_BINARY = 128 * 1024 * 1024


def download(url):
    return subprocess.check_output([
        'curl', '-q', '--proto', '=https', '--fail', '--silent', '--show-error', '--location',
        '--retry', '2', '--max-time', '90', '--max-filesize', str(MAX_BINARY), url,
    ], timeout=300)


def verify_signature(bundle, signature, key):
    if not re.fullmatch(rb'[a-fA-F0-9]{128}\s*', signature):
        raise ValueError('Invalid Ed25519 sidecar')
    # Use Node's Ed25519 implementation with the DER SPKI prefix for a raw key.
    subprocess.run(['node', '-e', """
        const { createPublicKey, verify } = require('node:crypto')
        const key = createPublicKey({format: 'der', type: 'spki',
          key: Buffer.from('302a300506032b6570032100' + process.argv[1], 'hex')})
        if (!verify(null, require('node:fs').readFileSync(0), key, Buffer.from(process.argv[2], 'hex')))
          process.exit(1)
    """, key, signature.strip().decode('ascii')], input=bundle, check=True, timeout=15)


def tar_files(data, required, limit, executables=()):
    """Read fixed file names into memory. Never extract a path supplied by a tar."""
    files = {}
    with tarfile.open(fileobj=io.BytesIO(data), mode='r|gz') as archive:
        for member in archive:
            if 'plugin.json' in required and member.isdir() and member.name in ('skills', 'skills/nova-grounding'):
                continue
            if (member.name not in required or member.name in files or not member.isfile()
                    or not 0 < member.size <= limit):
                raise ValueError(f'Invalid tar member {member.name!r}')
            if member.name in executables and not member.mode & 0o111:
                raise ValueError('Missing executable bit')
            files[member.name] = archive.extractfile(member).read()
    if set(files) != required:
        raise ValueError('Incomplete archive')
    return files


def binary(data, platform, name):
    required = {name, 'LICENSE'}
    if platform != 'windows':
        return tar_files(data, required, MAX_BINARY, {name})[name]
    with zipfile.ZipFile(io.BytesIO(data)) as archive:
        if len(archive.namelist()) != len(required) or set(archive.namelist()) != required:
            raise ValueError('Invalid Windows archive')
        entry = archive.getinfo(name)
        if not 0 < entry.file_size <= MAX_BINARY or stat.S_IFMT(entry.external_attr >> 16) not in (0, stat.S_IFREG):
            raise ValueError('Invalid Windows executable')
        return archive.read(entry)


def package_version(version, operation):
    if not re.fullmatch(r'(?:0|[1-9][0-9]*)(?:\.(?:0|[1-9][0-9]*)){2}', version):
        raise ValueError('Expected a stable release version without v')
    if operation == 'activate' and version == '0.3.1':
        return '0.3.1-oidc.0'
    if operation not in ('publish', 'verify'):
        raise ValueError('Unsupported operation or activation release')
    return version


def release_assets(version, expected_commit):
    tag = f'v{version}'
    ref = f'refs/tags/{tag}'
    commit = subprocess.check_output(['git', 'rev-parse', ref + '^{commit}'], text=True).strip()
    if expected_commit and expected_commit != commit:
        raise ValueError('Release tag moved')
    subprocess.run(['git', 'merge-base', '--is-ancestor', commit, 'HEAD'], check=True)
    cargo = subprocess.check_output(['git', 'show', f'{commit}:Cargo.toml'], text=True)
    if re.search(r'^version\s*=\s*"([^"]+)"', cargo, re.M)[1] != version:
        raise ValueError('Cargo version mismatch')
    release = json.loads(subprocess.check_output(['gh', 'api', f'repos/bigduu/Nova/releases/tags/{tag}']))
    if release['tag_name'] != tag or release['draft'] or release['prerelease'] or not release['published_at']:
        raise ValueError('Expected a published stable GitHub release')
    print(f'Nova {tag} at {commit}')
    return {asset['name']: asset['digest'] for asset in release['assets']}


def assemble(version, assets, fetch=download):
    base = f'{HOME}/releases/download/v{version}/'

    def asset(name):
        data = fetch(base + name)
        if assets[name] != 'sha256:' + hashlib.sha256(data).hexdigest():
            raise ValueError(f'GitHub digest mismatch for {name}')
        return data

    bundle_name = f'nova-plugin-v{version}.tar.gz'
    bundle, signature = asset(bundle_name), asset(bundle_name + '.sig')
    digest = hashlib.sha256(bundle).hexdigest()
    if asset(bundle_name + '.sha256').decode().split() != [digest, bundle_name]:
        raise ValueError('Bundle checksum mismatch')
    key = Path(__file__).resolve().parents[1] / 'packaging/plugin/signing-key.pub'
    verify_signature(bundle, signature, key.read_text().strip().splitlines()[-1])
    required = {'plugin.json', 'README.md', 'LICENSE', 'skills/nova-grounding/SKILL.md'}
    files = tar_files(bundle, required, 1024 * 1024)
    files.update({'bundle.tar.gz': bundle, 'bundle.tar.gz.sig': signature})
    manifest = json.loads(files['plugin.json'])
    # v1 manifests have one archive per OS. The signed npm receipt also
    # authenticates a native Linux ARM64 binary under its own digest key.
    linux = tuple(map(int, version.split('.'))) >= (0, 3, 6)
    targets = {**TARGETS, 'linux': LINUX_TARGETS['linux']} if linux else TARGETS
    if (manifest['id'] != 'nova' or manifest['version'] != version or
            sorted(manifest['platforms']) != sorted(targets) or set(manifest['artifacts']) != set(targets)):
        raise ValueError('Unexpected signed plugin identity or platforms')
    for platform, suffix in targets.items():
        artifact = manifest['artifacts'][platform]
        filename = f'nova-v{version}-{suffix}'
        if artifact['url'] != base + filename:
            raise ValueError('Unexpected artifact URL')
        data = asset(filename)
        if hashlib.sha256(data).hexdigest() != artifact['sha256']:
            raise ValueError('Signed platform digest mismatch')
        name = 'nova.exe' if platform == 'windows' else 'nova'
        files[f'bin/{platform}/{name}'] = binary(data, platform, name)
    receipt = f'nova-plugin-v{version}.release.json'
    if linux:
        if receipt not in assets or receipt + '.sig' not in assets:
            raise ValueError('Linux packages require signed release metadata')
        arm = asset(f"nova-v{version}-{LINUX_TARGETS['linux-arm64']}")
        files['bin/linux-arm64/nova'] = binary(arm, 'linux-arm64', 'nova')
    if receipt in assets or receipt + '.sig' in assets:
        payload, sig = asset(receipt), asset(receipt + '.sig')
        verify_signature(payload, sig, key.read_text().strip().splitlines()[-1])
        if json.loads(payload) != {
            'id': 'nova', 'schema': 'bamboo-plugin-release/v1', 'version': version,
            'sha256': digest, 'manifest_sha256': hashlib.sha256(files['plugin.json']).hexdigest(),
            'executable_sha256': {path.split('/')[1]: hashlib.sha256(data).hexdigest()
                                  for path, data in files.items() if path.startswith('bin/')},
            'app_sha256': assets[f'nova-v{version}-universal-apple-darwin-development-app.zip'].removeprefix('sha256:'),
        }:
            raise ValueError('Release metadata differs from signed package')
        files['bamboo-release.json'] = payload
        files['bamboo-release.json.sig'] = sig
    print(f'Signed bundle sha256 {digest}')
    return files


def metadata(version, files):
    result = {
        'name': NAME, 'version': version, 'license': 'MIT',
        'description': 'Nova plugin for Bamboo',
        'repository': {'type': 'git', 'url': f'git+{HOME}.git'},
        'homepage': HOME,
    }

    if 'bamboo-release.json' in files:
        result['bambooRelease'] = {
            'payload': files['bamboo-release.json'].decode(),
            'signature': files['bamboo-release.json.sig'].decode().strip(),
        }
    return result


def check_package(data, version, files):
    paths = {f'package/{path}' for path in files}
    executables = {path for path in paths if path.startswith('package/bin/')}
    actual = tar_files(data, paths | {'package/package.json'}, MAX_BINARY, executables)
    manifest = json.loads(actual.pop('package/package.json'))
    expected = metadata(version, files)
    if version == '0.3.1' and manifest != expected:
        # Bamboo published this immutable first version before the repo handoff.
        expected['repository']['url'] = 'git+https://github.com/bigduu/Bamboo-agent.git'
    if manifest != expected or actual != {f'package/{path}': body for path, body in files.items()}:
        raise ValueError('npm package differs from the signed release')


def pack(version, files):
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        (root / 'package.json').write_text(json.dumps(metadata(version, files), indent=2) + '\n')
        for path, data in files.items():
            target = root / path
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(data)
            target.chmod(0o755 if path.startswith('bin/') else 0o644)
        subprocess.run(['npm', 'pack', '--ignore-scripts', '--offline', '--silent'], cwd=root, check=True)
        data = (root / f'bigduu-nova-plugin-{version}.tgz').read_bytes()
    if len(data) > MAX_BINARY:
        raise ValueError('Package exceeds the supported npm download size')
    check_package(data, version, files)
    return data


def published(registry, version, files, fetch=download):
    if registry['name'] != NAME:
        raise ValueError('Unexpected registry package')
    if version not in registry['versions']:
        return False
    dist = registry['versions'][version]['dist']
    data = fetch(f'{REGISTRY}/-/nova-plugin-{version}.tgz')
    integrity = 'sha512-' + base64.b64encode(hashlib.sha512(data).digest()).decode()
    if dist['integrity'] != integrity:
        raise ValueError('npm integrity mismatch')
    check_package(data, version, files)
    print(f'Existing {NAME}@{version} verified, skipping publication')
    return True


def prepare(version, operation, commit=''):
    target = package_version(version, operation)
    files = assemble(version, release_assets(version, commit))
    data = pack(target, files)
    registry = json.loads(download(REGISTRY))
    if operation == 'activate' and not published(registry, version, files):
        raise ValueError('Activation requires the original npm release')
    missing = not published(registry, target, files)
    if missing and operation == 'publish' and 'bamboo-release.json' not in files:
        raise ValueError('New stable packages require signed release metadata')
    digest = hashlib.sha256(data).hexdigest()
    print(f'{NAME}@{target} sha256 {digest}, missing={missing}')
    Path('plugin.tgz').write_bytes(data)
    if 'GITHUB_OUTPUT' in os.environ:
        with open(os.environ['GITHUB_OUTPUT'], 'a') as out:
            print(f'version={target}\nmissing={str(missing).lower()}\nsha256={digest}', file=out)


if __name__ == '__main__':
    prepare(*sys.argv[1:])
