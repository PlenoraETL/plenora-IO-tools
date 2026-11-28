#!/usr/bin/env python3
"""Le buste che il manifesto v2 descrive sono quelle che il binario emette.

# Che cosa protegge

`release/cli-protocol-v2.json` e' il contratto su cui un consumatore scrive il
proprio parser. Fino a questo gate ne descriveva il **primo livello**: per
`read`, nove chiavi; per `convert`, quattordici. Sotto quelle chiavi c'e' tutto
il resto -- `layer.geometry.crs_resolution.definition_format`, gli indici
opzionali di una ragione, la forma di un esempio di perdita -- e nessuna riga
del contratto lo diceva.

Un consumatore che scrive il proprio tipo su quel documento lo deriva percio'
dall'osservazione, cioe' dagli esempi che ha visto passare. Il contratto non
gliene risponde, e il giorno in cui un campo cambia forma nessuno dei due se ne
accorge: il manifesto non lo nominava, e le sonde della CLI verificano che i
campi dichiarati **ci siano**, non che non ce ne siano altri.

# Perche' esegue il binario

Le sonde di `plenora-io-tools` costruiscono le buste in-process. E' utile e non
e' la stessa cosa: verificano che una funzione produca un documento, non che il
comando che un utente digita lo consegni. Fra le due c'e' il dispatch, la scelta
del protocollo, la scrittura su stdout invece che su stderr e il codice
d'uscita.

Questo gate esegue il **binario compilato** su fixture versionate e legge cio'
che esce dai due flussi. E' la sola forma in cui l'affermazione «la CLI emette
questo» si puo' verificare invece di dedurla.

# Il confronto e' nei due versi, e sono due difetti diversi

* un percorso **osservato e non dichiarato** e' un campo che il prodotto emette
  e il contratto non promette. E' il verso che protegge chi legge: consuma un
  campo che nessuno si e' impegnato a mantenere;
* un percorso **dichiarato e non osservato** e' una promessa che nessuna
  esecuzione onora. Puo' voler dire che il campo e' sparito dal codice, o che
  la matrice non lo raggiunge piu': in entrambi i casi il contratto afferma
  qualcosa che nessuno sta verificando.

Il secondo verso e' quello che rende la matrice onesta. Senza, si potrebbe
dichiarare qualunque cosa e non esercitarla mai.

# `sempre` e' esatto, non un minimo

Un percorso e' dichiarato `sempre: true` quando compare in **ogni** busta di
quel contratto che la matrice produce, `false` quando in almeno una manca. Il
gate pretende che la dichiarazione coincida con l'osservazione, nei due sensi.

Dichiarare `false` un campo che c'e' sempre sarebbe un'affermazione piu' debole
del vero -- non falsa -- e proprio per questo lascerebbe passare in silenzio il
giorno in cui il campo diventasse davvero condizionale. La coerenza esatta
costringe invece la matrice a contenere il caso che rende un campo opzionale, o
a non dichiararlo tale.

# Che cosa non guarda

I **valori**. Che `status` sia una stringa lo dice questo gate; che valga `ok` o
`error` lo dicono le sonde della CLI e il vocabolario chiuso dei contratti. Qui
si confronta la forma, e allargarlo ai valori gli darebbe il credito di
verifiche che non fa.

Non guarda nemmeno se la matrice **basti**. Che ogni busta possibile sia
rappresentata non e' dimostrabile da qui: si dimostra che cio' che la matrice
raggiunge e cio' che il contratto dichiara sono la stessa cosa. Il resto lo
tiene il verso inverso, che rende visibile ogni dichiarazione non esercitata.
"""

from __future__ import annotations

import argparse
from contextlib import closing
import json
import os
import shutil
import sqlite3
import subprocess
import sys
import tempfile
from pathlib import Path
from typing import Any

try:
    from . import strict_json
except ImportError:
    import strict_json

ROOT = Path(__file__).resolve().parents[1]
CONTRATTO = ROOT / "release" / "cli-protocol-v2.json"
FIXTURE = ROOT / "crates" / "plenora-io-tools" / "tests" / "fixtures"
CANONICHE = FIXTURE / "canoniche"
OSTILI = FIXTURE / "ostili"

#: I nomi JSON dei tipi, dai tipi Python in cui `json` li decodifica.
#:
#: `bool` prima di `int`: in Python un booleano **e'** un intero, e l'ordine di
#: un dizionario per tipo non lo distinguerebbe.
def _tipo(valore: Any) -> str:
    if valore is None:
        return "null"
    if isinstance(valore, bool):
        return "boolean"
    if isinstance(valore, int):
        return "integer"
    if isinstance(valore, float):
        return "number"
    if isinstance(valore, str):
        return "string"
    if isinstance(valore, list):
        return "array"
    return "object"


#: Gli oggetti le cui **chiavi sono dati**, non contratto.
#:
#: `row_diagnostics.counts` associa una causa al proprio conteggio, e le cause
#: le decide il driver che ha respinto la riga: `kml.invalid_placemark` oggi,
#: un'altra domani, e nessuna delle due e' una promessa del wire. Esplorarle
#: come si esplora un oggetto normale metterebbe un dato dentro il contratto --
#: il manifesto dichiarerebbe che esiste la chiave `kml.invalid_placemark` --
#: e il gate diventerebbe rosso al primo file che ne porta un'altra.
#:
#: Collassano percio' su `{}`, come gli elementi di un array su `[]`: il
#: contratto dice che c'e' una mappa e di che tipo sono i suoi valori, e i nomi
#: delle chiavi li governa il vocabolario delle cause, che sta altrove.
#: `.error.details.row_diagnostics.counts` e non `.error.row_diagnostics.counts`:
#: la diagnostica di riga sta sotto `details`, che e' dove
#: ROW-DIAGNOSTICS-1.0 la mette quando la busta usa `error-v1.schema.json`.
#:
#: I `metadata` Arrow di layer e di campo (L-IO7) sono mappe per la stessa
#: ragione: le chiavi sono il vocabolario dei metadati Arrow (`plenora.*`,
#: `gpkg.*`, `ARROW:extension:name`, alias e domini), governato dai registri
#: degli ingressi Arrow e dagli schemi, non dal wire. Dichiararle una per una
#: qui farebbe rosso il gate a ogni chiave nuova di un driver.
MAPPE: frozenset[str] = frozenset(
    {
        ".error.details.row_diagnostics.counts",
        ".result.layer.metadata",
        ".result.layer.fields[].metadata",
        ".result.layers[].metadata",
        ".result.layers[].fields[].metadata",
    }
)


def forma(valore: Any, prefisso: str = "", out: dict[str, set[str]] | None = None):
    """I percorsi di un documento, con i tipi osservati a ciascuno.

    Gli elementi di un array collassano su un unico percorso `[]`: il contratto
    parla del **tipo** dell'elemento, non della sua posizione, e distinguere
    `layers[0]` da `layers[1]` produrrebbe una struttura che dipende da quante
    righe aveva la fixture. Le chiavi degli oggetti elencati in `MAPPE`
    collassano su `{}` per la stessa ragione.
    """
    if out is None:
        out = {}
    if isinstance(valore, dict):
        for chiave, dentro in valore.items():
            percorso = f"{prefisso}{{}}" if prefisso in MAPPE else f"{prefisso}.{chiave}"
            out.setdefault(percorso, set()).add(_tipo(dentro))
            forma(dentro, percorso, out)
    elif isinstance(valore, list):
        for dentro in valore:
            percorso = f"{prefisso}[]"
            out.setdefault(percorso, set()).add(_tipo(dentro))
            forma(dentro, percorso, out)
    return out


#: I casi che la matrice esegue, e che cosa ciascuno esiste per raggiungere.
#:
#: Non e' un elenco di comandi: e' l'insieme che rende **esatta** la colonna
#: `sempre`. Ogni caso qui sta perche' porta una busta che gli altri non
#: portano -- un campo condizionale presente o assente, un flusso invece
#: dell'altro -- e toglierne uno sposta una dichiarazione da `false` a `true`,
#: che il gate vede.
#:
#: `busta` dice quale documento il caso deve produrre, ed e' verificato. Senza,
#: una fixture cancellata farebbe uscire una busta d'**errore** al posto di
#: quella attesa, e il gate resterebbe verde: la busta d'errore e' dichiarata
#: come le altre, quindi tutti i suoi percorsi tornerebbero. Il caso sparirebbe
#: dalla matrice in silenzio, e con lui la copertura che porta.
MATRICE: tuple[dict[str, Any], ...] = (
    {"nome": "recognize-shp", "busta": "plenora-io-recognize-v1",
     "argomenti": ["recognize", "{canoniche}/canonico_punti.shp"],
     "perche": "Riconoscimento dai byte e dal nome, senza apertura driver."},
    {"nome": "recognize-unknown", "busta": "plenora-io-recognize-v1",
     "argomenti": ["recognize", "{uscita}/unknown.bin"],
     "perche": "Nessun formato dai byte o dal nome: null esplicito."},
    {"nome": "inspect-proposals", "busta": "plenora-io-inspect-v1",
     "argomenti": ["inspect", "{uscita}/native-field.csv", "--opt", "wkt_column=shape"],
     "perche": "Inspect tollerante senza CRS, proposte geometriche senza applicarle."},
    {"nome": "inspect-dbf-undecidable", "busta": "plenora-io-inspect-v1",
     "argomenti": ["inspect", "{uscita}/no-crs.shp", "--limit", "1"],
     "perche": "Codifica indecidibile e conteggio da header, CRS proposto dal bbox."},

    {"nome": "read-native-field-index", "busta": "plenora-io-read-result-v2",
     "argomenti": ["read", "{uscita}/native-field.csv", "--opt", "wkt_column=shape", "--assume-crs", "EPSG:4326"],
     "perche": "Il nome della colonna WKT consumata cambia: esempio nativo con field_index."},
    {"nome": "convert-native-field-index", "busta": "plenora-io-convert-v1",
     "argomenti": ["convert", "{uscita}/native-field.csv", "{uscita}/native-field.arrow", "--from", "csv", "--to", "ipc", "--in-opt", "wkt_column=shape", "--assume-crs", "EPSG:4326"],
     "perche": "Perdita di lettura nativa con indice di campo nella conversione."},

    {
        "nome": "catalogo",
        "busta": "plenora-io-catalog-v2",
        "argomenti": ["catalog"],
        "perche": "l'unica busta del comando: non prende argomenti.",
    },
    {
        "nome": "inspect-geojson",
        "busta": "plenora-io-inspect-v1",
        "argomenti": ["inspect", "{canoniche}/canonico.geojson"],
        "perche": "un descrittore con CRS fisso e un layer con geometria.",
    },
    {
        "nome": "inspect-gpkg",
        "busta": "plenora-io-inspect-v1",
        "argomenti": ["inspect", "{canoniche}/canonico.gpkg"],
        "perche": (
            "un descrittore con CRS incorporato e opzioni di formato diverse: "
            "il descrittore e' lo stesso tipo del catalogo, e un solo driver "
            "non ne esercita i rami."
        ),
    },
    {
        "nome": "inspect-shp",
        "busta": "plenora-io-inspect-v1",
        "argomenti": [
            "inspect",
            "{canoniche}/canonico_punti.shp",
            "--assume-crs",
            "EPSG:3003",
        ],
        "perche": (
            "l'unico descrittore con limiti di nome interi: il DBF li ha, e "
            "senza questo caso `field_names.max_bytes` uscirebbe solo `null`. "
            "`--assume-crs` e' necessario e non incidentale: il `.prj` di "
            "questa fixture porta una definizione senza autorita', e il driver "
            "rifiuta chiuso invece di indovinare un codice EPSG. E' una "
            "decisione di prodotto, non un difetto da aggirare qui."
        ),
    },
    {
        "nome": "inspect-parquet",
        "busta": "plenora-io-inspect-v1",
        "argomenti": ["inspect", "{canoniche}/canonico.parquet"],
        "perche": (
            "l'unico descrittore che dichiara una versione di specifica: senza, "
            "`spec_version_supported` uscirebbe solo `null`."
        ),
    },
    {
        "nome": "inspect-senza-geometria",
        "busta": "plenora-io-inspect-v1",
        "argomenti": ["inspect", "{canoniche}/canonico_senza_geometria.arrow"],
        "perche": (
            "un layer senza colonna geometrica: `layers[].geometry` e' `null`. "
            "Senza questo caso il manifesto dichiarava `geometry` sempre un "
            "oggetto, e l'SDK Python rifiutava con `ProtocolError` un layer che "
            "il binario legge e scrive (suite di interoperabilita', lacuna "
            "`io-sdk-senza-geometria`)."
        ),
    },
    {
        "nome": "inspect-senza-crs",
        "busta": "plenora-io-inspect-v1",
        "argomenti": ["inspect", "{canoniche}/canonico_senza_crs.arrow"],
        "perche": (
            "una geometria senza CRS: `crs` e' `null` e `crs_resolution` porta "
            "il solo `status: missing`, come lo schema `plenora-io-inspect-v1` "
            "ammette. Stessa lacuna del caso precedente."
        ),
    },
    {
        "nome": "layers-senza-crs",
        "busta": "plenora-io-layers-v1",
        "argomenti": ["layers", "{canoniche}/canonico_senza_crs.arrow"],
        "perche": "il riassunto di un layer senza CRS: `geometry_crs` e' `null`.",
    },
    {
        "nome": "read-senza-geometria",
        "busta": "plenora-io-read-result-v2",
        "argomenti": ["read", "{canoniche}/canonico_senza_geometria.arrow"],
        "perche": "la lettura di un layer senza geometria: `layer.geometry` e' `null`.",
    },
    {
        "nome": "read-senza-crs",
        "busta": "plenora-io-read-result-v2",
        "argomenti": ["read", "{canoniche}/canonico_senza_crs.arrow"],
        "perche": "la lettura di una geometria senza CRS.",
    },
    {
        "nome": "layers-gpkg",
        "busta": "plenora-io-layers-v1",
        "argomenti": ["layers", "{canoniche}/canonico.gpkg"],
        "perche": "il riassunto per layer, che non porta i campi.",
    },
    {
        "nome": "layers-geojson",
        "busta": "plenora-io-layers-v1",
        "argomenti": ["layers", "{canoniche}/canonico.geojson"],
        "perche": "lo stesso comando su un formato a layer unico.",
    },
    {
        "nome": "read-geojson",
        "busta": "plenora-io-read-result-v2",
        "argomenti": ["read", "{canoniche}/canonico.geojson"],
        "perche": "una lettura intera: `truncated` falso.",
    },
    {
        "nome": "read-con-consegna",
        "busta": "plenora-io-read-result-v2",
        "argomenti": [
            "read",
            "{canoniche}/canonico.geojson",
            "--output",
            "{uscita}/consegnato.arrow",
        ],
        "perche": (
            "la forma che **consegna**: e' l'unico caso che porta `delivered` "
            "non nullo, e senza di esso il contratto descriverebbe una lettura "
            "che non restituisce mai i dati -- che e' cio' che `io.read` era "
            "fino alla 4.0.0."
        ),
    },
    {
        "nome": "read-troncato",
        "busta": "plenora-io-read-result-v2",
        "argomenti": ["read", "{canoniche}/canonico.geojson", "--limit", "1"],
        "perche": (
            "`truncated` vero. E' l'unico caso che lo porta: senza, il campo "
            "sarebbe dichiarato su un solo valore osservato."
        ),
    },
    {
        "nome": "read-parquet",
        "busta": "plenora-io-read-result-v2",
        "argomenti": ["read", "{canoniche}/canonico_pieno.parquet"],
        "perche": "uno schema piu' ricco, e un CRS risolto per identificatore.",
    },
    {
        "nome": "write-csv",
        "busta": "plenora-io-write-result-v2",
        "argomenti": [
            "write",
            "{uscita}/consegnato.arrow",
            "{uscita}/pubblicato.csv",
            "--to",
            "csv",
        ],
        "perche": (
            "la pubblicazione di un dataset Arrow in un formato che perde "
            "qualcosa: e' il caso che porta le tre fedelta' con valori "
            "**diversi**, ed e' l'unico modo in cui il contratto puo' dire "
            "che sono tre e non una ripetuta. L'ingresso e' il file che "
            "`read-con-consegna` ha prodotto: le due buste descrivono i due "
            "capi della stessa catena."
        ),
    },
    {
        "nome": "write-geojson",
        "busta": "plenora-io-write-result-v2",
        "argomenti": [
            "write",
            "{uscita}/consegnato.arrow",
            "{uscita}/pubblicato.geojson",
            "--to",
            "geojson",
        ],
        "perche": (
            "un secondo sink, perche' `format` e `layers[].name` non siano "
            "dichiarati su un solo valore osservato."
        ),
    },
    {
        "nome": "convert-geojson-csv",
        "busta": "plenora-io-convert-v1",
        "argomenti": [
            "convert",
            "{canoniche}/canonico.geojson",
            "{uscita}/da-geojson.csv",
            "--from",
            "geojson",
            "--to",
            "csv",
        ],
        "perche": (
            "una conversione pubblicata con perdita in scrittura: e' il caso "
            "che porta `write_loss.counts` ed `esempi` non vuoti, e le ragioni "
            "con `field_index` e `layer_index`."
        ),
    },
    {
        "nome": "convert-geojson-geojson",
        "busta": "plenora-io-convert-v1",
        "argomenti": [
            "convert",
            "{canoniche}/canonico.geojson",
            "{uscita}/da-geojson.geojson",
            "--from",
            "geojson",
            "--to",
            "geojson",
        ],
        "perche": (
            "il giro GeoJSON dichiara anche le normalizzazioni dello schema nativo."
        ),
    },
    {
        "nome": "write-ipc-lossless",
        "busta": "plenora-io-write-result-v2",
        "argomenti": ["write", "{canoniche}/canonico_senza_geometria.arrow", "{uscita}/lossless.arrow", "--to", "ipc"],
        "perche": "Una scrittura senza perdite esercita conteggi e ragioni vuoti.",
    },
    {
        "nome": "convert-ipc-lossless",
        "busta": "plenora-io-convert-v1",
        "argomenti": ["convert", "{canoniche}/canonico_senza_geometria.arrow", "{uscita}/lossless-convert.arrow", "--from", "ipc", "--to", "ipc"],
        "perche": "Una conversione senza perdite esercita conteggi e ragioni vuoti.",
    },
    {'nome': 'write-property-plan', 'busta': 'plenora-io-write-result-v2', 'argomenti': ['write', '{proprieta}', '{uscita}/property-plan.gpkg', '--to', 'gpkg'], 'perche': 'IO-a: inventario completo per campo/chiave, valori nullable e provenienza write/source_write.'},
    {'nome': 'read-property-plan', 'busta': 'plenora-io-read-result-v2', 'argomenti': ['read', '{uscita}/property-plan.gpkg'], 'perche': 'IO-a: inventario completo per campo/chiave, valori nullable e provenienza write/source_write.'},
    {'nome': 'convert-property-write', 'busta': 'plenora-io-convert-v1', 'argomenti': ['convert', '{proprieta}', '{uscita}/converted-property.gpkg', '--from', 'ipc', '--to', 'gpkg'], 'perche': 'IO-a: inventario completo per campo/chiave, valori nullable e provenienza write/source_write.'},
    {'nome': 'convert-property-read', 'busta': 'plenora-io-convert-v1', 'argomenti': ['convert', '{uscita}/property-plan.gpkg', '{uscita}/property-read.arrow', '--from', 'gpkg', '--to', 'ipc'], 'perche': 'IO-a: inventario completo per campo/chiave, valori nullable e provenienza write/source_write.'},
    {"nome": "write-type-class", "busta": "plenora-io-write-result-v2",
     "argomenti": ["write", "{uscita}/native-field.arrow", "{uscita}/type-class.xlsx", "--to", "xls"],
     "perche": "Interi ricostruiti come Float64: esempio di perdita con type_class."},
    {"nome": "convert-type-class", "busta": "plenora-io-convert-v1",
     "argomenti": ["convert", "{uscita}/native-field.csv", "{uscita}/type-class-convert.xlsx", "--from", "csv", "--to", "xls", "--in-opt", "wkt_column=shape", "--assume-crs", "EPSG:4326"],
     "perche": "Coercizione numerica verificata sul writer XLSX."},
    {
        "nome": "errore-semplice",
        "busta": "plenora-error-v1",
        "argomenti": ["read", "{uscita}/non-esiste.geojson"],
        "perche": "la busta d'errore nella sua forma minima: sei chiavi.",
    },
    {
        "nome": "errore-capability",
        "busta": "plenora-error-v1",
        "argomenti": ["read", "{uscita}/vista.gpkg", "--layer", "0"],
        "perche": "Il motivo tipizzato del rifiuto in details.capability_reason.",
    },
    {
        "nome": "layers-xlsx",
        "busta": "plenora-io-layers-v1",
        "argomenti": ["layers", "{canoniche}/canonico.xlsx", "--assume-crs", "EPSG:3003", "--opt", "wkt_column=geometry"],
        "perche": "La visibilita del foglio nello stato dell'oggetto.",
    },
    {
        "nome": "inspect-xlsx",
        "busta": "plenora-io-inspect-v1",
        "argomenti": ["inspect", "{canoniche}/canonico.xlsx", "--assume-crs", "EPSG:3003", "--opt", "wkt_column=geometry"],
        "perche": "La visibilita del foglio nello stato dell'oggetto.",
    },
    {
        "nome": "errore-con-diagnostica-di-riga",
        "busta": "plenora-error-v1",
        "argomenti": ["read", "{ostili}/lettura.kml", "--layer", "3"],
        "perche": (
            "la busta d'errore con `row_diagnostics`, la settima chiave. Il "
            "manifesto affermava sei chiavi «e nessuna in piu'»: questo caso "
            "e' la ragione per cui l'affermazione non reggeva."
        ),
    },
    {
        "nome": "errore-d-uso",
        "busta": "plenora-error-v1",
        "argomenti": ["--opzione-che-non-esiste"],
        "perche": "la via d'uso, che passa da `usage_err` e non da `map_err`.",
    },
    {
        "nome": "capabilities",
        "busta": "plenora-capabilities-v2",
        "argomenti": ["capabilities", "--format", "json"],
        "perche": (
            "la settima busta, e la sola il cui contratto non e' nostro: lo "
            "schema del documento capability vive in `plenora-contracts` e altri "
            "componenti emettono lo stesso. E' la busta che dice quali "
            "operazioni l'artefatto espone, e una busta non censita e' "
            "precisamente cio' che questo gate esiste per escludere."
        ),
    },
    {
        "nome": "versione",
        "busta": "plenora-io-version-v2",
        "argomenti": ["--version", "--format", "json"],
        "perche": (
            "la sesta busta su stdout. Era l'unica **senza** `contract` ne' "
            "`protocol_version`: si leggeva prima di sapere con quale "
            "protocollo si stesse parlando, e il manifesto la dichiarava a "
            "schema chiuso proprio per questo. CLI 2.0 chiede invece che anche "
            "la scoperta passi dalla busta comune, e ora ce l'ha come le altre."
        ),
    },
)


def binario() -> str:
    """Il binario da esercitare: quello indicato, o quello appena costruito.

    `cargo build` e' eseguito qui invece che pretendere un artefatto gia'
    pronto, perche' un gate che verifica «cio' che il binario emette» non puo'
    dipendere da chi lo ha costruito e quando.
    """
    indicato = os.environ.get("PLENORA_IO_BIN")
    if indicato:
        return indicato

    esito = subprocess.run(
        [
            "cargo",
            "build",
            "-p",
            "plenora-io-tools",
            "--message-format=json-render-diagnostics",
        ],
        cwd=ROOT,
        capture_output=True,
        text=True,
        check=False,
    )
    if esito.returncode != 0:
        raise SystemExit(f"il binario non si costruisce:\n{esito.stderr}")
    for riga in esito.stdout.splitlines():
        try:
            messaggio = json.loads(riga)
        except json.JSONDecodeError:
            continue
        if (
            messaggio.get("reason") == "compiler-artifact"
            and messaggio.get("target", {}).get("name") == "plenora-io"
            and messaggio.get("executable")
        ):
            return messaggio["executable"]
    raise SystemExit("cargo non ha dichiarato l'eseguibile di plenora-io")


def esegui(percorso_binario: str, uscita: Path) -> list[dict[str, Any]]:
    """La matrice, eseguita. Ogni caso torna con la busta che ha prodotto.

    La busta e' cercata su **stdout e poi stderr**, nell'ordine in cui il
    protocollo le colloca: il successo va su stdout, l'errore su stderr. Un
    caso che non produce JSON su nessuno dei due e' un difetto e viene detto,
    non saltato.
    """
    (uscita / "native-field.csv").write_text("shape,name,value\nPOINT (1 2),x,1\n", encoding="utf8")
    (uscita / "unknown.bin").write_bytes(b"unknown")
    point = uscita / 'point.geojson'
    point.write_text(json.dumps({'type': 'FeatureCollection', 'features': [
        {'type': 'Feature', 'properties': {'name': 'sample'},
         'geometry': {'type': 'Point', 'coordinates': [1, 2]}}]}), encoding='utf-8')
    subprocess.run([percorso_binario, 'convert', str(point), str(uscita / 'no-crs.shp'),
                    '--from', 'geojson', '--to', 'shp', '--out-opt', 'publish_mode=loose_shapefile_set'],
                   cwd=ROOT, check=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    (uscita / 'no-crs.prj').unlink()
    (uscita / "no-crs.cpg").write_text("unknown-codepage", encoding="ascii")
    vista = uscita / "vista.gpkg"
    shutil.copyfile(CANONICHE / "canonico.gpkg", vista)
    with closing(sqlite3.connect(vista)) as conn:
        conn.execute('CREATE VIEW "000_vista" AS SELECT * FROM gpkg_contents')
        conn.commit()
    sostituzioni = {
        "canoniche": CANONICHE.as_posix(),
        "ostili": OSTILI.as_posix(),
        "uscita": uscita.as_posix(),
        "proprieta": (ROOT / "sdk/python/tests/fixtures/property_plan.arrow").as_posix(),
    }
    osservazioni = []
    for caso in MATRICE:
        argomenti = [a.format(**sostituzioni) for a in caso["argomenti"]]
        esito = subprocess.run(
            [percorso_binario, *argomenti],
            cwd=ROOT,
            capture_output=True,
            text=True,
            check=False,
        )
        documento = None
        flusso = None
        for nome, testo in (("stdout", esito.stdout), ("stderr", esito.stderr)):
            if not testo.strip():
                continue
            try:
                documento = json.loads(testo)
                flusso = nome
                break
            except json.JSONDecodeError:
                continue
        osservazioni.append(
            {
                "caso": caso["nome"],
                "attesa": caso["busta"],
                "argomenti": argomenti,
                "exit": esito.returncode,
                "flusso": flusso,
                "documento": documento,
            }
        )
    return osservazioni


def genitore(percorso: str) -> tuple[str, str]:
    """Il percorso che contiene `percorso`, e il tipo che deve avere per contenerlo.

    `.a[]` sta dentro l'array `.a`, `.a{}` dentro l'oggetto-mappa `.a`, `.a.b`
    dentro l'oggetto `.a`. Il genitore di un campo di primo livello e' la
    radice, `""`, che c'e' sempre.
    """
    if percorso.endswith("[]"):
        return percorso[:-2], "array"
    if percorso.endswith("{}"):
        return percorso[:-2], "object"
    return percorso[: percorso.rfind(".")], "object"


def sempre_presenti(documenti: list[dict[str, set[str]]]) -> set[str]:
    """I percorsi presenti in ogni busta in cui il loro **contenitore** c'e'.

    `sempre` dice «quando il genitore c'e', c'e' anche questo campo». Senza la
    condizione, un oggetto annullabile -- `layers[].geometry`, che e' `null`
    per un layer senza geometria -- renderebbe opzionali tutti i suoi campi
    solo perche' in quella busta non c'e' l'oggetto che li contiene, e un
    modello che li pretende quando l'oggetto c'e' risulterebbe sbagliato.

    Il genitore conta in una busta se vi compare **con il tipo che contiene**:
    un oggetto per un campo, un array per i suoi elementi. Un array vuoto
    conta -- l'elemento puo' mancare, e quel caso resta `sempre: false` come
    prima --; un `null` al posto dell'oggetto no.
    """
    tutti: set[str] = set()
    for documento in documenti:
        tutti.update(documento)
    sempre: set[str] = set()
    for percorso in tutti:
        padre, contenitore = genitore(percorso)
        if all(
            percorso in documento
            for documento in documenti
            if padre == "" or contenitore in documento.get(padre, set())
        ):
            sempre.add(percorso)
    return sempre


def raggruppa(osservazioni: list[dict[str, Any]]) -> tuple[dict[str, dict], list[str]]:
    """Le osservazioni per busta, con i percorsi visti e quelli visti sempre.

    La chiave e' il `contract` della busta, che e' l'identita' che il documento
    dichiara di se'. `--version` non ne ha uno -- ed e' il difetto che questo
    censimento ha trovato -- quindi la sua busta si raccoglie sotto un nome
    riservato, che il manifesto usa per nominarla.
    """
    per_busta: dict[str, dict] = {}
    problemi: list[str] = []
    for osservazione in osservazioni:
        documento = osservazione["documento"]
        if documento is None:
            problemi.append(
                f"il caso «{osservazione['caso']}» non ha prodotto JSON su "
                f"nessuno dei due flussi (exit {osservazione['exit']})"
            )
            continue
        nome = documento.get("contract") or "senza-contratto"
        if nome != osservazione["attesa"]:
            problemi.append(
                f"il caso «{osservazione['caso']}» doveva produrre "
                f"«{osservazione['attesa']}» e ha prodotto «{nome}»"
                + (
                    f": {documento.get('error', {}).get('message', '')}"
                    if nome == "plenora-error-v1"
                    else ""
                )
            )
        stato = per_busta.setdefault(
            nome,
            {"osservati": {}, "in_tutte": None, "casi": [], "flussi": set(), "documenti": []},
        )
        stato["casi"].append(osservazione["caso"])
        stato["flussi"].add(osservazione["flusso"])
        percorsi = forma(documento)
        for percorso, tipi in percorsi.items():
            stato["osservati"].setdefault(percorso, set()).update(tipi)
        stato["documenti"].append(percorsi)
    for stato in per_busta.values():
        stato["in_tutte"] = sempre_presenti(stato.pop("documenti"))
    return per_busta, problemi


def _schema_esatto(bootstrap: dict[str, Any], stato: dict | None) -> list[str]:
    """La busta di bootstrap ha quei campi e nessun altro.

    Il confronto generale gia' pretende che dichiarato e osservato coincidano,
    e questo controllo non lo duplica: fissa lo schema in un **elenco chiuso**
    dentro il manifesto, invece di lasciarlo alla struttura censita.
    La differenza conta perche' la struttura si rigenera dal binario, e
    rigenerandola un campo aggiunto entrerebbe nel contratto insieme al codice
    che lo ha introdotto. Qui no: `schema_esatto` e' scritto a mano, e un campo
    in piu' e' rosso finche' qualcuno non decide di aggiungerlo li'.
    E' la difesa che una busta letta prima della negoziazione richiede: chi la
    consuma non sa ancora con che cosa sta parlando, e non ha una versione su
    cui appoggiarsi per capire che cosa sia cambiato.
    """
    # Lo schema chiuso riguarda il **risultato**, non la busta che lo avvolge:
    # i sei campi d'identita' sono gli stessi di ogni altra busta, e fissarli
    # anche qui direbbe due volte la stessa cosa.
    atteso = set(bootstrap["required_result_fields"])
    problemi: list[str] = []

    dichiarati = {
        percorso[len(".result.") :]
        for percorso in bootstrap["struttura"]
        if percorso.startswith(".result.")
    }
    if dichiarati != atteso:
        problemi.append(
            "risultato a schema chiuso: `required_result_fields` dice "
            f"{sorted(atteso)} e la struttura dichiara {sorted(dichiarati)}"
        )
    for percorso, voce in bootstrap["struttura"].items():
        if not percorso.startswith(".result."):
            continue
        if not voce["sempre"]:
            problemi.append(
                f"risultato a schema chiuso: «{percorso}» dev'essere sempre "
                "presente"
            )

    if stato is None:
        problemi.append(
            "risultato a schema chiuso: nessun caso della matrice lo produce, "
            "quindi lo schema esatto non e' verificato su niente"
        )
        return problemi
    # Sul **risultato**: i campi della busta li confronta il controllo generale,
    # e ripeterli qui direbbe due volte la stessa cosa.
    osservati = {
        percorso[len(".result.") :]
        for percorso in stato["osservati"]
        if percorso.startswith(".result.")
    }
    if osservati != atteso:
        problemi.append(
            f"risultato a schema chiuso: il binario emette {sorted(osservati)} "
            f"e lo schema esatto dice {sorted(atteso)}"
        )
    return problemi


def confronta(nome: str, dichiarata: dict[str, dict], stato: dict) -> list[str]:
    """I due versi, e la colonna `sempre`."""
    problemi: list[str] = []
    osservati = stato["osservati"]
    in_tutte = stato["in_tutte"] or set()

    for percorso in sorted(set(osservati) - set(dichiarata)):
        problemi.append(
            f"{nome}: il binario emette «{percorso}» e il manifesto non lo "
            f"dichiara (tipi osservati: {sorted(osservati[percorso])})"
        )
    for percorso in sorted(set(dichiarata) - set(osservati)):
        problemi.append(
            f"{nome}: il manifesto dichiara «{percorso}» e nessun caso della "
            "matrice lo produce"
        )
    for percorso in sorted(set(osservati) & set(dichiarata)):
        visti = osservati[percorso]
        detti = dichiarata[percorso]["tipi"]
        if visti - detti:
            problemi.append(
                f"{nome}: «{percorso}» esce come {sorted(visti - detti)}, che "
                f"il manifesto non dichiara (dice {sorted(detti)})"
            )
        if detti - visti:
            problemi.append(
                f"{nome}: «{percorso}» e' dichiarato {sorted(detti - visti)} e "
                "nessun caso lo produce con quel tipo"
            )
        sempre_davvero = percorso in in_tutte
        if dichiarata[percorso]["sempre"] != sempre_davvero:
            problemi.append(
                f"{nome}: «{percorso}» e' dichiarato "
                f"sempre={dichiarata[percorso]['sempre']} e la matrice lo "
                f"osserva sempre={sempre_davvero}"
            )
    return problemi


def censimento(per_busta: dict[str, dict]) -> dict[str, Any]:
    """La struttura osservata, nella forma che il manifesto dichiara.

    Serve a **scrivere** il manifesto la prima volta e a rivederlo quando il
    wire cambia per una decisione. Non e' il gate: un censimento che si
    riscrivesse da solo confronterebbe il binario con se stesso.
    """
    fuori: dict[str, Any] = {}
    for nome, stato in sorted(per_busta.items()):
        in_tutte = stato["in_tutte"] or set()
        fuori[nome] = {
            percorso: {
                "tipi": sorted(tipi),
                "sempre": percorso in in_tutte,
            }
            for percorso, tipi in sorted(stato["osservati"].items())
        }
    return fuori


def main(argv: list[str] | None = None) -> int:
    argomenti = argparse.ArgumentParser(description=__doc__)
    argomenti.add_argument(
        "--censisci",
        action="store_true",
        help="stampa la struttura osservata invece di confrontarla",
    )
    argomenti.add_argument('--aggiorna', action='store_true', help='aggiorna le strutture JSON dalla matrice eseguita')
    opzioni = argomenti.parse_args(argv)

    percorso_binario = binario()
    with tempfile.TemporaryDirectory(prefix="plenora-buste-") as temporanea:
        osservazioni = esegui(percorso_binario, Path(temporanea))
    per_busta, problemi = raggruppa(osservazioni)

    if opzioni.aggiorna:
        if problemi:
            raise SystemExit('\n'.join(problemi))
        manifesto = strict_json.loads(CONTRATTO.read_text(encoding='utf-8'))
        for contract, struttura in censimento(per_busta).items():
            voce = next((v for v in manifesto['envelopes'].values() if v.get('contract') == contract), None)
            if voce is None:
                raise SystemExit('Dichiarare prima la nuova busta: ' + contract)
            voce['struttura'] = struttura
        CONTRATTO.write_text(json.dumps(manifesto, ensure_ascii=False, indent=2) + '\n', encoding='utf-8', newline='\n')
        return 0

    if opzioni.censisci:
        json.dump(censimento(per_busta), sys.stdout, indent=2, ensure_ascii=False)
        sys.stdout.write("\n")
        return 0

    manifesto = strict_json.loads(CONTRATTO.read_text(encoding="utf-8"))
    dichiarate = {
        voce["contract"]: voce
        for voce in manifesto.get("envelopes", {}).values()
        if "contract" in voce
    }
    # I due casi speciali sono finiti, e non perche' il gate sia diventato piu'
    # tollerante: perche' le due buste hanno smesso di essere speciali.
    #
    # La busta d'errore stava fuori da `envelopes` perche' il v2 la riusava dal
    # v1 senza modifiche. Dalla 4.0.0 porta i sei campi d'identita', esce su
    # stdout e proietta la categoria: e' una busta del v2 come le altre.
    #
    # La busta di bootstrap stava fuori perche' `--version` non portava un
    # contratto -- si leggeva prima di sapere con quale protocollo si stesse
    # parlando. Ora `--version --format json` risponde nella busta comune, e il
    # suo risultato resta a schema chiuso: lo verifica `_schema_esatto` sulla
    # voce che il manifesto dichiara tale.
    for nome, voce in manifesto.get("envelopes", {}).items():
        if voce.get("risultato_a_schema_chiuso"):
            problemi.extend(_schema_esatto(voce, per_busta.get(voce["contract"])))

    for nome in sorted(set(per_busta) - set(dichiarate)):
        problemi.append(
            f"la matrice produce la busta «{nome}» e il manifesto non la "
            "dichiara affatto"
        )
    for nome in sorted(set(dichiarate) - set(per_busta)):
        if "struttura" in dichiarate[nome]:
            problemi.append(
                f"il manifesto dichiara la struttura di «{nome}» e nessun caso "
                "della matrice la produce"
            )

    for nome in sorted(set(per_busta) & set(dichiarate)):
        voce = dichiarate[nome]
        if "struttura" not in voce:
            problemi.append(
                f"la busta «{nome}» e' nominata dal manifesto senza una "
                "`struttura`: il primo livello da solo non descrive cio' che "
                "un consumatore deve leggere"
            )
            continue
        dichiarata = {
            percorso: {"tipi": set(v["tipi"]), "sempre": v["sempre"]}
            for percorso, v in voce["struttura"].items()
        }
        problemi.extend(confronta(nome, dichiarata, per_busta[nome]))

    if problemi:
        for problema in problemi:
            print(problema, file=sys.stderr)
        print(
            f"\n{len(problemi)} divergenze fra il manifesto v2 e il binario.",
            file=sys.stderr,
        )
        return 1

    percorsi = sum(len(s["osservati"]) for s in per_busta.values())
    print(
        f"buste v2 verificate: {len(MATRICE)} casi, {len(per_busta)} buste, "
        f"{percorsi} percorsi confrontati col manifesto."
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
