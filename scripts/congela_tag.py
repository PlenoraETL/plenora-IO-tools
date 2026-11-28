"""Registra il tag immutabile; non inventa qualifica o autorizzazione."""
import json
import os
from pathlib import Path
import subprocess
import tomllib


def main():
    root = Path(__file__).resolve().parents[1]
    def git(*args):
        return subprocess.check_output(['git', *args], cwd=root, text=True).strip()
    version = tomllib.loads((root / 'Cargo.toml').read_text(encoding='utf-8'))['workspace']['package']['version']
    tag = os.environ['RELEASE_TAG']
    revision = git('rev-parse', 'HEAD')
    if tag != 'v' + version or git('rev-parse', 'refs/tags/' + tag + '^{}') != revision:
        raise SystemExit('Tag, versione e checkout non coincidono')
    if git('status', '--porcelain'):
        raise SystemExit('Congelamento rifiutato: albero sporco')
    record = dict(tag=tag, revisione=revision, versione=version,
                  albero=git('rev-parse', 'HEAD^{tree}'), tag_object=git('rev-parse', 'refs/tags/' + tag))
    path = root / 'target/congelamento.json'
    path.parent.mkdir(exist_ok=True)
    path.write_text(json.dumps(record, indent=2) + '\n', encoding='utf-8')
    with open(os.environ['GITHUB_OUTPUT'], 'a', encoding='utf-8') as stream:
        stream.write(f'revisione={revision}\nversione={version}\n')


if __name__ == '__main__':
    main()
