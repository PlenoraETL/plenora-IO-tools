"""Controprove del controllo diretto sui default WKB."""
from pathlib import Path
import tempfile
import unittest
from scripts import check_wkb_limits_defaults as gate


class DefaultWkb(unittest.TestCase):
    def check(self, text):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            path = root / 'crates/example/src/lib.rs'
            path.parent.mkdir(parents=True)
            path.write_text(text, encoding='utf-8')
            return gate.verifica(root)[0]

    def test_default_non_motivato_fallisce(self):
        self.assertTrue(self.check('fn f() { let x = WkbLimits::default(); }'))

    def test_default_motivato_passa(self):
        self.assertEqual(self.check('// Motivo default WKB: Input del fuzzer gia limitato dall harness.\nfn f() { let x = WkbLimits::default(); }'), [])

    def test_una_seconda_chiamata_richiede_motivazione(self):
        self.assertTrue(self.check('// Motivo default WKB: Input del fuzzer gia limitato dall harness.\nfn f() { let x = WkbLimits::default(); }\nfn g() { let x = WkbLimits::default(); }'))

    def test_commento_non_e_chiamata(self):
        self.assertEqual(self.check('// WkbLimits::default()'), [])

    def test_repository(self):
        self.assertEqual(gate.verifica(gate.ROOT)[0], [])
