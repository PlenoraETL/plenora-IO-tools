"""Pin esatti dove servono: interfacce di famiglia e crate vendorizzati.

Regola di famiglia (05/12/2026): il lock e' il pin. Nei manifest una
dipendenza da registro chiede la linea semver; la versione esatta `=x.y.z`
resta obbligatoria per le interfacce di famiglia (`[[interfaces]]` della
politica comune, i tipi che attraversano i confini fra librerie) e per i
crate sostituiti da una copia vendorizzata (`vendor/<nome>`, dove il
requisito deve coincidere con la versione della copia). Le forme invalide
le rifiuta gia' Cargo.
"""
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


def exact_required(root=ROOT):
    """I crate che devono restare a versione esatta: interfacce e vendorizzati."""
    policy = root / '.ci' / 'plenora-dependencies' / 'plenora-dependencies.toml'
    interfaces = set()
    if policy.is_file():
        interfaces = {item['crate'] for item in tomllib.loads(policy.read_text(encoding='utf-8')).get('interfaces', [])}
    vendored = set()
    if (root / 'vendor').is_dir():
        for path in (root / 'vendor').iterdir():
            manifest = path / 'Cargo.toml'
            if manifest.is_file():
                vendored.add(tomllib.loads(manifest.read_text(encoding='utf-8'))['package']['name'])
            vendored.add(path.name)
    return interfaces | vendored


def check(root=ROOT):
    errors = []
    required = exact_required(root)
    for path in [root / 'Cargo.toml', *sorted((root / 'crates').glob('*/Cargo.toml')), root / 'fuzz/Cargo.toml']:
        for name, spec in dependencies(tomllib.loads(path.read_text(encoding='utf-8'))):
            version = spec if isinstance(spec, str) else spec.get('version') if isinstance(spec, dict) else None
            crate = spec.get('package', name) if isinstance(spec, dict) else name
            if isinstance(version, str) and crate in required and not version.startswith('='):
                errors.append(f'{path.relative_to(root)}: {name}: interfaccia o crate vendorizzato senza pin esatto')
    return errors


if __name__ == '__main__':
    errors = check()
    print('\n'.join(errors) if errors else 'Pin esatti su interfacce e crate vendorizzati; gli altri chiedono la linea')
    raise SystemExit(bool(errors))
