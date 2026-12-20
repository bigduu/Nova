"""Offline release and OIDC boundaries for the unified Nova package."""

import base64
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import yaml
import cli_npm as cli
from test_signed_release import build, fixture

ROOT = Path(__file__).resolve().parents[1]
WORKFLOWS = ROOT / '.github/workflows'


class CliTests(unittest.TestCase):
    def setUp(self):
        self.source = {f'package/{f}': (ROOT / 'npm' / f).read_bytes() for f in cli.FILES}
        self.version = json.loads(self.source['package/package.json'])['version']
        with patch('signed_release.verify_signature'):
            self.signed = build(self.version, fixture(self.version))
        self.files = self.make_files(self.version)

    def make_files(self, version):
        with patch.object(cli, 'release_assets', return_value={}), \
                patch.object(cli, 'assemble', return_value=self.signed), \
                patch.object(cli.subprocess, 'check_output', side_effect=lambda args:
                             self.source['package/' + args[-1].split(':npm/')[1]]):
            return cli.release_files(version, 'a' * 40)

    def test_bamboo_and_cli_share_one_archive(self):
        meta = json.loads(self.files['package/package.json'])
        self.assertEqual(meta['name'], '@bigduu/nova')
        self.assertNotIn('scripts', meta)
        self.assertEqual(meta['bin'], {'nova': 'bin/nova.js'})
        self.assertEqual(meta['bambooRelease']['payload'].encode(), self.signed['bamboo-release.json'])
        self.assertEqual(meta['bambooRelease']['signature'].encode(), self.signed['bamboo-release.json.sig'])
        self.assertEqual(self.files['package/README.md'], self.source['package/README.md'])
        for path, data in self.signed.items():
            if path not in ('LICENSE', 'README.md'):
                self.assertEqual(self.files['package/' + path], data)
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / 'nova.tgz').write_bytes(cli.pack(self.files))
            subprocess.run(['npm', 'install', '--offline', '--ignore-scripts', '--no-audit', '--no-fund',
                            './nova.tgz'], cwd=root, check=True, timeout=30)
            self.assertTrue(os.access(root / 'node_modules/.bin/nova', os.X_OK))
            self.assertTrue(os.access(root / 'node_modules/@bigduu/nova/bin/linux/nova', os.X_OK))


    def test_existing_version_must_match(self):
        data = cli.pack(self.files)
        dist = {'tarball': f'{cli.REGISTRY}/-/nova-{self.version}.tgz',
                'integrity': 'sha512-' + base64.b64encode(hashlib.sha512(data).digest()).decode()}
        info = {'name': cli.NAME, 'versions': {self.version: {'dist': dist}}}
        self.assertFalse(cli.published(None, self.version, self.files))
        self.assertTrue(cli.published(info, self.version, self.files, lambda url: data))
        with self.assertRaisesRegex(ValueError, 'integrity'):
            cli.published(info, self.version, self.files, lambda url: data + b'!')
        with self.assertRaisesRegex(ValueError, 'bin/nova.js'):
            cli.published(info, self.version, {**self.files, 'package/bin/nova.js': b'changed'}, lambda url: data)
        dist['tarball'] = 'https://example.invalid/override'
        with self.assertRaisesRegex(ValueError, 'URL'):
            cli.published(info, self.version, self.files, self.fail)

    def test_tag_and_assets(self):
        for version, commit in [('0.3.6-beta', 'a' * 40), ('1.1.1', 'master'), ('01.0.0', 'a' * 40)]:
            with self.assertRaises(ValueError):
                cli.release_files(version, commit)
        with self.assertRaisesRegex(ValueError, 'identity'):
            self.make_files('999.999.999')
        meta = json.loads(self.source['package/package.json'])
        meta['scripts'] = {'postinstall': 'node install.js'}
        self.source['package/package.json'] = json.dumps(meta).encode()
        with self.assertRaisesRegex(ValueError, 'install contract'):
            self.make_files(self.version)

    def test_no_implicit_bootstrap(self):
        with patch.object(cli, 'release_files', return_value=self.files), \
                patch.object(cli, 'registry', return_value=None), \
                patch.object(cli, 'pack', return_value=b'tarball'):
            with self.assertRaisesRegex(ValueError, 'trusted publisher'):
                cli.prepare(self.version, 'publish', 'a' * 40)

    def test_retry_checks_latest_without_republishing(self):
        info = {'versions': {'0.3.6': {}, '0.3.10': {}}, 'dist-tags': {}}
        with patch.object(cli, 'release_files', return_value=self.files), \
                patch.object(cli, 'registry', return_value=info), \
                patch.object(cli, 'pack', return_value=b'tarball'), \
                patch.object(cli, 'published', return_value=True), \
                patch.object(Path, 'write_bytes'), patch.dict(os.environ, {}, clear=True):
            for latest in ['', '0.3.5', 'invalid', '0.3.11']:
                info['dist-tags']['latest'] = latest
                with self.assertRaisesRegex(ValueError, 'latest'):
                    cli.prepare('0.3.6', 'publish', 'a' * 40)
            for latest in ['0.3.6', '0.3.10']:
                info['dist-tags']['latest'] = latest
                cli.prepare('0.3.6', 'publish', 'a' * 40)

    def test_workflow_authority(self):
        release = (WORKFLOWS / 'release.yml').read_text()
        source = (WORKFLOWS / 'publish-cli-npm.yml').read_text()
        for token in ('NPM_TOKEN', 'NODE_AUTH_TOKEN'):
            self.assertNotIn(token, release + source)
        dispatch = yaml.safe_load(release)['jobs']['dispatch-cli-npm']
        self.assertNotIn('dispatch-plugin-npm', release)
        self.assertFalse((WORKFLOWS / 'publish-plugin-npm.yml').exists())
        self.assertIn("needs.plugin-manifest.outputs.signed == 'true'", dispatch['if'])
        self.assertIn('"windows-arm64":$win_arm', release)
        self.assertEqual(dispatch['needs'], ['release-meta', 'plugin-manifest'])
        self.assertEqual(dispatch['permissions'], {'actions': 'write'})
        step, = dispatch['steps']
        self.assertIn('publish-cli-npm.yml --repo bigduu/Nova --ref master', step['run'])
        self.assertIn('needs.release-meta.outputs.commit', step['env']['COMMIT'])
        self.assertIn('release_commit="$COMMIT"', step['run'])
        jobs = yaml.safe_load(source)['jobs']
        self.assertEqual(jobs['verify']['permissions'], {'contents': 'read'})
        self.assertIn("github.ref == 'refs/heads/master'", jobs['verify']['if'])
        publish = jobs['publish']
        self.assertEqual(publish['permissions'], {'id-token': 'write'})
        self.assertEqual(publish['environment'], 'npm-cli')
        self.assertIn("github.ref == 'refs/heads/master'", publish['if'])
        self.assertIn("needs.verify.outputs.missing == 'true'", publish['if'])
        self.assertIn("inputs.operation == 'publish'", publish['if'])
        self.assertNotIn('checkout', str(publish['steps']))
        self.assertEqual(publish['needs'], 'verify')

    def test_publisher_guards_and_readback(self):
        workflow = yaml.safe_load((WORKFLOWS / 'publish-cli-npm.yml').read_text())
        script = workflow['jobs']['publish']['steps'][-1]['run']
        mock = r'''
            npm() {
                if [[ "$1" == publish ]]; then
                    echo "$*" >> published
                else
                    echo '{"latest":"0.3.6"}'
                fi
            }
            curl() {
                if [[ "$*" == *published.tgz* ]]; then
                    if [[ ! -f retry ]]; then touch retry; return 22; fi
                    echo "$DOWNLOAD" > published.tgz
                else
                    echo "$TAGS"
                fi
            }
            sleep() { :; }
        '''
        def run(tags, expected, writes, download='ok', original='ok'):
            with tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                (root / 'cli.tgz').write_text(original + '\n')
                env = dict(os.environ, EXPECTED=hashlib.sha256(b'ok\n').hexdigest(),
                           TAGS=json.dumps({'dist-tags': tags}), DOWNLOAD=download, VERSION='0.3.6',
                           NPM_CONFIG_REGISTRY='https://registry.npmjs.org')
                proc = subprocess.run(['bash', '-c', mock + script], env=env, cwd=tmp,
                                      capture_output=True, text=True, timeout=5)
                self.assertEqual(proc.returncode == 0, expected, proc.stderr)
                log = root / 'published'
                if writes:
                    self.assertEqual(log.read_text().splitlines(), [
                        'publish ./cli.tgz --ignore-scripts --access public --provenance --tag latest --fetch-retries=0'])
                else:
                    self.assertFalse(log.exists())
        run({'bootstrap': '0.3.5'}, True, True)
        run({'latest': '0.3.5'}, True, True)
        for previous in ['0.3.6', '0.3.10', 'invalid']:
            run({'latest': previous}, False, False)
        run({}, False, False)
        run({'latest': '0.3.5'}, False, False, original='changed')
        run({'latest': '0.3.5'}, False, True, download='changed')


if __name__ == '__main__':
    unittest.main()
