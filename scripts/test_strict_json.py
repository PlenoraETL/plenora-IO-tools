"""Sonde del lettore JSON dei documenti di controllo."""

import io
import json
import unittest

try:
    from . import gate_support
except ImportError:
    import gate_support


class StrictJsonTests(unittest.TestCase):
    def assert_duplicate(self, text):
        for read in (lambda: gate_support.loads(text),
                     lambda: gate_support.load(io.StringIO(text))):
            with self.subTest(read=read):
                with self.assertRaises(json.JSONDecodeError) as caught:
                    read()
                self.assertEqual(caught.exception.msg, "chiave JSON duplicata")
                self.assertEqual(caught.exception.doc, "")
                self.assertEqual(str(caught.exception),
                                 "chiave JSON duplicata: line 1 column 1 (char 0)")

    def test_surface_duplicate(self):
        self.assert_duplicate('{"segreto": "dato-uno", "segreto": "dato-due"}')

    def test_nested_duplicate(self):
        self.assert_duplicate('{"esterno": {"segreto": 1, "segreto": 2}}')

    def test_duplicate_in_array(self):
        self.assert_duplicate('[{"segreto": 1, "segreto": 2}]')

    def test_valid_document(self):
        text = '{"oggetti": [{"a": 1}, {"a": 2}], "vuoto": {}, "ok": true}'
        expected = {"oggetti": [{"a": 1}, {"a": 2}], "vuoto": {}, "ok": True}
        self.assertEqual(gate_support.loads(text), expected)
        self.assertEqual(gate_support.loads(text.encode("utf-8")), expected)
        self.assertEqual(gate_support.load(io.StringIO(text)), expected)


if __name__ == "__main__":
    unittest.main()
