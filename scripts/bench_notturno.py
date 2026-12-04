"""Suite fissa del runner plenora-bench: una warmup e sette misure, mediana +15% e +1 ms."""
import argparse
from decimal import Decimal
import json
import math
import os
import platform
from pathlib import Path
import statistics
import subprocess

DRIVERS = 'csv,xlsx,ipc,geoparquet,geojson,gpkg,shp,kml,dxf,filegdb,csv-table'


def medians(document):
    result = {}
    for driver in DRIVERS.split(','):
        for op in ('read', 'write'):
            rows = [r for r in document['benchmarks'] if r['driver'] == driver and r['op'] == op]
            if len(rows) != 8 or any(r.get('status') != 'ok' or r.get('rows') != 10000 for r in rows):
                raise ValueError(f'{driver}/{op}: campioni mancanti, falliti o cardinalita diversa da 10000')
            values = [r['wall_ms'] for r in rows[1:]]
            if any(not math.isfinite(v) or v <= 0 for v in values):
                raise ValueError(f'{driver}/{op}: tempo invalido')
            result[f'{driver}/{op}'] = statistics.median(values)
    return result


PAVIMENTO_MS = Decimal('1')


def compare(current, previous):
    """Referto, non gate: su runner condivisi la stessa revisione varia del 25-30%
    da una corsa all'altra (04/12/2026, due prove su due), e un rosso che non
    distingue il rumore da una regressione non e' una misura. La soglia resta
    come etichetta («REGRESSIONE?») per chi legge il referto; l'esito e' sempre
    0. Una regressione vera si accerta rimisurando sulla stessa macchina.
    """
    flagged = 0
    for key, value in current.items():
        delta = None if previous is None else value / previous[key] - 1
        # Etichetta = +15% E almeno +1 ms: sotto il millisecondo il rumore del
        # runner condiviso supera il 15% anche su codice identico (v11.2.0).
        regression = previous is not None and (
            Decimal(str(value)) > Decimal(str(previous[key])) * Decimal('1.15')
            and Decimal(str(value)) - Decimal(str(previous[key])) > PAVIMENTO_MS)
        flagged += int(regression)
        comparison = 'prima baseline' if delta is None else f'{delta:+.1%}; soglia +15% e +{PAVIMENTO_MS} ms'
        print(f'{key}: {value:.2f} ms; {comparison}; {"REGRESSIONE? (referto, non gate)" if regression else "OK"}')
    if flagged:
        print(f'{flagged} misure oltre soglia: referto informativo, nessun rosso (regola di famiglia 05/12/2026)')
    return 0


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--previous', type=Path)
    parser.add_argument('--output', type=Path, default=Path('target/bench/current.json'))
    args = parser.parse_args()
    env = dict(os.environ, PLENORA_BENCH_ROWS='10000', PLENORA_BENCH_REPETITIONS='8',
               PLENORA_BENCH_DRIVERS=DRIVERS, PLENORA_BENCH_GEOM='point',
               PLENORA_BENCH_FIXDIR='target/bench/fixtures', PLENORA_BENCH_OUTPUT=str(args.output))
    subprocess.run(['cargo', 'run', '--release', '--locked', '-p', 'plenora-bench',
                    '--features', 'gdal-backend', '--bin', 'plenora-bench'], env=env, check=True)
    document = json.loads(args.output.read_text())
    document['suite'] = 'io-10000-int32-point-table-v1'
    document['host'] = dict(platform=platform.platform(), processor=platform.processor())
    document['rustc'] = subprocess.check_output(['rustc', '--version'], text=True).strip()
    document['source_revision'] = subprocess.check_output(['git', 'rev-parse', 'HEAD'], text=True).strip()
    document['working_tree_dirty'] = bool(subprocess.check_output(['git', 'status', '--porcelain']))
    document['median_ms'] = medians(document)
    args.output.write_text(json.dumps(document, indent=2) + '\n')
    previous = None
    if args.previous:
        previous = json.loads(args.previous.read_text())
        if previous.get('suite') != document['suite']:
            raise ValueError('Baseline incompatibile: versione fixture diversa')
        previous = medians(previous)
    return compare(document['median_ms'], previous)


if __name__ == '__main__':
    raise SystemExit(main())
