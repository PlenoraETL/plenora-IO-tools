"""Piano eseguibile condiviso da qualifica, discovery e gruppi CI.

I workflow custodiscono provisioning e matrici; qui si dichiarano comandi,
ambienti e rinvii. Nessun comando viene indovinato dai blocchi shell.
"""
from __future__ import annotations
import argparse
import os
from pathlib import Path
import shlex
import sys

ROOT = Path(__file__).resolve().parents[1]
GRUPPI = {
    'rust': {'workspace', 'workspace-all-features', 'doctest', 'fmt', 'clippy', 'clippy-safety', 'buste-cli'},
    'statici': {'prove-fonte-unica', 'fixture-generators'},
    'sdk': {'sdk-python'},
}

# Comandi statici: nessuna build, rete, registrazione o misura sostituita da
# uno snapshot. La lista e' una politica di esecuzione, non un conteggio.
STATIC = [
    ["fuzz_release.py", "--check-policy"],
    ["check_python_version.py", "--runtime"], ["system_qualification.py"], ["check_async_surface.py"],
    ["check_action_pins.py"], ["check_public_identity.py"],
    ["check_docset.py"], ["check_comments.py"], ["check_test_layout.py"],
    ["code_size.py"], ["check_unsafe_forbid.py"],
    ["check_dependency_pins.py"], ["check_toolchain_pins.py"],
    ["check_coverage_exclusions.py"], ["check_prevalidazione_decoder.py"],
    ["check_assurance_n1_prove.py", "--confine-deterministiche"], ["check_quarantena_fuzz.py"], ["check_riuso_evidenze.py"],
    ["check_assurance_fallbacks.py"], ["check_no_legacy_budget.py"],
    ["check_assurance_n1.py", "--integrita"],
    ["check_errori_redatti.py"], ["check_wkb_limits_defaults.py"],
    ["check_permit_boundary.py"], ["check_niente_leak.py"],
    ["check_capability_input_ostile.py"],
    ["check_metadati_geoparquet.py"], ["check_schemi_geoparquet.py"],
    ["check_categorie_di_perdita.py"], ["check_protocollo_v2.py"],
    ["check-conversioni.py"],
    ["check-fixture-canoniche.py"], ["generate_shared_wkb_corpus.py", "--check"],
    ["genera_semi_shp.py", "--verifica"],
    ["genera_fixture_filegdb.py", "--verifica"],
    ["genera_semi_filegdb.py", "--verifica"],
    ["genera_semi_s12.py", "--verifica"], ["genera_semi_gpkg.py", "--verifica"],
    ["check_cargo_deny.py"],
]


EXTRA = [
    ('guardia/scripts/check_profondita_fuzz.py/shp_reader', ['PY', 'scripts/check_profondita_fuzz.py', 'shp_reader'], None, 'Clone LF / runtime Linux'),
    ('guardia/scripts/check_profondita_fuzz.py/filegdb_reader', ['PY', 'scripts/check_profondita_fuzz.py', 'filegdb_reader'], None, 'Clone LF / runtime Linux'),
    ('guardia/scripts/check_profondita_fuzz.py/wkt_parse', ['PY', 'scripts/check_profondita_fuzz.py', 'wkt_parse'], None, 'Clone LF / runtime Linux'),
    ('guardia/scripts/check_profondita_fuzz.py/geojson_reader', ['PY', 'scripts/check_profondita_fuzz.py', 'geojson_reader'], None, 'Clone LF / runtime Linux'),
    ('guardia/scripts/check_asan_filegdb.py', ['PY', 'scripts/check_asan_filegdb.py'], None, 'Clone LF / runtime Linux'),
    ('guardia/scripts/check_arrow_external.py', ['PY', 'scripts/check_arrow_external.py', '--static-only'], None, None),
    ('guardia/scripts/check_gdal_fork.py', ['PY', 'scripts/check_gdal_fork.py'], None, None),
    ('rust/Verify governed DXF fork', ['PY', 'scripts/check_dxf_fork.py'], None, None),
    ('guardia/scripts/check_shapefile_fork.py', ['PY', 'scripts/check_shapefile_fork.py'], None, None),
    ('guardia/scripts/check_parquet_fork.py', ['PY', 'scripts/check_parquet_fork.py'], None, None),
    ('fuzz/Replay every versioned seed under AddressSanitizer', ['PY', 'scripts/fuzz_release.py', '--execute'], None, 'Ambiente Linux/CI richiesto'),
    ('windows/Gli avvisi di licenza dei crate, sul grafo Windows', ['PY', 'scripts/avvisi_crate.py'], None, None),
    ('gdal-linux-matrix/Verify compiled GDAL symbol compatibility', ['PY', 'scripts/check_gdal_symbols.py'], None, 'Ambiente Linux/CI richiesto'),
    ('coverage/Verify the coverage report respects the declared scope', ['PY', 'scripts/check_coverage_exclusions.py', '--lcov', 'lcov.info'], None, 'Ambiente Linux/CI richiesto'),
    ('guardia/scripts/check_manifesto_adozione.py', ['PY', 'scripts/check_manifesto_adozione.py', '--contracts', '.plenora-contracts', '--redatto'], None, None),
    ('guardia/scripts/check_copie_dal_pin.py', ['PY', 'scripts/check_copie_dal_pin.py', '--contracts', '.plenora-contracts'], None, None),
    ('profilo-pubblico/Verifica black-box contro il pin', ['PY', 'scripts/check_public_contracts.py', '--contracts', '.plenora-contracts', '--cli', 'target/debug/plenora-io'], None, None),
    ('profilo-pubblico/Conflitti footer e campo, tutte le celle anche dopo un errore', ['PY', 'scripts/check_footer_field_conflicts.py', '--cli', 'target/debug/plenora-io'], None, None),
    ('guardia/scripts/check_superficie_rust.py', ['PY', 'scripts/check_superficie_rust.py'], None, 'Clone LF / runtime Linux'),
    ('python-sdk/Costruisci wheel e sdist', ['PY', 'scripts/costruisci-pacchetto-python.py', '--uscita', 'target/qualifica-pacchetti'], None, None),
    ('python-sdk/I modelli non divergono dal protocollo', ['PY', 'scripts/check_sdk_python.py'], None, None),
    ('misura/shp_reader', ['bash', 'scripts/fuzz-profondita.sh', 'shp_reader'], 'Clone LF e toolchain fuzz Linux', 'Clone LF e toolchain fuzz Linux'),
    ('misura/geojson_reader', ['bash', 'scripts/fuzz-profondita.sh', 'geojson_reader'], 'Clone LF e toolchain fuzz Linux', 'Clone LF e toolchain fuzz Linux'),
    ('misura/wkt_parse', ['bash', 'scripts/fuzz-profondita.sh', 'wkt_parse'], 'Clone LF e toolchain fuzz Linux', 'Clone LF e toolchain fuzz Linux'),
    ('misura/filegdb_reader', ['bash', 'scripts/fuzz-profondita.sh', 'filegdb_reader'], 'Clone LF e toolchain fuzz Linux', 'Clone LF e toolchain fuzz Linux'),
    ('misura/asan', ['bash', 'scripts/asan-filegdb.sh'], 'Clone LF e toolchain ASan Linux', 'Clone LF e toolchain ASan Linux'),
    ('rinvii/impronte-LF', ['PY', 'scripts/check_profondita_fuzz.py', '--aggiorna-rinvii'], 'Solo in --rigenera su clone LF; WSL/CI/VM, mai una misura nuova', 'Solo in --rigenera su clone LF; WSL/CI/VM, mai una misura nuova'),
]

# Rinvii per ambiente; matrici, provisioning e passi sono espansi da ci_locale.
AMBIENTI_CI = (
    '.github/workflows/ci.yml:qualifica[0]',
    '.github/workflows/ci.yml:windows[0]',
    '.github/workflows/ci.yml:gdal[0]',
    '.github/workflows/notturno.yml:fuzz[0]',
    '.github/workflows/notturno.yml:coverage[0]',
    '.github/workflows/notturno.yml:dependency-policy[0]',
    '.github/workflows/notturno.yml:supply-chain[0]',
    '.github/workflows/notturno.yml:gdal-linux-matrix[0]',
    '.github/workflows/notturno.yml:gdal-linux-matrix[1]',
    '.github/workflows/release.yml:python-wheel-abi3[0]',
    '.github/workflows/release.yml:python-wheel-abi3[1]',
    '.github/workflows/release.yml:python-abi3-runtime[0]',
    '.github/workflows/release.yml:python-abi3-runtime[1]',
)


def selezioni_invocate(run: str):
    """Legge argv e selezione del runner, indipendentemente dal nome di Python."""
    parser = argparse.ArgumentParser(add_help=False, exit_on_error=False)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument('--solo-verifica', action='store_true')
    mode.add_argument('--rigenera', action='store_true')
    parser.add_argument('--gruppo', choices=('completo', *GRUPPI), default='completo')
    parser.add_argument('--timeout', type=int, default=1800)
    parser.add_argument('--gate', action='append')
    for line in run.splitlines():
        try:
            argv = shlex.split(line)
            if len(argv) < 3 or Path(argv[0]).name not in ('python', 'python3', 'python.exe', 'python3.14'):
                continue
            if argv[1] != 'scripts/qualifica.py':
                continue
            args, unknown = parser.parse_known_args(argv[2:])
        except (ValueError, argparse.ArgumentError):
            continue
        if unknown or not args.solo_verifica or (args.gate and args.gruppo != 'completo'):
            continue
        yield args


def gruppi_invocati(run: str) -> set[str]:
    groups = set()
    for args in selezioni_invocate(run):
        if args.gate:
            continue
        if args.gruppo == 'completo':
            groups.update(GRUPPI)
        else:
            groups.add(args.gruppo)
    return groups


def gate_invocati(run: str) -> set[str]:
    return {name for args in selezioni_invocate(run) for name in args.gate or []}


def piano(rigenera=False):
    py = sys.executable
    commands = []

    def add(name, args, env=None, deferred=None):
        if (sys.platform == 'win32' and '--all-features' in args
                and not (os.environ.get('GDAL_HOME') or os.environ.get('GDAL_LIB_DIR'))):
            deferred = 'Runtime GDAL nativo non configurato; eseguire nella CI/VM con libgdal-dev'
        commands.append(dict(gate=name, argv=args, ambiente=env or {}, motivo=deferred))

    if rigenera:
        for script, args in [
            ('check_gdal_fork.py', ['--aggiorna']),
        ]:
            add('rigenera/' + script, [py, 'scripts/' + script, *args])
        add('rigenera/rinvii-LF', [py, 'scripts/check_profondita_fuzz.py', '--aggiorna-rinvii'],
            deferred='Richiede clone LF in WSL/CI/VM' if sys.platform == 'win32' else None)
    add('workspace', ['cargo', 'test', '--workspace', '--all-targets', '--locked'])
    add('workspace-all-features', ['cargo', 'test', '--workspace', '--all-targets', '--all-features', '--locked', '--no-fail-fast'])
    add('doctest', ['cargo', 'test', '--workspace', '--doc', '--locked'])
    add('build-release', ['cargo', 'build', '--workspace', '--release', '--locked'])
    add('buste-cli', [py, 'scripts/check_buste_v2.py'])
    add('grafo-workspace', ['cargo', 'metadata', '--locked', '--format-version', '1'])
    add('grafo-fuzz', ['cargo', 'metadata', '--manifest-path', 'fuzz/Cargo.toml', '--locked', '--format-version', '1'])
    add('prove-fonte-unica', [py, 'scripts/gate_inventory.py'])
    # Piano piatto: qualifica e' l'unico runner, anche per la discovery.
    try:
        from .gate_inventory import discover_tests
    except ImportError:
        from gate_inventory import discover_tests
    for native, paths in discover_tests(ROOT).items():
        for path in paths:
            name = 'self-test/' + path.relative_to(ROOT).as_posix()
            add(name, [py, '-m', 'unittest', '.'.join(path.relative_to(ROOT).with_suffix('').parts)],
                deferred='Ambiente Linux/CI richiesto' if native and sys.platform == 'win32' else None)
            GRUPPI['statici'].add(name)
    for path in sorted((ROOT / 'scripts').rglob('test_*.sh')):
        add('self-test/' + path.name, ['bash', path.relative_to(ROOT).as_posix()],
            deferred='Ambiente Linux/CI richiesto' if sys.platform == 'win32' else None)
    for command in STATIC:
        name = 'statico/' + command[0]
        add(name, [py, 'scripts/' + command[0], *command[1:]])
        GRUPPI['statici'].add(name)
    add('fixture-generators', [py, 'scripts/check_fixture_generators.py'])
    add('deny', [py, 'scripts/check_cargo_deny.py', '--esegui'], deferred='Workflow notturno: supply-chain')
    add('audit', [py, 'scripts/audit_ignores.py', '--esegui'], deferred='Workflow notturno: supply-chain')
    add('fmt', ['cargo', 'fmt', '--all', '--', '--check'])
    add('clippy', ['cargo', 'clippy', '--workspace', '--all-targets', '--all-features', '--locked', '--', '-D', 'warnings'])
    add('clippy-safety', ['cargo', 'clippy', '--workspace', '--lib', '--bins', '--all-features', '--locked',
                         '--exclude', 'plenora-bench', '--exclude', 'plenora-fuzz', '--', '-D', 'warnings',
                         '-D', 'unsafe-code', *sum((['-D', 'clippy::' + x] for x in
                         ('unwrap_used', 'expect_used', 'panic', 'unreachable', 'todo', 'unimplemented')), [])])
    add('build-cli', ['cargo', 'build', '--locked', '-p', 'plenora-io-tools'])
    add('sdk-python', [py, '-m', 'unittest', 'discover', '-s', 'sdk/python/tests', '-p', 'test_*.py'],
        {'PYTHONPATH': str(ROOT / 'sdk/python/src'), 'PLENORA_INVENTARIO_STRETTO': '1',
         'PLENORA_IO_BIN': str(ROOT / 'target/debug' / ('plenora-io.exe' if sys.platform == 'win32' else 'plenora-io'))})
    add('catalogo-filegdb', ['bash', '-e', '-o', 'pipefail', '-c',
        'ogrinfo --formats | grep -F OpenFileGDB; cargo run --quiet -p plenora-io-tools --features gdal-backend --locked -- catalog | python3 scripts/check_filegdb_catalog.py'],
        deferred='Richiede Linux e GDAL' if sys.platform == 'win32' else None)
    add('licenze-fork', [py, 'scripts/audit-fork.py', '--scarico', 'target/crate-upstream'])
    add('publish-cross-fs', ['cargo', 'test', '-p', 'plenora-io-core',
        'cross_filesystem_publish_is_rejected_before_any_output_is_visible', '--locked'],
        {'PLENORA_CROSS_FS_TEST_ROOT': '/dev/shm'},
        deferred='Richiede tmpfs Linux' if sys.platform == 'win32' else None)
    for script in ('vettori_arrow_data', 'vettori_primary_geometry'):
        add(script, [py, 'scripts/' + script + '.py', '--contracts', '.plenora-contracts',
            '--cli', 'target/debug/plenora-io', '--referto', 'target/' + script + '.json'])
    for name, argv, motivo, motivo_windows in EXTRA:
        deferred = motivo_windows if sys.platform == 'win32' else motivo
        if name.startswith(('fuzz/', 'coverage/', 'gdal-linux-matrix/')):
            deferred = 'Workflow notturno: misura dedicata'
        add(name, [py if x == 'PY' else x for x in argv], deferred=deferred)
    for name, script, args in (
        ('sdk-riproducibilita', 'verifica-riproducibilita-python.sh', []),
        ('sdk-installato', 'smoke-pacchetto-python.sh', ['target/qualifica-pacchetti']),
    ):
        add(name, ['bash', 'scripts/' + script, *args],
            deferred='Smoke venv POSIX: Linux' if sys.platform == 'win32' else None)
    for job in AMBIENTI_CI:
        commands.append(dict(gate='ambiente/' + job, ambiente={},
            motivo='Matrice/provisioning/artefatti: ' + job,
            comando='scripts/ci_locale.py: ' + job))
    return commands
