"""Offline tests for the Nova plugin's separate npm publisher."""

import base64
import hashlib
import io
import json
import os
from pathlib import Path
import subprocess
import tarfile
import tempfile
import unittest
from unittest.mock import patch
import zipfile

import yaml

import plugin_npm as plugin


def tar(files):
    data = io.BytesIO()
    with tarfile.open(fileobj=data, mode='w:gz') as archive:
        for name, content in files.items():
            info = tarfile.TarInfo(name)
            info.size = len(content)
            info.mode = 0o755
            archive.addfile(info, io.BytesIO(content))
    return data.getvalue()


def fixture():
    windows = io.BytesIO()
    with zipfile.ZipFile(windows, 'w') as archive:
        archive.writestr('nova.exe', b'windows')
        archive.writestr('LICENSE', b'MIT')
    mac = tar({'nova': b'macos', 'LICENSE': b'MIT'})
    assets = {}
    manifest = {'id': 'nova', 'version': '0.3.1', 'platforms': list(plugin.TARGETS), 'artifacts': {}}
    for platform, suffix in plugin.TARGETS.items():
        filename = f'nova-v0.3.1-{suffix}'
        data = mac if platform == 'macos' else windows.getvalue()
        assets[filename] = data
        manifest['artifacts'][platform] = {
            'url': f'{plugin.HOME}/releases/download/v0.3.1/{filename}',
            'sha256': hashlib.sha256(data).hexdigest(),
        }
    name = 'nova-plugin-v0.3.1.tar.gz'
    bundle = tar({'plugin.json': json.dumps(manifest).encode(), 'skills/nova-grounding/SKILL.md': b'skill',
                  'README.md': b'readme', 'LICENSE': b'MIT'})
    assets[name] = bundle
    assets[name + '.sha256'] = f'{hashlib.sha256(bundle).hexdigest()}  {name}'.encode()
    assets[name + '.sig'] = b'f' * 128
    return assets


def assemble(assets):
    digests = {k: 'sha256:' + hashlib.sha256(v).hexdigest() for k, v in assets.items()}
    return plugin.assemble('0.3.1', digests, lambda url: assets[url.split('/')[-1]])


class Tests(unittest.TestCase):
    def test_new_stable_upload_requires_signed_metadata(self):
        with patch.object(plugin, 'release_assets'), patch.object(plugin, 'assemble', return_value={}), \
                patch.object(plugin, 'pack', return_value=b'package'), \
                patch.object(plugin, 'download', return_value=json.dumps({'name': plugin.NAME, 'versions': {}})):
            with self.assertRaisesRegex(ValueError, 'signed release metadata'):
                plugin.prepare('2.7.10', 'publish')

    def test_invalid_inputs(self):
        for version in ['v0.3.1', '0.3.1-beta', '../1.2.3', '0.3.1\nx', '00.3.1']:
            with self.assertRaises(ValueError):
                plugin.package_version(version, 'publish')
        with self.assertRaises(ValueError):
            plugin.package_version('0.3.2', 'activate')
        with self.assertRaisesRegex(ValueError, 'tag moved'):
            with patch.object(subprocess, 'check_output', return_value='a' * 40):
                plugin.release_assets('0.3.1', 'b' * 40)

    def test_signature_and_digest_guards(self):
        assets = fixture()
        with self.assertRaises(subprocess.CalledProcessError):
            assemble(assets)
        with patch.object(plugin, 'verify_signature'):
            assets['nova-v0.3.1-' + plugin.TARGETS['windows']] = b'replaced'
            with self.assertRaisesRegex(ValueError, 'Signed platform digest'):
                assemble(assets)
            assets['nova-plugin-v0.3.1.tar.gz'] += b'changed'
            with self.assertRaisesRegex(ValueError, 'Bundle checksum'):
                assemble(assets)

    def test_signed_release_metadata_is_bound_to_executables_and_app(self):
        assets = fixture()
        name = 'nova-plugin-v0.3.1.release.json'
        assets['nova-v0.3.1-universal-apple-darwin-development-app.zip'] = b'app'
        digest = lambda data: hashlib.sha256(data).hexdigest()
        with patch.object(plugin, 'verify_signature'):
            files = assemble(assets)
            payload = {
                'id': 'nova', 'version': '0.3.1', 'schema': 'bamboo-plugin-release/v1',
                'sha256': digest(files['bundle.tar.gz']), 'manifest_sha256': digest(files['plugin.json']),
                'executable_sha256': {'macos': digest(b'macos'), 'windows': digest(b'windows')},
                'app_sha256': digest(b'app'),
            }
            assets[name] = json.dumps(payload).encode()
            assets[name + '.sig'] = b'a' * 128
            proof = plugin.metadata('0.3.1', assemble(assets))['bambooRelease']
            self.assertEqual(json.loads(proof['payload']), payload)
            self.assertEqual(proof['signature'], 'a' * 128)
            payload['executable_sha256']['windows'] = '0' * 64
            assets[name] = json.dumps(payload).encode()
            with self.assertRaisesRegex(ValueError, 'Release metadata'):
                assemble(assets)

    def test_linux_architectures_are_bound_separately(self):
        version = '0.3.6'
        assets = {}
        digest = lambda data: hashlib.sha256(data).hexdigest()
        targets = {**plugin.TARGETS, **plugin.LINUX_TARGETS}
        manifest = {'id': 'nova', 'version': version,
                    'platforms': ['macos', 'windows', 'linux'], 'artifacts': {}}
        for platform, suffix in targets.items():
            name = f'nova-v{version}-{suffix}'
            data = (fixture()['nova-v0.3.1-' + suffix] if platform in plugin.TARGETS
                    else tar({'nova': platform.encode(), 'LICENSE': b'MIT'}))
            assets[name] = data
            if platform != 'linux-arm64':
                manifest['artifacts'][platform] = {
                    'url': f'{plugin.HOME}/releases/download/v{version}/{name}', 'sha256': digest(data)}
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
        def build():
            digests = {k: 'sha256:' + digest(v) for k, v in assets.items()}
            return plugin.assemble(version, digests, lambda url: assets[url.split('/')[-1]])
        with patch.object(plugin, 'verify_signature'):
            with self.assertRaisesRegex(ValueError, 'require signed'):
                build()
            assets[receipt] = json.dumps({
                'id': 'nova', 'version': version, 'schema': 'bamboo-plugin-release/v1',
                'sha256': checksum, 'manifest_sha256': digest(raw),
                'executable_sha256': {p: digest(p.encode()) for p in targets},
                'app_sha256': digest(b'app'),
            }).encode()
            assets[receipt + '.sig'] = b'a' * 128
            files = build()
            for platform in plugin.LINUX_TARGETS:
                self.assertEqual(files[f'bin/{platform}/nova'], platform.encode())
            plugin.pack(version, files)
            assets[f"nova-v{version}-{targets['linux-arm64']}"] = assets[f"nova-v{version}-{targets['linux']}"]
            with self.assertRaisesRegex(ValueError, 'Release metadata'):
                build()

    def test_package_and_retries(self):
        with patch.object(plugin, 'verify_signature'):
            files = assemble(fixture())
        self.assertEqual(files['bin/macos/nova'], b'macos')
        self.assertEqual(files['bin/windows/nova.exe'], b'windows')
        version = plugin.package_version('0.3.1', 'activate')
        self.assertEqual(version, '0.3.1-oidc.0')
        data = plugin.pack(version, files)
        registry = {'name': plugin.NAME, 'versions': {}}
        self.assertFalse(plugin.published(registry, version, files))
        sri = 'sha512-' + base64.b64encode(hashlib.sha512(data).digest()).decode()
        registry['versions'][version] = {'dist': {'integrity': sri}}
        self.assertTrue(plugin.published(registry, version, files, lambda _: data))
        with self.assertRaisesRegex(ValueError, 'integrity'):
            plugin.published(registry, version, files, lambda _: data + b'x')
        with self.assertRaisesRegex(ValueError, 'differs'):
            plugin.check_package(data, version, {**files, 'bin/windows/nova.exe': b'changed'})
        with self.assertRaisesRegex(ValueError, 'Invalid tar member'):
            plugin.check_package(tar({'package/../unexpected': b'bad'}), version, files)

    def test_workflow_boundaries(self):
        root = Path(__file__).resolve().parents[1] / '.github/workflows'
        dispatch = yaml.safe_load((root / 'release.yml').read_text())['jobs']['dispatch-plugin-npm']
        self.assertEqual(dispatch['needs'], ['release-meta', 'plugin-manifest'])
        self.assertIn("needs.plugin-manifest.outputs.signed == 'true'", dispatch['if'])
        self.assertIn('--ref master', dispatch['steps'][0]['run'])
        source = (root / 'publish-plugin-npm.yml').read_text()
        jobs = yaml.safe_load(source)['jobs']
        self.assertNotIn('NPM_TOKEN', source)
        self.assertNotIn('NODE_AUTH_TOKEN', source)
        self.assertIn("github.ref == 'refs/heads/master'", jobs['verify']['if'])
        self.assertEqual(jobs['verify']['permissions'], {'contents': 'read'})
        publish = jobs['publish']
        self.assertEqual(publish['permissions'], {'id-token': 'write'})
        self.assertEqual(publish['environment'], 'npm-plugin')
        self.assertIn("needs.verify.outputs.missing == 'true'", publish['if'])
        script = publish['steps'][-1]['run']
        # Exercise the actual release gates with local stubs and a fake tarball.
        mock = r'''
            npm() {
                if [[ "$1" == publish ]]; then
                    echo "$*" >> invocation
                elif [[ "$3" == dist-tags.latest ]]; then
                    echo 0.3.9
                elif (( SECONDS < TAG_AT )); then
                    echo '{"latest":"0.3.9"}'
                else
                    echo "$TAGS"
                fi
            }
            curl() {
                (( SECONDS >= TARBALL_AT )) || return 22
                echo download >> downloads
                if [[ "$BAD_SHA" == yes ]]; then
                    echo tampered > published.tgz
                else
                    cp plugin.tgz published.tgz
                fi
            }
            sleep() { SECONDS=$((SECONDS + $1)); }
        '''
        with tempfile.TemporaryDirectory() as tmp:
            Path(tmp, 'plugin.tgz').write_bytes(b'test')
            invocation = Path(tmp, 'invocation')

            downloads = Path(tmp, 'downloads')

            def run(operation, version, latest, tarball_at=0, tag_at=0, bad_sha='no'):
                invocation.unlink(missing_ok=True)
                downloads.unlink(missing_ok=True)
                env = dict(PATH=os.environ["PATH"], OPERATION=operation, VERSION=version, NPM_CONFIG_REGISTRY='offline',
                           TARBALL_AT=str(tarball_at), TAG_AT=str(tag_at), BAD_SHA=bad_sha,
                           EXPECTED=hashlib.sha256(b'test').hexdigest(),
                           TAGS=json.dumps({'latest': latest, 'oidc-check': '0.3.1-oidc.0'}))
                return subprocess.run(['bash', '-c', mock + script], cwd=tmp, env=env,
                                      capture_output=True, timeout=5).returncode

            for old in ['0.3.8', '0.3.9', '0.4.0-beta']:
                self.assertNotEqual(run('publish', old, old), 0)
                self.assertFalse(invocation.exists())
            # Simulate six minutes of CDN 404s followed by two minutes of stale tags.
            self.assertEqual(run('publish', '0.3.10', '0.3.10', tarball_at=360, tag_at=480), 0)
            self.assertEqual(len(invocation.read_text().splitlines()), 1)
            self.assertEqual(downloads.read_text().splitlines(), ['download'])
            self.assertIn('--provenance --tag latest', invocation.read_text())
            self.assertEqual(run('activate', '0.3.1-oidc.0', '0.3.9'), 0)
            self.assertIn('--provenance --tag oidc-check', invocation.read_text())
            self.assertNotEqual(run('activate', '0.3.1-oidc.0', '0.3.1-oidc.0'), 0)
            for case in [dict(tarball_at=600), dict(tarball_at=360, tag_at=600), dict(bad_sha='yes')]:
                self.assertNotEqual(run('publish', '0.3.10', '0.3.10', **case), 0)
                self.assertEqual(len(invocation.read_text().splitlines()), 1)


if __name__ == '__main__':
    unittest.main()
