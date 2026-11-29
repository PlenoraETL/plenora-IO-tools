"""Versioni dirette esatte; le forme invalide sono gia rifiutate da Cargo."""
from pathlib import Path
import tomllib
ROOT = Path(__file__).resolve().parents[1]

def dependencies(value):
    if isinstance(value, dict):
        for key, child in value.items():
            if key in ('dependencies', 'dev-dependencies', 'build-dependencies'):
                yield from child.items()
            else:
                yield from dependencies(child)

def check(root=ROOT):
    errors=[]
    for path in [root/'Cargo.toml', *sorted((root/'crates').glob('*/Cargo.toml')), root/'fuzz/Cargo.toml']:
        for name, spec in dependencies(tomllib.loads(path.read_text(encoding='utf-8'))):
            version=spec if isinstance(spec,str) else spec.get('version') if isinstance(spec,dict) else None
            if isinstance(version,str) and not version.startswith('='):
                errors.append(f'{path.relative_to(root)}: {name}: pin di versione non esatto')
    return errors

if __name__ == '__main__':
    errors=check()
    print('\n'.join(errors) if errors else 'Versioni dirette esatte')
    raise SystemExit(bool(errors))
