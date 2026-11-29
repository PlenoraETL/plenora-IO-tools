"""Il client, contro un binario finto e contro quello vero.

# Perche' un binario finto

Le sonde devono poter descrivere risposte che il prodotto vero non produce a
comando: un codice d'uscita diverso da zero con una busta di successo, un JSON
malformato, il silenzio su tutti e due i flussi. Sono le condizioni in cui il
client deve fallire chiuso, e costruirle con il binario vero vorrebbe dire
guastarlo.

# E perche' anche quello vero

Un finto risponde come lo si e' scritto: verifica il client, non il contratto.
La sonda d'integrazione esegue il binario **reale** quando c'e', e guarda che le
due buste di questo ciclo si decodifichino davvero. Senza, l'SDK sarebbe
verificato contro la propria idea del prodotto.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import sys
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

from datetime import timedelta

from plenora_io import (
    Client,
    CommandFailed,
    Limits,
    NativeRunner,
    ProtocolError,
    ResourceLimitError,
    NotFoundError,
    InvalidConfigurationError,
    __version__,
)
from plenora_io._discovery import NOME, VARIABILE

from _nativo import client_di_prova, variante_nativa
from _repository import RADICE, serve_le_fixture


def finto(directory: Path, corpo: str) -> Path:
    """Un «binario» che e' uno script Python: risponde come gli si dice."""
    percorso = directory / NOME
    percorso.write_text(
        "#!/usr/bin/env python3\nimport sys, json\n" + corpo, encoding="utf-8"
    )
    percorso.chmod(0o755)
    return percorso


class ConUnFinto(unittest.TestCase):
    def setUp(self) -> None:
        self._ambiente = dict(os.environ)
        os.environ.pop(VARIABILE, None)
        self._temporanea = TemporaryDirectory(prefix="plenora-sdk-client-")
        self.tmp = Path(self._temporanea.name)

    def tearDown(self) -> None:
        os.environ.clear()
        os.environ.update(self._ambiente)
        self._temporanea.cleanup()

    def client(self, corpo: str) -> Client:
        return Client(binary=finto(self.tmp, corpo))

    # Su Windows uno script senza interprete associato non si esegue: le sonde
    # che ne hanno bisogno lo dicono invece di fallire per una ragione che non
    # riguarda cio' che verificano.
    saltabile = unittest.skipIf(
        sys.platform == "win32", "il finto e' uno script POSIX"
    )

    @saltabile
    def test_la_busta_di_successo_arriva_da_stdout(self) -> None:
        client = self.client(
            'print(json.dumps({"status": "ok", "protocol_version": 2, "contract": "plenora-io-version-v2", "result": {"component_version": "9.9.9", "cli_protocol_version": 2}}))\n'
        )
        self.assertEqual(client.version().version, "9.9.9")

    @saltabile
    def test_una_busta_d_errore_diventa_un_eccezione(self) -> None:
        client = self.client(
            'print(json.dumps({"status": "error", "protocol_version": 2,'
            ' "contract": "plenora-error-v1", "error": {"code": "FORMAT_ERROR",'
            ' "category": "io", "phase": "read", "remote_effect": "none",'
            ' "retry": {"kind": "never"}, "message": "niente da leggere"}}))'
            "\nsys.exit(5)\n"
        )
        with self.assertRaises(CommandFailed) as preso:
            client.catalog()
        errore = preso.exception
        self.assertEqual(errore.exit_code, 5)
        self.assertEqual(errore.envelope.category, "io")
        self.assertEqual(errore.envelope.phase, "read")
        self.assertFalse(errore.retryable)
        # Gli assi arrivano interi, e non riassunti in una stringa: sono la
        # sola informazione machine-readable che la busta porta.
        self.assertEqual(errore.envelope.retry, {"kind": "never"})

    @saltabile
    def test_un_ritentativo_con_ritardo_resta_leggibile(self) -> None:
        client = self.client(
            'print(json.dumps({"status": "error", "protocol_version": 2, "contract": "plenora-error-v1", "error": {"code": "X",'
            ' "category": "transient", "phase": "connect", "remote_effect": "none",'
            ' "retry": {"kind": "after", "delay_ms": 2750}, "message": "riprova"}}))'
            "\nsys.exit(5)\n"
        )
        with self.assertRaises(CommandFailed) as preso:
            client.catalog()
        self.assertTrue(preso.exception.retryable)
        self.assertEqual(preso.exception.envelope.retry["delay_ms"], 2750)

    @saltabile
    def test_niente_json_dove_il_protocollo_mette_la_busta(self) -> None:
        """Il messaggio nomina il **flusso** atteso, e quanto vi ha trovato.

        Non «non ho trovato JSON»: chi legge deve poter capire se il binario ha
        scritto sul flusso sbagliato o non ha scritto affatto, e sono due
        guasti diversi. La lunghezza basta a distinguerli; il contenuto non si
        riporta, perche' un errore non porta dati.
        """
        client = self.client('print("non sono JSON")\nsys.exit(3)\n')
        with self.assertRaises(ProtocolError) as preso:
            client.version()
        self.assertIn("su stdout", str(preso.exception))
        self.assertIn("14 caratteri", str(preso.exception))
        self.assertNotIn("non sono JSON", str(preso.exception))

    @saltabile
    def test_uscita_a_zero_con_una_busta_che_non_si_dichiara_riuscita(self) -> None:
        """Il protocollo non prevede questa combinazione.

        Passarla oltre farebbe consumare come buono un documento che il
        prodotto non ha dichiarato tale. L'altra meta' -- un'uscita diversa da
        zero con una busta di successo -- la copre `test_process.py`, dove il
        flusso atteso e' l'altro.
        """
        client = self.client(
            'print(json.dumps({"status": "boh", "protocol_version": 2, "contract": "plenora-io-version-v2", "version": "1.0.0"}))\n'
        )
        with self.assertRaises(ProtocolError) as preso:
            client.version()
        self.assertIn("non prevede questa combinazione", str(preso.exception))

    @saltabile
    def test_il_manifesto_e_none_per_un_binario_nudo(self) -> None:
        client = self.client('print(json.dumps({"status": "ok", "protocol_version": 2, "contract": "plenora-io-version-v2", "result": {"component_version": "1.0.0", "cli_protocol_version": 2}}))\n')
        self.assertIsNone(client.manifest)


@serve_le_fixture
class ContrIlBinarioVero(unittest.TestCase):
    """L'integrazione: le due buste di questo ciclo, dal prodotto."""

    @classmethod
    def setUpClass(cls) -> None:
        indicato = os.environ.get(VARIABILE)
        cls.binario = indicato or shutil.which(NOME)
        if cls.binario is None:
            costruito = RADICE / "target" / "debug" / NOME
            cls.binario = str(costruito) if costruito.is_file() else None

    def setUp(self) -> None:
        if self.binario is None:
            self.skipTest(
                "nessun binario plenora-io: la sonda d'integrazione non ha "
                "niente da esercitare"
            )

    def nuovo_client(self) -> Client:
        return client_di_prova(self.binario)

    def test_la_versione_si_decodifica(self) -> None:
        versione = self.nuovo_client().version()
        self.assertTrue(versione.version)

    def test_il_catalogo_si_decodifica_intero(self) -> None:
        catalogo = self.nuovo_client().catalog()
        self.assertTrue(catalogo.drivers)
        # I dieci driver del prodotto: il numero non e' fissato qui -- lo fissa
        # il catalogo -- ma che ce ne sia piu' d'uno e che ciascuno si
        # decodifichi senza campi mancanti e' cio' che questa sonda afferma.
        for driver in catalogo.drivers:
            self.assertTrue(driver.id)
            self.assertIn(driver.direction, ("bidirectional", "read_only", "write_only"))


    def test_inspect_si_decodifica_intero(self) -> None:
        cliente = self.nuovo_client()
        fixture = RADICE / "crates/plenora-io-tools/tests/fixtures/canoniche/canonico.geojson"
        esito = cliente.inspect(fixture)
        self.assertEqual(esito.format.id, "geojson")
        self.assertTrue(esito.format.readable and esito.format.writable)

        strato = esito.layers[0]
        self.assertTrue(strato.fields)
        # La geometria sta fra i campi **e** ha una sezione sua: le due viste
        # devono concordare, o una delle due mente.
        geometriche = [c for c in strato.fields if c.geometry]
        self.assertEqual(len(geometriche), 1)
        self.assertEqual(geometriche[0].name, strato.geometry.name)
        self.assertEqual(
            len(strato.attributes) + 1, len(strato.fields), "gli attributi sono il resto"
        )
        self.assertEqual(strato.field(geometriche[0].name).type, geometriche[0].type)

        # Il CRS e da dove viene: `status` distingue un identificatore risolto
        # da uno assunto, e i due hanno lo stesso aspetto in `id`.
        self.assertTrue(strato.geometry.crs)
        self.assertTrue(strato.geometry.crs_resolution.status)
        self.assertEqual(strato.geometry.crs_resolution.id, strato.geometry.crs)

    def test_layers_riassume_senza_lo_schema(self) -> None:
        cliente = self.nuovo_client()
        fixture = RADICE / "crates/plenora-io-tools/tests/fixtures/canoniche/canonico.gpkg"
        esito = cliente.layers(fixture)
        self.assertEqual(esito.format, "gpkg")
        self.assertTrue(esito.layers)
        for riassunto in esito.layers:
            if riassunto.raw["status"]["readable"]:
                self.assertGreater(riassunto.field_count, 0)
                if riassunto.raw["name"] == "secondario":
                    self.assertIsNone(riassunto.geometry_crs)
                else:
                    self.assertTrue(riassunto.geometry_crs)
            else:
                self.assertIn("error", riassunto.raw["status"])

    def test_i_due_comandi_concordano_sullo_stesso_file(self) -> None:
        """`layers` e' `inspect` senza lo schema, e i due devono dire lo stesso.

        E' la sonda che rende utile avere entrambi i metodi: se divergessero,
        chi sceglie il piu' economico otterrebbe una risposta diversa da chi
        paga l'inferenza.
        """
        cliente = self.nuovo_client()
        fixture = RADICE / "crates/plenora-io-tools/tests/fixtures/canoniche/canonico.gpkg"
        completo = cliente.inspect(fixture)
        riassunto = cliente.layers(fixture)

        self.assertEqual(completo.format.id, riassunto.format)
        self.assertEqual(
            [(s.id, s.name) for s in completo.layers],
            [(s.id, s.name) for s in riassunto.layers],
        )
        for strato, sommario in zip(completo.layers, riassunto.layers):
            self.assertEqual(len(strato.fields), sommario.field_count)
            self.assertEqual(strato.geometry.crs if strato.geometry else None, sommario.geometry_crs)
            self.assertEqual(strato.raw["status"], sommario.raw["status"])

    def test_la_fedelta_arriva_strutturata(self) -> None:
        cliente = self.nuovo_client()
        fixture = RADICE / "crates/plenora-io-tools/tests/fixtures/canoniche/canonico.gpkg"
        fedelta = cliente.layers(fixture).fidelity

        self.assertTrue(fedelta.level)
        self.assertFalse(fedelta.troncato)
        self.assertTrue(fedelta.omesse_esatte)
        self.assertFalse(fedelta.omesse.any, "niente e' stato lasciato fuori")
        # GPKG dichiara una fedelta' condizionata, quindi le ragioni ci sono:
        # una sezione senza ragioni e un livello non esatto sarebbero
        # incoerenti, ed e' cio' che questa sonda distingue.
        self.assertTrue(fedelta.reasons)
        for ragione in fedelta.reasons:
            self.assertTrue(ragione.code and ragione.detail)

    def test_un_crs_che_non_si_risolve_e_un_rifiuto_tipizzato(self) -> None:
        """Il driver rifiuta chiuso invece di indovinare un codice EPSG.

        E' una decisione di prodotto, e l'SDK la porta a chi lo usa come
        categoria: `assume_crs` e' la via per dire «lo so io».
        """
        cliente = self.nuovo_client()
        fixture = RADICE / "crates/plenora-io-tools/tests/fixtures/canoniche/canonico_punti.shp"
        with self.assertRaises(CommandFailed) as preso:
            cliente.inspect(fixture)
        self.assertEqual(preso.exception.envelope.category, "crs")

        # E con l'assunzione esplicita il file si legge.
        esito = cliente.inspect(fixture, assume_crs="EPSG:3003")
        self.assertEqual(esito.format.id, "shp")
        self.assertEqual(esito.layers[0].geometry.crs, "EPSG:3003")


    def test_validate_legge_conta_e_non_da_righe(self) -> None:
        cliente = self.nuovo_client()
        fixture = RADICE / "crates/plenora-io-tools/tests/fixtures/canoniche/canonico.geojson"
        esito = cliente.validate(fixture)
        self.assertGreater(esito.rows_read, 0)
        self.assertGreater(esito.batches, 0)
        self.assertTrue(esito.complete)
        # Lo schema c'e', i dati no: e' la ragione del nome.
        self.assertTrue(esito.layer.fields)
        self.assertNotIn("rows", esito.raw)

    def test_il_conteggio_di_validate_e_quello_di_inspect(self) -> None:
        """Le due strade guardano lo stesso file e devono descriverlo uguale."""
        cliente = self.nuovo_client()
        fixture = RADICE / "crates/plenora-io-tools/tests/fixtures/canoniche/canonico.gpkg"
        # The canonical GeoPackage has two layers: selection is mandatory.
        guardato = cliente.inspect(fixture)
        with self.assertRaises(CommandFailed) as preso:
            cliente.validate(fixture)
        self.assertEqual(preso.exception.envelope.category, "invalid_plan")
        letto = cliente.validate(fixture, layer=0)

        self.assertEqual(letto.format, guardato.format.id)
        self.assertEqual(letto.layer.name, guardato.layers[0].name)
        self.assertEqual(
            [c.name for c in letto.layer.fields],
            [c.name for c in guardato.layers[0].fields],
        )

    def test_il_limite_e_esatto_e_truncated_indica_limite_raggiunto(self) -> None:
        """Limite esatto, sotto EOF e oltre EOF sul binario reale."""
        cliente = self.nuovo_client()
        fixture = RADICE / "crates/plenora-io-tools/tests/fixtures/canoniche/canonico.geojson"
        intero = cliente.validate(fixture)
        righe = intero.rows_read

        assaggio = cliente.validate(fixture, limit=1)
        self.assertEqual(
            assaggio.rows_read, 1, "il conteggio deve fermarsi al limite"
        )
        self.assertTrue(assaggio.truncated)

        esatto = cliente.validate(fixture, limit=righe)
        self.assertTrue(esatto.truncated)
        self.assertFalse(esatto.complete)

        oltre = cliente.validate(fixture, limit=righe + 1)
        self.assertFalse(oltre.truncated)
        self.assertTrue(oltre.complete)

    def test_r4_sorgente_assente_e_quota_zero_hanno_categorie_precise(self) -> None:
        cliente = self.nuovo_client()
        with TemporaryDirectory() as directory:
            source = Path(directory) / "SECRET-missing.geojson"
            with self.assertRaises(NotFoundError) as missing:
                cliente.validate(source)
            self.assertEqual(missing.exception.envelope.code, "SOURCE_NOT_FOUND")
            self.assertNotIn("SECRET", missing.exception.envelope.message)
            with self.assertRaises(InvalidConfigurationError) as invalid:
                cliente.validate(source, limits=Limits(max_rows=0))
            self.assertEqual(invalid.exception.envelope.code, "CLI_USAGE")

    def test_r4c_tutte_le_quote_sdk_rifiutano_zero_e_negativi(self) -> None:
        from dataclasses import fields
        cliente = self.nuovo_client()
        with TemporaryDirectory() as directory:
            source = Path(directory) / "missing.csv"
            for field in fields(Limits):
                if field.name == "deadline":
                    continue
                for value in (0, -1):
                    with self.subTest(quota=field.name, value=value):
                        with self.assertRaises(InvalidConfigurationError) as invalid:
                            cliente.validate(source, limits=Limits(**{field.name: value}))
                        self.assertEqual(invalid.exception.envelope.code, "CLI_USAGE")
                        self.assertIn(field.name, invalid.exception.envelope.message)

    def test_un_tetto_superato_e_un_errore_tipizzato(self) -> None:
        """La difesa che scatta e' un'informazione, non un guasto: chi la
        incontra alza il tetto o riduce il lavoro, e in entrambi i casi decide."""
        cliente = self.nuovo_client()
        fixture = RADICE / "crates/plenora-io-tools/tests/fixtures/canoniche/canonico.geojson"
        with self.assertRaises(ResourceLimitError) as preso:
            cliente.validate(fixture, limits=Limits(max_rows=1))
        self.assertEqual(preso.exception.envelope.category, "resource_limit")
        self.assertFalse(preso.exception.retryable)

    def test_una_deadline_governata_non_e_un_timeout_dell_sdk(self) -> None:
        """Le due cose si distinguono nell'esito, ed e' il punto.

        La `deadline` la rispetta il prodotto: quando scade risponde con una
        busta che descrive il lavoro fatto. Il `timeout` del client uccide il
        processo, e quel che resta e' «non si sa».
        """
        cliente = self.nuovo_client()
        fixture = RADICE / "crates/plenora-io-tools/tests/fixtures/canoniche/canonico.geojson"
        # Una deadline generosa non cambia l'esito: la sonda non misura il
        # tempo, misura che l'opzione arrivi al prodotto senza rompere niente.
        esito = cliente.validate(fixture, limits=Limits(deadline=timedelta(seconds=30)))
        self.assertTrue(esito.complete)

    def test_un_layer_che_non_esiste_e_un_rifiuto(self) -> None:
        cliente = self.nuovo_client()
        fixture = RADICE / "crates/plenora-io-tools/tests/fixtures/canoniche/canonico.geojson"
        with self.assertRaises(CommandFailed) as preso:
            cliente.validate(fixture, layer=99)
        self.assertTrue(preso.exception.envelope.code)

    def test_un_comando_che_fallisce_porta_la_busta(self) -> None:
        """La via d'errore, dal prodotto vero e non da un finto.

        Passa da `inspect()`, che e' pubblico: la prima stesura chiamava un
        metodo privato dell'esecutore, e verificava una strada che nessun utente
        dell'SDK percorre.
        """
        cliente = self.nuovo_client()
        with self.assertRaises(CommandFailed) as preso:
            cliente.inspect("/non/esiste.geojson")
        self.assertEqual(preso.exception.envelope.phase, "read")
        self.assertTrue(preso.exception.envelope.code)
        # La classe viene dalla categoria, non dal testo: quale sia la
        # categoria lo decide il prodotto, e la sonda non la fissa -- verifica
        # che la classe sollevata sia **quella** che le compete.
        from plenora_io import _errors as errors

        attesa = errors.CATEGORIE[preso.exception.envelope.category]
        self.assertIs(type(preso.exception), attesa)

    def test_una_opzione_ignota_e_rifiutata(self) -> None:
        """`options=` arriva davvero al driver, e una chiave inventata fallisce.

        Fino alla 4.0.0 questa sonda sarebbe stata verde per la ragione
        sbagliata -- anzi, rossa: `read`, `inspect` e `layers` accettavano
        `--in-opt` e la scartavano, quindi `options={...}` dall'SDK non aveva
        alcun effetto e una chiave sbagliata non produceva niente. Il difetto
        e' emerso scrivendo `plenora-io-read-input-v1`, che dichiara
        `input_options` come opzioni che il driver **vede**.

        Provarlo da qui, e non solo in Rust, e' cio' che verifica il tratto di
        strada fra il parametro Python e il driver: un SDK che costruisse
        l'argomento sbagliato passerebbe le prove Rust e fallirebbe questa.
        """
        cliente = self.nuovo_client()
        fixture = RADICE / "crates/plenora-io-tools/tests/fixtures/canoniche/canonico.geojson"
        with self.assertRaises(CommandFailed) as preso:
            cliente.validate(fixture, options={"chiave_inventata": "1"})
        self.assertEqual(preso.exception.envelope.code, "CLI_USAGE")
        self.assertNotIn("chiave_inventata", preso.exception.envelope.message)

    def test_una_opzione_nota_passa(self) -> None:
        """Il contro-esempio: senza, «rifiuta tutto» sarebbe indistinguibile.

        Una chiave che il driver conosce deve passare. Se questa fallisse, la
        sonda qui sopra starebbe misurando un rifiuto indiscriminato invece
        della validazione delle chiavi.
        """
        cliente = self.nuovo_client()
        fixture = RADICE / "crates/plenora-io-tools/tests/fixtures/canoniche/canonico.csv"
        esito = cliente.validate(
            fixture, assume_crs="EPSG:4326", options={"wkt_column": "geometry"}
        )
        self.assertGreater(esito.rows_read, 0)


    def test_sigint_predefinito_e_personalizzato(self) -> None:
        """Stesso SIGINT reale nei due backend, con arresto e ripristino."""
        import signal
        import threading
        from plenora_io import CancelledError

        class DalGestore(BaseException):
            pass

        def ordinario(numero, quadro):
            raise ValueError("SEGRETO-gestore")

        def asincrono(numero, quadro):
            raise DalGestore("SEGRETO-gestore")

        client = self.nuovo_client()
        with TemporaryDirectory(prefix="plenora-sdk-segnale-") as cartella:
            radice = Path(cartella)
            sorgente = radice / "grande.csv"
            with sorgente.open("w", encoding="utf-8") as file:
                file.write("id,etichetta,geom\n")
                riga = "1," + "x" * 320 + ",POINT(1.5 2.5)\n"
                for _ in range(600_000):
                    file.write(riga)
            for gestore in (signal.default_int_handler, ordinario, asincrono):
                with self.subTest(gestore=gestore.__name__):
                    uscita = radice / (gestore.__name__ + ".arrow")
                    fermo = threading.Event()
                    inviato = threading.Event()

                    def al_primo_staging():
                        while not fermo.wait(0.001):
                            if any(v != sorgente for v in radice.iterdir()):
                                inviato.set()
                                signal.raise_signal(signal.SIGINT)
                                return

                    precedente = signal.signal(signal.SIGINT, gestore)
                    timer = threading.Thread(target=al_primo_staging, daemon=True)
                    senza_inoltro = sys.platform == "win32" and client.backend == "process"
                    atteso = CancelledError
                    if senza_inoltro:
                        atteso = {signal.default_int_handler: KeyboardInterrupt,
                                  ordinario: ProtocolError, asincrono: DalGestore}[gestore]
                    try:
                        timer.start()
                        with self.assertRaises(atteso) as preso:
                            client.convert(sorgente, uscita, source_format="csv",
                                           target_format="ipc", assume_crs="EPSG:4326",
                                           read_options={"wkt_column": "geom"})
                        if isinstance(preso.exception, Exception):
                            self.assertNotIn("SEGRETO", str(preso.exception))
                        self.assertIs(signal.getsignal(signal.SIGINT), gestore)
                    finally:
                        fermo.set()
                        timer.join()
                        signal.signal(signal.SIGINT, precedente)
                    self.assertTrue(inviato.is_set())
                    self.assertFalse(uscita.exists())
                    if not senza_inoltro:
                        self.assertEqual(sorted(radice.iterdir()), [sorgente])
                    else:
                        # Il processo Windows viene terminato, non cancellato:
                        # lo staging non ha la garanzia di cleanup cooperativo.
                        for voce in radice.iterdir():
                            if voce != sorgente:
                                if voce.is_dir():
                                    shutil.rmtree(voce)
                                else:
                                    voce.unlink()



# Le stesse sonde d'integrazione, dal modulo nativo della wheel abi3 (vedi
# `_nativo.py`), piu' quella che solo la variante nativa puo' fare.
@serve_le_fixture
class ConIlModuloNativo(variante_nativa(ContrIlBinarioVero)):  # type: ignore[misc]
    def test_timeout_reale_inferiore_a_50_ms(self) -> None:
        client = self.nuovo_client()
        fixture = RADICE / "crates/plenora-io-tools/tests/fixtures/canoniche/canonico.geojson"
        client.inspect(fixture)  # senza timeout lo stesso input riesce
        _, _, scaduto = client._runner._nativo.esegui(["inspect", str(fixture)], 0.000001)
        self.assertTrue(scaduto)
        runner = NativeRunner(client._runner._nativo, timeout=0.000001)
        with self.assertRaises(ProtocolError):
            runner.run(["inspect", str(fixture)])

    def test_capabilities_dichiara_la_superficie_python(self) -> None:
        capacita = self.nuovo_client().capabilities()
        self.assertIn("python_sdk", capacita.operation("io.write").surfaces)

    def test_la_versione_e_quella_del_pacchetto(self) -> None:
        """Lo SDK e il prodotto che esegue escono con la stessa versione."""
        self.assertEqual(self.nuovo_client().version().version, __version__)



class IlRunnerNativo(unittest.TestCase):
    """`NativeRunner` contro un modulo finto: le condizioni che il vero non produce."""

    class Finto:
        def __init__(self, codice: int, stdout: str, scaduto: bool) -> None:
            self.risposta = (codice, stdout, scaduto)
            self.chiamate: list[tuple[list[str], float | None]] = []

        def esegui(self, argv: list[str], timeout: float | None, interrotto=None):
            self.chiamate.append((argv, timeout))
            return self.risposta

    BUSTA_OK = json.dumps({"status": "ok", "protocol_version": 2, "contract": "plenora-io-catalog-v2", "result": {"x": 1}})
    BUSTA_ERRORE = json.dumps(
        {
            "status": "error", "protocol_version": 2, "contract": "plenora-error-v1",
            "error": {
                "category": "cancelled",
                "phase": "read",
                "remote_effect": "none",
                "retry": {"kind": "never"},
                "code": "CANCELLED",
                "message": "annullata",
            },
        }
    )

    def test_il_timeout_passa_al_modulo(self) -> None:
        finto = self.Finto(0, self.BUSTA_OK, False)
        NativeRunner(finto, timeout=2.5).run(["catalog"])
        self.assertEqual(finto.chiamate, [(["catalog"], 2.5)])

    def test_scaduto_e_annullato_e_un_errore_di_protocollo(self) -> None:
        finto = self.Finto(130, self.BUSTA_ERRORE, True)
        with self.assertRaises(ProtocolError) as preso:
            NativeRunner(finto, timeout=1.0).run(["read", "x"])
        self.assertIn("annullato", str(preso.exception))

    def test_scaduto_anche_se_riuscito_rende_timeout(self) -> None:
        """Una risposta oltre la scadenza non nasconde il timeout."""
        finto = self.Finto(0, self.BUSTA_OK, True)
        with self.assertRaises(ProtocolError):
            NativeRunner(finto, timeout=1.0).run(["catalog"])

    def test_una_busta_d_errore_e_l_errore_della_sua_categoria(self) -> None:
        finto = self.Finto(130, self.BUSTA_ERRORE, False)
        with self.assertRaises(CommandFailed):
            NativeRunner(finto).run(["read", "x"])



class IlConfineNativo(unittest.TestCase):
    def test_guasto_dopo_scrittura_senza_dati_ne_catena(self) -> None:
        class Finto:
            def esegui(self, argv, timeout, interrotto=None):
                raise ValueError("SEGRETO")
        for argv, effetto in [(["convert", "SEGRETO"], "unknown"), (["catalog"], "none")]:
            with self.subTest(argv=argv), self.assertRaises(ProtocolError) as preso:
                NativeRunner(Finto()).run(argv)
            self.assertEqual(preso.exception.remote_effect, effetto)
            self.assertNotIn("SEGRETO", str(preso.exception))
            self.assertIsNone(preso.exception.__context__)
            self.assertIsNone(preso.exception.__cause__)

    def test_interruzione_di_scrittura_annotata(self) -> None:
        class Finto:
            def esegui(self, argv, timeout, interrotto=None):
                raise KeyboardInterrupt
        with self.assertRaises(KeyboardInterrupt) as preso:
            NativeRunner(Finto()).run(["write", "x"])
        self.assertTrue(preso.exception.__notes__)

    def test_scelta_backend_e_copia(self) -> None:
        import copy
        from unittest import mock
        from plenora_io import UnexpectedError
        finto = IlRunnerNativo.Finto(0, IlRunnerNativo.BUSTA_OK, False)
        with mock.patch.dict(os.environ, {}, clear=True), mock.patch(
            "plenora_io._client.modulo_nativo", return_value=finto
        ) as scoperta:
            client = Client()
            self.assertEqual(client.backend, "native")
            self.assertIsNone(client.binary)
            self.assertEqual(copy.copy(client).backend, "native")
            self.assertEqual(copy.copy(client._runner).run(["catalog"]), {"x": 1})
            with mock.patch("plenora_io._client.trova_binario", return_value=Path("binario")), mock.patch(
                "plenora_io._client.leggi_manifesto", return_value=None
            ):
                scoperta.reset_mock()
                self.assertEqual(Client(binary="esplicito").backend, "process")
                with mock.patch.dict(os.environ, {VARIABILE: "ambiente"}):
                    self.assertEqual(Client().backend, "process")
                scoperta.assert_not_called()
            scoperta.side_effect = ImportError("SEGRETO")
            with self.assertRaises(UnexpectedError):
                Client()


if __name__ == "__main__":
    unittest.main()
