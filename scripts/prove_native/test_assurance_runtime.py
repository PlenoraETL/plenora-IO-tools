"""Prove che richiedono binari e GDAL: discovery nel job Rust di ogni PR."""
import io
import subprocess
import unittest
from contextlib import redirect_stdout, redirect_stderr
from scripts import check_asan_filegdb as asan_gate

class SondaDellaMisuraVera(unittest.TestCase):
    def test_il_gate_e_verde_sull_albero_corrente(self):
        uscita, errori = io.StringIO(), io.StringIO()
        with redirect_stdout(uscita), redirect_stderr(errori):
            codice = asan_gate.main([])
        self.assertEqual(codice, 0, errori.getvalue())
