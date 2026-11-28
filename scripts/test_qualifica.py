"""Il comando comune non nasconde un rosso e non rigenera in verifica."""
import contextlib
import io
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import qualifica


class Qualifica(unittest.TestCase):
    def test_verifica_non_rigenera(self):
        plan = qualifica.piano(False)
        self.assertTrue(plan)
        self.assertFalse(any(g['gate'].startswith('rigenera/') for g in plan))
        self.assertTrue(any(g['gate'] == 'workspace-all-features' for g in plan))
        self.assertTrue(any(g['gate'] == 'sdk-python' and 'PYTHONPATH' in g['ambiente'] for g in plan))
        self.assertTrue(any(g.get('motivo') and any('asan-filegdb.sh' in a for a in g.get('argv', [])) for g in plan))

    def test_rosso_non_ferma_il_secondo_gate_e_il_rinvio_non_e_verde(self):
        gates = [dict(gate=str(code), argv=[sys.executable, '-c', f'raise SystemExit({code})'], ambiente={}, motivo=None)
                 for code in (1, 0)]
        gates.append(dict(gate='linux', argv=['bash', 'misura.sh'], ambiente={}, motivo='Linux'))
        with tempfile.TemporaryDirectory() as directory, patch.object(qualifica, 'ROOT', Path(directory)), \
                patch.object(qualifica, 'impronta', return_value='immutato'), \
                patch.object(qualifica, 'piano', return_value=gates), contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(qualifica.main(['--solo-verifica']), 1)
            report = json.loads(next(Path(directory).glob('target/qualifica/*/verbale.json')).read_text())
            self.assertEqual([g['esito'] for g in report['gate']], ['rosso', 'verde', 'da CI/VM'])


if __name__ == '__main__':
    unittest.main()
