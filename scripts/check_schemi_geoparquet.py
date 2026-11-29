"""Identita e riferimenti degli schemi indipendenti fissati nel lock."""
import hashlib
import json
import sys
from pathlib import Path
try:
    from . import gate_support as gate_support
except ImportError:
    import gate_support as gate_support
ROOT=Path(__file__).resolve().parents[1]
LOCK=ROOT/'assurance/registries/geoparquet-schemi-lock.json'
DRAFT_ATTESO='http://json-schema.org/draft-07/schema#'

def lock() -> dict:
    return gate_support.loads(LOCK.read_text(encoding="utf-8"))

def schemi_fissati(registro: dict | None = None) -> tuple[dict[str, dict], list[str]]:
    """I quattro schemi, verificati contro il lock voce per voce.

    Il registro e' iniettabile perche' le sonde di questo gate ne costruiscono
    di storti: provare la regola su un lock inventato e' l'unico modo di provare
    la regola invece del lock di oggi.
    """
    errori: list[str] = []
    documenti: dict[str, dict] = {}
    if registro is None:
        registro = lock()
    if registro.get("schema_version") != 2:
        errori.append("il lock degli schemi non e' alla versione 2")
        return {}, errori

    for voce in registro["schemi"]:
        percorso = ROOT / voce["percorso"]
        if not percorso.is_file():
            errori.append(f"{voce['percorso']}: assente")
            continue
        grezzo = percorso.read_bytes()
        if len(grezzo) != voce["byte"]:
            errori.append(
                f"{voce['percorso']}: {len(grezzo)} byte, il lock ne dichiara "
                f"{voce['byte']}"
            )
        atteso = hashlib.sha256(grezzo).hexdigest()
        if atteso != voce["sha256"]:
            errori.append(
                f"{voce['percorso']}: sha256 «{atteso[:16]}», il lock dichiara "
                f"«{voce['sha256'][:16]}». Uno schema modificato in casa e' "
                "un'autorita' che dice cio' che vogliamo noi."
            )
        try:
            documento = gate_support.loads(grezzo)
        except json.JSONDecodeError as errore:
            errori.append(f"{voce['percorso']}: non e' JSON ({errore})")
            continue
        canonico = json.dumps(documento, sort_keys=True, separators=(",", ":")).encode(
            "utf-8"
        )
        if hashlib.sha256(canonico).hexdigest() != voce["sha256_canonico"]:
            errori.append(f"{voce['percorso']}: impronta canonica diversa dal lock")
        if documento.get("$schema") != DRAFT_ATTESO:
            errori.append(
                f"{voce['percorso']}: dichiara draft «{documento.get('$schema')}», "
                f"atteso «{DRAFT_ATTESO}». Il validatore e' compilato per Draft 7."
            )
        if voce["draft"] != DRAFT_ATTESO:
            errori.append(f"{voce['percorso']}: il lock dichiara un altro draft")
        atteso_id = documento.get("$id")
        if voce["famiglia"] == "projjson" and atteso_id != voce["id"]:
            errori.append(
                f"{voce['percorso']}: `$id` «{atteso_id}» diverso da quello del "
                "lock. E' con quell'URI che il registro in memoria lo indicizza: "
                "se non combacia, il `$ref` non si risolve."
            )
        documenti[f"{voce['famiglia']}-{voce['versione']}"] = documento
    return documenti, errori

def ref_risolti(documenti: dict[str, dict]) -> list[str]:
    """Ogni `$ref` esterno di GeoParquet punta a un PROJJSON fissato."""
    errori: list[str] = []
    identificatori = {
        documento.get("$id")
        for chiave, documento in documenti.items()
        if chiave.startswith("projjson-")
    }
    for chiave, documento in documenti.items():
        if not chiave.startswith("geoparquet-"):
            continue
        for ref in riferimenti(documento):
            if ref.startswith("#"):
                continue
            if ref not in identificatori:
                errori.append(
                    f"{chiave}: il `$ref` «{ref}» non e' fra gli schemi fissati "
                    f"{sorted(i for i in identificatori if i)}. Il registro e' in "
                    "memoria e non scarica niente: un `$ref` che non c'e' fa "
                    "fallire la compilazione, non una richiesta di rete."
                )
    return errori

def riferimenti(nodo) -> list[str]:
    """Tutti i `$ref` di un documento, a qualunque profondita'."""
    trovati: list[str] = []
    if isinstance(nodo, dict):
        for chiave, valore in nodo.items():
            if chiave == "$ref" and isinstance(valore, str):
                trovati.append(valore)
            else:
                trovati.extend(riferimenti(valore))
    elif isinstance(nodo, list):
        for valore in nodo:
            trovati.extend(riferimenti(valore))
    return trovati

def verifica():
    documents, errors=schemi_fissati()
    if not errors:
        errors.extend(ref_risolti(documents))
    return errors, documents

if __name__ == '__main__':
    errors,_=verifica()
    print('\n'.join(errors) if errors else 'Schemi esterni: digest e riferimenti verificati')
    raise SystemExit(bool(errors))
