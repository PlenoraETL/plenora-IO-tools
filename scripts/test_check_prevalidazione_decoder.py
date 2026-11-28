"""Sonde negative del gate anti-chiamata-nuda (FZ-0).

Un gate che non fallisce mai non e' un gate. Queste sonde costruiscono un
albero minimo conforme, verificano che passi, poi introducono un modo di
aggirare la prevalidazione per volta e verificano che venga intercettato.

L'albero e' finto apposta: provare le sonde mutando i file veri lascerebbe il
repository sporco se un test si interrompe a meta'.
"""

from __future__ import annotations

import tempfile
import unittest
from pathlib import Path

from scripts.check_prevalidazione_decoder import righe_di_test, verifica

IPC_CONFORME = """use arrow_ipc::reader::FileReader;

impl FormatDriver for IpcDriver {
    fn open(&self, source: Source, mut opts: ReadOptions) -> Result<Box<dyn Handle>> {
        let path = preflight_source(source, &mut opts)?;
        driver_common::prevalida_arrow::valida_file_ipc("arrow", &path)?;
        let reader = leggendo_arrow("arrow", || {
            FileReader::try_new(File::open(&path)?, None)
        })?;
        Ok(reader)
    }

    fn open_layer_reader(&self, request: &ReadRequest) -> Result<Box<dyn LayerReader>> {
        let path = self.path.clone();
        driver_common::prevalida_arrow::valida_file_ipc("arrow", &path)?;
        let reader = leggendo_arrow("arrow", move || {
            FileReader::try_new(File::open(&path)?, projection)
        })?;
        Ok(reader)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rilegge_cio_che_ha_scritto() {
        // Input costruito dal test: nessun dato non fidato da prevalidare.
        let schema = FileReader::try_new(File::open(output).unwrap(), None).unwrap();
        assert!(schema.is_ok());
    }
}
"""

PARQUET_CONFORME = """mod aperto;

fn valida_bit_width_dizionario(sorgente: &Arc<File>, chunk: &ColumnChunkMetaData) -> Result<()> {
    pagine::valida_chunk(sorgente, inizio, lunghezza, non_compressi)?;
    let mut lettore_pagine = SerializedPageReader::new(Arc::clone(sorgente), chunk, righe, None)?;
    while let Some(pagina) = lettore_pagine.get_next_page()? {
        valida_pagina_a_dizionario(&pagina)?;
    }
    Ok(())
}
"""

PARQUET_APERTO = """
struct ParquetAperto { sorgente: Input, metadata: ArrowReaderMetadata }
impl ParquetAperto {
    fn new(sorgente: Input) -> Result<Self> {
        let metadati = valida_schema_arrow_incorporato(sorgente)?;
        let metadata = ArrowReaderMetadata::try_new(metadati, options)?;
        Ok(Self { sorgente, metadata })
    }
    fn builder(&self) -> Builder {
        ParquetRecordBatchReaderBuilder::new_with_metadata(self.sorgente.clone(), self.metadata.clone())
    }
}
"""

SHP_CONFORME = """
struct ShapefileAperto { file: File }
impl Sorgenti {
    fn valida(&self) -> Result<ShapefileAperto> {
        valida_struttura_aperta()?;
        read_dbf_layout_aperto()?;
        Ok(ShapefileAperto { file })
    }
}
impl ShapefileAperto {
    fn shapes(&self) {
        ShapeReader::new(source)
    }
    fn records(&self) {
        shapefile::dbase::ReaderBuilder::new().build(source)
    }
}
"""

ALBERO = {
    "crates/driver-ipc/src/lib.rs": IPC_CONFORME,
    "crates/driver-geoparquet/src/lib.rs": PARQUET_CONFORME,
    "crates/driver-shp/src/lib.rs": "mod aperto;\n",
    "crates/driver-shp/src/aperto.rs": SHP_CONFORME,
    "crates/driver-geoparquet/src/aperto.rs": PARQUET_APERTO,
}


class SondeChiamataNuda(unittest.TestCase):
    def albero(self, sostituzioni: dict[str, str] | None = None) -> Path:
        radice = Path(tempfile.mkdtemp())
        self.addCleanup(self._rimuovi, radice)
        contenuti = dict(ALBERO)
        contenuti.update(sostituzioni or {})
        for relativo, testo in contenuti.items():
            percorso = radice / relativo
            percorso.parent.mkdir(parents=True, exist_ok=True)
            percorso.write_text(testo, encoding="utf-8")
        return radice

    @staticmethod
    def _rimuovi(radice: Path) -> None:
        for percorso in sorted(radice.rglob("*"), reverse=True):
            if percorso.is_file():
                percorso.unlink()
            else:
                percorso.rmdir()
        radice.rmdir()

    @staticmethod
    def violazioni(esito: list[str]) -> list[str]:
        return [voce for voce in esito if not voce.startswith("__esclusi__")]

    # --- l'albero conforme passa ----------------------------------------

    def test_parquet_rifiuta_stato_fabbricato(self):
        mutato = PARQUET_APERTO + "\nfn nudo() { ParquetAperto { sorgente, metadata } }"
        self.assertTrue(self.violazioni(verifica(self.albero({"crates/driver-geoparquet/src/aperto.rs": mutato}))))

    def test_parquet_rifiuta_campi_pubblici(self):
        mutato = PARQUET_APERTO.replace("metadata: ArrowReaderMetadata", "pub metadata: ArrowReaderMetadata")
        self.assertTrue(self.violazioni(verifica(self.albero({"crates/driver-geoparquet/src/aperto.rs": mutato}))))

    def test_parquet_rifiuta_decoder_esterno(self):
        mutato = PARQUET_CONFORME + "\nfn nudo() { ParquetRecordBatchReaderBuilder::try_new(file); }"
        self.assertTrue(self.violazioni(verifica(self.albero({"crates/driver-geoparquet/src/lib.rs": mutato}))))

    def test_parquet_rifiuta_footer_non_validato(self):
        mutato = PARQUET_APERTO.replace("valida_schema_arrow_incorporato(sorgente)?", "footer(sorgente)?")
        self.assertTrue(self.violazioni(verifica(self.albero({"crates/driver-geoparquet/src/aperto.rs": mutato}))))

    def test_albero_conforme_non_produce_violazioni(self) -> None:
        self.assertEqual(self.violazioni(verifica(self.albero())), [])

    def test_costruttori_fuori_modulo_sono_rifiutati(self) -> None:
        for constructor in ("ShapeReader::new", "ShapeReader::with_shx", "ShapeReader::from_path",
                            "shapefile::dbase::Reader::new", "shapefile::dbase::Reader::from_path",
                            "shapefile::dbase::ReaderBuilder::new", "ReaderBuilder::default"):
            with self.subTest(constructor=constructor):
                radice = self.albero({"crates/driver-shp/src/lib.rs": "mod aperto;\nfn nuda() { " + constructor + "(source); }"})
                errori = self.violazioni(verifica(radice))
                self.assertTrue(any("fuori dal modulo" in e for e in errori), errori)

    def test_alias_fuori_modulo_non_aggira_il_gate(self) -> None:
        for tipo in ("shapefile::ShapeReader", "shapefile::dbase::Reader", "shapefile::dbase::ReaderBuilder"):
            with self.subTest(tipo=tipo):
                sorgente = f"mod aperto;\nuse {tipo} as Nativo;\nfn nuda() {{ Nativo::new(source); }}"
                errori = self.violazioni(verifica(self.albero({"crates/driver-shp/src/lib.rs": sorgente})))
                self.assertTrue(any("fuori dal modulo" in e for e in errori), errori)

    def test_turbofish_e_alias_di_tipo_non_aggirano_il_gate(self) -> None:
        for uso in (
            "ShapeReader::<BufReader<File>>::new(source)",
            "shapefile::dbase::Reader::<BufReader<File>>::new(source)",
            "type Nativo = shapefile::ShapeReader<File>; Nativo::new(source)",
            "type Nativo = shapefile::dbase::Reader<File>; Nativo::new(source)",
        ):
            with self.subTest(uso=uso):
                mutato = "mod aperto;\nfn nuda() { " + uso + "; }"
                errori = self.violazioni(verifica(self.albero({"crates/driver-shp/src/lib.rs": mutato})))
                self.assertTrue(any("fuori dal modulo" in e for e in errori), errori)

    def test_import_cfg_test_non_esclude_il_codice_successivo(self) -> None:
        testo = "#[cfg(test)]\nuse super::Sonda;\nfn nuda() {\n ShapeReader::new(source);\n}"
        self.assertNotIn(3, righe_di_test(testo))

    def test_costruttore_in_altro_metodo_del_modulo_e_rifiutato(self) -> None:
        mutato = SHP_CONFORME + "\nfn nuda() { ShapeReader::new(source); }\n"
        errori = self.violazioni(verifica(self.albero({"crates/driver-shp/src/aperto.rs": mutato})))
        self.assertTrue(any("metodo shapes" in e for e in errori), errori)

    def test_decoder_non_puo_riaprire_un_percorso(self) -> None:
        for prima, dopo in (
            ("ShapeReader::new(source)", "ShapeReader::from_path(path)"),
            (".build(source)", ".open(path)"),
        ):
            mutato = SHP_CONFORME.replace(prima, dopo)
            errori = self.violazioni(verifica(self.albero({"crates/driver-shp/src/aperto.rs": mutato})))
            self.assertTrue(any("riapre" in e for e in errori), errori)

    def test_stato_fabbricabile_fuori_modulo_e_rifiutato(self) -> None:
        mutato = SHP_CONFORME.replace("file: File", "pub file: File")
        errori = self.violazioni(verifica(self.albero({"crates/driver-shp/src/aperto.rs": mutato})))
        self.assertTrue(any("campi privati" in e for e in errori), errori)

    def test_newtype_senza_validazione_e_rifiutato(self) -> None:
        for regola in ("valida_struttura_aperta", "read_dbf_layout_aperto"):
            mutato = SHP_CONFORME.replace(regola + "()?;", "")
            errori = self.violazioni(verifica(self.albero({"crates/driver-shp/src/aperto.rs": mutato})))
            self.assertTrue(any("validazione completa" in e for e in errori), errori)

    def test_modulo_pubblico_e_rifiutato(self) -> None:
        errori = self.violazioni(verifica(self.albero({"crates/driver-shp/src/lib.rs": "pub mod aperto;"})))
        self.assertTrue(any("modulo privato" in e for e in errori), errori)

    def test_decoder_rimosso_e_rifiutato(self) -> None:
        mutato = SHP_CONFORME.replace("ShapeReader::new(source)", "altro(source)")
        errori = self.violazioni(verifica(self.albero({"crates/driver-shp/src/aperto.rs": mutato})))
        self.assertTrue(any("devono essere presenti" in e for e in errori), errori)

    def test_il_codice_di_test_e_riconosciuto(self) -> None:
        """L'esclusione dei test e' mirata, non un'amnistia sul file intero."""
        righe = righe_di_test(IPC_CONFORME)
        sorgenti = IPC_CONFORME.splitlines()
        dentro = {sorgenti[numero] for numero in righe}
        self.assertTrue(any("rilegge_cio_che_ha_scritto" in riga for riga in dentro))
        self.assertFalse(any("fn open(&self" in riga for riga in dentro))

    # --- modi di aggirare la prevalidazione -----------------------------

    def test_prevalidazione_assente(self) -> None:
        mutato = IPC_CONFORME.replace(
            '        driver_common::prevalida_arrow::valida_file_ipc("arrow", &path)?;\n'
            "        let reader = leggendo_arrow(\"arrow\", || {\n",
            "        let reader = leggendo_arrow(\"arrow\", || {\n",
            1,
        )
        esito = self.violazioni(verifica(self.albero({"crates/driver-ipc/src/lib.rs": mutato})))
        self.assertTrue(esito, "una costruzione senza prevalidazione deve fallire")

    def test_prevalidazione_dopo_la_costruzione(self) -> None:
        """Prevalidare dopo non serve: il panico avviene durante la costruzione."""
        mutato = IPC_CONFORME.replace(
            '        driver_common::prevalida_arrow::valida_file_ipc("arrow", &path)?;\n'
            "        let reader = leggendo_arrow(\"arrow\", || {\n"
            "            FileReader::try_new(File::open(&path)?, None)\n"
            "        })?;\n",
            "        let reader = leggendo_arrow(\"arrow\", || {\n"
            "            FileReader::try_new(File::open(&path)?, None)\n"
            "        })?;\n"
            '        driver_common::prevalida_arrow::valida_file_ipc("arrow", &path)?;\n',
            1,
        )
        esito = self.violazioni(verifica(self.albero({"crates/driver-ipc/src/lib.rs": mutato})))
        self.assertTrue(esito, "l'ordine deve contare")

    def test_prevalidazione_in_un_altra_funzione(self) -> None:
        """Verificare in `open` non copre `open_layer_reader`, che riapre il file."""
        mutato = IPC_CONFORME.replace(
            "    fn open_layer_reader(&self, request: &ReadRequest) -> Result<Box<dyn LayerReader>> {\n"
            "        let path = self.path.clone();\n"
            '        driver_common::prevalida_arrow::valida_file_ipc("arrow", &path)?;\n',
            "    fn open_layer_reader(&self, request: &ReadRequest) -> Result<Box<dyn LayerReader>> {\n"
            "        let path = self.path.clone();\n",
            1,
        )
        esito = self.violazioni(verifica(self.albero({"crates/driver-ipc/src/lib.rs": mutato})))
        self.assertTrue(esito, "ogni funzione che costruisce deve prevalidare")

    def test_lettore_di_pagine_senza_prevalidazione(self) -> None:
        """FZ-0.2: senza `pagine::valida_chunk` l'allocazione la decide il file.

        E' il caso peggiore della famiglia, perche' l'esito non e' un panico ma
        un **abort**: nessun `catch_unwind` lo intercetta, quindi la barriera a
        valle non lo trasforma in errore. Deve fermarsi qui o non si ferma.
        """
        mutato = PARQUET_CONFORME.replace("    pagine::valida_chunk(sorgente, inizio, lunghezza, non_compressi)?;\n", "")
        esito = self.violazioni(
            verifica(self.albero({"crates/driver-geoparquet/src/lib.rs": mutato}))
        )
        self.assertTrue(
            any("SerializedPageReader::new" in voce for voce in esito),
            f"la chiamata nuda al lettore di pagine non e' stata intercettata: {esito}",
        )

    def test_lettore_di_pagine_prevalidato_dopo(self) -> None:
        """Prevalidare dopo aver costruito il lettore non protegge niente."""
        mutato = PARQUET_CONFORME.replace(
            "    pagine::valida_chunk(sorgente, inizio, lunghezza, non_compressi)?;\n    let mut lettore_pagine = SerializedPageReader::new(Arc::clone(sorgente), chunk, righe, None)?;",
            "    let mut lettore_pagine = SerializedPageReader::new(Arc::clone(sorgente), chunk, righe, None)?;\n    pagine::valida_chunk(sorgente, inizio, lunghezza, non_compressi)?;",
        )
        esito = self.violazioni(
            verifica(self.albero({"crates/driver-geoparquet/src/lib.rs": mutato}))
        )
        self.assertTrue(
            any("SerializedPageReader::new" in voce for voce in esito),
            f"l'ordine invertito non e' stato intercettato: {esito}",
        )

    def test_costruzione_spostata_in_un_altra_crate(self) -> None:
        """Spostare la chiamata fuori dal driver non la mette al sicuro."""
        radice = self.albero(
            {
                "crates/plenora-io-tools/src/main.rs": "fn leggi() {\n"
                "    let reader = FileReader::try_new(File::open(&path)?, None)?;\n"
                "}\n"
            }
        )
        esito = self.violazioni(verifica(radice))
        self.assertTrue(esito, "la costruzione fuori perimetro deve fallire")

    def test_percorso_sparito(self) -> None:
        """Se il costruttore non c'e' piu', il gate va aggiornato, non ignorato."""
        mutato = IPC_CONFORME.replace("FileReader::try_new", "AltroLettore::apri")
        esito = self.violazioni(verifica(self.albero({"crates/driver-ipc/src/lib.rs": mutato})))
        self.assertTrue(esito, "un perimetro che non trova piu' nulla deve dirlo")

    def test_prevalidazione_solo_in_un_commento(self) -> None:
        mutato = IPC_CONFORME.replace(
            '        driver_common::prevalida_arrow::valida_file_ipc("arrow", &path)?;',
            "        // qui andrebbe valida_file_ipc, prima o poi",
            1,
        )
        esito = self.violazioni(verifica(self.albero({"crates/driver-ipc/src/lib.rs": mutato})))
        self.assertTrue(
            esito,
            "un commento che nomina la prevalidazione non e' una prevalidazione",
        )


if __name__ == "__main__":
    unittest.main()
