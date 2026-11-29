"""L-IO2: riconoscimento locale, modelli e superficie awaitable."""
import asyncio
import os
from pathlib import Path
import tempfile
import unittest

from _repository import RADICE

from plenora_io import (
    AsyncClient, Client, InvalidArgumentError, NotFoundError,
    ProtocolError, Riconoscimento,
)


class Riconosci(unittest.TestCase):
    def setUp(self):
        configured = os.environ.get("PLENORA_IO_BIN")
        self.binary = Path(configured) if configured else (
            RADICE / "target" / "debug" / ("plenora-io.exe" if os.name == "nt" else "plenora-io")
            if RADICE else None
        )
        if self.binary is None or not self.binary.is_file():
            self.skipTest("serve il backend plenora-io")

    def test_contenuto_prevale_sul_nome(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "rinominato.csv"
            path.write_bytes(b"PAR1")
            result = Client(self.binary).riconosci(path)
            self.assertIsInstance(result, Riconoscimento)
            self.assertEqual(result.content.id, "geoparquet")
            self.assertEqual(result.name.id, "csv")
            self.assertEqual(result.raw["content"]["id"], "geoparquet")

    def test_sconosciuto_anche_async(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "ignoto.bin"
            path.write_bytes(b"ignoto")
            result = asyncio.run(AsyncClient(self.binary).riconosci(path))
            self.assertIsNone(result.content)
            self.assertIsNone(result.name)

    def test_errori_tipizzati(self):
        client = Client(self.binary)
        with self.assertRaises(InvalidArgumentError):
            client.riconosci(123)
        with tempfile.TemporaryDirectory() as directory:
            with self.assertRaises(NotFoundError):
                client.riconosci(Path(directory) / "assente")



class ModelloRiconoscimento(unittest.TestCase):
    def test_modello_rifiuta_documenti_incompleti_o_tipi_errati(self):
        for document in ({}, {"content": None}, {"content": 1, "name": None}):
            with self.subTest(document=document), self.assertRaises(ProtocolError):
                Riconoscimento.from_json(document)


if __name__ == "__main__":
    unittest.main()
