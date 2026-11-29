"""Ingresso compatibile per i test SDK; implementazione unica in gate_support."""
try:
    from .gate_support import load, loads, _unique_pairs
except ImportError:
    from gate_support import load, loads, _unique_pairs
