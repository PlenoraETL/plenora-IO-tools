#!/usr/bin/env python3
"""Ereditarieta dei lint e deroghe dichiarate; unsafe gia rifiutato da rustc."""

from __future__ import annotations

import json
import pathlib
import re
import sys
import tomllib

try:
    from . import gate_support
except ImportError:
    import gate_support

RADICE = pathlib.Path(__file__).resolve().parent.parent
REGISTRO = RADICE / "assurance" / "registries" / "dependency-exceptions.json"

# Un `unsafe` scritto: blocco, funzione, impl, trait, extern. Nei commenti e
# nelle stringhe la parola puo' comparire, e il gate guarda solo il codice.
UNSAFE = re.compile(r"\bunsafe\s*(\{|fn\b|impl\b|trait\b|extern\b)")
ALLOW = re.compile(r"allow\s*\(\s*unsafe_code\s*\)")


STRINGA = re.compile(r'"(?:\\.|[^"\\])*"')




def problemi(radice: pathlib.Path) -> list[str]:
    trovati: list[str] = []
    registro = gate_support.loads((radice / REGISTRO.relative_to(RADICE)).read_text(encoding="utf-8"))
    registrati = {voce.get("crate_del_workspace") for voce in registro.get("unsafe_nelle_dipendenze", [])}
    derogati = {voce.get("crate_del_workspace") for voce in registro.get("deroghe_al_forbid", [])}

    for manifesto in sorted((radice / "crates").glob("*/Cargo.toml")):
        crate = manifesto.parent
        nome = crate.name
        dati = tomllib.loads(manifesto.read_text(encoding="utf-8"))
        if nome in derogati:
            # Una deroga dichiarata vale solo per un crate che non si spedisce.
            if dati.get("package", {}).get("publish") is not False:
                trovati.append(f"{nome}: derogato al `forbid` ma pubblicabile")
            continue
        if dati.get("lints", {}).get("workspace") is not True:
            trovati.append(f"{nome}: non eredita i lint del workspace (`[lints] workspace = true`)")
        if "pyo3" in dati.get("dependencies", {}) and nome not in registrati:
            trovati.append(
                f"{nome}: dipende da `pyo3` e non ha la voce in "
                "`unsafe_nelle_dipendenze` del registro delle eccezioni"
            )
    return trovati


def main() -> int:
    trovati = problemi(RADICE)
    for problema in trovati:
        print(problema, file=sys.stderr)
    if trovati:
        return 1
    print("Lint ereditati; deroghe e unsafe delle dipendenze registrati")
    return 0


if __name__ == "__main__":
    sys.exit(main())
