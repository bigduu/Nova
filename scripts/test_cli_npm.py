"""Offline release and OIDC boundaries for the standalone npm launcher."""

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

ROOT = Path(__file__).resolve().parents[1]
WORKFLOWS = ROOT / '.github/workflows'


class CliTests(unittest.TestCase):
    def setUp(self):
        self.files = {f'package/{f}': (ROOT / 'npm' / f).read_bytes() for f in cli.FILES}
        self.version = json.loads(self.files['package/package.json'])['version']

    def test_existing_version_must_match(self):
        data = cli.pack(self.files)
        dist = {'tarball': f'{cli.REGISTRY}/-/nova-{self.version}.tgz',
                'integrity': 'sha512-' + base64.b64encode(hashlib.sha512(data).digest()).decode()}
        info = {'name': cli.NAME, 'versions': {self.version: {'dist': dist}}}
        self.assertFalse(cli.published(None, self.version, self.files))
        self.assertTrue(cli.published(info, self.version, self.files, lambda url: data))
        with self.assertRaisesRegex(ValueError, 'integrity'):
            cli.published(info, self.version, self.files, lambda url: data + b'!')
        with self.assertRaisesRegex(ValueError, 'install.js'):
            cli.published(info, self.version, {**self.files, 'package/install.js': b'changed'}, lambda url: data)
        dist['tarball'] = 'https://example.invalid/override'
        with self.assertRaisesRegex(ValueError, 'URL'):
            cli.published(info, self.version, self.files, self.fail)

    def test_tag_and_assets(self):
        for version, commit in [('0.3.6-beta', 'a' * 40), ('1.1.1', 'master'), ('01.0.0', 'a' * 40)]:
            with self.assertRaises(ValueError):
                cli.release_files(version, commit)
        with patch.object(cli, 'release_assets', return_value={}), \
                patch.object(cli.subprocess, 'check_output', side_effect=lambda args:
                             self.files['package/' + args[-1].split(':npm/')[1]]):
            with self.assertRaisesRegex(ValueError, 'Missing release asset'):
                cli.release_files(self.version, 'a' * 40)
            with self.assertRaisesRegex(ValueError, 'identity'):
                cli.release_files('999.999.999', 'a' * 40)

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
