#!/usr/bin/env python3
"""Nomi legacy vietati: modulo resource, tipi e accessori. Nessun censimento di file o Default."""

from __future__ import annotations

import re
import sys
from pathlib import Path
try:
    from .gate_support import spoglia
except ImportError:
    from gate_support import spoglia

ROOT = Path(__file__).resolve().parents[1]

# I file che non devono esistere.

VIETATI = [
(
        # Sia `mod resource;` sia il modulo inline `mod resource { ... }`: il
        # secondo reintrodurrebbe il modello senza bisogno di ricreare il
        # file, ed e' la forma che la prima versione del gate non vedeva.
        re.compile(
            r"^\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+resource\s*[;{]",
            re.MULTILINE,
        ),
        "il modulo `resource` e' stato eliminato in S4.e insieme al modello "
        "legacy dei contatori",
    ),
(
        re.compile(r"\bResourceBudget\b"),
        "`ResourceBudget` e' sostituito da `OperationBudget`: i contatori "
        "cumulativi vivono nell'operazione, non in un budget parallelo",
    ),
(
        re.compile(r"\bResourceLease\b"),
        "`ResourceLease` e' sostituito da `CountedLease` per i contatori e da "
        "`InternalMemoryLease`/`SpillLease` per le occupazioni: solo queste "
        "ultime sanno ridursi senza restituire quota, che e' cio' su cui "
        "poggia l'handoff senza finestra",
    ),
(
        re.compile(r"\bResourceLimits\b"),
        "`ResourceLimits` e' confluito in `PipelineLimits`, dove la "
        "divergenza dal vecchio `Limits` — finding L0.2 — non e' piu' "
        "rappresentabile",
    ),
(
        re.compile(r"\bResourceKind\b"),
        "`ResourceKind` e' sostituito da `OperationCounter` per i contatori e "
        "dai metodi del context per memoria, spill e concorrenza",
    ),
(
        # Il tipo esatto, non `PipelineLimits` ne' `WkbLimits`: **la sola**
        # lookbehind basta, perche' esclude qualunque cosa preceda il nome
        # dentro un identificatore composto.
        #
        # La prima versione aggiungeva anche `(?!\s*::\s*wkb)`. Era un buco:
        # non escludeva nulla di legittimo — `WkbLimits` e' gia' coperto dalla
        # lookbehind — e lasciava passare un `Limits` reintrodotto con quello
        # specifico accesso, che e' proprio la forma piu' probabile in un
        # revert del vecchio `effective_wkb()`.
        re.compile(r"(?<![A-Za-z0-9_])Limits\b"),
        "il tipo `Limits` e' sostituito da `PipelineLimits`. `WkbLimits` "
        "resta: e' un tipo del contratto geometrico, non del budget",
    ),
(
        re.compile(r"\bBudgetPayload\b"),
        "`BudgetPayload` era il ponte transitorio fra i due modelli: senza un "
        "secondo modello non ha nulla da mediare",
    ),
(
        re.compile(r"\bfrom_legacy\b"),
        "i costruttori `from_legacy` costruivano opzioni sul modello vecchio",
    ),
(
        re.compile(r"\blegacy_budget\b|\blegacy_limits\b"),
        "gli accessori `legacy_*` esponevano il ramo vecchio del payload",
    ),
(
        re.compile(r"\bresource_budget\b"),
        "`resource_budget` era l'accessore al budget legacy dalle opzioni",
    )
]


def sorgenti_rust(root: Path) -> list[Path]:
    """Ogni `.rs` di ogni crate piu' `fuzz/`, non solo quelli sotto `src/`.

    Un test d'integrazione, un benchmark, un `examples/` o un `build.rs` sono
    posti dove si scrive codice di servizio con meno attenzione, ed e' li' che
    un tipo rimosso rientrerebbe piu' facilmente.
    """
    trovati: list[Path] = []
    for radice in (root / "crates", root / "fuzz"):
        if not radice.is_dir():
            continue
        for sorgente in sorted(radice.rglob("*.rs")):
            if "target" in sorgente.relative_to(radice).parts:
                continue
            trovati.append(sorgente)
    return trovati




def main() -> int:
    errori: list[str] = []

    for sorgente in sorgenti_rust(ROOT):
        testo = spoglia(sorgente.read_text(encoding="utf-8"))
        percorso = sorgente.relative_to(ROOT).as_posix()
        for modello, motivo in VIETATI:
            for trovato in modello.finditer(testo):
                riga = testo.count("\n", 0, trovato.start()) + 1
                nome = trovato.group(0).strip().splitlines()[0]
                errori.append(f"{percorso}:{riga}: `{nome}` — {motivo}.")

    if errori:
        print(
            "Il modello budget legacy e' rientrato. Rimosso in S4.e, non ha "
            "un percorso di ritorno supportato:",
            file=sys.stderr,
        )
        for messaggio in errori:
            print(f"  {messaggio}", file=sys.stderr)
        return 1

    print("nessun residuo del modello budget legacy")
    return 0


if __name__ == "__main__":
    sys.exit(main())
