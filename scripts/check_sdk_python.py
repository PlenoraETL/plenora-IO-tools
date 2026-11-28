#!/usr/bin/env python3
"""I modelli e gli errori dell'SDK sono quelli che il protocollo v2 dichiara.

# Che cosa protegge

L'SDK espone dataclass tipizzate per le buste della CLI, e una gerarchia di
eccezioni per le categorie d'errore. Sono una **seconda scrittura** di cose che
il contratto gia' dice, e due scritture della stessa cosa divergono.

Le divergenze non sono simmetriche.

* un campo che il protocollo dichiara e il modello non ha e' un pezzo di busta
  che l'SDK **butta via in silenzio**. Chi lo usa non sa che esiste, e per
  saperlo deve leggere il JSON grezzo -- cioe' fare a mano il lavoro per cui ha
  installato l'SDK;
* un campo che il modello ha e il protocollo non dichiara e' un campo
  **inventato**: `from_json` lo pretende, e il primo binario che non lo manda
  fa fallire l'SDK su una busta perfettamente valida.

Lo stesso vale per le categorie: una categoria del contratto senza la propria
classe costringe chi la incontra a leggere `envelope.category` a mano, e una
classe senza categoria e' un `except` che non scattera' mai.

# Che cosa non pretende

Che l'SDK modelli **tutto**. `write_capabilities` e `format_options` restano
dizionari grezzi, e non e' una dimenticanza: servono a `convert`, che l'SDK non
copre ancora, e modellarli adesso li lascerebbe scritti e non esercitati -- la
promessa non onorata che il gate delle buste esiste per impedire. Il gate lo sa
perche' e' **dichiarato qui**, con la sua ragione: una sottostruttura che
sparisse da questo elenco tornerebbe a essere pretesa.

# Perche' legge il sorgente e non importa i moduli

Importare l'SDK vorrebbe dire eseguirlo, e un gate che esegue cio' che verifica
gli concede di prepararsi. Qui si legge l'AST: le tuple `_OBBLIGATORI` e la mappa
delle categorie sono letterali, e un letterale si legge senza chiedere il
permesso a nessuno.
"""

from __future__ import annotations

import ast
import json
import re
import sys
import typing
from pathlib import Path
from typing import Any

try:
    from . import strict_json
except ImportError:
    import strict_json

ROOT = Path(__file__).resolve().parents[1]
CONTRATTO = ROOT / "release" / "cli-protocol-v2.json"
SDK = ROOT / "sdk" / "python" / "src" / "plenora_io"
MODELLI = SDK / "_models.py"
TETTI = SDK / "_limits.py"
ERRORI = SDK / "_errors.py"
CATEGORIE_RUST = ROOT / "crates" / "plenora-io-model" / "src" / "error.rs"
# `lib.rs`: i tetti che la CLI ammette si leggono dal parser, che sta nella
# libreria insieme alle operazioni. `main.rs` e' il binding di processo.
CLI = ROOT / "crates" / "plenora-io-tools" / "src" / "lib.rs"

#: Le opzioni della CLI che **non** sono tetti: hanno un parametro proprio nei
#: metodi del client, o sono comandi. Dichiarate qui perche' un elenco che si
#: allunga da solo sarebbe il modo in cui «non e' un tetto» diventa «me ne sono
#: dimenticato».
NON_SONO_TETTI = frozenset(
    {
        "--assume-crs",
        "--layer",
        "--limit",
        "--in-opt",
        "--out-opt",
        "--opt",
        "--durable",
        "--version",
        # Il selettore del modo macchina: l'SDK parla JSON e non ha un'altra
        # modalita' da scegliere. Offrirlo come parametro vorrebbe dire offrire
        # un valore solo.
        "--format",
        # La destinazione della consegna di `read`. Non e' un tetto: e'
        # l'argomento che distingue le due forme dell'operazione, e l'SDK lo
        # offre come parametro posizionale di `Client.read(source, output)`.
        "--output",
        # Il formato del sink di `write`, che il profilo pretende **esplicito**:
        # l'SDK lo offre come `format=` obbligatorio di `Client.write`, e un
        # default -- "deducilo dal nome" -- reintrodurrebbe nell'SDK la
        # deduzione che il prodotto ha tolto.
        "--to",
        # Il formato della sorgente di `convert`, esplicito per la stessa
        # ragione di `--to`: l'SDK lo offre come `source_format=` obbligatorio.
        "--from",
        # Le sorgenti senza percorso: `Bytes` (i byte sullo stdin, mai in
        # argv) e `Archivio` (la voce). Sono la sorgente, non un tetto.
        "--source-stdin",
        "--archive-entry",
    }
)

def limiti_d_archivio_dell_sdk() -> set[str]:
    """Le opzioni che `LimitiArchivio` produce, lette dal sorgente dell'SDK."""
    import ast  # noqa: PLC0415

    albero = ast.parse(
        (ROOT / "sdk" / "python" / "src" / "plenora_io" / "_sources.py").read_text(encoding="utf-8"))
    for nodo in albero.body:
        if (isinstance(nodo, ast.AnnAssign) and isinstance(nodo.target, ast.Name)
                and nodo.target.id == "FLAG_DEI_LIMITI"):
            return set(ast.literal_eval(nodo.value).values())
    return set()


#: Dove ciascun modello va confrontato: la busta e il prefisso nella sua
#: struttura. Il livello e' quello **immediato**: la profondita' la governano i
#: modelli annidati, che compaiono qui con il proprio prefisso.
#: Dove ogni modello vive nel manifesto: la busta, e il percorso dentro di
#: essa.
#:
#: I percorsi scendono tutti dentro `.result`, che dalla 4.0.0 e' dove il
#: protocollo mette i dati dell'operazione. Prima partivano dal primo
#: livello, accanto ai campi della busta, e un modello del risultato
#: finiva per pretendere `status` e `contract` -- che appartengono a chi
#: lo trasporta, non a lui.
POSTI: dict[str, tuple[str, str]] = {
    "Catalog": ("catalog", ".result"),
    "Driver": ("catalog", ".result.drivers[]"),
    "FormatDescriptor": ("inspect", ".result.format"),
    "Inspect": ("inspect", ".result"),
    "Layer": ("inspect", ".result.layers[]"),
    "Field": ("inspect", ".result.layers[].fields[]"),
    "Geometry": ("inspect", ".result.layers[].geometry"),
    "CrsResolution": ("inspect", ".result.layers[].geometry.crs_resolution"),
    "Layers": ("layers", ".result"),
    "LayerSummary": ("layers", ".result.layers[]"),
    "Validation": ("read", ".result"),
    "ConvertResult": ("convert", ".result"),
    "ConvertedLayer": ("convert", ".result.layers[]"),
    "WriteResult": ("write", ".result"),
    "WriteInput": ("write", ".result.input"),
    # La perdita si confronta con `write_loss`: e' l'unica delle due che la
    # matrice del gate delle buste raggiunge non vuota, e su `read_loss` i
    # percorsi interni di `counts` ed `esempi` non compaiono affatto. Il tipo e'
    # lo stesso -- e' il caso che cambia.
    "PropertyChange": ("convert", ".result.write_loss.property_changes[]"),
    "PropertyEffect": ("convert", ".result.write_loss.property_changes[].effect"),
    "LossReport": ("convert", ".result.write_loss"),
    "LossCount": ("convert", ".result.write_loss.counts[]"),
    "LossExample": ("convert", ".result.write_loss.esempi[]"),
    "Fidelity": ("layers", ".result.fidelity"),
    "Omissions": ("layers", ".result.fidelity.omesse"),
    # Le ragioni si confrontano con quelle di `convert`, non con quelle di
    # `layers`: sono le sole che la matrice del gate delle buste raggiunge con
    # gli indici opzionali, e un confronto altrove direbbe che `field_index`
    # non esiste. Il tipo e' lo stesso -- e' il caso che cambia.
    "FidelityReason": ("convert", ".result.conversion_fidelity.reasons[]"),
    "Capabilities": ("capabilities", ".result"),
    "CapabilityInterface": ("capabilities", ".result.interfaces[]"),
    "CapabilityOperation": ("capabilities", ".result.operations[]"),
    "OperationControls": ("capabilities", ".result.operations[].controls"),
    # `input` e `output` hanno la stessa forma e lo stesso modello: il
    # confronto si fa sull'ingresso, e `OperationContent` legge entrambi.
    "OperationContent": ("capabilities", ".result.operations[].input"),
}

#: I campi che il manifesto dice «sempre» e che un **elemento** puo' non avere.
#:
#: La colonna `sempre` di `release/cli-protocol-v2.json` misura la presenza
#: per busta: un campo dentro un elenco e' «sempre» se ogni busta osservata lo
#: porta in **almeno un** elemento. Un modello per elemento non puo' pretenderlo
#: da ciascuno. Dichiarati qui, con la ragione, invece che accettati da una
#: regola generale: un'eccezione che si estende da sola smetterebbe di vedere
#: un campo davvero obbligatorio che il modello ha dimenticato.
OPZIONALI_PER_ELEMENTO: dict[str, str] = {
    ".result.layers[].proposals": "Aggiunto in 10.1.0: il parser SDK conserva la compatibilita con le buste precedenti; il campo viene letto e modellato quando presente.",
    ".result.layers[].row_estimate": "Aggiunto in 10.1.0: assenza nelle buste precedenti equivale a nessuna stima, non a zero righe.",
    ".result.write_loss.esempi[].field_index": (
        "Posizione omette gli indici assenti; le normalizzazioni dello schema "
        "GeoPackage riguardano il layer, senza un campo specifico."
    ),
    ".result.write_loss.esempi[].layer_index": (
        "Posizione rende facoltativo anche il layer: un esempio puo' descrivere "
        "una perdita senza localizzazione, senza inventare un indice zero."
    ),
    ".result.operations[].attributes": (
        "CAPABILITY-DISCOVERY-2.0 lo rende facoltativo per operazione, e oggi "
        "solo `io.read` lo porta; il modello lo dichiara in `_OPZIONALI`."
    ),
}

#: I modelli che dichiarano campi **propri** oltre a quelli ereditati.
#: `Driver` e' un `FormatDescriptor` piu' i due campi che il catalogo aggiunge,
#: e il gate somma le due tuple prima di confrontare.
EREDITA: dict[str, str] = {"Driver": "FormatDescriptor"}

#: Le sottostrutture che l'SDK lascia grezze, e perche'.
GREZZE: dict[str, str] = {
    ".result.drivers[].write_capabilities": (
        "undici sottostrutture e un vocabolario chiuso per ciascuna, che "
        "servono a `convert`. Modellarle in un ciclo che non copre `convert` "
        "le lascerebbe scritte e non esercitate."
    ),
    ".result.drivers[].format_options": (
        "il valore di un'opzione e' una somma -- testo, carattere, enum, "
        "intervallo di interi -- e la sua forma dipende dall'opzione. La "
        "modellazione ha senso quando qualcuno dovra' **passarle** per nome, "
        "cioe' con i comandi che le prendono tutte."
    ),
}


def _tuple_di_stringhe(nodo: ast.AST) -> list[str] | None:
    if not isinstance(nodo, (ast.Tuple, ast.List)):
        return None
    fuori: list[str] = []
    for elemento in nodo.elts:
        if not isinstance(elemento, ast.Constant) or not isinstance(elemento.value, str):
            return None
        fuori.append(elemento.value)
    return fuori


def tuple_dichiarate(percorso: Path, nome: str) -> dict[str, list[str]]:
    """`<Classe>.<nome>` per ogni classe che ne dichiara una.

    Fallisce chiuso su una tupla che non sia di stringhe letterali: se un domani
    quell'elenco venisse costruito a runtime, questo gate leggerebbe una lista
    vuota e direbbe verde su un confronto che non ha fatto.
    """
    albero = ast.parse(percorso.read_text(encoding="utf-8"), filename=str(percorso))
    fuori: dict[str, list[str]] = {}
    for nodo in ast.walk(albero):
        if not isinstance(nodo, ast.ClassDef):
            continue
        for corpo in nodo.body:
            if not isinstance(corpo, ast.Assign):
                continue
            if nome not in [t.id for t in corpo.targets if isinstance(t, ast.Name)]:
                continue
            campi = _tuple_di_stringhe(corpo.value)
            if campi is None:
                raise SystemExit(
                    f"{nodo.name}.{nome} non e' una tupla di stringhe letterali: "
                    "il gate la leggerebbe vuota e direbbe verde su un "
                    "confronto che non ha fatto."
                )
            fuori[nodo.name] = campi
    return fuori


def campi_del_protocollo(struttura: dict[str, Any], prefisso: str) -> dict[str, bool]:
    """I campi immediatamente sotto `prefisso`, con la loro obbligatorieta'."""
    fuori: dict[str, bool] = {}
    for percorso, voce in struttura.items():
        if not percorso.startswith(prefisso + "."):
            continue
        resto = percorso[len(prefisso) + 1 :]
        if "." in resto or "[]" in resto or "{}" in resto:
            continue
        fuori[resto] = bool(voce["sempre"])
    return fuori


def confronta(
    nome: str,
    obbligatori: list[str],
    opzionali: list[str],
    attesi: dict[str, bool],
    dove: str,
) -> list[str]:
    problemi: list[str] = []
    dichiarati = obbligatori + opzionali
    if len(dichiarati) != len(set(dichiarati)):
        ripetuti = sorted({c for c in dichiarati if dichiarati.count(c) > 1})
        problemi.append(f"{nome}: gli elenchi ripetono {ripetuti}")

    sempre = {
        campo
        for campo, s in attesi.items()
        if s and f"{dove}.{campo}" not in OPZIONALI_PER_ELEMENTO
    }
    a_volte = {campo for campo, s in attesi.items() if campo not in sempre}

    for campo in sorted(sempre - set(obbligatori)):
        problemi.append(
            f"{nome}: il protocollo dichiara «{dove}.{campo}» sempre presente e "
            "il modello non lo pretende: l'SDK lo butta via in silenzio, e chi "
            "lo usa deve leggere il JSON grezzo per saperlo."
        )
    for campo in sorted(a_volte - set(opzionali)):
        if campo in obbligatori:
            problemi.append(
                f"{nome}: «{campo}» e' dichiarato opzionale dal protocollo e "
                "obbligatorio dal modello. Un campo che a volte non c'e' non si "
                "puo' pretendere."
            )
        else:
            problemi.append(
                f"{nome}: il protocollo dichiara «{dove}.{campo}» come "
                "opzionale e il modello non lo espone affatto."
            )
    for campo in sorted(set(dichiarati) - set(attesi)):
        problemi.append(
            f"{nome}: il modello nomina «{campo}» e il protocollo non lo "
            "dichiara. Il primo binario che non lo manda fa fallire l'SDK su "
            "una busta valida."
        )
    return problemi


def categorie_del_contratto() -> list[str]:
    """Le varianti di `ErrorCategory`, in snake_case come arrivano sul wire."""
    return varianti_rust("ErrorCategory")


def varianti_rust(enum: str) -> list[str]:
    """Le varianti di un enum di `error.rs`, in snake_case come sul wire."""
    sorgente = CATEGORIE_RUST.read_text(encoding="utf-8")
    corpo = re.search(rf"pub enum {enum}\s*\{{(.*?)\n\}}", sorgente, re.S)
    if corpo is None:
        raise SystemExit(f"`{enum}` non si trova: il gate non sa che cosa confrontare.")
    fuori = []
    for riga in corpo.group(1).splitlines():
        riga = riga.strip()
        if not riga or riga.startswith("//") or riga.startswith("#"):
            continue
        variante = riga.split("(")[0].split("{")[0].strip().rstrip(",")
        if not variante or not variante[0].isupper():
            continue
        fuori.append(re.sub(r"(?<!^)(?=[A-Z])", "_", variante).lower())
    return fuori


def categorie_dell_sdk() -> dict[str, str]:
    """La mappa `CATEGORIE` dell'SDK: categoria -> nome della classe."""
    albero = ast.parse(ERRORI.read_text(encoding="utf-8"), filename=str(ERRORI))
    for nodo in ast.walk(albero):
        if not isinstance(nodo, (ast.Assign, ast.AnnAssign)):
            continue
        bersagli = (
            [nodo.target] if isinstance(nodo, ast.AnnAssign) else list(nodo.targets)
        )
        if "CATEGORIE" not in [t.id for t in bersagli if isinstance(t, ast.Name)]:
            continue
        if not isinstance(nodo.value, ast.Dict):
            raise SystemExit("`CATEGORIE` non e' un dizionario letterale.")
        fuori: dict[str, str] = {}
        for chiave, valore in zip(nodo.value.keys, nodo.value.values):
            if not isinstance(chiave, ast.Constant) or not isinstance(valore, ast.Name):
                raise SystemExit(
                    "`CATEGORIE` deve associare stringhe letterali a nomi di "
                    "classe: il gate la legge senza eseguirla."
                )
            fuori[chiave.value] = valore.id
        return fuori
    raise SystemExit("`CATEGORIE` non si trova in _errors.py.")



def opzioni_della_cli() -> set[str]:
    """Le opzioni che `OPZIONI_AMMESSE` elenca, dalla CLI stessa."""
    sorgente = CLI.read_text(encoding="utf-8")
    riga = re.search(r'const OPZIONI_AMMESSE: &str = "(.*?)";', sorgente, re.S)
    if riga is None:
        raise SystemExit(
            "`OPZIONI_AMMESSE` non si trova nella CLI: il gate non sa che cosa "
            "confrontare, e dirsi verde su un confronto non fatto e' peggio che "
            "essere rosso."
        )
    return {pezzo.strip() for pezzo in riga.group(1).split(",") if pezzo.strip()}


def tetti_dell_sdk() -> set[str]:
    """I nomi delle opzioni che `Limits` sa produrre, dai suoi campi.

    Si leggono dall'AST, come tutto il resto: i campi di una dataclass sono
    annotazioni, e un'annotazione si legge senza eseguire il modulo.
    """
    albero = ast.parse(TETTI.read_text(encoding="utf-8"), filename=str(TETTI))
    for nodo in ast.walk(albero):
        if not isinstance(nodo, ast.ClassDef) or nodo.name != "Limits":
            continue
        durata = None
        campi = []
        for corpo in nodo.body:
            if isinstance(corpo, ast.AnnAssign) and isinstance(corpo.target, ast.Name):
                campi.append(corpo.target.id)
            elif isinstance(corpo, ast.Assign):
                nomi = [t.id for t in corpo.targets if isinstance(t, ast.Name)]
                if "_DURATA" in nomi and isinstance(corpo.value, ast.Constant):
                    durata = corpo.value.value
        if durata is None:
            raise SystemExit("`Limits._DURATA` non e' una costante letterale.")
        return {
            "--deadline-ms" if campo == durata else f"--{campo.replace('_', '-')}"
            for campo in campi
        }
    raise SystemExit("`Limits` non si trova in _limits.py.")


def _sdk_importato():
    """I moduli dell'SDK, importati dal sorgente di questo checkout.

    Il confronto dei **tipi** non si fa sull'AST come quello dei nomi: la
    traduzione dall'annotazione al tipo JSON e' `models.tipi_json`, la stessa
    funzione che valida a runtime, e rileggerla qui con un'altra regola
    vorrebbe dire approvare una regola diversa da quella che gira.
    """
    sys.path.insert(0, str(SDK.parent))
    try:
        from plenora_io import _errors as errors, _models as models  # noqa: PLC0415
    finally:
        sys.path.pop(0)
    return errors, models


def tipi_contro_il_protocollo(manifesto: dict[str, Any]) -> list[str]:
    """Ogni campo modellato ammette **esattamente** i tipi che il protocollo dichiara.

    La validazione dei modelli rifiuta un tipo che l'annotazione non ammette.
    Un'annotazione piu' stretta del protocollo rifiuterebbe buste corrette; una
    piu' larga lascerebbe passare cio' che il protocollo esclude. Il confronto
    e' per uguaglianza, campo per campo, e per gli elenchi anche sugli elementi.
    I campi `_OPZIONALI` si confrontano senza `null`: la loro assenza si scrive
    omettendoli, e `None` in Python e' l'assenza, non un valore del wire.
    """
    _, modelli = _sdk_importato()
    problemi: list[str] = []
    for nome, (busta, prefisso) in POSTI.items():
        classe = getattr(modelli, nome)
        suggerimenti = typing.get_type_hints(classe)
        struttura = manifesto["envelopes"][busta]["struttura"]
        base = EREDITA.get(nome)
        obbligatori = (
            tuple(getattr(modelli, base)._OBBLIGATORI) + tuple(classe._PROPRI)
            if base
            else tuple(classe._OBBLIGATORI)
        )
        opzionali = tuple(getattr(classe, "_OPZIONALI", ()))
        # Gli opzionali che quando ci sono possono valere `null`: il modello li
        # dichiara in `_ANNULLABILI`, e per loro il `null` e' un valore del wire.
        annullabili = tuple(getattr(classe, "_ANNULLABILI", ()))
        rinominati_qui = getattr(classe, "_RINOMINATI", {})
        for campo in obbligatori + opzionali:
            annotazione = suggerimenti[rinominati_qui.get(campo, campo)]
            percorso = f"{prefisso}.{campo}"
            if percorso not in struttura:
                continue  # l'assenza la segnala gia' il confronto dei nomi
            dichiarati = set(struttura[percorso]["tipi"])
            ammessi = modelli.tipi_json(annotazione)
            if ammessi is None:
                problemi.append(
                    f"{nome}.{campo}: annotato `Any`, il protocollo lo dichiara "
                    f"{sorted(dichiarati)}: la validazione non lo guarderebbe."
                )
                continue
            if campo in opzionali and campo not in annullabili:
                ammessi = ammessi - {"null"}
            if set(ammessi) != dichiarati:
                problemi.append(
                    f"{nome}.{campo}: l'SDK ammette {sorted(ammessi)}, il "
                    f"protocollo dichiara {sorted(dichiarati)} in «{percorso}»."
                )
            elementi = modelli._tipi_degli_elementi(annotazione)
            dichiarati_el = struttura.get(percorso + "[]", {}).get("tipi")
            if (
                elementi is not None
                and dichiarati_el is not None
                and set(elementi) != set(dichiarati_el)
            ):
                problemi.append(
                    f"{nome}.{campo}[]: l'SDK ammette {sorted(elementi)}, il "
                    f"protocollo dichiara {sorted(dichiarati_el)}."
                )
    return problemi


def vocabolari_della_busta() -> list[str]:
    """Gli assi chiusi della busta d'errore contro cio' che il prodotto emette.

    L'SDK rifiuta con `ProtocolError` un `remote_effect` o un `retry.kind` fuori
    dal vocabolario di `plenora-error-v1`. Se il prodotto ne emettesse uno che
    l'SDK non conosce, ogni busta con quel valore diventerebbe un guasto: il
    vocabolario dell'SDK deve contenere tutte le varianti di `RemoteEffect` e
    `RetryDisposition`.
    """
    errori, _ = _sdk_importato()
    problemi: list[str] = []
    for enum, sdk, nome_sdk in (
        ("RemoteEffect", errori.EFFETTI_REMOTI, "EFFETTI_REMOTI"),
        ("RetryDisposition", errori.TIPI_DI_RITENTATIVO, "TIPI_DI_RITENTATIVO"),
    ):
        for variante in varianti_rust(enum):
            if variante not in sdk:
                problemi.append(
                    f"`{enum}::{variante}` non e' in `{nome_sdk}`: l'SDK "
                    "rifiuterebbe come violazione di protocollo una busta che "
                    "il prodotto emette."
                )
    return problemi


def rinominati(nome: str) -> dict[str, str]:
    """`<Classe>._RINOMINATI`: i campi del wire che in Python prendono altro nome.

    `from` e' una parola chiave e non puo' essere un attributo. La deviazione
    e' **dichiarata** invece che dedotta: un gate che indovinasse quale campo
    corrisponde a quale attributo accetterebbe anche i refusi.
    """
    albero = ast.parse(MODELLI.read_text(encoding="utf-8"), filename=str(MODELLI))
    for nodo in ast.walk(albero):
        if not isinstance(nodo, ast.ClassDef) or nodo.name != nome:
            continue
        for corpo in nodo.body:
            if not isinstance(corpo, ast.Assign):
                continue
            if "_RINOMINATI" not in [t.id for t in corpo.targets if isinstance(t, ast.Name)]:
                continue
            if not isinstance(corpo.value, ast.Dict):
                raise SystemExit(f"{nome}._RINOMINATI non e' un dizionario letterale.")
            return {
                chiave.value: valore.value
                for chiave, valore in zip(corpo.value.keys, corpo.value.values)
                if isinstance(chiave, ast.Constant) and isinstance(valore, ast.Constant)
            }
    return {}


def versione_allineata() -> list[str]:
    """`plenora_io.__version__` e' la versione del workspace, cioe' del CLI.

    La wheel nativa prende la versione dal `Cargo.toml` del workspace, la wheel
    pura da `__version__`: due sorgenti per lo stesso pacchetto, e la 4.1.0 ha
    spedito lo SDK 4.0.0 accanto al CLI 4.1.0. Questo controllo le tiene
    uguali.
    """
    cargo = (ROOT / "Cargo.toml").read_text(encoding="utf-8")
    dichiarata = re.search(
        r'^\[workspace\.package\][^\[]*?^version = "([^"]+)"$', cargo, re.M | re.S
    )
    sdk = re.search(
        r'^__version__ = "([^"]+)"$',
        (ROOT / "sdk" / "python" / "src" / "plenora_io" / "__init__.py").read_text(
            encoding="utf-8"
        ),
        re.M,
    )
    if dichiarata is None or sdk is None:
        return ["la versione del workspace o quella dello SDK non si trovano"]
    if dichiarata.group(1) != sdk.group(1):
        return [
            f"lo SDK dichiara {sdk.group(1)} e il workspace {dichiarata.group(1)}: "
            "la wheel pura e quella nativa uscirebbero con versioni diverse"
        ]
    return []


def main() -> int:
    manifesto = strict_json.loads(CONTRATTO.read_text(encoding="utf-8"))
    obbligatori = tuple_dichiarate(MODELLI, "_OBBLIGATORI")
    opzionali = tuple_dichiarate(MODELLI, "_OPZIONALI")
    propri = tuple_dichiarate(MODELLI, "_PROPRI")
    problemi: list[str] = []

    problemi.extend(versione_allineata())

    for nome, (busta, prefisso) in POSTI.items():
        if nome not in obbligatori and nome not in propri:
            problemi.append(f"il modello «{nome}» non dichiara `_OBBLIGATORI`.")
            continue
        campi = list(obbligatori.get(nome, []))
        base = EREDITA.get(nome)
        if base is not None:
            campi = list(obbligatori.get(base, [])) + list(propri.get(nome, []))
        struttura = manifesto["envelopes"][busta]["struttura"]
        attesi = campi_del_protocollo(struttura, prefisso)
        problemi.extend(
            confronta(
                nome,
                campi,
                list(opzionali.get(nome, [])),
                attesi,
                prefisso or busta,
            )
        )

    # I campi rinominati esistono davvero come attributi: una mappa che
    # nominasse un attributo assente direbbe di aver deviato un campo che
    # nessuno legge.
    sorgente_modelli = MODELLI.read_text(encoding="utf-8")
    for nome in POSTI:
        for del_wire, in_python in rinominati(nome).items():
            if f"    {in_python}: " not in sorgente_modelli:
                problemi.append(
                    f"{nome}: `{del_wire}` e' dichiarato rinominato in "
                    f"«{in_python}», che non e' un attributo della dataclass."
                )
            if f'"{del_wire}"' not in sorgente_modelli:
                problemi.append(
                    f"{nome}: il campo del wire «{del_wire}» non compare in "
                    "`_models.py`: se e' rinominato, va comunque letto da li'."
                )

    # Il risultato di `--version` ha uno schema **chiuso**, e il modello lo
    # rifiuta anche per eccesso: il confronto qui e' coi campi che il manifesto
    # dichiara obbligatori per quel risultato.
    sorgente = MODELLI.read_text(encoding="utf-8")
    for nome, voce in manifesto["envelopes"].items():
        if not voce.get("risultato_a_schema_chiuso"):
            continue
        for campo in voce["required_result_fields"]:
            if f'"{campo}"' not in sorgente:
                problemi.append(
                    f"la busta «{nome}» dichiara «{campo}» a schema chiuso e "
                    "`_models.py` non lo nomina."
                )

    catalogo = manifesto["envelopes"]["catalog"]["struttura"]
    for percorso in GREZZE:
        if percorso not in catalogo:
            problemi.append(
                f"«{percorso}» e' dichiarato grezzo e il protocollo non lo "
                "contiene piu': l'esenzione non ha piu' un oggetto."
            )

    for percorso in OPZIONALI_PER_ELEMENTO:
        dichiarati = [
            voce["struttura"].get(percorso)
            for voce in manifesto["envelopes"].values()
            if percorso in voce.get("struttura", {})
        ]
        if not dichiarati:
            problemi.append(
                f"«{percorso}» e' dichiarato facoltativo per elemento e il "
                "protocollo non lo contiene piu': l'eccezione non ha piu' un "
                "oggetto."
            )
        elif "[]" not in percorso:
            problemi.append(
                f"«{percorso}» non sta dentro un elenco: la presenza per busta e "
                "quella per elemento coincidono, e l'eccezione non ha ragione."
            )

    # --- i tetti, contro le opzioni che la CLI ammette ---------------------
    #
    # Un tetto che l'SDK offre e la CLI non conosce e' un comando che fallira'
    # sull'uso; uno che la CLI accetta e l'SDK non offre e' un tetto
    # raggiungibile solo scrivendo la riga a mano, cioe' facendo a mano il
    # lavoro per cui l'SDK esiste.
    ammesse = opzioni_della_cli()
    # I limiti d'archivio sono i campi di `LimitiArchivio`, dalla stessa tabella.
    offerte = tetti_dell_sdk() | limiti_d_archivio_dell_sdk()
    for opzione in sorted(offerte - ammesse):
        problemi.append(
            f"l'SDK offre il tetto «{opzione}», che la CLI non ammette: chi lo "
            "passa ottiene un errore d'uso."
        )
    for opzione in sorted(ammesse - offerte - NON_SONO_TETTI):
        problemi.append(
            f"la CLI ammette «{opzione}» e l'SDK non lo offre: e' raggiungibile "
            "solo scrivendo la riga a mano. Se non e' un tetto, va dichiarato "
            "in `NON_SONO_TETTI`."
        )

    # --- i tipi dei campi, e i vocabolari che decidono un ritentativo -------
    problemi.extend(tipi_contro_il_protocollo(manifesto))
    problemi.extend(vocabolari_della_busta())

    # --- le categorie d'errore --------------------------------------------
    attese = set(categorie_del_contratto())
    coperte = categorie_dell_sdk()
    for categoria in sorted(attese - set(coperte)):
        problemi.append(
            f"la categoria «{categoria}» non ha una classe: chi la incontra "
            "deve leggere `envelope.category` a mano, che e' esattamente cio' "
            "che questa gerarchia esiste per evitare."
        )
    for categoria in sorted(set(coperte) - attese):
        problemi.append(
            f"l'SDK mappa la categoria «{categoria}», che il contratto non "
            f"dichiara: `except {coperte[categoria]}` non scattera' mai."
        )

    if problemi:
        for problema in problemi:
            print(problema, file=sys.stderr)
        print(
            f"\n{len(problemi)} divergenze fra l'SDK e il protocollo v2.",
            file=sys.stderr,
        )
        return 1

    campi = sum(len(v) for v in obbligatori.values()) + sum(
        len(v) for v in opzionali.values()
    )
    print(
        f"SDK verificato: {len(POSTI)} modelli e {campi} campi confrontati col "
        f"protocollo v2, {len(coperte)} categorie d'errore coperte una a una, "
        f"{len(GREZZE)} sottostrutture dichiarate grezze, "
        f"{len(offerte)} tetti che la CLI ammette."
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
