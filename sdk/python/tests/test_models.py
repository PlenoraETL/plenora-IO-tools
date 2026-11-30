"""I modelli, e che cosa fanno di una busta che non e' quella attesa.

Il principio che le sonde qui sotto muovono e' uno solo: **fail-closed**. Un
campo obbligatorio che manca e' un errore e non un `None`, perche' un `None`
trasforma un'incompatibilita' di versione in dati sbagliati piu' avanti, dove
nessuno la riconosce piu'.
"""

from __future__ import annotations

import unittest
from plenora_io import (
    Catalog,
    CrsResolution,
    Driver,
    Fidelity,
    FidelityReason,
    Field,
    FormatDescriptor,
    Geometry,
    Inspect,
    Layer,
    Layers,
    LayerSummary,
    LossExample,
    Omissions,
    ProtocolError,
    ResultLookupError,
    Validation,
    Version,
)

from _repository import CONTRATTO, leggi_json_controllo, serve_il_repository


def driver_sano(**modifiche):
    documento = {campo: "x" for campo in Driver._OBBLIGATORI}
    documento.update(
        {
            "id": "geojson",
            "available": True,
            "required_feature": None,
            "requires_declared_geometry_types": True,
            "geometry_cardinality": "single",
            "direction": "bidirectional",
            "multi_layer": False,
            "multi_file": False,
            "hostile_input_hardened": True,
            "spec_version_supported": None,
            "descriptor_version": 9,
            "driver_version": 6,
            "semantic_version": 1,
            "format_options": [],
            "recognised_suffixes": [".x"],
            "write_capabilities": {"attributes": "all"},
        }
    )
    documento.update(modifiche)
    return documento


def catalogo_sano(**modifiche):
    documento = {
        "status": "ok",
        "protocol_version": 2,
        "contract": "plenora-io-catalog-v1",
        "determinism": "byte_for_byte",
        "drivers": [driver_sano(), driver_sano(id="csv", available=False)],
    }
    documento.update(modifiche)
    return documento


class CrsDaDefinizione(unittest.TestCase):
    def test_risolto_senza_identificatore_di_autorita(self):
        document = {
            "status": "resolved", "id": None, "axis_order": None,
            "definition": 'LOCAL_CS["locale",UNIT["metre",1]]',
            "definition_format": "wkt1",
        }
        resolution = CrsResolution.from_json(document)
        self.assertIsNone(resolution.id)
        self.assertEqual(resolution.definition, document["definition"])
        with self.assertRaises(ProtocolError):
            CrsResolution.from_json({**document, "id": 7})


class LaBustaDiBootstrap(unittest.TestCase):
    def test_i_due_campi(self) -> None:
        versione = Version.from_json(
            {"component_version": "2.0.0", "cli_protocol_version": 2}
        )
        self.assertEqual(versione.component_version, "2.0.0")
        self.assertEqual(versione.cli_protocol_version, 2)
        # `version` resta leggibile: significa la stessa cosa, e chi la
        # usava non deve cambiare riga per un campo rinominato.
        self.assertEqual(versione.version, "2.0.0")

    def test_un_campo_mancante_e_un_errore(self) -> None:
        with self.assertRaises(ProtocolError) as preso:
            Version.from_json({"component_version": "1.0.0"})
        self.assertIn("cli_protocol_version", str(preso.exception))

    def test_un_campo_in_piu_e_un_errore(self) -> None:
        """Qui, e **solo** qui, un campo in piu' non si ignora.

        Lo schema di bootstrap e' chiuso perche' si legge prima della
        negoziazione: chi lo consuma non ha una versione su cui appoggiarsi per
        capire che cosa sia cambiato, quindi deve accorgersene subito invece di
        scoprirlo quando il campo nuovo gli serviva.
        """
        with self.assertRaises(ProtocolError) as preso:
            Version.from_json(
                {
                    "component_version": "2.0.0",
                    "cli_protocol_version": 2,
                    "campo_nuovo": True,
                }
            )
        # Quanti, non quali: il nome viene dal documento, e un errore non
        # porta dati di chi l'ha scritto.
        self.assertIn("1 campi in piu'", str(preso.exception))
        self.assertNotIn("campo_nuovo", str(preso.exception))
        self.assertIn("chiuso", str(preso.exception))


class IlCatalogo(unittest.TestCase):
    def test_letto_intero(self) -> None:
        catalogo = Catalog.from_json(catalogo_sano())
        self.assertEqual(len(catalogo.drivers), 2)
        self.assertEqual([d.id for d in catalogo.available], ["geojson"])

    def test_un_campo_di_primo_livello_mancante_e_un_errore(self) -> None:
        for campo in Catalog._OBBLIGATORI:
            with self.subTest(campo=campo):
                documento = catalogo_sano()
                del documento[campo]
                with self.assertRaises(ProtocolError):
                    Catalog.from_json(documento)

    def test_un_campo_di_driver_mancante_e_un_errore(self) -> None:
        for campo in Driver._OBBLIGATORI:
            with self.subTest(campo=campo):
                documento = driver_sano()
                del documento[campo]
                with self.assertRaises(ProtocolError) as preso:
                    Driver.from_json(documento)
                self.assertIn(campo, str(preso.exception))

    def test_un_campo_in_piu_arriva_comunque_a_chi_legge(self) -> None:
        """Le regole di compatibilita' del protocollo consentono
        `add_optional_field`, e un campo aggiunto deve poter essere letto prima
        che l'SDK lo modelli: senza `raw`, chi lo usa dovrebbe aspettare una
        nostra release per leggere qualcosa che il prodotto gli manda gia'."""
        driver = Driver.from_json(driver_sano(campo_nuovo="valore"))
        self.assertEqual(driver.raw["campo_nuovo"], "valore")

    def test_drivers_non_elenco(self) -> None:
        with self.assertRaises(ProtocolError) as preso:
            Catalog.from_json(catalogo_sano(drivers={}))
        self.assertIn("non un elenco", str(preso.exception))

    def test_un_id_che_non_c_e_solleva_invece_di_tornare_none(self) -> None:
        """Un `None` restituito diventa un `AttributeError` tre righe piu' in
        la', dove il nome sbagliato non si vede piu'."""
        catalogo = Catalog.from_json(catalogo_sano())
        with self.assertRaises(KeyError) as preso:
            catalogo.driver("gpkg-cercato")
        # Un errore non porta dati: ne' l'id cercato ne' quelli del catalogo.
        self.assertIsInstance(preso.exception, ResultLookupError)
        self.assertNotIn("csv", str(preso.exception))
        self.assertNotIn("gpkg-cercato", str(preso.exception))

    def test_le_due_direzioni_derivate(self) -> None:
        self.assertTrue(Driver.from_json(driver_sano()).writable)
        solo_lettura = Driver.from_json(driver_sano(direction="read_only"))
        self.assertFalse(solo_lettura.writable)
        self.assertTrue(solo_lettura.readable)



def fedelta_sana(**modifiche):
    documento = {
        "level": "conditional",
        "reasons": [{"code": "format_constraint", "detail": "il formato limita"}],
        "troncato": False,
        "omesse": {
            "categorie_omesse": 0,
            "ragioni_omesse": 0,
            "esempi_omessi": 0,
            "omesse_per_byte": 0,
        },
        "omesse_esatte": True,
    }
    documento.update(modifiche)
    return documento


def geometria_sana(**modifiche):
    documento = {
        "name": "geometry",
        "kind": "Geographic",
        "crs": "OGC:CRS84",
        "crs_resolution": {
            "id": "OGC:CRS84",
            "kind": "geographic",
            "status": "resolved",
            "axis_order": "longitude_latitude",
            "definition": None,
            "definition_format": None,
        },
    }
    documento.update(modifiche)
    return documento


def strato_sano(**modifiche):
    documento = {
        "id": 0,
        "name": "canonico",
        "fields": [
            {"name": "geometry", "type": "Binary", "nullable": True, "geometry": True, "metadata": {}},
            {"name": "codice", "type": "Utf8", "nullable": True, "geometry": False, "metadata": {}},
        ],
        "geometry": geometria_sana(),
        "status": {"readable": True},
        "metadata": {},
    }
    documento.update(modifiche)
    return documento


def descrittore_sano(**modifiche):
    documento = {campo: "x" for campo in FormatDescriptor._OBBLIGATORI}
    documento.update(
        {
            "id": "geojson",
            "direction": "bidirectional",
            "multi_layer": False,
            "multi_file": False,
            "hostile_input_hardened": True,
            "spec_version_supported": None,
            "descriptor_version": 9,
            "driver_version": 6,
            "semantic_version": 1,
            "format_options": [],
            "recognised_suffixes": [".x"],
            "write_capabilities": {"attributes": "all"},
        }
    )
    documento.update(modifiche)
    return documento


def inspect_sano(**modifiche):
    documento = {
        "status": "ok",
        "protocol_version": 2,
        "contract": "plenora-io-inspect-v1",
        "format": descrittore_sano(),
        "fidelity": fedelta_sana(),
        "layers": [strato_sano()],
    }
    documento.update(modifiche)
    return documento


def layers_sano(**modifiche):
    documento = {
        "status": "ok",
        "protocol_version": 2,
        "contract": "plenora-io-layers-v1",
        "format": "gpkg",
        "fidelity": fedelta_sana(),
        "layers": [
            {"id": 0, "name": "principale", "field_count": 9, "status": {"readable": True}, "geometry_crs": "EPSG:3003"}
        ],
    }
    documento.update(modifiche)
    return documento


class GliEsempiDiPerdita(unittest.TestCase):
    def test_perdita_di_schema_senza_campo_e_posizione_assente(self) -> None:
        esempio = dict(category="gpkg_schema_normalized", context="schema")
        globale = LossExample.from_json(esempio)
        self.assertIsNone(globale.field_index)
        self.assertIsNone(globale.layer_index)
        layer = LossExample.from_json(dict(esempio, layer_index=2))
        self.assertEqual(layer.layer_index, 2)
        self.assertIsNone(layer.field_index)
        for campo in ("field_index", "layer_index"):
            for invalido in (None, "0", True):
                with self.subTest(campo=campo, invalido=invalido), self.assertRaises(ProtocolError):
                    LossExample.from_json(dict(esempio, **{campo: invalido}))

    def test_classe_del_tipo_opzionale_preservata_e_validata(self) -> None:
        esempio = dict(category="csv_type_erased", context="", field_index=0, layer_index=0)
        self.assertIsNone(LossExample.from_json(esempio).type_class)
        self.assertEqual(
            LossExample.from_json(dict(esempio, type_class="temporal")).type_class,
            "temporal",
        )
        for invalido in (None, 1, True, []):
            with self.subTest(invalido=invalido), self.assertRaises(ProtocolError):
                LossExample.from_json(dict(esempio, type_class=invalido))


class LaSezioneDiFedelta(unittest.TestCase):
    def test_letta_intera(self) -> None:
        fedelta = Fidelity.from_json(fedelta_sana())
        self.assertEqual(fedelta.level, "conditional")
        self.assertEqual(len(fedelta.reasons), 1)
        self.assertFalse(fedelta.omesse.any)

    def test_esatta_vuol_dire_esatta_e_non_troncata(self) -> None:
        """Una sezione troncata non puo' dirsi esatta: le ragioni che mancano
        non si sono viste, e concludere dall'assenza di una ragione che quella
        perdita non c'e' e' l'errore che `troncato` esiste per impedire."""
        self.assertTrue(Fidelity.from_json(fedelta_sana(level="exact")).exact)
        self.assertFalse(
            Fidelity.from_json(fedelta_sana(level="exact", troncato=True)).exact
        )
        self.assertFalse(Fidelity.from_json(fedelta_sana()).exact)

    def test_le_quattro_omissioni_restano_separate(self) -> None:
        """Portano a decisioni diverse: chi ha perso categorie non conosce tutti
        i tipi di perdita, chi ha perso esempi li conosce e non ne ha campioni."""
        for causa in Omissions._OBBLIGATORI:
            with self.subTest(causa=causa):
                omesse = dict(fedelta_sana()["omesse"])
                omesse[causa] = 3
                fedelta = Fidelity.from_json(fedelta_sana(omesse=omesse))
                self.assertTrue(fedelta.omesse.any)
                self.assertEqual(getattr(fedelta.omesse, causa), 3)

    def test_una_ragione_localizzata_porta_i_due_indici(self) -> None:
        generica = FidelityReason.from_json({"code": "c", "detail": "d"})
        self.assertFalse(generica.localized)
        self.assertIsNone(generica.field_index)

        precisa = FidelityReason.from_json(
            {"code": "c", "detail": "d", "field_index": 2, "layer_index": 0}
        )
        self.assertTrue(precisa.localized)
        self.assertEqual((precisa.field_index, precisa.layer_index), (2, 0))

    def test_ragione_con_classe_arrow_e_localizzazione_opzionale(self) -> None:
        for location in ({}, {"layer_index": 0}, {"field_index": 2},
                         {"layer_index": 0, "field_index": 2}):
            document = dict(code="c", detail="d", type_class="temporal", **location)
            reason = FidelityReason.from_json(document)
            self.assertEqual(reason.type_class, "temporal")
            self.assertEqual(reason.raw, document)
            self.assertEqual(reason.localized, "field_index" in location)
        self.assertIsNone(FidelityReason.from_json(dict(code="c", detail="d")).type_class)
        for value in (None, 3, False, [], {}):
            with self.subTest(value=value), self.assertRaises(ProtocolError):
                FidelityReason.from_json(dict(code="c", detail="d", type_class=value))

    def test_un_campo_mancante_e_un_errore(self) -> None:
        for campo in Fidelity._OBBLIGATORI:
            with self.subTest(campo=campo):
                documento = fedelta_sana()
                del documento[campo]
                with self.assertRaises(ProtocolError):
                    Fidelity.from_json(documento)

    def test_reasons_non_elenco(self) -> None:
        with self.assertRaises(ProtocolError) as preso:
            Fidelity.from_json(fedelta_sana(reasons={}))
        self.assertIn("non un elenco", str(preso.exception))


class LaBustaDiInspect(unittest.TestCase):
    def test_letta_intera(self) -> None:
        esito = Inspect.from_json(inspect_sano())
        self.assertEqual(esito.format.id, "geojson")
        self.assertEqual(esito.layers[0].name, "canonico")
        self.assertEqual(esito.layers[0].geometry.crs_resolution.status, "resolved")

    def test_gli_attributi_sono_i_campi_meno_la_geometria(self) -> None:
        strato = Inspect.from_json(inspect_sano()).layers[0]
        self.assertEqual([c.name for c in strato.attributes], ["codice"])
        self.assertEqual(len(strato.fields), 2)

    def test_un_campo_che_non_c_e_solleva_senza_nomi(self) -> None:
        strato = Inspect.from_json(inspect_sano()).layers[0]
        with self.assertRaises(KeyError) as preso:
            strato.field("inesistente")
        self.assertIsInstance(preso.exception, ResultLookupError)
        self.assertNotIn("codice", str(preso.exception))
        self.assertNotIn("inesistente", str(preso.exception))

    def test_un_layer_che_non_c_e_solleva(self) -> None:
        esito = Inspect.from_json(inspect_sano())
        with self.assertRaises(KeyError) as preso:
            esito.layer("altro-cercato")
        self.assertIsInstance(preso.exception, ResultLookupError)
        self.assertNotIn("canonico", str(preso.exception))
        self.assertNotIn("altro-cercato", str(preso.exception))

    def test_ogni_campo_obbligatorio_mancante_e_un_errore(self) -> None:
        for campo in Inspect._OBBLIGATORI:
            with self.subTest(campo=campo):
                documento = inspect_sano()
                del documento[campo]
                with self.assertRaises(ProtocolError):
                    Inspect.from_json(documento)

    def test_l_errore_dice_dove_manca_il_campo(self) -> None:
        """Un campo mancante in fondo all'albero non deve produrre un messaggio
        che parla della busta intera: chi lo legge deve sapere dove guardare."""
        documento = inspect_sano()
        # `status` e' l'unico campo che `crs_resolution` porta sempre: gli
        # altri mancano legittimamente a una geometria senza CRS.
        del documento["layers"][0]["geometry"]["crs_resolution"]["status"]
        with self.assertRaises(ProtocolError) as preso:
            Inspect.from_json(documento)
        self.assertIn("crs_resolution", str(preso.exception))
        self.assertIn("status", str(preso.exception))

    def test_un_campo_in_piu_resta_leggibile(self) -> None:
        esito = Inspect.from_json(inspect_sano(campo_futuro=1))
        self.assertEqual(esito.raw["campo_futuro"], 1)


class LaBustaDiLayers(unittest.TestCase):
    def test_letta_intera(self) -> None:
        esito = Layers.from_json(layers_sano())
        self.assertEqual(esito.format, "gpkg")
        self.assertEqual(esito.layers[0].field_count, 9)

    def test_il_riassunto_non_promette_uno_schema(self) -> None:
        """`LayerSummary` non e' un `Layer` incompleto: un modello che
        promettesse `fields` vuoti farebbe credere a un layer senza colonne."""
        riassunto = Layers.from_json(layers_sano()).layers[0]
        self.assertIsInstance(riassunto, LayerSummary)
        self.assertFalse(hasattr(riassunto, "fields"))

    def test_format_e_una_stringa_qui_e_un_oggetto_in_inspect(self) -> None:
        """I due campi hanno lo stesso nome e tipi diversi, ed e' il wire a
        volerlo: modellarli uguali avrebbe richiesto di inventare un descrittore
        che questa busta non porta."""
        self.assertIsInstance(Layers.from_json(layers_sano()).format, str)
        self.assertIsInstance(
            Inspect.from_json(inspect_sano()).format, FormatDescriptor
        )

    def test_ogni_campo_obbligatorio_mancante_e_un_errore(self) -> None:
        for campo in Layers._OBBLIGATORI:
            with self.subTest(campo=campo):
                documento = layers_sano()
                del documento[campo]
                with self.assertRaises(ProtocolError):
                    Layers.from_json(documento)



def perdita_sana(**modifiche):
    """Un rapporto di perdita vuoto, nella forma del protocollo corrente."""
    documento = {
        "lossless": True,
        "counts": [],
        "esempi": [],
        "troncato": False,
        "omesse_esatte": True,
        "omesse": {
            "categorie_omesse": 0,
            "ragioni_omesse": 0,
            "esempi_omessi": 0,
            "omesse_per_byte": 0,
        },
    }
    documento.update(modifiche)
    return documento


def consegna_sana(**modifiche):
    """Una consegna Arrow riuscita."""
    documento = {
        "content_type": "application/vnd.apache.arrow.file",
        "interchange_contract": "plenora-arrow-interchange-v1",
        "bytes_written": 5138,
        "publish_outcome": "published",
    }
    documento.update(modifiche)
    return documento


def validazione_sana(**modifiche):
    documento = {
        "status": "ok",
        "protocol_version": 2,
        "contract": "plenora-io-read-result-v1",
        "format": "geojson",
        "layer": strato_sano(),
        "rows_read": 5,
        "batches": 1,
        "truncated": False,
        "fidelity": fedelta_sana(),
        "loss": perdita_sana(),
        # `delivered` c'e' sempre, e vale `None` quando non c'e' stata
        # consegna: l'assenza si legge, non si deduce.
        "delivered": None,
    }
    documento.update(modifiche)
    return documento


class LaBustaDiValidate(unittest.TestCase):
    def test_letta_intera(self) -> None:
        esito = Validation.from_json(validazione_sana())
        self.assertEqual(esito.rows_read, 5)
        self.assertEqual(esito.batches, 1)
        self.assertEqual(esito.layer.name, "canonico")
        self.assertTrue(esito.complete)

    def test_completo_e_il_contrario_di_troncato(self) -> None:
        """Il nome positivo e' quello che si scrive in un `if`: `if complete`
        invece di `if not truncated`, che si legge male e si nega peggio."""
        self.assertFalse(Validation.from_json(validazione_sana(truncated=True)).complete)

    def test_non_porta_righe(self) -> None:
        """La busta conta e non consegna: se un giorno portasse dati, questo
        modello li butterebbe via in silenzio e la sonda lo direbbe."""
        esito = Validation.from_json(validazione_sana())
        self.assertFalse(hasattr(esito, "rows"))
        self.assertFalse(hasattr(esito, "data"))
        self.assertNotIn("rows", esito.raw)

    def test_ogni_campo_obbligatorio_mancante_e_un_errore(self) -> None:
        for campo in Validation._OBBLIGATORI:
            with self.subTest(campo=campo):
                documento = validazione_sana()
                del documento[campo]
                with self.assertRaises(ProtocolError):
                    Validation.from_json(documento)


class IModelliSeguonoIlContratto(unittest.TestCase):
    """La controprova che il gate `check_sdk_python.py` fa da fuori.

    Vive anche qui perche' l'SDK dev'essere verificabile da chi lo installa,
    senza gli script di questo repository: `sdk/python` e' un pacchetto, e un
    pacchetto porta con se' le prove di cio' che afferma.
    """

    def struttura(self, prefisso: str) -> dict[str, bool]:
        manifesto = leggi_json_controllo(CONTRATTO)
        struttura = manifesto["envelopes"]["catalog"]["struttura"]
        fuori = {}
        for percorso, voce in struttura.items():
            if not percorso.startswith(prefisso + "."):
                continue
            resto = percorso[len(prefisso) + 1 :]
            if "." in resto or "[]" in resto or "{}" in resto:
                continue
            fuori[resto] = bool(voce["sempre"])
        return fuori

    @serve_il_repository
    def test_il_driver_espone_i_campi_che_il_protocollo_dichiara(self) -> None:
        """`Driver` e' un `FormatDescriptor` piu' i due campi del catalogo.

        La somma delle due tuple e' cio' che il protocollo dichiara sotto
        `.drivers[]`: e' la stessa affermazione che il gate fa da fuori, e vive
        anche qui perche' l'SDK dev'essere verificabile da chi lo installa,
        senza gli script di questo repository.
        """
        attesi = {c for c, sempre in self.struttura(".result.drivers[]").items() if sempre}
        self.assertEqual(set(FormatDescriptor._OBBLIGATORI) | set(Driver._PROPRI), attesi)

    @serve_il_repository
    def test_il_descrittore_di_inspect_e_quello_del_catalogo(self) -> None:
        """I due campi del catalogo sono **esattamente** la differenza.

        Se un giorno `inspect` portasse un campo che il catalogo non ha, questo
        modello unico direbbe una cosa falsa: sarebbero due tipi diversi con lo
        stesso nome.
        """
        manifesto = leggi_json_controllo(CONTRATTO)

        def immediati(busta: str, prefisso: str) -> set[str]:
            struttura = manifesto["envelopes"][busta]["struttura"]
            fuori = set()
            for percorso in struttura:
                if not percorso.startswith(prefisso + "."):
                    continue
                resto = percorso[len(prefisso) + 1 :]
                if "." not in resto and "[]" not in resto:
                    fuori.add(resto)
            return fuori

        del_catalogo = immediati("catalog", ".result.drivers[]")
        di_inspect = immediati("inspect", ".result.format")
        self.assertEqual(del_catalogo - di_inspect, set(Driver._PROPRI))
        self.assertEqual(di_inspect, set(FormatDescriptor._OBBLIGATORI))

    @serve_il_repository
    def test_il_catalogo_espone_i_campi_che_il_protocollo_dichiara(self) -> None:
        # `.result`: e' li' che il protocollo mette i dati dell'operazione, e
        # il modello descrive il risultato, non la busta che lo trasporta.
        attesi = {c for c, sempre in self.struttura(".result").items() if sempre}
        self.assertEqual(set(Catalog._OBBLIGATORI), attesi)


if __name__ == "__main__":
    unittest.main()


class StratiSenzaGeometriaOSenzaCrs(unittest.TestCase):
    """Le forme che il binario emette e che il protocollo ammette.

    `layers[].geometry` e' `null` per un layer senza geometria; `crs` e' `null`
    e `crs_resolution` porta il solo `status` per una geometria senza CRS
    (schema `plenora-io-inspect-v1`: `geometry` e' `object|null`,
    `crs_resolution` pretende soltanto `status`). L'SDK alzava `ProtocolError`
    su entrambe, mentre il binario le legge e le scrive. Trovato dalla suite di
    interoperabilita' (`io-sdk-senza-geometria`); i documenti qui sono quelli
    che `plenora-io inspect` rende sui vettori `tipi_comuni` e `geo_senza_crs`.
    """

    SENZA_GEOMETRIA = {"status": {"readable": True}, "fields": [{"geometry": False, "name": "id", "nullable": False,
                                   "type": "Int64", "metadata": {}}],
                       "geometry": None, "id": 0, "name": "tipi_comuni", "metadata": {}}
    SENZA_CRS = {"status": {"readable": True}, "fields": [{"geometry": True, "name": "geom", "nullable": True,
                             "type": "Binary", "metadata": {}}],
                 "geometry": {"crs": None, "crs_resolution": {"status": "missing"},
                              "kind": "Unresolved", "name": "geom"},
                 "id": 0, "name": "geo_senza_crs", "metadata": {}}

    def test_un_layer_senza_geometria_si_legge(self) -> None:
        strato = Inspect.from_json(inspect_sano(layers=[self.SENZA_GEOMETRIA])).layers[0]
        self.assertIsNone(strato.geometry)
        self.assertEqual([c.name for c in strato.attributes], ["id"])

    def test_una_geometria_senza_crs_si_legge(self) -> None:
        strato = Inspect.from_json(inspect_sano(layers=[self.SENZA_CRS])).layers[0]
        self.assertIsNone(strato.geometry.crs)
        self.assertEqual(strato.geometry.crs_resolution.status, "missing")
        self.assertIsNone(strato.geometry.crs_resolution.id)
        self.assertIsNone(strato.geometry.crs_resolution.axis_order)

    def test_un_riassunto_senza_crs_si_legge(self) -> None:
        voce = {"id": 0, "name": "tipi_comuni", "field_count": 1, "status": {"readable": True}, "geometry_crs": None}
        self.assertIsNone(Layers.from_json(layers_sano(layers=[voce])).layers[0].geometry_crs)

    def test_lo_stato_resta_obbligatorio(self) -> None:
        """La tolleranza e' quella del protocollo, non di piu': senza `status`
        i tre stati di ARROW-007 non si distinguono."""
        senza_stato = {**self.SENZA_CRS, "geometry": {**self.SENZA_CRS["geometry"],
                                                      "crs_resolution": {}}}
        with self.assertRaises(ProtocolError):
            Inspect.from_json(inspect_sano(layers=[senza_stato]))

    def test_un_crs_di_tipo_sbagliato_resta_un_errore(self) -> None:
        sbagliato = {**self.SENZA_CRS, "geometry": {**self.SENZA_CRS["geometry"], "crs": 4326}}
        with self.assertRaises(ProtocolError):
            Inspect.from_json(inspect_sano(layers=[sbagliato]))


def busta_errore_sana(codice: str, categoria: str) -> dict:
    """La busta d'errore che `inspect` mette in `status.error` di un layer rifiutato."""
    return {
        "status": "error",
        "protocol_version": 2,
        "contract": "plenora-error-v1",
        "error": {
            "code": codice,
            "category": categoria,
            "phase": "validate",
            "remote_effect": "none",
            "retry": {"kind": "never"},
            "message": "la sorgente non dichiara il CRS della geometria",
        },
    }


class ProposteERigheStimate(unittest.TestCase):
    """L-IO3 (11.0.0): `proposals` e `row_estimate` per layer.

    Sono chiavi nuove e opzionali del contratto `plenora-io-inspect-v1`: una
    busta di una 10.0.x non le porta, e il modello le riempie con il vuoto
    (`Proposals()`, `None`) senza alzare. Quando ci sono, hanno la forma che lo
    schema dichiara, e un tipo sbagliato e' `ProtocolError` come per ogni
    altro campo.
    """

    RIFIUTATO = {
        "status": {"readable": False, "error": busta_errore_sana("CRS_REQUIRED", "crs")},
        "fields": [{"geometry": True, "name": "geometry", "nullable": True, "type": "Binary", "metadata": {}},
                   {"geometry": False, "name": "nome", "nullable": True, "type": "Utf8", "metadata": {}}],
        "geometry": {"crs": None, "crs_resolution": {"status": "missing"}, "kind": "Unresolved",
                     "name": "geometry"},
        "id": 0, "name": "punti", "metadata": {},
        "proposals": {"crs": [{"id": "EPSG:4326", "reason": "geographic_extent"}],
                      "dbf_encoding": [{"encoding": "windows-1252", "reason": "declared"},
                                       {"encoding": "iso-8859-1", "reason": "exact_decode"}],
                      "geometry": [{"options": {"x_column": "lon", "y_column": "lat"},
                                    "reason": "name_and_type"}]},
        "row_estimate": {"rows": 2, "source": "exact"},
    }

    def test_le_proposte_e_le_righe_si_leggono(self) -> None:
        strato = Inspect.from_json(inspect_sano(layers=[self.RIFIUTATO])).layers[0]
        self.assertFalse(strato.status["readable"])
        self.assertFalse(strato.proposals.empty)
        self.assertEqual([(c.id, c.reason) for c in strato.proposals.crs],
                         [("EPSG:4326", "geographic_extent")])
        self.assertEqual([c.encoding for c in strato.proposals.dbf_encoding],
                         ["windows-1252", "iso-8859-1"])
        self.assertEqual(strato.proposals.dbf_encoding[0].reason, "declared")
        self.assertEqual(dict(strato.proposals.geometry[0].options),
                         {"x_column": "lon", "y_column": "lat"})
        self.assertEqual(strato.proposals.geometry[0].reason, "name_and_type")
        self.assertEqual((strato.row_estimate.rows, strato.row_estimate.source), (2, "exact"))

    def test_una_busta_senza_le_chiavi_nuove_ha_il_vuoto(self) -> None:
        vecchio = {chiave: valore for chiave, valore in self.RIFIUTATO.items()
                   if chiave not in ("proposals", "row_estimate")}
        strato = Inspect.from_json(inspect_sano(layers=[vecchio])).layers[0]
        self.assertTrue(strato.proposals.empty)
        self.assertEqual(list(strato.proposals.crs), [])
        self.assertIsNone(strato.row_estimate)
        nullo = {**vecchio, "row_estimate": None, "proposals": {"crs": [], "dbf_encoding": [], "geometry": []}}
        strato = Inspect.from_json(inspect_sano(layers=[nullo])).layers[0]
        self.assertIsNone(strato.row_estimate)
        self.assertTrue(strato.proposals.empty)

    def test_una_forma_sbagliata_e_un_errore_di_protocollo(self) -> None:
        for guasto in (
            {"row_estimate": {"rows": "2", "source": "exact"}},
            {"row_estimate": 2},
            {"proposals": {"crs": [], "dbf_encoding": []}},
            {"proposals": {"crs": [{"id": "EPSG:4326"}], "dbf_encoding": [], "geometry": []}},
            {"proposals": {"crs": [], "dbf_encoding": [],
                           "geometry": [{"options": {"x_column": 1}, "reason": "name_and_type"}]}},
        ):
            with self.assertRaises(ProtocolError, msg=repr(guasto)):
                Inspect.from_json(inspect_sano(layers=[{**self.RIFIUTATO, **guasto}]))
