"""Regressioni: gate prima della pubblicazione e nessuna promozione di byte nuovi."""
import copy
import hashlib
from pathlib import Path
import sys
import tempfile
import unittest

import yaml

sys.path.insert(0, str(Path(__file__).resolve().parent))
import pubblica_release


class Rilascio(unittest.TestCase):
    def test_grafo_non_consente_di_pubblicare_prima_del_gate(self):
        root = Path(__file__).resolve().parents[1]
        workflow = yaml.load((root / '.github/workflows/release.yml').read_text(encoding='utf-8'), Loader=yaml.BaseLoader)
        self.assertEqual(workflow['on']['push'], {'tags': ['v*']})
        jobs = workflow['jobs']
        self.assertIn('qualifica', jobs['costruzione']['needs'])
        self.assertEqual(set(jobs['pubblicazione']['needs']), {'congelamento', 'qualifica', 'costruzione', 'python-abi3-runtime'})
        self.assertIn("needs.qualifica.result == 'success'", jobs['pubblicazione']['if'])
        self.assertEqual(jobs['pubblicazione']['environment'], 'release')
        qualification = yaml.load((root / '.github/workflows/release-qualification.yml').read_text(encoding='utf-8'), Loader=yaml.BaseLoader)
        self.assertIn('functional-gates', qualification['jobs']['qualify-current-checkout']['needs'])
        self.assertIn('supply-chain', qualification['jobs']['qualify-current-checkout']['needs'])
        self.assertNotIn('if', qualification['jobs']['qualify-current-checkout'])

    def test_byte_cambiati_o_extra_non_si_pubblicano(self):
        data = b'archivio qualificato'
        candidate = dict(versione_manifesto='11.0.0', release_action_allowed=True,
                         artefatti=[dict(nome='io.zip', dimensione=len(data), sha256=hashlib.sha256(data).hexdigest())])
        actual = {'io.zip': (len(data), hashlib.sha256(data).hexdigest())}
        pubblica_release.verify_frozen(candidate, actual, 'v11.0.0')
        for wrong in ({'io.zip': (1, 'cambiato')}, {**actual, 'extra.whl': (1, 'altro')}, {}):
            with self.assertRaises(ValueError):
                pubblica_release.verify_frozen(candidate, wrong, 'v11.0.0')
        denied = copy.deepcopy(candidate)
        denied['release_action_allowed'] = False
        with self.assertRaises(ValueError):
            pubblica_release.verify_frozen(denied, actual, 'v11.0.0')

    def test_download_vuoto_non_e_una_verifica(self):
        with tempfile.TemporaryDirectory() as directory:
            with self.assertRaises(ValueError):
                pubblica_release.inventory(Path(directory))


if __name__ == '__main__':
    unittest.main()
