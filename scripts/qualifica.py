#!/usr/bin/env python3
"""Qualifica locale: raccoglie tutti i rossi, senza pubblicare o cambiare il tetto."""
from __future__ import annotations

import argparse
import hashlib
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import shlex
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[1]


def impronta():
    paths = subprocess.check_output(['git', 'ls-files', '--cached', '--others', '--exclude-standard', '-z'], cwd=ROOT)
    digest = hashlib.sha256()
    for name in sorted(set(paths.split(b'\0')) - {b''}):
        path = ROOT / os.fsdecode(name)
        digest.update(name + b'\0')
        digest.update(path.read_bytes() if path.is_file() else b'<assente>')
        digest.update(b'\0')
    return digest.hexdigest()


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
            ('check_quartetto_sito.py', ['--aggiorna']),
            ('check_assurance_fallbacks.py', ['--aggiorna']),
            ('check_gdal_fork.py', ['--aggiorna']),
            ('check_test_layout.py', ['--aggiorna', '--ragione', '10.1.0: helper delle nuove prove di proposte, curve e riconoscimento; moduli inline estratti senza eliminare prove.']),
            ('code_size.py', ['--aggiorna']),
            ('check_docset.py', ['--riscrivi-stato']),
            ('check_docset.py', ['--riscrivi-prodotto']),
            ('check_buste_v2.py', ['--aggiorna']),
            ('arrow_public_api.py', ['--aggiorna', '--decisioni', 'scripts/fixtures/arrow_1010_review.json']),
        ]:
            add('rigenera/' + script, [py, 'scripts/' + script, *args])
        add('rigenera/handoff', ['cargo', 'test', '--locked', '-p', 'plenora-io-tools',
                                'la_matrice_di_handoff_e_aggiornata'], {'PLENORA_RIGENERA_HANDOFF': '1'})
        add('rigenera/rinvii-LF', [py, 'scripts/check_profondita_fuzz.py', '--aggiorna-rinvii'],
            deferred='Richiede clone LF in WSL/CI/VM' if sys.platform == 'win32' else None)
    add('workspace', ['cargo', 'test', '--workspace', '--all-targets', '--locked'])
    add('workspace-all-features', ['cargo', 'test', '--workspace', '--all-targets', '--all-features', '--locked', '--no-fail-fast'])
    add('doctest', ['cargo', 'test', '--workspace', '--doc', '--locked'])
    add('build-release', ['cargo', 'build', '--workspace', '--release', '--locked'])
    add('buste-cli', [py, 'scripts/check_buste_v2.py'])
    add('grafo-workspace', ['cargo', 'metadata', '--locked', '--format-version', '1'])
    add('grafo-fuzz', ['cargo', 'metadata', '--manifest-path', 'fuzz/Cargo.toml', '--locked', '--format-version', '1'])
    add('prove-fonte-unica', [py, 'scripts/check_prove_fonte_unica.py', '--run'])
    add('fixture-generators', [py, 'scripts/check_fixture_generators.py'])
    add('deny', [py, 'scripts/check_cargo_deny.py', '--esegui'])
    add('audit', [py, 'scripts/audit_ignores.py', '--esegui'])
    add('fmt', ['cargo', 'fmt', '--all', '--', '--check'])
    add('clippy', ['cargo', 'clippy', '--workspace', '--all-targets', '--all-features', '--locked', '--', '-D', 'warnings'])
    add('clippy-safety', ['cargo', 'clippy', '--workspace', '--lib', '--bins', '--all-features', '--locked',
                         '--exclude', 'plenora-bench', '--exclude', 'plenora-fuzz', '--', '-D', 'warnings',
                         '-D', 'unsafe-code', *sum((['-D', 'clippy::' + x] for x in
                         ('unwrap_used', 'expect_used', 'panic', 'unreachable', 'todo', 'unimplemented')), [])])
    add('sdk-python', [py, '-m', 'unittest', 'discover', '-s', 'sdk/python/tests', '-p', 'test_*.py'],
        {'PYTHONPATH': str(ROOT / 'sdk/python/src'), 'PLENORA_INVENTARIO_STRETTO': '1'})
    # Il workflow resta l'autorita' per i gate specifici di piattaforma.
    # Ogni comando residuo conserva ambiente, shell e job nel verbale.
    try:
        from .ci_locale import derive, flatten
        from .check_prove_fonte_unica import STATIC, python_tests
    except ImportError:
        from ci_locale import derive, flatten
        from check_prove_fonte_unica import STATIC, python_tests
    covered = {tuple(['scripts/' + c[0], *c[1:]]) for c in STATIC}
    covered.update(tuple(c['argv'][1:]) for c in commands if c['argv'][0] == py)
    known_tests = {'.'.join(p.relative_to(ROOT).with_suffix('').parts) for p in python_tests(ROOT)}

    def already_run(line):
        if not line.strip() or line.lstrip().startswith('#'):
            return True
        try:
            args = shlex.split(line)
        except ValueError:
            return False
        if args[:3] in (['python', '-m', 'unittest'], ['python3', '-m', 'unittest']):
            return bool(args[3:]) and set(args[3:]) <= known_tests
        if args and args[0] in ('python', 'python3') and tuple(args[1:]) in covered:
            return True
        if 'scripts/ci_receipt.py' in args and '--' in args:
            args = args[args.index('--') + 1:]
        return any(args == c.get('argv') for c in commands)
    plan = derive(ROOT, 'HEAD')
    for job in plan['jobs']:
        for step in flatten(job['steps']):
            run = step.get('run', '')
            if not run or 'scripts/qualifica.py' in run:
                continue
            # I comandi Python semplici sono portabili. I blocchi di shell,
            # le matrici runtime e le action restano nel loro ambiente CI.
            try:
                parts = shlex.split(run)
            except ValueError:
                parts = []
            if (len(run.splitlines()) == 1 and parts and parts[0] in ('python', 'python3')
                    and len(parts) > 1 and parts[1].startswith('scripts/')
                    and '${{' not in run and '$' not in run and '*' not in run
                    and 'ci_receipt.py' not in run
                    and job['key'] not in ('python-wheel-abi3', 'python-abi3-runtime')):
                key = tuple(parts[1:])
                if key in covered:
                    continue
                covered.add(key)
                if parts[1] == 'scripts/costruisci-pacchetto-python.py' and '--uscita' in parts:
                    # I pacchetti sono output della prova, non derivati versionati.
                    parts[parts.index('--uscita') + 1] = 'target/qualifica-pacchetti'
                # Le misure native non si fingono portabili.
                native = any(x in run for x in ('asan', 'profondita_fuzz', '--native-tests',
                    'coverage', 'fuzz_release.py --execute', 'superficie_rust', 'gdal_symbols'))
                add(job['key'] + '/' + step['name'], [py, *parts[1:]],
                    deferred='Ambiente Linux/CI richiesto' if native and sys.platform == 'win32' else None)
            else:
                # Estrae le guardie portabili anche dai blocchi di shell,
                # senza eseguire provisioning, pipeline o espansioni di shell.
                for line in run.splitlines():
                    try:
                        args = shlex.split(line.strip())
                    except ValueError:
                        continue
                    if (len(args) >= 2 and args[0] in ('python', 'python3')
                            and args[1].startswith('scripts/check_') and not any(c in line for c in '$|\\*<>')
                            and 'check_filegdb_catalog.py' not in args[1]
                            and tuple(args[1:]) not in covered):
                        covered.add(tuple(args[1:]))
                        native = any(x in line for x in ('asan', 'profondita_fuzz', 'gdal_symbols', 'check_release_contract.py', 'check_superficie_rust.py'))
                        add('guardia/' + args[1], [py, *args[1:]], deferred=
                            'Clone LF / runtime Linux' if native and sys.platform == 'win32' else None)
                if not all(already_run(line) for line in run.splitlines()):
                    commands.append(dict(gate=job['id'] + '/' + step['name'], comando=run,
                        ambiente=step.get('env', {}), shell=step.get('shell'),
                        motivo='Matrice/provisioning/artefatti del workflow: ' + job['id']))
    for target in ('shp_reader', 'geojson_reader', 'wkt_parse', 'filegdb_reader'):
        add('misura/' + target, ['bash', 'scripts/fuzz-profondita.sh', target], deferred='Clone LF e toolchain fuzz Linux')
    add('misura/asan', ['bash', 'scripts/asan-filegdb.sh'], deferred='Clone LF e toolchain ASan Linux')
    add('rinvii/impronte-LF', [py, 'scripts/check_profondita_fuzz.py', '--aggiorna-rinvii'],
        deferred='Solo in --rigenera su clone LF; WSL/CI/VM, mai una misura nuova')
    return commands


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument('--solo-verifica', action='store_true')
    mode.add_argument('--rigenera', action='store_true')
    parser.add_argument('--timeout', type=int, default=1800, help='secondi massimi per gate')
    parser.add_argument('--gruppo', choices=('completo', 'rust', 'statici', 'sdk'), default='completo',
                        help='partizione CI; il comando locale predefinito esegue tutto')
    args = parser.parse_args(argv)
    directory = ROOT / 'target/qualifica' / datetime.now(timezone.utc).strftime('%Y%m%dT%H%M%S%fZ')
    directory.mkdir(parents=True)
    report = {'modalita': 'rigenera' if args.rigenera else 'solo-verifica', 'gate': [], 'esito': 'in_corso'}
    report.update(impronta_iniziale=impronta(), python=sys.version, piattaforma=sys.platform)
    path = directory / 'verbale.json'

    def save():
        path.write_text(json.dumps(report, ensure_ascii=False, indent=2) + '\n', encoding='utf-8')

    save()
    environment = dict(os.environ, CARGO_BUILD_JOBS='4', CARGO_INCREMENTAL='0', PYTHONUTF8='1')
    environment.pop('PLENORA_RIGENERA_HANDOFF', None)
    environment['PLENORA_ENUM_PYTHON'] = sys.executable
    groups = {'rust': {'workspace', 'workspace-all-features', 'doctest', 'fmt', 'clippy', 'clippy-safety', 'buste-cli'},
              'statici': {'prove-fonte-unica'}, 'sdk': {'sdk-python'}}
    gates = piano(args.rigenera)
    if args.gruppo != 'completo':
        if args.rigenera:
            parser.error('--rigenera richiede il gruppo completo')
        gates = [g for g in gates if g['gate'] in groups[args.gruppo]]
    report['gruppo'] = args.gruppo
    for index, gate in enumerate(gates):
        record = dict(gate, durata=0, esito='da CI/VM' if gate.get('motivo') else 'in_corso')
        report['gate'].append(record)
        save()
        if not gate.get('motivo'):
            log = directory / f'{index:03d}.log'
            start = time.monotonic()
            print('Eseguo ' + gate['gate'], flush=True)
            with log.open('w', encoding='utf-8') as output:
                try:
                    command = gate['argv']
                    if os.environ.get('GITHUB_ACTIONS') == 'true' and gate['gate'] in ('fmt', 'clippy', 'workspace'):
                        name = 'test_default' if gate['gate'] == 'workspace' else gate['gate']
                        command = [sys.executable, 'scripts/ci_receipt.py', '--record',
                                   'target/ci-receipts/' + name + '.json', '--name', name, '--', *command]
                    code = subprocess.run(command, cwd=ROOT, env={**environment, **gate['ambiente']},
                                          stdout=output, stderr=subprocess.STDOUT, timeout=args.timeout).returncode
                except (OSError, subprocess.TimeoutExpired) as exc:
                    output.write(str(exc))
                    code = 125
            record.update(esito='verde' if code == 0 else 'rosso', exit_code=code,
                          durata=round(time.monotonic() - start, 3), log=str(log.relative_to(ROOT)))
        save()
        print(f"{record['gate']} | {record['esito']} | {record['durata']:.3f}s", flush=True)
    failed = any(g['esito'] == 'rosso' for g in report['gate'])
    report['impronta_finale'] = impronta()
    if args.solo_verifica and report['impronta_iniziale'] != report['impronta_finale']:
        report['gate'].append(dict(gate='albero-invariato', esito='rosso', durata=0,
                                   motivo='Un file sorgente o derivato e cambiato durante --solo-verifica'))
        failed = True
    report['esito'] = ('rosso' if failed else 'locale_verde_con_rinvii'
                       if any(g['esito'] == 'da CI/VM' for g in report['gate']) else 'verde')
    save()
    print('\nGATE | ESITO | DURATA')
    for g in report['gate']:
        print(f"{g['gate']} | {g['esito']} | {g['durata']:.3f}s")
        if g['esito'] == 'da CI/VM':
            print('  ' + g.get('comando', shlex.join(g.get('argv', []))))
    print('Verbale: ' + str(path))
    return 1 if failed else 0


if __name__ == '__main__':
    raise SystemExit(main())
