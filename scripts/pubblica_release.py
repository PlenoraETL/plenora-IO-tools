"""Pubblica solo i byte gia' qualificati; nessun aggiornamento di una release esistente."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]


def inventory(directory):
    files = list(directory.iterdir())
    if not files or any(not p.is_file() for p in files):
        raise ValueError('Directory degli asset vuota o non piatta')
    return {p.name: (p.stat().st_size, hashlib.sha256(p.read_bytes()).hexdigest()) for p in files}


def verify_frozen(candidate, actual, tag):
    version = candidate['versione_manifesto']
    if tag != 'v' + version or candidate.get('release_action_allowed') is not True:
        raise ValueError('Candidate/tag non autorizzati: nessuna promozione dello stato storico')
    rows = candidate.get('artefatti', [])
    if not rows or len({v['nome'] for v in rows}) != len(rows):
        raise ValueError('Inventario congelato vuoto o ambiguo')
    expected = {v['nome']: (v['dimensione'], v['sha256']) for v in rows}
    archives = {name for name in actual if name.endswith(('.tar.gz', '.zip', '.whl'))}
    if archives != set(expected) or any(actual.get(name) != value for name, value in expected.items()):
        raise ValueError('I nuovi artefatti non sono i byte congelati: nuova qualifica necessaria')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--directory', type=Path, required=True)
    parser.add_argument('--pubblica', action='store_true')
    args = parser.parse_args()
    tag, revision = os.environ['RELEASE_TAG'], os.environ['RELEASE_REVISION']
    candidate = json.loads((ROOT / 'assurance/current-state.json').read_text(encoding='utf-8'))['aperto']['candidate_release']
    actual = inventory(args.directory)
    verify_frozen(candidate, actual, tag)
    head = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=ROOT, text=True).strip()
    tagged = subprocess.check_output(['git', 'rev-parse', 'refs/tags/' + tag + '^{}'], cwd=ROOT, text=True).strip()
    if head != revision or tagged != revision:
        raise SystemExit('La pubblicazione non riguarda il checkout qualificato')
    if not args.pubblica:
        return
    repo = os.environ['GITHUB_REPOSITORY']
    def gh(*command):
        return subprocess.check_output(['gh', *command, '--repo', repo], cwd=ROOT, text=True)
    # create fallisce se la release esiste: nessun --clobber e nessuna
    # riconciliazione implicita di una bozza di un'altra corsa.
    gh('release', 'create', tag, *[str(p.resolve()) for p in sorted(args.directory.iterdir())],
       '--verify-tag', '--target', revision, '--draft', '--title', tag, '--generate-notes')
    with tempfile.TemporaryDirectory(prefix='release-verifica-') as temp:
        draft = Path(temp) / 'bozza'
        gh('release', 'download', tag, '--dir', str(draft))
        if inventory(draft) != actual:
            raise SystemExit('Byte della bozza diversi: non pubblico')
        gh('release', 'edit', tag, '--draft=false')
        published = Path(temp) / 'pubblicata'
        gh('release', 'download', tag, '--dir', str(published))
        if inventory(published) != actual:
            raise SystemExit('Byte pubblicati diversi: intervento del titolare richiesto')
    print('Pubblicata e riletta: tutti gli asset coincidono con la bozza verificata.')


if __name__ == '__main__':
    main()
