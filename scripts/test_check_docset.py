"""Controprove dei link locali, indipendenti dalla forma dei documenti."""
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest import mock
from scripts import check_docset as gate


class Collegamenti(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        subprocess.run(['git', 'init', '-q', str(self.root)], check=True)

    def scrivi(self, name, text=''):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding='utf-8')
        return path

    def test_documento_nuovo_senza_inventario_o_frasi_obbligatorie(self):
        self.scrivi('docs/nuovo.md', 'Prosa libera. [Dati](../dati.csv)')
        self.scrivi('dati.csv', 'x\n1\n')
        self.assertEqual(gate.collegamenti(self.root), [])

    def test_link_rotto_in_untracked_e_sdk(self):
        self.scrivi('sdk/python/README.md', '[Dati](../../assente.csv)')
        errors = gate.collegamenti(self.root)
        self.assertEqual(len(errors), 1)
        self.assertIn('assente.csv', errors[0])

    def test_link_tracciato_diventa_rosso_se_destinazione_eliminata(self):
        self.scrivi('README.md', '[Guida](docs/guida.md)')
        dest = self.scrivi('docs/guida.md')
        subprocess.run(['git', 'add', '.'], cwd=self.root, check=True)
        self.assertEqual(gate.collegamenti(self.root), [])
        dest.unlink()
        self.assertEqual(len(gate.collegamenti(self.root)), 1)
        self.assertNotIn(dest, gate.documenti(self.root))

    def test_directory_spazi_titoli_e_fragmenti(self):
        self.scrivi('README.md', '[A](docs/) [B](docs/a%20b.md#sezione) '
                    '[C](<docs/a b.md> "Titolo") [D](/docs/a%20b.md)')
        self.scrivi('docs/a b.md', '# Sezione\n')
        self.assertEqual(gate.collegamenti(self.root), [])

    def test_reference_e_immagini_non_esistenti(self):
        self.scrivi('README.md', '![Figura](assente.png)\n[Guida][g]\n\n[g]: docs/assente.md\n')
        self.assertEqual(len(gate.collegamenti(self.root)), 2)

    def test_codice_commenti_e_url_non_sono_percorsi_locali(self):
        self.scrivi('README.md', "```python\n'[x](assente)'\n```\n"
                    '~~~text\n[x](assente)\n~~~\n`[x](assente)`\n'
                    '<!-- [x](assente) -->\n[x](https://example.org/a) '
                    '[x](mailto:a@example.org) [x](#ancora) [x](//example.org/a)')
        self.assertEqual(gate.collegamenti(self.root), [])

    def test_copie_terze_e_file_ignorati_esclusi(self):
        self.scrivi('vendor/lib/README.md', '[x](assente)')
        self.scrivi('contracts/copie-dal-pin/profilo.md', '[x](assente)')
        self.scrivi('.gitignore', 'target/\n')
        self.scrivi('target/appunti.md', '[x](assente)')
        self.assertEqual(gate.documenti(self.root), [])

    def test_cli_non_compila_ne_riscrive(self):
        with mock.patch.object(gate, 'collegamenti', return_value=[]) as links, \
                mock.patch.object(gate.subprocess, 'run') as process:
            self.assertEqual(gate.main(['--binary', 'inesistente']), 0)
        links.assert_called_once_with()
        process.assert_not_called()

    def test_cli_ritorna_errore_per_link_rotto(self):
        with mock.patch.object(gate, 'collegamenti', return_value=['link rotto']):
            self.assertEqual(gate.main([]), 1)


if __name__ == '__main__':
    unittest.main()
