#!/usr/bin/env python3
"""Verifica i link locali dei Markdown senza imporre forma o inventari.

Include documenti tracciati e nuovi non ignorati; esclude le copie di terzi,
i cui link appartengono ai repository di origine. Non compila o riscrive file.
Verifica i percorsi, non gli URL remoti o i frammenti HTML.
"""
from __future__ import annotations
import argparse
from pathlib import Path
import re
import subprocess
import sys
from urllib.parse import unquote, urlsplit

ROOT = Path(__file__).resolve().parents[1]


def documenti(root: Path = ROOT) -> list[Path]:
    """Discovery dei Markdown presenti, senza un elenco di nomi ammessi."""
    result = subprocess.run(
        ['git', 'ls-files', '--cached', '--others', '--exclude-standard', '-z', '--', '*.md'],
        cwd=root, capture_output=True, check=True)
    names = {name.decode('utf-8') for name in result.stdout.split(b'\0') if name}
    return [root / name for name in sorted(names)
            if not name.startswith(('vendor/', 'contracts/copie-dal-pin/'))
            and (root / name).is_file()]


def destinazioni(text: str) -> list[str]:
    """Link inline, immagini e definizioni reference; esclusi esempi di codice."""
    text = re.sub(r'^\s*(`{3,}|~{3,})[^\n]*\n.*?^\s*\1\s*$', '', text, flags=re.M | re.S)
    text = re.sub(r'<!--.*?-->', '', text, flags=re.S)
    text = re.sub(r'`+[^`\n]*`+', '', text)
    target = r'''(<[^>\n]+>|[^\s)]+)(?:\s+['"][^\n]*?['"])?'''
    inline = re.findall(r'!?\[[^\]\n]*\]\(\s*' + target + r'\s*\)', text)
    references = re.findall(r'^\s*\[[^\]\n]+\]:\s*' + target, text, re.M)
    return [value.removeprefix('<').removesuffix('>') for value in inline + references]


def collegamenti(root: Path = ROOT) -> list[str]:
    errors = []
    for source in documenti(root):
        for target in destinazioni(source.read_text(encoding='utf-8')):
            url = urlsplit(target)
            if url.scheme or url.netloc or not url.path:
                continue
            path = unquote(url.path)
            resolved = (root / path.lstrip('/') if path.startswith('/') else source.parent / path)
            if not resolved.exists():
                errors.append(f'{source.relative_to(root).as_posix()}: collegamento rotto verso {target}')
    return errors


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    # Compatibilita con le invocazioni esistenti: i link non dipendono dal binario.
    parser.add_argument('--binary', type=Path, help=argparse.SUPPRESS)
    parser.parse_args(argv)
    errors = collegamenti()
    for error in errors:
        print(error, file=sys.stderr)
    if not errors:
        print('docset: collegamenti locali validi')
    return int(bool(errors))


if __name__ == '__main__':
    raise SystemExit(main())
