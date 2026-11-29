"""Ogni ripiego dichiara la propria ragione accanto alla chiamata, senza registro."""
from pathlib import Path
import re
try:
    from .check_errori_redatti import spoglia
except ImportError:
    from check_errori_redatti import spoglia

ROOT = Path(__file__).resolve().parents[1]
CHIAMATA = re.compile(r"\bunwrap_or(?:_else|_default)?\s*\(")


def verifica_testo(testo, nome):
    pulito = spoglia(testo)
    righe = testo.splitlines()
    errori = []
    for match in CHIAMATA.finditer(pulito):
        riga = pulito.count('\n', 0, match.start())
        # Il commento deve essere sulla riga immediatamente precedente;
        # stringhe e chiamate nominate nei commenti non sono ripieghi.
        motivo = re.fullmatch(r'\s*// Motivo fallback:\s*(\S.*)', righe[riga - 1]) if riga else None
        if not motivo or len(motivo[1].strip()) < 15:
            errori.append(f'{nome}:{riga + 1}: fallback senza motivazione adiacente')
    return errori


def verifica(root=ROOT):
    return [error for path in sorted((root / 'crates').rglob('*.rs'))
            for error in verifica_testo(path.read_text(encoding='utf-8'), path.relative_to(root))]


def main():
    errors = verifica()
    print('\n'.join(errors) if errors else 'Fallback: motivazioni adiacenti verificate, nessun conteggio atteso.')
    return int(bool(errors))


if __name__ == '__main__':
    raise SystemExit(main())
