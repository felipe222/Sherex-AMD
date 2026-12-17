#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-only
set -euo pipefail

SELF="$(readlink -f -- "${BASH_SOURCE[0]}")"
SCRIPT_DIR="$(dirname -- "$SELF")"
APP="$SCRIPT_DIR/sherex-launcher-linux.py"

BASE="${SHEREX_BASE:-$HOME/.local/share/sherex-amd}"
VENV="${SHEREX_VENV:-$BASE/venv}"
VENV_PY="$VENV/bin/python"
UV_DIR="$BASE/bin"
PY_VER="${SHEREX_PYTHON_VERSION:-3.12}"

say() { printf 'Sherex: %s\n' "$*" >&2; }

resolve_root() {
    if [[ -n "${SHEREX_ROOT:-}" ]]; then
        readlink -f -- "$SHEREX_ROOT"
    elif [[ -f "$SCRIPT_DIR/vodka.exe" ]]; then
        printf '%s\n' "$SCRIPT_DIR"
    elif [[ "$(basename -- "$SCRIPT_DIR")" == "linux" ]]; then
        readlink -f -- "$SCRIPT_DIR/.."
    else
        printf '%s\n' "$SCRIPT_DIR"
    fi
}

ensure_plan() {
    local root cand src cargo built
    root="$(resolve_root)"
    for cand in \
        "${SHEREX_PLAN_BIN:-}" \
        "$root/sherex-plan" \
        "$SCRIPT_DIR/sherex-plan" \
        "$BASE/bin/sherex-plan" \
        "$root/tools/sherex-plan/target/release/sherex-plan" \
        "$SCRIPT_DIR/../tools/sherex-plan/target/release/sherex-plan" \
        "$(command -v sherex-plan 2>/dev/null || true)"; do
        if [[ -n "$cand" && -x "$cand" ]]; then
            return 0
        fi
    done
    for src in "$root/tools/sherex-plan" "$SCRIPT_DIR/../tools/sherex-plan" "$SCRIPT_DIR/tools/sherex-plan"; do
        if [[ -f "$src/Cargo.toml" ]]; then
            cargo="$(command -v cargo 2>/dev/null || true)"
            if [[ -n "$cargo" ]]; then
                say "sherex-plan ainda nao compilado; compilando de $src (primeira vez pode demorar)..."
                if "$cargo" build --release --locked --manifest-path "$src/Cargo.toml" >&2; then
                    built="$src/target/release/sherex-plan"
                    if [[ -x "$built" ]]; then
                        mkdir -p "$BASE/bin"
                        install -m 0755 "$built" "$BASE/bin/sherex-plan"
                        return 0
                    fi
                fi
            fi
            break
        fi
    done
    return 0
}

find_uv() {
    local cand
    for cand in \
        "${SHEREX_UV_BIN:-}" \
        "$UV_DIR/uv" \
        "$(command -v uv 2>/dev/null || true)" \
        "$HOME/.local/bin/uv" \
        "$HOME/.cargo/bin/uv"; do
        if [[ -n "$cand" && -x "$cand" ]]; then
            printf '%s\n' "$cand"
            return 0
        fi
    done
    return 1
}

install_uv() {
    command -v curl >/dev/null 2>&1 || return 1
    mkdir -p "$UV_DIR"
    say "baixando uv (gerenciador Python standalone) em $UV_DIR..."
    curl -fsSL --proto '=https' --tlsv1.2 --connect-timeout 10 --max-time 60 https://astral.sh/uv/install.sh \
        | env UV_UNMANAGED_INSTALL="$UV_DIR" INSTALLER_NO_MODIFY_PATH=1 sh >&2 || return 1
    [[ -x "$UV_DIR/uv" ]]
}

bootstrap_venv() {
    local uv_bin=""
    mkdir -p "$BASE" "$UV_DIR"

    if [[ "${QT_QPA_PLATFORM:-}" != "offscreen" ]] && command -v notify-send >/dev/null 2>&1; then
        notify-send --app-name="Sherex AMD" --urgency=normal --expire-time=8000 \
            "Port Sherex Linux" \
            "Preparando ambiente Python $PY_VER + PyQt6 isolado na primeira execução..." >/dev/null 2>&1 || true
    fi

    if ! uv_bin="$(find_uv)"; then
        install_uv || return 1
        uv_bin="$(find_uv)" || return 1
    fi

    say "criando ambiente isolado Python $PY_VER + PyQt6 em $VENV..."
    if ! "$uv_bin" venv --python "$PY_VER" --python-preference only-managed --clear "$VENV" >&2; then
        "$uv_bin" venv --python "$PY_VER" --clear "$VENV" >&2 || return 1
    fi

    "$uv_bin" pip install --python "$VENV_PY" PyQt6 >&2 || return 1
    "$VENV_PY" -c "import PyQt6" >/dev/null 2>&1 || return 1
}

try_system_python() {
    if command -v python3 >/dev/null 2>&1 && python3 -c "import PyQt6" >/dev/null 2>&1; then
        exec python3 "$APP" "$@"
    fi
    return 1
}

main() {
    ensure_plan

    if [[ "${SHEREX_USE_SYSTEM_PYTHON:-0}" == "1" ]]; then
        try_system_python "$@" || {
            say "ERRO: SHEREX_USE_SYSTEM_PYTHON=1 definido, mas python3 + PyQt6 do sistema não estão disponíveis."
            exit 1
        }
    fi

    if [[ -x "$VENV_PY" ]] && "$VENV_PY" -c "import PyQt6" >/dev/null 2>&1; then
        exec "$VENV_PY" "$APP" "$@"
    fi

    if bootstrap_venv; then
        exec "$VENV_PY" "$APP" "$@"
    fi

    say "aviso: não foi possível preparar o venv isolado com uv (tentando Python + PyQt6 do sistema)..."
    if try_system_python "$@"; then
        exit 0
    fi

    local msg="Falha ao preparar o ambiente Python/PyQt6 (sem conexão ou sem PyQt6 no sistema). Instale 'curl' e tente com internet, ou instale python3-pyqt6 no sistema."
    say "ERRO: $msg"
    if [[ "${QT_QPA_PLATFORM:-}" != "offscreen" ]] && command -v zenity >/dev/null 2>&1; then
        zenity --error --title="Port Sherex Linux" --text="$msg" 2>/dev/null || true
    fi
    exit 1
}

main "$@"
