"""Il pin esatto e' richiesto alle interfacce di famiglia e ai crate vendorizzati; gli altri chiedono la linea."""
import tempfile
from pathlib import Path
import unittest
from scripts.check_dependency_pins import check


class Pins(unittest.TestCase):
    def test_interfaces_and_vendored_need_exact_pins_others_a_line(self):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            (root / 'fuzz').mkdir()
            (root / 'fuzz/Cargo.toml').write_text('[dependencies]')
            (root / '.ci/plenora-dependencies').mkdir(parents=True)
            (root / '.ci/plenora-dependencies/plenora-dependencies.toml').write_text('[[interfaces]]\ncrate = "serde"\n')
            (root / 'vendor/parquet').mkdir(parents=True)
            (root / 'vendor/parquet/Cargo.toml').write_text('[package]\nname = "parquet"\nversion = "60.0.0"\n')
            p = root / 'Cargo.toml'
            for spec in ('"=1.0.0"', '{version="=1.0.0"}'):
                # Un crate fuori da interfacce e vendor: esatto o a linea, entrambi ammessi.
                p.write_text('[dependencies]\nx=' + spec)
                self.assertEqual(check(root), [])
                p.write_text('[dependencies]\nx=' + spec.replace('=1.0.0', '1.0.0'))
                self.assertEqual(check(root), [])
                # Interfaccia di famiglia e crate vendorizzato: solo esatto.
                for crate in ('serde', 'parquet'):
                    p.write_text('[dependencies]\n' + crate + '=' + spec)
                    self.assertEqual(check(root), [])
                    p.write_text('[dependencies]\n' + crate + '=' + spec.replace('=1.0.0', '1.0.0'))
                    self.assertEqual(len(check(root)), 1)
            # Il nome del pacchetto conta, non l'alias: `tiberius` che rinomina un'interfaccia.
            (root / '.ci/plenora-dependencies/plenora-dependencies.toml').write_text('[[interfaces]]\ncrate = "tiberius-ng"\n')
            p.write_text('[dependencies]\ntiberius={package="tiberius-ng", version="0.13.1"}')
            self.assertEqual(len(check(root)), 1)
