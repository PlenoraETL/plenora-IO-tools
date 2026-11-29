"""Verifica direttamente separazione e raggiungibilita dei moduli di prova; nessun conteggio atteso."""

from __future__ import annotations

import pathlib
import re
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))

import perimetro_dei_sorgenti as perimetro  # noqa: E402

RADICE = pathlib.Path(__file__).resolve().parent.parent

#: `plenora-fuzz` e `plenora-bench` sono attrezzaggio: le loro prove, se ce ne
#: fossero, non sono il codice che si spedisce.
FUORI = frozenset({"plenora-fuzz", "plenora-bench"})

#: Un modulo di prove **inline**: l'attributo, poi `mod nome {` con la graffa.
#: La forma che il gate vuole e' `mod nome;`, senza graffa.
MODULO_INLINE = re.compile(
    r"^#\[cfg\((?:all\()?test\b[^\]]*\]\n(?:#\[[^\]]*\]\n)*mod\s+([a-z_][a-z0-9_]*)\s*\{",
    re.M,
)

#: Un `#[cfg(test)]` che **non** dichiara un modulo di prove. Serve a contare
#: quelli che restano su singoli elementi: la dichiarazione `mod tests;` e'
#: precisamente la forma che il gate vuole, e contarla fra i superstiti direbbe
#: che ogni file separato e' un residuo.
ATTRIBUTO_SU_UN_ELEMENTO = re.compile(
    r"^\s*#\[cfg\((?:all\()?test\b[^\]]*\]\n"
    r"(?>(?:\s*#\[[^\]]*\]\n)*)"
    r"(?>\s*)(?!mod\s+[a-z_][a-z0-9_]*\s*;)",
    re.M,
)


def scansiona() -> tuple[list[str], int, int]:
    """`(violazioni, attributi superstiti, file di prove)`."""
    violazioni: list[str] = []
    superstiti = 0
    file_di_prove = 0

    for crate in perimetro.crates(FUORI):
        persi = perimetro.file_non_raggiunti(crate)
        if persi:
            violazioni.append(
                f"{crate.name}: la visita dei `mod` non raggiunge "
                f"{sorted(p.name for p in persi)}. Un file che non e' ne' prodotto "
                "ne' prove sfugge a questo gate e a quello delle dimensioni."
            )
            continue
        prodotto, prove = perimetro.classifica(crate)
        file_di_prove += len(prove)
        for percorso in sorted(prodotto):
            testo = percorso.read_text(encoding="utf-8")
            relativo = percorso.relative_to(RADICE).as_posix()
            for nome in MODULO_INLINE.findall(testo):
                violazioni.append(
                    f"{relativo}: `mod {nome}` e' un modulo di prove **dentro** un "
                    "file di prodotto. Spostalo in un file suo e dichiaralo "
                    f"`#[cfg(test)] mod {nome};`: resta un modulo figlio e vede gli "
                    "stessi privati."
                )
            superstiti += len(ATTRIBUTO_SU_UN_ELEMENTO.findall(testo))

    return violazioni, superstiti, file_di_prove


def main() -> int:
    violazioni, superstiti, file_di_prove = scansiona()
    if violazioni:
        for una in violazioni:
            print(una, file=sys.stderr)
        return 1

    print(
        f"disposizione delle prove verificata: nessun modulo `#[cfg(test)]` inline nei "
        f"sorgenti di prodotto, {file_di_prove} file di prove dichiarati come moduli "
        f"figli, {superstiti} attributi su singoli elementi misurati direttamente."
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
