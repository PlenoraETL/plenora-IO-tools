import unittest
from scripts.check_assurance_fallbacks import verifica_testo


class Motivazioni(unittest.TestCase):
    def test_ripiego_senza_ragione_fallisce(self):
        self.assertTrue(verifica_testo('let n = count.unwrap_or(0);', 'prova.rs'))

    def test_ragione_adiacente(self):
        self.assertEqual(verifica_testo('// Motivo fallback: Nessun elemento contribuisce al conteggio.\nlet n = count.unwrap_or(0);', 'prova.rs'), [])

    def test_commenti_e_stringhe_non_sono_chiamate(self):
        self.assertEqual(verifica_testo('// count.unwrap_or(0)\nlet s = "count.unwrap_or(0)";', 'prova.rs'), [])

    def test_secondo_ripiego_richiede_la_propria_ragione(self):
        self.assertTrue(verifica_testo('// Motivo fallback: Nessun elemento contribuisce al conteggio.\nlet n = count.unwrap_or(0);\nlet m = other.unwrap_or(0);', 'prova.rs'))

    def test_ragione_vuota_o_distante_non_basta(self):
        for source in ('// Motivo fallback: \nlet n = x.unwrap_or(0);', '// Motivo fallback: Nessun elemento contribuisce al conteggio.\nlet x = None;\nx.unwrap_or(0);'):
            self.assertTrue(verifica_testo(source, 'prova.rs'))
