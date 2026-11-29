"""Release: same SHA, tutti i gate prima della pubblicazione, identita del tag."""
from pathlib import Path
import os
import tempfile
import unittest
from unittest import mock
import yaml
from scripts import verifica_tag

ROOT = Path(__file__).resolve().parents[1]

class Rilascio(unittest.TestCase):
    def workflow(self, name):
        return yaml.load((ROOT / '.github/workflows' / name).read_text(encoding='utf-8'), Loader=yaml.BaseLoader)

    def test_publication_requires_all_gates_without_bypass(self):
        workflow = self.workflow('release.yml')
        self.assertEqual(workflow['on']['push'], {'tags': ['v*']})
        jobs = workflow['jobs']
        self.assertEqual(set(jobs['pubblicazione']['needs']),
                         {'identita', 'ci', 'notturno', 'costruzione', 'python-wheel-abi3', 'python-abi3-runtime'})
        self.assertNotIn('if', jobs['pubblicazione'])
        for job in ('ci', 'notturno'):
            self.assertEqual(jobs[job]['uses'], f'./.github/workflows/{job}.yml')
            self.assertEqual(jobs[job]['with']['candidate_sha'], '${{ needs.identita.outputs.revisione }}')
        self.assertEqual(jobs['costruzione']['with']['revisione'], '${{ needs.identita.outputs.revisione }}')
        self.assertEqual(jobs['python-abi3-runtime']['needs'], 'python-wheel-abi3')
        self.assertNotIn('environment', jobs['pubblicazione'])
        self.assertFalse((ROOT / '.github/workflows/release-qualification.yml').exists())

    def test_weekly_exploration_also_runs_when_called_from_tag(self):
        workflow = self.workflow('notturno.yml')
        self.assertIn('workflow_call', workflow['on'])
        steps = workflow['jobs']['fuzz']['steps']
        exploration = next(s for s in steps if 'fuzz-smoke.sh' in s.get('run', ''))
        self.assertNotIn('if', exploration)
        self.assertIn('workflow_dispatch', self.workflow('distribuzione.yml')['on'])

    def test_tag_mismatch_revision_mismatch_and_dirty_tree_are_rejected(self):
        import tomllib
        version = tomllib.loads((ROOT / 'Cargo.toml').read_text(encoding='utf-8'))['workspace']['package']['version']
        sha = 'a' * 40
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / 'output'
            for tag, revision, dirty, passed in (
                ('v' + version, sha, '', True),
                ('v0.0.0', sha, '', False),
                ('v' + version, 'b' * 40, '', False),
                ('v' + version, sha, ' M Cargo.toml', False),
            ):
                def git(command, **kwargs):
                    return dirty if command[1] == 'status' else sha if command[-1] == 'HEAD' else revision
                with self.subTest(tag=tag, revision=revision, dirty=dirty), mock.patch.dict(os.environ, RELEASE_TAG=tag, GITHUB_OUTPUT=str(output)), mock.patch.object(verifica_tag.subprocess, 'check_output', side_effect=git):
                    if passed:
                        verifica_tag.main()
                        self.assertIn('revisione=' + sha, output.read_text())
                    else:
                        with self.assertRaises(SystemExit):
                            verifica_tag.main()

if __name__ == '__main__':
    unittest.main()
