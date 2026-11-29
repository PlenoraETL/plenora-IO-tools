"""Un pin rilassato e rilevato anche quando il lock non cambia."""
import tempfile
from pathlib import Path
import unittest
from scripts.check_dependency_pins import check

class Pins(unittest.TestCase):
    def test_exact_and_relaxed(self):
        with tempfile.TemporaryDirectory() as d:
            root=Path(d)
            (root/'fuzz').mkdir()
            (root/'fuzz/Cargo.toml').write_text('[dependencies]')
            p=root/'Cargo.toml'
            for spec in ('"=1.0.0"', '{version="=1.0.0"}'):
                p.write_text('[dependencies]\nx='+spec)
                self.assertEqual(check(root),[])
                p.write_text('[dependencies]\nx='+spec.replace('=1.0.0','1.0.0'))
                self.assertEqual(len(check(root)),1)
