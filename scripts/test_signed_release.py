"""Offline checks for signed release assembly."""

import hashlib
import io
import json
import subprocess
import tarfile
import unittest
from unittest.mock import patch
import zipfile

import signed_release as release


def tar(files):
    data = io.BytesIO()
    with tarfile.open(fileobj=data, mode='w:gz') as archive:
        for name, content in files.items():
            info = tarfile.TarInfo(name)
            info.size = len(content)
            info.mode = 0o755
            archive.addfile(info, io.BytesIO(content))
    return data.getvalue()


def digest(data):
    return hashlib.sha256(data).hexdigest()


def fixture(version):
    assets = {}
    targets = {**release.TARGETS, **release.ARM_TARGETS}
    manifest = {'id': 'nova', 'version': version,
                'platforms': list(release.TARGETS), 'artifacts': {}}
    for platform, suffix in targets.items():
        name = f'nova-v{version}-{suffix}'
        if platform.startswith('windows'):
            windows = io.BytesIO()
            with zipfile.ZipFile(windows, 'w') as archive:
                archive.writestr('nova.exe', platform.encode())
                archive.writestr('LICENSE', b'MIT')
            data = windows.getvalue()
        else:
            data = tar({'nova': platform.encode(), 'LICENSE': b'MIT'})
        assets[name] = data
        if platform in release.TARGETS:
            manifest['artifacts'][platform] = {
                'url': f'{release.HOME}/releases/download/v{version}/{name}', 'sha256': digest(data)}
    base = f'nova-plugin-v{version}'
    bundle = base + '.tar.gz'
    receipt = base + '.release.json'
    raw = json.dumps(manifest).encode()
    assets[bundle] = tar({'plugin.json': raw, 'skills/nova-grounding/SKILL.md': b'skill',
                          'README.md': b'readme', 'LICENSE': b'MIT'})
    checksum = digest(assets[bundle])
    assets[bundle + '.sha256'] = f'{checksum}  {bundle}'.encode()
    assets[bundle + '.sig'] = b'f' * 128
    assets[f'nova-v{version}-universal-apple-darwin-development-app.zip'] = b'app'
    assets[receipt] = json.dumps({
        'id': 'nova', 'version': version, 'schema': 'bamboo-plugin-release/v1',
        'sha256': checksum, 'manifest_sha256': digest(raw),
        'executable_sha256': {p: digest(p.encode()) for p in targets},
        'app_sha256': digest(b'app'),
    }).encode()
    assets[receipt + '.sig'] = b'a' * 128
    return assets


def build(version, assets):
    digests = {k: 'sha256:' + digest(v) for k, v in assets.items()}
    return release.assemble(version, digests, lambda url: assets[url.split('/')[-1]])


class Tests(unittest.TestCase):
    def setUp(self):
        self.version = '0.3.8'
        self.assets = fixture(self.version)

    def test_tag_must_match(self):
        with patch.object(subprocess, 'check_output', return_value='a' * 40):
            with self.assertRaisesRegex(ValueError, 'tag moved'):
                release.release_assets(self.version, 'b' * 40)

    def test_invalid_signature(self):
        with self.assertRaises(subprocess.CalledProcessError):
            build(self.version, self.assets)

    @patch.object(release, 'verify_signature')
    def test_authenticate_both_payloads(self, verify):
        files = build(self.version, self.assets)
        self.assertEqual([c.args[:2] for c in verify.call_args_list], [
            (files[key], files[key + '.sig']) for key in ('bundle.tar.gz', 'bamboo-release.json')])
        for platform in {**release.TARGETS, **release.ARM_TARGETS}:
            suffix = '.exe' if platform.startswith('windows') else ''
            self.assertEqual(files[f'bin/{platform}/nova{suffix}'], platform.encode())
        del self.assets['nova-plugin-v0.3.8.release.json.sig']
        with self.assertRaisesRegex(ValueError, 'requires signed'):
            build(self.version, self.assets)

    @patch.object(release, 'verify_signature')
    def test_signed_digests(self, _):
        for platform, suffix in release.ARM_TARGETS.items():
            assets = dict(self.assets)
            assets[f'nova-v0.3.8-{suffix}'] = assets['nova-v0.3.8-' + release.TARGETS[platform.split('-')[0]]]
            with self.assertRaisesRegex(ValueError, 'Release metadata'):
                build(self.version, assets)
        self.assets['nova-v0.3.8-universal-apple-darwin-development-app.zip'] = b'fake'
        with self.assertRaisesRegex(ValueError, 'Release metadata'):
            build(self.version, self.assets)
        self.assets['nova-v0.3.8-' + release.TARGETS['windows']] = b'replaced'
        with self.assertRaisesRegex(ValueError, 'Signed platform digest'):
            build(self.version, self.assets)
        self.assets['nova-plugin-v0.3.8.tar.gz'] += b'changed'
        with self.assertRaisesRegex(ValueError, 'Bundle checksum'):
            build(self.version, self.assets)


if __name__ == '__main__':
    unittest.main()
