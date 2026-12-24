import importlib.util
import os
from pathlib import Path
import subprocess
import sys
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import release


class ReleaseSourceTests(unittest.TestCase):
    def test_shared_refresh_retries_a_superseded_pending_deployment(self):
        from types import SimpleNamespace
        calls = {'lists': 0, 'dispatches': 0}
        tag = 'rs-v0.1.0-b12'
        def api(path, method='GET', body=None):
            if path.endswith('/dispatches'):
                calls['dispatches'] += 1
                self.assertEqual(body, dict(ref='main', inputs=dict(source_release=tag)))
                return None
            calls['lists'] += 1
            if calls['lists'] == 1: return {'workflow_runs': []}
            identifier = calls['lists'] - 1
            return {'workflow_runs': [dict(id=identifier, display_title='Refresh update feeds · ' + tag,
                status='completed', conclusion='cancelled' if identifier == 1 else 'success', html_url='https://github.com/test/run')]}
        with patch.object(release, 'api', api), patch.object(release.time, 'sleep'):
            release.refresh_site(SimpleNamespace(tag=tag))
        self.assertEqual(calls['dispatches'], 2)

    def git(self, *args):
        return '[workspace.package]\nversion="0.1.0"' if args[0] == 'show' else 'a' * 40

    @patch.dict(os.environ, GITHUB_SHA='a' * 40, GITHUB_REPOSITORY='iPocket-APP/MijiaLAN')
    def test_version_and_build_come_from_exact_source(self):
        with patch.object(release, 'git', self.git), patch.object(subprocess, 'run'):
            result = release.source_plan('rs-v0.1.0-b12', '')
            self.assertEqual(result['build_number'], '12')
            self.assertEqual(result['source_sha'], 'a' * 40)
            self.assertEqual(release.source_plan('', '13')['tag'], 'rs-v0.1.0-b13')

    def test_rejects_tag_version_build_and_option_mixups(self):
        with patch.object(release, 'git', self.git), patch.object(subprocess, 'run'):
            for ref, build in [('rs-v0.2.0-b12', ''), ('rs-v0.1.0-b12', '13'), ('--upload', ''), ('rs-v0.1.0-b1２', '')]:
                with self.subTest(ref=ref), self.assertRaises(ValueError):
                    release.source_plan(ref, build)

    def test_rejects_source_outside_trusted_branch(self):
        with patch.object(release, 'git', self.git), patch.object(subprocess, 'run', side_effect=subprocess.CalledProcessError(1, 'git')):
            with self.assertRaises(subprocess.CalledProcessError):
                release.source_plan('rs-v0.1.0-b12', '')

    @patch.dict(os.environ, GITHUB_REPOSITORY='iPocket-APP/MijiaLAN')
    def test_only_trusted_same_source_build_runs_are_reused(self):
        run = dict(head_sha='a' * 40, head_branch='MijiaLAN-rs', event='push', head_repository=dict(full_name='iPocket-APP/MijiaLAN'))
        self.assertTrue(release.ready(run, 'a' * 40))
        for change in [dict(event='pull_request'), dict(head_branch='main'), dict(head_sha='b' * 40), dict(head_repository=dict(full_name='fork/MijiaLAN'))]:
            self.assertFalse(release.ready(run | change, 'a' * 40))

    def test_synology_info_template_and_multi_arch_nas_staging(self):
        import hashlib
        import tempfile
        import linux_release

        spec = importlib.util.spec_from_file_location(
            'test_nas_packages',
            Path(__file__).resolve().parents[1] / 'test-nas-packages.py',
        )
        nas_tests = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(nas_tests)

        repo_root = Path(__file__).resolve().parents[3]
        template = (repo_root / 'packaging/nas/synology/INFO').read_text(encoding='utf-8')
        self.assertEqual(
            linux_release.synology_package_names('0.5.6', '22'),
            [
                'MijiaLAN-rs-0.5.6-b22-synology-x86_64.spk',
                'MijiaLAN-rs-0.5.6-b22-synology-armv8.spk',
            ],
        )

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for arch in ('x86_64', 'armv8'):
                pkg_dir = root / f'spk-{arch}'
                pkg_dir.mkdir()
                payload_bytes = f'fake-payload-{arch}'.encode()
                (pkg_dir / 'package.tgz').write_bytes(payload_bytes)
                md5 = hashlib.md5(payload_bytes).hexdigest()
                rendered = (
                    template.replace('@VERSION@', '0.5.6')
                    .replace('@BUILD@', '22')
                    .replace('@ARCH@', arch)
                    .replace('@EXTRACTSIZE@', '16840')
                    .replace('@CHECKSUM@', md5)
                )
                (pkg_dir / 'INFO').write_text(rendered, encoding='utf-8')
                parsed = nas_tests.verify_synology_metadata(pkg_dir, arch)
                self.assertEqual(parsed['os_min_ver'], '7.0-40000')
                self.assertEqual(parsed['arch'], arch)
                self.assertEqual(parsed['extractsize'], '16840')

            with self.assertRaises(AssertionError):
                nas_tests.parse_synology_info(template)

            nas_out = root / 'nas-out'
            nas_out.mkdir()
            files = [
                'MijiaLAN-rs-0.5.6-b22-synology-x86_64.spk',
                'MijiaLAN-rs-0.5.6-b22-synology-armv8.spk',
                'MijiaLAN-rs-0.5.6-b22-fnos-x86_64-test.fpk',
            ]
            manifest_lines = []
            for name in files:
                data = f'archive-{name}'.encode()
                (nas_out / name).write_bytes(data)
                manifest_lines.append(f'{hashlib.sha256(data).hexdigest()}  {name}\n')
            (nas_out / 'NAS-SHA256SUMS.txt').write_text(''.join(manifest_lines), encoding='utf-8')
            verified = nas_tests.verify_manifest_hashes(nas_out)
            self.assertEqual([item[2] for item in verified], ['x86_64', 'armv8', 'x86_64'])


if __name__ == '__main__':
    unittest.main()
