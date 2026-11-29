#!/usr/bin/env python3
"""I default WKB in produzione richiedono una ragione adiacente; nessuno snapshot."""

from __future__ import annotations

import re
import sys

sys.path.insert(0, str(__import__('pathlib').Path(__file__).resolve().parent))

import perimetro_dei_sorgenti as perimetro  # noqa: E402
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


def spoglia(sorgente: str) -> str:
    """Rimuove commenti e stringhe, sostituendoli con spazi.

    Un commento che spiega **perche'** un tipo e' stato rimosso ne nomina il
    nome, ed e' esattamente cio' che questo file fa in ogni sua riga. Senza lo
    spoglio, un gate del genere vieterebbe di documentare la propria ragione.
    """
    fuori: list[str] = []
    i = 0
    n = len(sorgente)
    while i < n:
        c = sorgente[i]
        due = sorgente[i : i + 2]
        if due == "//":
            j = sorgente.find("\n", i)
            j = n if j == -1 else j
            fuori.append(" " * (j - i))
            i = j
        elif due == "/*":
            profondita = 1
            j = i + 2
            while j < n and profondita:
                if sorgente[j : j + 2] == "/*":
                    profondita += 1
                    j += 2
                elif sorgente[j : j + 2] == "*/":
                    profondita -= 1
                    j += 2
                else:
                    j += 1
            fuori.append("".join(" " if ch != "\n" else "\n" for ch in sorgente[i:j]))
            i = j
        elif c == "r" and sorgente[i + 1 : i + 2] in ('"', "#"):
            m = re.match(r'r(#*)"', sorgente[i:])
            if not m:
                fuori.append(c)
                i += 1
                continue
            chiusura = '"' + m.group(1)
            j = sorgente.find(chiusura, i + m.end())
            j = n if j == -1 else j + len(chiusura)
            fuori.append("".join(" " if ch != "\n" else "\n" for ch in sorgente[i:j]))
            i = j
        elif c == '"':
            j = i + 1
            while j < n:
                if sorgente[j] == "\\":
                    j += 2
                    continue
                if sorgente[j] == '"':
                    j += 1
                    break
                j += 1
            fuori.append("".join(" " if ch != "\n" else "\n" for ch in sorgente[i:j]))
            i = j
        else:
            fuori.append(c)
            i += 1
    return "".join(fuori)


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
        # sono produzione. La classificazione la da' `perimetro_dei_sorgenti`.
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
