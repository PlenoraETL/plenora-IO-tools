#!/usr/bin/env bash
set -eu
# Verifica diretta delle motivazioni accanto ai ripieghi, senza registri.
exec python3 "$(dirname "$0")/check_assurance_fallbacks.py" "$@"
