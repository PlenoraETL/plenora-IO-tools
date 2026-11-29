"""Il lock degli schemi non puo accettare byte diversi."""
import copy
import unittest
from scripts import check_schemi_geoparquet as gate

class Schemi(unittest.TestCase):
    def test_current_lock(self):
        self.assertEqual(gate.verifica()[0], [])
    def test_modified_digest(self):
        lock=copy.deepcopy(gate.lock())
        lock['schemi'][0]['sha256']='0'*64
        self.assertTrue(gate.schemi_fissati(lock)[1])
    def test_unpinned_reference(self):
        self.assertTrue(gate.ref_risolti({'geoparquet-test':{'$ref':'https://invalid.example/schema'}}))
