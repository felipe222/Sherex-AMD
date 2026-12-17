#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-only
# Wrapper para execucoes via Heroic Games Launcher: inicia sherex-fullscreen.py
# (EWMH _NET_WM_STATE_FULLSCREEN) junto com o umu-run/Proton e encerra o auxiliar
# assim que o jogo fecha.
set -u

if [[ $# -eq 0 ]]; then
    printf 'Uso: %s <comando> [args...]\n' "$0" >&2
    exit 2
fi

SELF="$(readlink -f -- "${BASH_SOURCE[0]}")"
SELF_DIR="$(dirname -- "$SELF")"
BASE="${SHEREX_BASE:-$HOME/.local/share/sherex-amd}"

HELPER=""
for cand in \
    "${SHEREX_FULLSCREEN_HELPER:-}" \
    "$SELF_DIR/sherex-fullscreen.py" \
    "$BASE/bin/sherex-fullscreen.py"; do
    if [[ -n "$cand" && -f "$cand" ]]; then
        HELPER="$cand"
        break
    fi
done

PY=""
if [[ -x "$BASE/venv/bin/python" ]]; then
    PY="$BASE/venv/bin/python"
elif command -v python3 >/dev/null 2>&1; then
    PY="$(command -v python3)"
fi

FULLPID=""
CHILDPID=""
cleanup() {
    if [[ -n "${FULLPID:-}" ]]; then
        kill "$FULLPID" 2>/dev/null || true
        FULLPID=""
    fi
}
on_signal() {
    if [[ -n "${CHILDPID:-}" ]]; then
        kill -TERM "$CHILDPID" 2>/dev/null || true
    fi
    cleanup
    exit 143
}
trap cleanup EXIT
trap on_signal INT TERM HUP

if [[ "${SHEREX_FULLSCREEN:-1}" != "0" && -n "$HELPER" && -n "$PY" && -n "${DISPLAY:-}" ]]; then
    "$PY" "$HELPER" --parent "$$" --class "vodka|scarlett" --display "${DISPLAY}" --quiet \
        </dev/null >/dev/null 2>&1 &
    FULLPID=$!
fi

"$@" &
CHILDPID=$!
wait "$CHILDPID"
RC=$?
CHILDPID=""
cleanup
exit "$RC"
