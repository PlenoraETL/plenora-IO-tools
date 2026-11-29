#!/usr/bin/env python3
"""I default WKB in produzione richiedono una ragione adiacente; nessuno snapshot."""

from __future__ import annotations

import re
try:
    from .gate_support import spoglia
except ImportError:
    from gate_support import spoglia
import sys

sys.path.insert(0, str(__import__('pathlib').Path(__file__).resolve().parent))

import gate_support as perimetro  # noqa: E402
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]

OCCORRENZA = re.compile(r"WkbLimits::default\(\)")

ATTREZZAGGIO = ("plenora-bench", "plenora-fuzz", "fuzz")


def sorgenti(radice: Path) -> list[Path]:
    trovati: list[Path] = []
    for sotto in (radice / "crates", radice / "fuzz"):
        if not sotto.is_dir():
            continue
        for sorgente in sorted(sotto.rglob("*.rs")):
            if "target" in sorgente.relative_to(sotto).parts:
                continue
            trovati.append(sorgente)
    return trovati




def righe_di_test(testo: str) -> set[int]:
    """Numeri di riga (1-based) dentro un modulo `#[cfg(test)]`."""
    dentro: set[int] = set()
    i = 0
    while True:
        j = testo.find("#[cfg(test)]", i)
        if j == -1:
            break
        apertura = testo.find("{", j)
        if apertura == -1:
            break
        if "mod " not in testo[j:apertura]:
            i = j + 1
            continue
        profondita = 0
        k = apertura
        while k < len(testo):
            if testo[k] == "{":
                profondita += 1
            elif testo[k] == "}":
                profondita -= 1
                if profondita == 0:
                    break
            k += 1
        prima = testo.count("\n", 0, j) + 1
        ultima = testo.count("\n", 0, k) + 1
        dentro.update(range(prima, ultima + 1))
        i = k
    return dentro


def verifica(radice: Path) -> tuple[list[str], dict[str, int]]:
    """Ritorna `(violazioni, conteggi per categoria)`."""
    conteggi = {nome: 0 for nome in ("test", "attrezzaggio", "produzione")}
    errori: list[str] = []

    for sorgente in sorgenti(radice):
        testo = spoglia(sorgente.read_text(encoding="utf-8"))
        if not OCCORRENZA.search(testo):
            continue
        percorso = sorgente.relative_to(radice).as_posix()
        parti = sorgente.relative_to(radice).parts
        crate = parti[1] if percorso.startswith("crates/") else parti[0]
        # Un file **intero** di prove conta come test, riga per riga: da quando
        # i moduli `#[cfg(test)]` sono usciti dai file di prodotto, cercare
        # l'attributo dentro il file direbbe che ottantuno occorrenze di prova
        # sono produzione. La classificazione la da' `gate_support`.
        if perimetro.e_codice_di_prova(sorgente):
            in_test = set(range(1, testo.count(chr(10)) + 2))
        else:
            in_test = righe_di_test(testo)
        for trovata in OCCORRENZA.finditer(testo):
            riga = testo.count("\n", 0, trovata.start()) + 1
            if crate in ATTREZZAGGIO:
                conteggi["attrezzaggio"] += 1
            elif riga in in_test:
                conteggi["test"] += 1
            else:
                conteggi["produzione"] += 1
                originali = sorgente.read_text(encoding="utf-8").splitlines()
                if riga < 2 or not re.fullmatch(r"\s*// Motivo default WKB: \S.{14,}", originali[riga - 2]):
                    errori.append(f"{percorso}:{riga}: default WKB senza ragione adiacente")

    return errori, conteggi


def main() -> int:
    errori, conteggi = verifica(ROOT)
    if errori:
        for messaggio in errori:
            print(messaggio, file=sys.stderr)
        return 1

    print(
        "WkbLimits::default() censiti: "
        f"{conteggi['produzione']} motivati in produzione, "
        "zero residui, "
        f"{conteggi['test']} nei test, "
        f"{conteggi['attrezzaggio']} nell'attrezzaggio"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
