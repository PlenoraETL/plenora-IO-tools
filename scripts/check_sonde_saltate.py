#!/usr/bin/env python3
"""Verifica completezza della corsa installata e motivazioni ammesse dei salti, senza snapshot."""

from __future__ import annotations

import argparse
import json
import pathlib
import sys

try:
    from . import gate_support
except ImportError:
    import gate_support

ROOT = pathlib.Path(__file__).resolve().parents[1]
POLITICA = ROOT / "assurance/registries/sonde-saltate-policy.json"


def genera(politica: dict, misurato: dict, precedente: dict | None = None) -> dict:
    """Only approved reasons; identities and totals come from actual discovery."""
    import copy
    result = copy.deepcopy(politica)
    ids = misurato.get("sonde", [])
    skipped = misurato["saltate"]
    platform = misurato.get('piattaforma', sys.platform)
    if (misurato["fallite"] or not ids or len(ids) != len(set(ids)) or
            misurato["eseguite"] != len(ids) or
            len({s['id'] for s in skipped}) != len(skipped) or
            not {s['id'] for s in skipped} <= set(ids)):
        raise ValueError("misurazione incompleta, duplicata o con fallimenti")
    reasons = [c['ragione_del_salto'] for c in result['condizioni']]
    if len(set(reasons)) != len(reasons) or any(s['ragione'] not in reasons for s in skipped):
        raise ValueError("ragione di salto non approvata o ambigua")
    for condition in result['condizioni']:
        for key in ('che_cosa_manca', 'perche_non_sta_nella_sdist', 'che_cosa_resta_verificato'):
            if not condition.get(key, '').strip():
                raise ValueError("esclusione senza motivazione")
        condition['sonde'] = sorted(s['id'] for s in skipped if s['ragione'] == condition['ragione_del_salto'])
        if 'piattaforme' in condition and platform not in condition['piattaforme']:
            if condition['sonde']:
                raise ValueError('salto non applicabile alla piattaforma')
            previous = next((c for c in (precedente or {}).get('condizioni', []) if c['id'] == condition['id']), {})
            condition['sonde'] = previous.get('sonde', [])
            if not set(condition['sonde']) <= set(ids):
                raise ValueError('esclusione di piattaforma obsoleta')
        condition['quante'] = len(condition['sonde'])
    common = {s for c in result['condizioni'] if 'piattaforme' not in c for s in c['sonde']}
    result['totale'] = len(common)
    result['eseguite_nella_sdist'] = len(ids) - len(common)
    result['sonde_eseguite'] = sorted(set(ids) - common)
    return result


def main(argv=None):
    parser = argparse.ArgumentParser(description="Controlla ragioni e completezza della corsa installata, senza snapshot.")
    parser.add_argument('--misurato', required=True, type=pathlib.Path)
    args = parser.parse_args(argv)
    try:
        result = genera(gate_support.loads(POLITICA.read_text(encoding='utf-8')),
                        gate_support.loads(args.misurato.read_text(encoding='utf-8')))
    except (ValueError, KeyError, TypeError) as exc:
        print(str(exc), file=sys.stderr)
        return 1
    print(f"Sonde installate: {result['eseguite_nella_sdist']} eseguite; salti motivati verificati.")
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
