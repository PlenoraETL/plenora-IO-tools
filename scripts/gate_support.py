"""Supporti condivisi dei gate superstiti: JSON, perimetro Rust, lessico e doctest."""
from __future__ import annotations
import json
import os
import pathlib
from pathlib import Path
import re

def _unique_pairs(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise json.JSONDecodeError("chiave JSON duplicata", "", 0)
        result[key] = value
    return result

def loads(text):
    """Legge un documento controllando anche gli oggetti annidati e negli array."""
    return json.loads(text, object_pairs_hook=_unique_pairs)

def load(handle):
    """Legge un documento da un file aperto."""
    return loads(handle.read())

RADICE = pathlib.Path(__file__).resolve().parent.parent

DICHIARAZIONE = re.compile(
    r"^(?P<attributi>(?:\s*#\[[^\]]*\]\s*\n)*)"
    r"\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+(?P<nome>[a-z_][a-z0-9_]*)\s*;",
    re.M,
)

# `cfg(test)`, `cfg(all(test, ...))` e `cfg(any(test, feature = "..."))`: un
# modulo compilato solo nelle prove o in uno strumento di misura (il fuzzer, con
# una feature) non e' prodotto (regola del 06/12/2026).
E_DI_PROVA = re.compile(r"#\[cfg\((?:all\(|any\()?test\b")

def _file_del_modulo(genitore: pathlib.Path, nome: str) -> pathlib.Path | None:
    """Dove vive `mod nome;` dichiarato dentro `genitore`.

    Le due forme dell'edizione 2018: `cartella/nome.rs` e
    `cartella/nome/mod.rs`, dove `cartella` e' la directory del modulo
    genitore -- quella con lo stesso nome del file, per un modulo non radice.
    """
    if genitore.name in {"lib.rs", "main.rs", "mod.rs"}:
        cartella = genitore.parent
    else:
        cartella = genitore.parent / genitore.stem
    for candidato in (cartella / f"{nome}.rs", cartella / nome / "mod.rs"):
        if candidato.is_file():
            return candidato
    return None

def classifica(radice_del_crate: pathlib.Path) -> tuple[set[pathlib.Path], set[pathlib.Path]]:
    """I file di prodotto e quelli di prova di un crate, dalla sua radice.

    La visita parte da `lib.rs` o `main.rs` e segue i `mod`. Un modulo
    dichiarato sotto `#[cfg(test)]` mette **se stesso e tutta la sua
    discendenza** fra le prove: un sottomodulo di un modulo di prove e' prove
    anche se la sua dichiarazione non ripete l'attributo.
    """
    prodotto: set[pathlib.Path] = set()
    prove: set[pathlib.Path] = set()

    radici = [
        r for r in (radice_del_crate / "src" / "lib.rs", radice_del_crate / "src" / "main.rs")
        if r.is_file()
    ]
    da_visitare = [(r, False) for r in radici]
    visti: set[pathlib.Path] = set()

    while da_visitare:
        percorso, in_prova = da_visitare.pop()
        if percorso in visti:
            continue
        visti.add(percorso)
        (prove if in_prova else prodotto).add(percorso)

        try:
            testo = percorso.read_text(encoding="utf-8")
        except OSError:
            continue
        for trovata in DICHIARAZIONE.finditer(testo):
            explicit = re.search(r'#\[path\s*=\s*"([^"]+)"\]', trovata.group("attributi"))
            if explicit:
                # Il path nel modulo inline backend e' relativo alla sua directory.
                candidates = [percorso.parent / explicit.group(1)]
                candidates.extend(directory / explicit.group(1) for directory in percorso.parent.iterdir() if directory.is_dir())
                matches = {candidate.resolve() for candidate in candidates if candidate.is_file()}
                figlio = next(iter(matches)) if len(matches) == 1 else None
            else:
                figlio = _file_del_modulo(percorso, trovata.group("nome"))
            if figlio is None:
                continue
            da_visitare.append(
                (figlio, in_prova or bool(E_DI_PROVA.search(trovata.group("attributi"))))
            )

    return prodotto, prove

def file_non_raggiunti(radice_del_crate: pathlib.Path) -> set[pathlib.Path]:
    """I `.rs` del crate che la visita dei `mod` non ha toccato.

    Se non e' vuoto, la visita ha perso qualcosa -- un `#[path]`, un modulo
    dichiarato in una forma che [`DICHIARAZIONE`] non riconosce -- e il gate
    che la usa deve diventare rosso invece di classificare per difetto. Un file
    perso finirebbe in nessuna delle due categorie, e «nessuna violazione»
    sarebbe vero per omissione.
    """
    prodotto, prove = classifica(radice_del_crate)
    tutti = set()
    for cartella, sottocartelle, nomi in os.walk(radice_del_crate / "src"):
        sottocartelle[:] = [s for s in sottocartelle if s != "__pycache__"]
        tutti.update(pathlib.Path(cartella) / n for n in nomi if n.endswith(".rs"))
    return tutti - prodotto - prove

def crates(esclusi: frozenset[str] = frozenset()) -> list[pathlib.Path]:
    return sorted(
        c
        for c in (RADICE / "crates").iterdir()
        if c.is_dir() and (c / "src").is_dir() and c.name not in esclusi
    )

PER_POSIZIONE = ("tests", "benches", "examples")

_CACHE: dict[pathlib.Path, set[pathlib.Path]] = {}

def e_codice_di_prova(percorso: pathlib.Path) -> bool:
    """Vero per un file di prove, comunque lo sia diventato.

    Due modi, e nessuno dei due si vede aprendo il file:

    * **per posizione** -- sta sotto `crates/<crate>/tests|benches|examples/`;
    * **per dichiarazione** -- il `mod` che lo porta sta sotto `#[cfg(test)]`,
      direttamente o attraverso un antenato.

    Prima che le prove uscissero dai file di prodotto la seconda domanda non
    esisteva: bastava saltare le righe fra `#[cfg(test)] mod` e la sua graffa.
    Sette gate lo facevano, ciascuno col proprio ritaglio, e spostare le prove
    li avrebbe fatti sbagliare tutti nello stesso verso -- contando come
    prodotto cio' che prodotto non e'. Questa funzione e' la risposta unica.
    """
    percorso = percorso.resolve()

    # La posizione si legge dalla **forma** del percorso e non dalla sua
    # radice: i chiamanti che costruiscono alberi finti passano percorsi che
    # sotto questo repository non stanno, e pretendere la radice reale
    # risponderebbe «non e' prove» a `crates/driver-x/tests/ostili.rs`.
    parti = percorso.parts
    for i, parte in enumerate(parti):
        if parte == "crates" and i + 2 < len(parti) and parti[i + 2] in PER_POSIZIONE:
            return True

    # La dichiarazione invece vuole il crate vero: leggere i `mod` di un albero
    # che non esiste non e' una domanda a cui si possa rispondere.
    try:
        relativo = percorso.relative_to(RADICE).parts
    except ValueError:
        return False
    if len(relativo) < 3 or relativo[0] != "crates":
        return False

    crate = RADICE / "crates" / relativo[1]
    if crate not in _CACHE:
        _, prove = classifica(crate)
        _CACHE[crate] = {p.resolve() for p in prove}
    return percorso in _CACHE[crate]

DICHIARAZIONE_FN = re.compile(r"\bfn\s+([A-Za-z_][A-Za-z0-9_]*)")

FUORI_DA_UNA_FUNZIONE = "<modulo>"

def sorgenti(radice: Path) -> list[Path]:
    """Tutto il codice Rust del repository.

    Non solo `crates/`: i target di fuzzing vivono in `fuzz/`, e fino alla
    chiusura di S9 non venivano guardati da questo gate. Un costruttore legacy
    in un harness di fuzzing e' codice che compila e che qualcuno rilegge.
    """
    trovate: list[Path] = []
    for radice_parziale in (radice / "crates", radice / "fuzz"):
        if not radice_parziale.is_dir():
            continue
        trovate.extend(
            sorgente
            for sorgente in sorted(radice_parziale.rglob("*.rs"))
            if "target" not in sorgente.relative_to(radice_parziale).parts
        )
    return trovate

INIZIO_BLOCCO = re.compile(r"^\s*(?:///|//!)\s*```(?P<attributi>.*)$")

def doctest_che_devono_compilare(sorgente: str) -> list[tuple[int, str]]:
    """`(riga d'inizio, codice)` dei blocchi doctest che **devono** compilare.

    I blocchi `compile_fail` sono esclusi, e non e' un'allowlist: un blocco
    marcato cosi' e' per definizione la prova che quel codice *non* compila.
    Contarlo come violazione significherebbe rossare proprio la prova che la
    via legacy non esiste piu'.

    Serve perche' `spoglia` cancella i commenti, e un doctest e' codice che
    vive dentro un commento: senza questa funzione il gate non lo vedrebbe.
    """
    blocchi: list[tuple[int, str]] = []
    righe = sorgente.splitlines()
    indice = 0
    while indice < len(righe):
        apertura = INIZIO_BLOCCO.match(righe[indice])
        if apertura is None:
            indice += 1
            continue
        attributi = apertura.group("attributi")
        prima_riga = indice + 2
        corpo: list[str] = []
        indice += 1
        while indice < len(righe) and INIZIO_BLOCCO.match(righe[indice]) is None:
            corpo.append(re.sub(r"^\s*(?:///|//!) ?", "", righe[indice]))
            indice += 1
        indice += 1
        if "compile_fail" not in attributi and "ignore" not in attributi:
            blocchi.append((prima_riga, "\n".join(corpo)))
    return blocchi

CARATTERE_LETTERALE = re.compile(r"'(?:\\(?:u\{[0-9a-fA-F]{1,6}\}|x[0-9a-fA-F]{2}|.)|[^\\'\n])'")

def spoglia(sorgente: str) -> str:
    """Rimuove commenti e stringhe, sostituendoli con spazi.

    Questo file e la documentazione di S9 nominano i costruttori legacy in ogni
    riga: senza lo spoglio, un gate del genere conterebbe la propria
    motivazione.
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
        elif c == "'" and (carattere := CARATTERE_LETTERALE.match(sorgente, i)):
            # Un carattere letterale, anche `'"'`: senza questo ramo il suo
            # doppio apice apriva una stringa che inghiottiva il resto del file.
            # Un lifetime (`'a`) non chiude con un apice e non corrisponde.
            fuori.append(" " * (carattere.end() - i))
            i = carattere.end()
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

def _corpo(testo: str, dopo_il_nome: int) -> tuple[int, int] | None:
    n = len(testo)
    i = dopo_il_nome
    tonde = 0
    while i < n:
        c = testo[i]
        if c == "(":
            tonde += 1
        elif c == ")":
            tonde -= 1
        elif tonde == 0 and c == ";":
            return None
        elif tonde == 0 and c == "{":
            break
        i += 1
    if i >= n:
        return None
    profondita = 0
    j = i
    while j < n:
        if testo[j] == "{":
            profondita += 1
        elif testo[j] == "}":
            profondita -= 1
            if profondita == 0:
                return (i, j)
        j += 1
    return None

def intervalli_di_funzione(testo: str) -> list[tuple[int, int, str]]:
    intervalli: list[tuple[int, int, str]] = []
    for m in DICHIARAZIONE_FN.finditer(testo):
        estremi = _corpo(testo, m.end())
        if estremi is not None:
            intervalli.append((estremi[0], estremi[1], m.group(1)))
    return intervalli

def funzione_che_racchiude(
    intervalli: list[tuple[int, int, str]], posizione: int
) -> str:
    candidato = FUORI_DA_UNA_FUNZIONE
    inizio_migliore = -1
    for inizio, fine, nome in intervalli:
        if inizio <= posizione <= fine and inizio > inizio_migliore:
            candidato = nome
            inizio_migliore = inizio
    return candidato

