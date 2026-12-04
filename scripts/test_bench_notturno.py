"""Il confronto non deve promuovere campioni falliti o regressioni a verde."""
import contextlib
import io
import unittest
from scripts.bench_notturno import DRIVERS, compare, medians


class BenchGate(unittest.TestCase):
    def fixture(self):
        return {'benchmarks': [
            dict(driver=d, op=op, status='ok', rows=10000, wall_ms=t)
            for d in DRIVERS.split(',') for op in ('read', 'write')
            for t in (1000, 10, 11, 12, 13, 14, 15, 16)
        ]}

    def test_warmup_non_sposta_la_mediana(self):
        values = medians(self.fixture())
        self.assertEqual(len(values), 22)
        self.assertEqual(set(values.values()), {13})

    def test_fallimento_cardinalita_e_campioni_mancanti_non_sono_verdi(self):
        for change in ({'status': 'failed'}, {'rows': 9999}, {'wall_ms': float('nan')}):
            data = self.fixture()
            data['benchmarks'][1].update(change)
            with self.assertRaises(ValueError):
                medians(data)
        data = self.fixture()
        data['benchmarks'].pop()
        with self.assertRaises(ValueError):
            medians(data)

    def test_soglia_e_motivo_del_rosso(self):
        log = io.StringIO()
        with contextlib.redirect_stdout(log):
            self.assertEqual(compare({'csv/read': 115}, {'csv/read': 100}), 0)
            self.assertEqual(compare({'csv/read': 116}, {'csv/read': 100}), 0)
            # Sotto il pavimento assoluto il +15% e' rumore, non regressione.
            self.assertEqual(compare({'ipc/read': 1.9}, {'ipc/read': 1.0}), 0)
            self.assertEqual(compare({'ipc/read': 2.01}, {'ipc/read': 1.0}), 0)
        self.assertIn('csv/read: 116.00 ms; +16.0%', log.getvalue())
        self.assertIn('REGRESSIONE? (referto, non gate)', log.getvalue())


if __name__ == '__main__':
    unittest.main()
