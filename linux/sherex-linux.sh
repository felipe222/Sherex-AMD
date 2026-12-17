#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-only
# ---------------------------------------------------------------------------
# Sherex AMD 2.5.28 (base VODKA 0.7.6) - lancador Linux independente (Proton/umu-run)
#
# Executa o motor do Sherex via `sherex-plan` + `umu-run` / GE-Proton sem
# depender do Heroic Games Launcher (funciona pelo sherex-launcher-linux.py,
# pelo terminal ou por entrada opcional no Heroic).
#
# Uso:
#   ./sherex-linux.sh                          # joga (usa config/jogo.txt)
#   ./sherex-linux.sh "/mnt/disco/Jogo"        # pasta (ou .exe) do jogo
#   ./sherex-linux.sh --set-game "/mnt/.../Jogo"
#   ./sherex-linux.sh --setup                  # prepara prefixo Proton / compilador
#   ./sherex-linux.sh --check                  # verifica arquivos, Proton, GPU, plano
#   ./sherex-linux.sh --prepare                # prepara shaders (kind=shaders)
#   ./sherex-linux.sh --dry-run                # gera plano --no-effects e mostra comando
#   ./sherex-linux.sh --check-update           # verifica atualizacao no GitHub
#   ./sherex-linux.sh --check-proton           # mostra a ultima versao do GE-Proton
#   ./sherex-linux.sh --install-proton         # instala o GE-Proton recomendado
#   ./sherex-linux.sh --no-proton-update       # pula a auto-instalacao do GE-Proton
#   ./sherex-linux.sh --update [tag]           # instala atualizacao + limpa cache
#   ./sherex-linux.sh --list-versions          # lista releases disponiveis (AMD/RDNA)
#   ./sherex-linux.sh --no-update              # pula checagem automatica ao iniciar
#   ./sherex-linux.sh --no-notify              # desliga notificacao desktop
#   ./sherex-linux.sh --no-tail                # nao imprime tail do log na stdout
#   ./sherex-linux.sh --lang pt|en|auto        # idioma do menu F10 e notificacoes (auto = locale do PC)
#
# Tela cheia: o auxiliar sherex-fullscreen.py pede tela cheia real (EWMH)
# para evitar bordas do painel do GNOME. Desligar: SHEREX_FULLSCREEN=0.
# ---------------------------------------------------------------------------
set -uo pipefail

SELF="$(readlink -f -- "${BASH_SOURCE[0]}")"
SCRIPT_DIR="$(dirname -- "$SELF")"

# Raiz do pacote: pasta que contem vodka.exe. Funciona tanto com os scripts
# soltos ao lado do jogo (layout portatil) quanto em <pacote>/linux/ (layout do
# repositorio/pacote oficial, onde a raiz e a pasta pai de linux/).
if [[ -n "${SHEREX_ROOT:-}" ]]; then
    HERE="$(readlink -f -- "${SHEREX_ROOT}")"
elif [[ -f "$SCRIPT_DIR/vodka.exe" ]]; then
    HERE="$SCRIPT_DIR"
elif [[ "$(basename -- "$SCRIPT_DIR")" == "linux" ]]; then
    HERE="$(readlink -f -- "$SCRIPT_DIR/..")"
else
    HERE="$SCRIPT_DIR"
fi
VODKA="$HERE/vodka.exe"
COMPILER="$HERE/d3dcompiler_47.dll"
COMPILER_SHA="3e56c1a0867aa04cbca948b3664fcac5d51275865cd044a45a3fd6ce636ee914"
COMPILER_CAB_URL="https://download.microsoft.com/download/38ab8f6d-3676-4860-ae84-3361308b9d7f/KIT_BUNDLE_WINDOWSSDK_MEDIACREATION/Installers/61d57a7a82309cd161a854a6f4619e52.cab"
COMPILER_CAB_SHA="d951f1eefc051643ed28a0ba8bee804097bb9d6e7ee309d5c1be04f8272c0486"
COMPILER_MEMBER="fil3585cb2ea5db13cc0838f8d06b5c9679"

BASE="${SHEREX_BASE:-$HOME/.local/share/sherex-amd}"
DATA="${SHEREX_DATA_DIR:-$BASE/data}"
CACHE="${SHEREX_CACHE_DIR:-$BASE/cache}"
PREFIX="${SHEREX_PREFIX:-$BASE/proton}"
LOGDIR="$BASE/logs"
CFG="${SHEREX_CONFIG:-$BASE/launcher-config.json}"
PREFS_FILE="${SHEREX_LINUX_PREFS:-$BASE/linux-prefs.json}"
GAME_FILE="$HERE/jogo.txt"
FULLSCREEN_HELPER="$SCRIPT_DIR/sherex-fullscreen.py"
UPDATER_HELPER="$SCRIPT_DIR/sherex-updater-linux.py"
PLAN_FILE="$BASE/plan-play.json"

die() { printf 'Sherex: %s\n' "$*" >&2; exit 1; }
say() { printf 'Sherex: %s\n' "$*"; }

sha_ok() { [[ -f $1 && -r $1 ]] && [[ "$(sha256sum < "$1" | cut -d' ' -f1)" == "$2" ]]; }

require_tools() {
    local t
    for t in "$@"; do
        command -v "$t" >/dev/null 2>&1 || die "ferramenta obrigatoria ausente: $t"
    done
}

find_plan_bin() {
    local cand
    for cand in \
        "${SHEREX_PLAN_BIN:-}" \
        "$HERE/sherex-plan" \
        "$BASE/bin/sherex-plan" \
        "$HERE/tools/sherex-plan/target/release/sherex-plan" \
        "$SCRIPT_DIR/../tools/sherex-plan/target/release/sherex-plan" \
        "${SHEREX_PORT:-}/tools/sherex-plan/target/release/sherex-plan" \
        "$(command -v sherex-plan 2>/dev/null || true)"; do
        if [[ -n "$cand" && -x "$cand" ]]; then
            printf '%s\n' "$cand"
            return 0
        fi
    done
    return 1
}

find_plan_source() {
    local cand
    for cand in \
        "${SHEREX_PORT:-}/tools/sherex-plan" \
        "$HERE/tools/sherex-plan" \
        "$SCRIPT_DIR/../tools/sherex-plan" \
        "$SCRIPT_DIR/tools/sherex-plan"; do
        if [[ -n "$cand" && -f "$cand/Cargo.toml" ]]; then
            readlink -f -- "$cand"
            return 0
        fi
    done
    return 1
}

# Compila o sherex-plan incluido no repositorio quando ainda nao existe binario.
build_plan_from_source() {
    local src cargo built
    src="$(find_plan_source)" || return 1
    cargo="$(command -v cargo 2>/dev/null || true)"
    [[ -n "$cargo" ]] || return 1
    say "sherex-plan ainda nao compilado; compilando de $src (primeira vez pode demorar)..."
    "$cargo" build --release --locked --manifest-path "$src/Cargo.toml" >&2 || return 1
    built="$src/target/release/sherex-plan"
    [[ -x "$built" ]] || return 1
    mkdir -p "$BASE/bin" || return 1
    install -m 0755 "$built" "$BASE/bin/sherex-plan" || return 1
    say "sherex-plan instalado em $BASE/bin/sherex-plan"
    return 0
}

find_python_bin() {
    local cand
    for cand in "$BASE/venv/bin/python" "$(command -v python3 2>/dev/null || true)"; do
        if [[ -n "$cand" && -x "$cand" ]]; then
            printf '%s\n' "$cand"
            return 0
        fi
    done
    return 1
}

run_updater() {
    local py_bin
    if [[ -f "$UPDATER_HELPER" ]] && py_bin="$(find_python_bin)"; then
        "$py_bin" "$UPDATER_HELPER" "$@" --plan-bin "$PLAN_BIN"
    else
        "$PLAN_BIN" "$@"
    fi
}

read_pref() {
    local key=$1 default=${2:-}
    if [[ -f "$PREFS_FILE" ]] && command -v jq >/dev/null 2>&1; then
        local val
        val="$(jq -r --arg k "$key" '.[$k] // empty' "$PREFS_FILE" 2>/dev/null || true)"
        if [[ -n "$val" && "$val" != "null" ]]; then
            printf '%s\n' "$val"
            return 0
        fi
    fi
    printf '%s\n' "$default"
}

read_pref_bool() {
    local key=$1 default=$2
    if [[ -f "$PREFS_FILE" ]] && command -v jq >/dev/null 2>&1; then
        local val
        val="$(jq -r --arg k "$key" 'if has($k) then (.[$k] | tostring) else empty end' "$PREFS_FILE" 2>/dev/null || true)"
        case "$val" in
            true|1) printf '1\n'; return 0 ;;
            false|0) printf '0\n'; return 0 ;;
        esac
    fi
    printf '%s\n' "$default"
}

# Perfil grafico (Padrão Sherex x Personalizado).
# Fonte unica: launcher-config.json -> launch.sherexCustom (mesmo campo do
# launcher Windows). Fallback legado: linux-prefs.json -> sherexProfile,
# usado so enquanto a GUI ainda nao migrou (sem sherexProfileMigrated=true);
# instalacao nova, sem prefs, comeca no Padrão Sherex.
resolve_sherex_profile() {
    local custom="" migrated="" legacy=""
    if [[ -f "$CFG" ]] && command -v jq >/dev/null 2>&1; then
        custom="$(jq -r 'if (.launch | has("sherexCustom")) then (.launch.sherexCustom | tostring) else empty end' "$CFG" 2>/dev/null || true)"
    fi
    if [[ "$custom" == "true" ]]; then
        printf 'custom\n'; return 0
    fi
    if [[ -f "$PREFS_FILE" ]] && command -v jq >/dev/null 2>&1; then
        migrated="$(jq -r 'if has("sherexProfileMigrated") then (.sherexProfileMigrated | tostring) else empty end' "$PREFS_FILE" 2>/dev/null || true)"
        legacy="$(jq -r '.sherexProfile // empty' "$PREFS_FILE" 2>/dev/null || true)"
    fi
    if [[ "$migrated" != "true" ]]; then
        case "$legacy" in
            custom)   printf 'custom\n'; return 0 ;;
            standard) printf 'standard\n'; return 0 ;;
        esac
    fi
    printf 'standard\n'
}

export_sherex_profile() {
    SHEREX_PROFILE="$(resolve_sherex_profile)"
    export SHEREX_PROFILE
}

# Deixa os discos fora de /home visiveis dentro do container do Steam Runtime.
expose_path() {
    local p=$1 root
    [[ -n "$p" ]] || return 0
    case $p in
        /home/*|/tmp/*|/run/*|/usr/*|/etc/*|/dev/*|/sys/*|/proc/*|/) return 0 ;;
    esac
    if [[ $p == /mnt/*/* ]]; then
        root="/mnt/$(printf '%s' "$p" | cut -d/ -f3)"
    elif [[ $p == /run/media/*/*/* ]]; then
        root="/run/media/$(printf '%s' "$p" | cut -d/ -f4)/$(printf '%s' "$p" | cut -d/ -f5)"
    else
        root="$p"
    fi
    case ":${PRESSURE_VESSEL_FILESYSTEMS_RW:-}:" in
        *":$root:"*) ;;
        *) export PRESSURE_VESSEL_FILESYSTEMS_RW="${PRESSURE_VESSEL_FILESYSTEMS_RW:+$PRESSURE_VESSEL_FILESYSTEMS_RW:}$root" ;;
    esac
}

# GE-Proton sempre na ultima versao (linux-prefs.json: protonAutoUpdateLatest).
# Fail-soft: sem rede/GitHub fora do ar, avisa e segue com o Proton ja
# instalado; nunca impede jogar se ja houver um Proton valido. A GUI marca
# SHEREX_PROTON_AUTO_DONE=1 quando ja garantiu a ultima versao na sessao.
maybe_install_latest_proton() {
    [[ "${SHEREX_PROTON_AUTO_DONE:-}" == "1" ]] && return 0
    [[ "${NO_PROTON_UPDATE:-0}" == "1" ]] && return 0
    [[ "$(read_pref_bool protonAutoUpdateLatest 0)" == "1" ]] || return 0
    [[ -f "$UPDATER_HELPER" ]] || return 0
    say "GE-Proton: verificando/instalando a ultima versao disponivel..."
    local proton_json proton_path
    if proton_json="$(run_updater install-proton --root "$HERE" --base "$BASE" \
            --lang "$LANG_CODE" --timeout 20 --progress)"; then
        proton_path="$(jq -r '.path // empty' <<<"$proton_json" 2>/dev/null || true)"
        if [[ -n "$proton_path" && -x "$proton_path/proton" ]]; then
            export PROTONPATH="$proton_path"
            say "GE-Proton: usando $(basename -- "$proton_path") ($proton_path)"
            return 0
        fi
        say "AVISO: instalador do GE-Proton nao confirmou um Proton valido; seguindo com o atual."
    else
        say "AVISO: nao consegui atualizar o GE-Proton agora (offline?); seguindo com o Proton ja instalado."
    fi
    return 0
}

find_proton() {
    local d p pref_proton
    if [[ -n ${PROTONPATH:-} ]]; then
        [[ -x $PROTONPATH/proton ]] || die "PROTONPATH nao aponta para um Proton valido: $PROTONPATH"
        printf '%s\n' "$PROTONPATH"; return 0
    fi
    pref_proton="$(read_pref protonPath "")"
    if [[ -n "$pref_proton" && -x "$pref_proton/proton" ]]; then
        printf '%s\n' "$pref_proton"; return 0
    fi
    # 1) GE-Proton (recomendado pela VODKA, vkd3d-proton 3.2 em 11-16+), versao mais alta primeiro
    while IFS= read -r p; do
        [[ -x $p/proton ]] && { printf '%s\n' "$p"; return 0; }
    done < <(for d in "$HOME/.local/share/Steam/compatibilitytools.d" \
                      "$HOME/.steam/root/compatibilitytools.d" \
                      "$HOME/.steam/steam/compatibilitytools.d" \
                      "$HOME/.config/heroic/tools/proton" \
                      "/usr/share/steam/compatibilitytools.d"; do
                 [[ -d $d ]] && printf '%s\n' "$d"/GE-Proton* 2>/dev/null
             done | sort -Vr)
    # 2) Proton-CachyOS / Proton Experimental / outros Proton
    while IFS= read -r p; do
        [[ -x $p/proton ]] && { printf '%s\n' "$p"; return 0; }
    done < <(for d in "/usr/share/steam/compatibilitytools.d" \
                      "$HOME/.local/share/Steam/steamapps/common" \
                      "$HOME/.steam/steam/steamapps/common" \
                      "$HOME/.config/heroic/tools/proton"; do
                 [[ -d $d ]] || continue
                 printf '%s\n' "$d"/proton-cachyos* "$d"/"Proton - Experimental" "$d"/Proton* 2>/dev/null
             done)
    # 3) qualquer Proton encontrado
    for d in "/usr/share/steam/compatibilitytools.d" "$HOME/.local/share/Steam/compatibilitytools.d" "$HOME/.config/heroic/tools/proton"; do
        [[ -d $d ]] || continue
        for p in "$d"/*; do
            [[ -e $p/proton && -x $p/proton ]] && { printf '%s\n' "$p"; return 0; }
        done
    done
    return 1
}

warn_if_old_proton() {
    local proton_dir=$1 base_name major minor
    base_name="$(basename -- "$proton_dir")"
    if [[ "$base_name" =~ ^GE-Proton([0-9]+)-([0-9]+) ]]; then
        major="${BASH_REMATCH[1]}"
        minor="${BASH_REMATCH[2]}"
        if (( major < 11 || (major == 11 && minor < 16) )); then
            say "AVISO: $base_name pode nao incluir vkd3d-proton 3.2 (recomendado: GE-Proton 11-16+)."
        fi
    elif [[ "$base_name" == *proton-cachyos* || "$base_name" == *Proton* ]]; then
        say "AVISO: usando '$base_name'; para shaders sem erro recomenda-se GE-Proton 11-16+ (vkd3d-proton 3.2)."
    fi
}

detect_game() {
    local cand="" cfg_game=""
    if [[ -n ${1:-} ]]; then
        cand="$1"
    elif [[ -n ${SHEREX_GAME_DIR:-} ]]; then
        cand="$SHEREX_GAME_DIR"
    elif [[ -n ${SHEREX_GAME:-} ]]; then
        cand="$SHEREX_GAME"
    else
        if [[ -f "$CFG" ]] && command -v jq >/dev/null 2>&1; then
            cfg_game="$(jq -r '.paths.gameDir // empty' "$CFG" 2>/dev/null || true)"
            if [[ -n "$cfg_game" && ( -f "$cfg_game/game_scarlett_master.exe" || -f "$cfg_game/game/game_scarlett_master.exe" ) ]]; then
                cand="$cfg_game"
            fi
        fi
        if [[ -z "$cand" && -f "$GAME_FILE" ]]; then
            cand="$(head -n1 -- "$GAME_FILE" | tr -d '\r')"
        fi
        if [[ -z "$cand" ]]; then
            local d
            for d in /mnt/*/Jogos /mnt/*/jogos /mnt/*/Games /mnt/*/games "$HOME/Games" "$HOME/Jogos"; do
                [[ -d $d ]] || continue
                cand="$(find "$d" -maxdepth 3 -iname 'game_scarlett_master.exe' -print -quit 2>/dev/null || true)"
                [[ -n $cand ]] && break
            done
        fi
        if [[ -z "$cand" ]] && command -v zenity >/dev/null 2>&1; then
            cand="$(zenity --file-selection --directory --title='Sherex AMD - escolha a pasta do jogo (com game_scarlett_master.exe)' 2>/dev/null)" || cand=""
            if [[ -n "$cand" ]] && detect_game "$cand" >/dev/null; then
                printf '%s\n' "$(detect_game "$cand")" > "$GAME_FILE" 2>/dev/null || true
            fi
        fi
    fi
    [[ -n "$cand" ]] || return 1
    if [[ -d "$cand" ]]; then
        if [[ -f "$cand/game_scarlett_master.exe" ]]; then
            cand="$cand/game_scarlett_master.exe"
        elif [[ -f "$cand/game/game_scarlett_master.exe" ]]; then
            cand="$cand/game/game_scarlett_master.exe"
        else
            return 1
        fi
    fi
    [[ -f "$cand" ]] || return 1
    printf '%s\n' "$(readlink -f -- "$cand")"
}

ensure_config() {
    local game_dir=${1:-}
    [[ -f "$CFG" ]] && return 0
    mkdir -p "$(dirname -- "$CFG")" "$DATA" "$CACHE" "$LOGDIR"
    "$PLAN_BIN" bootstrap --root "$HERE" --base "$BASE" \
        | jq --arg game "$game_dir" \
             --arg vodka "$VODKA" \
             --arg data "$DATA" \
             --arg cache "$CACHE" \
             --arg bindings "${game_dir:+$game_dir/bindings.ini}" \
             '.config
              | .paths.gameDir = $game
              | .paths.larpExe = $vodka
              | .paths.dataDir = $data
              | .paths.cacheDir = $cache
              | (if $bindings != "" then .paths.bindings = $bindings else . end)
              | .launch.antiLag = false
              | .launch.exclusiveFullscreen = false
              | .launch.keyboardMouse = true
              | .launch.autoUpdate = true' \
        > "$CFG.tmp" && mv -f "$CFG.tmp" "$CFG"
    say "configuracao inicial criada em $CFG"
}

sync_data_cache_from_cfg() {
    if [[ -z "${SHEREX_DATA_DIR:-}" && -f "$CFG" ]]; then
        local d
        d="$(jq -r '.paths.dataDir // empty' "$CFG" 2>/dev/null || true)"
        [[ -n "$d" && "$d" != */USER/* ]] && DATA="$d"
    fi
    if [[ -z "${SHEREX_CACHE_DIR:-}" && -f "$CFG" ]]; then
        local c
        c="$(jq -r '.paths.cacheDir // empty' "$CFG" 2>/dev/null || true)"
        [[ -n "$c" && "$c" != */USER/* ]] && CACHE="$c"
    fi
}

install_compiler() {
    if sha_ok "$COMPILER" "$COMPILER_SHA"; then return 0; fi
    say "instalando o d3dcompiler_47.dll do Windows SDK (necessario no Proton)..."
    require_tools curl cabextract sha256sum
    local tmp
    tmp="$(mktemp -d -p "${TMPDIR:-/tmp}" sherex-dxc.XXXXXX)"
    curl -q --proto '=https' --proto-redir '=https' -fsSL --retry 3 -o "$tmp/sdk.cab" "$COMPILER_CAB_URL" \
        || die "falha ao baixar o compilador da Microsoft."
    sha_ok "$tmp/sdk.cab" "$COMPILER_CAB_SHA" || die "hash do pacote da Microsoft nao confere."
    cabextract -q -L -F "$COMPILER_MEMBER" -d "$tmp" "$tmp/sdk.cab" || die "falha ao extrair o compilador."
    sha_ok "$tmp/$COMPILER_MEMBER" "$COMPILER_SHA" || die "hash do d3dcompiler_47.dll nao confere."
    cp -f "$tmp/$COMPILER_MEMBER" "$COMPILER" || die "nao consegui gravar $COMPILER."
    rm -rf -- "$tmp"
    say "d3dcompiler_47.dll (Windows SDK) instalado ao lado do vodka.exe."
}

umu() { printf '%s' "${UMU_RUN:-$(command -v umu-run || true)}"; }

prefix_ready() { [[ -f $PREFIX/pfx/system.reg || -f $PREFIX/system.reg ]]; }

setup_prefix() {
    local u; u="$(umu)"
    [[ -n $u ]] || die "umu-run nao encontrado (instale umu-launcher)."
    mkdir -p "$DATA" "$CACHE" "$LOGDIR"
    expose_path "$HERE"
    expose_path "$BASE"
    expose_path "$DATA"
    expose_path "$CACHE"

    if ! prefix_ready; then
        say "criando o prefixo Proton em $PREFIX (primeira vez, pode demorar)..."
        "$u" cmd /c exit 0
    fi

    install_compiler
    if [[ -d $PREFIX/drive_c/windows/system32 ]]; then
        cp -f "$COMPILER" "$PREFIX/drive_c/windows/system32/d3dcompiler_47.dll" 2>/dev/null || true
    fi
    if [[ -d $PREFIX/pfx/drive_c/windows/system32 ]]; then
        cp -f "$COMPILER" "$PREFIX/pfx/drive_c/windows/system32/d3dcompiler_47.dll" 2>/dev/null || true
    fi

    local reg_target="$PREFIX/user.reg"
    [[ -f "$PREFIX/pfx/user.reg" ]] && reg_target="$PREFIX/pfx/user.reg"
    if ! grep -q 'AppDefaults\\\\vodka.exe' "$reg_target" 2>/dev/null; then
        "$u" reg add 'HKCU\Software\Wine\AppDefaults\vodka.exe' /v Version /t REG_SZ /d win11 /f >/dev/null 2>&1 || true
    fi
}

check_and_maybe_update() {
    local log_file=$1 lang_code=$2 notify_enabled=$3
    local notify_flag=()
    [[ "$notify_enabled" == "1" ]] && notify_flag=(--notify)

    local timeout="${SHEREX_UPDATE_TIMEOUT:-5}"
    local info_json
    if ! info_json="$(run_updater check-update --config "$CFG" --root "$HERE" --base "$BASE" \
            --lang "$lang_code" --timeout "$timeout" "${notify_flag[@]}" 2>>"$log_file")"; then
        printf 'Sherex: aviso ao checar atualizacoes (seguindo offline).\n' >>"$log_file"
        return 0
    fi

    local available latest current downgrade same_edition
    available="$(jq -r '.updateAvailable' <<<"$info_json" 2>/dev/null || echo false)"
    [[ "$available" == "true" ]] || return 0
    latest="$(jq -r '.latestVersion' <<<"$info_json")"
    current="$(jq -r '.currentVersion' <<<"$info_json")"
    downgrade="$(jq -r '.downgrade' <<<"$info_json")"
    same_edition="$(jq -r '.edition == .currentEdition' <<<"$info_json")"

    local mode="${SHEREX_AUTO_UPDATE:-}"
    if [[ -z "$mode" ]]; then
        mode="$(read_pref autoUpdateMode "auto")"
    fi
    if [[ "$mode" == "auto" ]]; then
        if [[ "$(jq -r '.launch.autoUpdate // false' "$CFG" 2>/dev/null || echo false)" == "true" ]]; then
            mode="1"
        else
            mode="0"
        fi
    fi

    [[ "$mode" == "0" ]] && return 0
    if [[ "$downgrade" == "true" || "$same_edition" != "true" ]]; then
        printf 'Sherex: atualizacao v%s disponivel (downgrade/troca de edicao requer acao manual).\n' "$latest" >>"$log_file"
        return 0
    fi

    if [[ "$mode" == "ask" ]]; then
        local msg="Sherex AMD v${latest} disponivel (instalada: v${current}). Atualizar agora e limpar o cache de shaders?"
        if command -v kdialog >/dev/null 2>&1; then
            kdialog --title "Sherex AMD" --yesno "$msg" || return 0
        elif command -v zenity >/dev/null 2>&1; then
            zenity --question --title="Sherex AMD" --text="$msg" || return 0
        else
            return 0
        fi
    fi

    printf 'Sherex: instalando atualizacao v%s (de v%s)...\n' "$latest" "$current" >>"$log_file"
    local upd_json
    if upd_json="$(run_updater update --config "$CFG" --root "$HERE" --base "$BASE" \
            --cache-dir "$CACHE" --game-dir "$GAME_DIR" --lang "$lang_code" \
            --clean-cache --progress "${notify_flag[@]}" 2>>"$log_file")"; then
        if [[ "$(jq -r '.plannerOutdated // false' <<<"$upd_json")" == "true" ]]; then
            printf 'Sherex: aviso — sherex-plan esta desatualizado frente a v%s; recompile o port se houver novas opcoes.\n' "$latest" >>"$log_file"
        fi
    else
        printf 'Sherex: atualizacao automatica falhou (mantendo versao atual).\n' >>"$log_file"
    fi
}

check_all() {
    local game_arg=${1:-}
    local shaders_dir="$HERE/shader-replace-amd-wide"
    if [[ -f "$HERE/sherex-076.marker" && -d "$HERE/shader-replace" ]]; then
        shaders_dir="$HERE/shader-replace"
    fi
    say "raiz:       $HERE"
    say "sherex-plan:$PLAN_BIN ($("$PLAN_BIN" --version 2>/dev/null || echo '?'))"
    say "config:     $CFG $([[ -f $CFG ]] && echo '(ok)' || echo '(sera criado)')"
    say "motor:      $VODKA $([[ -f $VODKA ]] && echo '(ok)' || echo '(FALTANDO)')"
    say "shaders:    $shaders_dir ($(find "$shaders_dir" -name '*.dxil' 2>/dev/null | wc -l) .dxil)"
    say "fsr:        $HERE/fsr"
    say "dados:      $DATA"
    say "cache:      $CACHE"
    say "prefixo:    $PREFIX"
    say "compilador: $(sha_ok "$COMPILER" "$COMPILER_SHA" && echo 'SDK ok' || echo 'FALTANDO/invalido')"
    grep -qw avx2 /proc/cpuinfo 2>/dev/null || say "AVISO: CPU sem AVX2? o motor exige x86-64-v3."
    local p; p="$(find_proton)" || die "nenhum Proton instalado (GE-Proton 11-16+ ou Proton Experimental)."
    say "proton:     $p"
    warn_if_old_proton "$p"
    if [[ "$(read_pref_bool protonAutoUpdateLatest 0)" == "1" ]]; then
        say "proton auto: sempre instalar a ultima versao (ligado)"
    else
        say "proton auto: desligado (botao 'Instalar GE-Proton recomendado' na GUI)"
    fi
    local g; g="$(detect_game "$game_arg")" && say "jogo:       $g" || say "jogo:       NAO configurado (use --set-game)"
    if [[ -n "${g:-}" && -f "$CFG" ]]; then
        local gdir; gdir="$(dirname -- "$g")"
        export_sherex_profile
        local plan_json
        if plan_json="$("$PLAN_BIN" play --config "$CFG" --root "$HERE" --game-dir "$gdir" \
                --data-dir "$DATA" --cache-dir "$CACHE" --lang "$LANG_CODE" --wine-paths --no-effects 2>&1)"; then
            say "hardware:   $(jq -c '.hardware' <<<"$plan_json")"
            say "plano:      ok ($(jq -r '.sherexVersion' <<<"$plan_json"))"
        else
            say "plano:      ERRO: $plan_json"
        fi
    fi
}

expose_all_from_cfg() {
    expose_path "$HERE"
    expose_path "$BASE"
    expose_path "$GAME_DIR"
    expose_path "$DATA"
    expose_path "$CACHE"
    if [[ -f "$CFG" ]]; then
        local extra
        for extra in "$(jq -r '.paths.bindings // empty' "$CFG")" "$(jq -r '.paths.shaderReplace // empty' "$CFG")"; do
            [[ -n "$extra" ]] && expose_path "$(dirname -- "$extra")" && expose_path "$extra"
        done
    fi
}

append_dll_override() {
    local item=$1
    case ";${WINEDLLOVERRIDES:-};" in
        *";$item;"*) ;;
        *) export WINEDLLOVERRIDES="${WINEDLLOVERRIDES:+$WINEDLLOVERRIDES;}$item" ;;
    esac
}

to_wine_path() {
    local p=$1
    p="${p//\//\\}"
    printf 'Z:%s\n' "$p"
}

read_setting_value() {
    local key=$1 f val=""
    for f in "$DATA/7952987A/settings.ini" "$DATA/settings.ini"; do
        [[ -f "$f" ]] || continue
        val="$(awk -F'=' -v k="$key" '
            {
                gsub(/\r/, "", $0)
                lhs = $1
                gsub(/^[ \t]+|[ \t]+$/, "", lhs)
                if (tolower(lhs) == tolower(k)) {
                    sub(/^[^=]*=/, "", $0)
                    gsub(/^[ \t]+|[ \t]+$/, "", $0)
                    print $0
                    exit
                }
            }' "$f" 2>/dev/null || true)"
        if [[ -n "$val" ]]; then
            printf '%s\n' "$val"
            return 0
        fi
    done
    return 1
}

detect_installed_version() {
    local ver=""
    if [[ -f "$HERE/.sherex-version" ]]; then
        ver="$(head -n 1 "$HERE/.sherex-version" 2>/dev/null | tr -d '\r' | xargs || true)"
    fi
    if [[ -z "$ver" && -f "$HERE/sherex-files.txt" ]]; then
        ver="$(head -n 1 "$HERE/sherex-files.txt" 2>/dev/null | sed -nE 's/^#[[:space:]]*Sherex[[:space:]]+(AMD|RDNA)[[:space:]]+([0-9][^[:space:]:]*).*/\2/ip' || true)"
    fi
    printf '%s\n' "${ver:-2.5.28}"
}

ensure_optiscaler_fsr4_guard() {
    local ini="$HERE/optiscaler/OptiScaler.ini"
    [[ -f "$ini" ]] || return 0
    grep -qi 'Fsr4DoNotLoadAmdxc64' "$ini" 2>/dev/null && return 0
    if grep -q '^\[FSR\]' "$ini" 2>/dev/null; then
        sed -i 's/^\[FSR\].*/&\r\nFsr4DoNotLoadAmdxc64=true/' "$ini" 2>/dev/null || true
    else
        printf '\r\n[FSR]\r\nFsr4DoNotLoadAmdxc64=true\r\n' >> "$ini" 2>/dev/null || true
    fi
}

apply_sherex_2528_overrides() {
    local plan_json=$1
    local _kind=${2:-play}
    local log_file=${3:-}

    local program is_nvidia=0
    program="$(jq -r '.program // empty' <<<"$plan_json" 2>/dev/null || true)"
    [[ "${program,,}" == *vodka-nvidia.exe ]] && is_nvidia=1

    local rt_off="false" subrender_workers="8" custom_sr=""
    if [[ -f "$CFG" ]]; then
        rt_off="$(jq -r '.launch.rtOff // false' "$CFG" 2>/dev/null || echo false)"
        subrender_workers="$(jq -r '.launch.subrenderWorkers // 8' "$CFG" 2>/dev/null || echo 8)"
        custom_sr="$(jq -r '.paths.shaderReplace // empty' "$CFG" 2>/dev/null || true)"
    fi

    local sherex_profile
    sherex_profile="$(resolve_sherex_profile)"
    export SHEREX_PROFILE="$sherex_profile"

    if [[ "$sherex_profile" == "standard" ]]; then
        export LARP_RESOLUTION="1920x1080"
        export LARP_UPSCALER="fsr"
        export LARP_UPSCALER_MODE="quality"
        export LARP_FRAME_GENERATOR="xess"
        export LARP_FRAME_GENERATION="2x"
        export LARP_XESS_FG="2"
        unset LARP_ULTRAWIDE LARP_OPTISCALER
    fi

    # Luzes Sherex (substitui o antigo "Desativar ray tracing")
    if [[ "$rt_off" == "true" ]]; then
        export LARP_LIGHTING="own"
        export LARP_AMBIENT="1"
        export LARP_AMBIENT_LEVEL="2.0"
        export LARP_RT="off"
    else
        unset LARP_LIGHTING LARP_AMBIENT LARP_AMBIENT_LEVEL
    fi

    # Politicas do motor VODKA 0.7.6 (Sherex 2.5.28)
    if [[ "$is_nvidia" -eq 0 && -f "$HERE/sherex-076.marker" ]]; then
        if [[ -z "$custom_sr" && -d "$HERE/shader-replace" ]]; then
            export LARP_SHADER_REPLACE="$(to_wine_path "$HERE/shader-replace")"
        fi

        local logical_cores
        logical_cores="$(nproc 2>/dev/null || echo 0)"
        if [[ "$logical_cores" -ge 1 && "$logical_cores" -le 12 && "$subrender_workers" == "8" && "${SHEREX_KEEP_WORKERS:-0}" != "1" ]]; then
            unset LARP_SUBRENDER_WORKERS
        fi

        export LARP_LAZY_PIPELINES="0"
        unset LARP_DSTORAGE_WORKERS LARP_SEND_AS_PREPARED_MIN_WEIGHT LARP_SEND_AS_PREPARED LARP_FSR_VERSION LARP_RT_FAST_TRACE

        # stable_light: envia enquanto prepara fica com o motor, tile pack desligado e draw_scale 40% em 4-8 GB se nao customizado
        export LARP_SUN_TILE_PACK="0"
        local vram_bytes
        vram_bytes="$(jq -r '.hardware.vramBytes // 0' <<<"$plan_json" 2>/dev/null || echo 0)"
        local min_4g=$((4 * 1024 * 1024 * 1024))
        local max_9g=$((9 * 1024 * 1024 * 1024))
        if [[ "$vram_bytes" -ge "$min_4g" && "$vram_bytes" -lt "$max_9g" ]]; then
            local draw_val draw_num
            draw_val="$(read_setting_value draw_scale || true)"
            draw_val="${draw_val,,}"
            if [[ -z "$draw_val" || "$draw_val" == "default" || "$draw_val" == "50%" ]]; then
                export LARP_DRAW_SCALE="40%"
            fi
        fi
    fi

    ensure_optiscaler_fsr4_guard
    if [[ -n "$log_file" ]]; then
        printf 'Sherex 2.5.28 env: SHEREX_PROFILE=%s LARP_SHADER_REPLACE=%s LARP_LIGHTING=%s LARP_SUN_TILE_PACK=%s LARP_LAZY_PIPELINES=%s LARP_DRAW_SCALE=%s\n' \
            "${SHEREX_PROFILE:-}" "${LARP_SHADER_REPLACE:-}" "${LARP_LIGHTING:-}" "${LARP_SUN_TILE_PACK:-}" "${LARP_LAZY_PIPELINES:-}" "${LARP_DRAW_SCALE:-}" >>"$log_file"
    fi
}

main() {
    local MODE="run" GAME_ARG="" DRY=0 NOTAIL=0 NO_UPDATE=0 NO_PROTON_UPDATE=0
    local UPDATE_TAG="" LANG_CODE="" NOTIFY_OVERRIDE=""
    while [[ $# -gt 0 ]]; do
        case "$1" in
            --set-game)        [[ -n ${2:-} ]] || die "use: --set-game \"/pasta/do/jogo\""; GAME_ARG="$2"; MODE="setgame"; shift 2 ;;
            --setup)           MODE="setup"; shift ;;
            --check)           MODE="check"; shift ;;
            --prepare|--prepare-shaders) MODE="prepare"; shift ;;
            --check-update)    MODE="check_update"; shift ;;
            --check-proton)    MODE="check_proton"; shift ;;
            --install-proton)  MODE="install_proton"; shift ;;
            --no-proton-update) NO_PROTON_UPDATE=1; shift ;;
            --update)
                MODE="update"
                if [[ -n ${2:-} && ${2:0:1} != "-" ]]; then
                    UPDATE_TAG="$2"; shift 2
                else
                    shift
                fi
                ;;
            --list-versions|--list-releases) MODE="list_versions"; shift ;;
            --dry-run)         DRY=1; shift ;;
            --no-tail)         NOTAIL=1; shift ;;
            --no-update)       NO_UPDATE=1; shift ;;
            --no-notify)       NOTIFY_OVERRIDE="0"; shift ;;
            --lang)            [[ -n ${2:-} ]] || die "use: --lang pt|en"; LANG_CODE="$2"; shift 2 ;;
            -h|--help)         sed -n '2,31p' "$SELF" | sed 's/^# \{0,1\}//'; exit 0 ;;
            --)                shift; [[ $# -gt 0 ]] && { GAME_ARG="$1"; shift; } ;;
            -*)                die "opcao desconhecida: $1" ;;
            *)                 GAME_ARG="$1"; shift ;;
        esac
    done

    require_tools jq
    PLAN_BIN="$(find_plan_bin || true)"
    if [[ -z "$PLAN_BIN" ]]; then
        build_plan_from_source || die "sherex-plan nao encontrado. Compile com 'cargo build --release --locked --manifest-path tools/sherex-plan/Cargo.toml' (requer cargo) ou defina SHEREX_PLAN_BIN."
        PLAN_BIN="$(find_plan_bin)" || die "sherex-plan nao encontrado apos compilar."
    fi
    [[ -f $VODKA ]] || die "vodka.exe nao esta em $HERE (defina SHEREX_ROOT ou use o layout com vodka.exe na raiz do pacote)."

    if [[ -z "$LANG_CODE" ]]; then
        LANG_CODE="${SHEREX_LANG:-$(read_pref lang auto)}"
    fi
    # Idioma igual ao launcher Windows: auto segue o locale (pt-* -> pt).
    case "$LANG_CODE" in
        pt|en) ;;
        *)
            case "${LANGUAGE:-${LC_ALL:-${LC_MESSAGES:-${LANG:-}}}}" in
                pt*) LANG_CODE="pt" ;;
                *) LANG_CODE="en" ;;
            esac
            ;;
    esac
    local NOTIFY_ENABLED
    if [[ -n "$NOTIFY_OVERRIDE" ]]; then
        NOTIFY_ENABLED="$NOTIFY_OVERRIDE"
    else
        NOTIFY_ENABLED="${SHEREX_UPDATE_NOTIFY:-$(read_pref_bool notify 1)}"
    fi
    local FULLSCREEN_ENABLED="${SHEREX_FULLSCREEN:-$(read_pref_bool fullscreen 1)}"

    sync_data_cache_from_cfg

    if [[ "$MODE" == "setgame" ]]; then
        local g; g="$(detect_game "$GAME_ARG")" || die "nao achei game_scarlett_master.exe em '$GAME_ARG'."
        local gdir; gdir="$(dirname -- "$g")"
        printf '%s\n' "$g" > "$GAME_FILE" || die "nao consegui gravar $GAME_FILE"
        ensure_config "$gdir"
        "$PLAN_BIN" config --config "$CFG" --set "paths.gameDir=$gdir" >/dev/null
        say "jogo configurado: $g"
        exit 0
    fi

    if [[ "$MODE" == "list_versions" ]]; then
        run_updater list-releases --root "$HERE" --base "$BASE"
        exit $?
    fi

    if [[ "$MODE" == "check_update" ]]; then
        local nflag=()
        [[ "$NOTIFY_ENABLED" == "1" ]] && nflag=(--notify)
        run_updater check-update --config "$CFG" --root "$HERE" --base "$BASE" \
            --lang "$LANG_CODE" --timeout "${SHEREX_UPDATE_TIMEOUT:-15}" "${nflag[@]}"
        exit $?
    fi

    if [[ "$MODE" == "update" ]]; then
        local nflag=() tag_flag=()
        [[ "$NOTIFY_ENABLED" == "1" ]] && nflag=(--notify)
        [[ -n "$UPDATE_TAG" ]] && tag_flag=(--tag "$UPDATE_TAG")
        local g_opt=()
        if GAME_EXE="$(detect_game "$GAME_ARG" 2>/dev/null)" && [[ -n "$GAME_EXE" ]]; then
            g_opt=(--game-dir "$(dirname -- "$GAME_EXE")")
        fi
        run_updater update --config "$CFG" --root "$HERE" --base "$BASE" \
            --cache-dir "$CACHE" "${g_opt[@]}" --lang "$LANG_CODE" \
            --clean-cache --progress "${nflag[@]}" "${tag_flag[@]}"
        exit $?
    fi

    if [[ "$MODE" == "check_proton" ]]; then
        run_updater install-proton --check --root "$HERE" --base "$BASE" \
            --lang "$LANG_CODE" --timeout "${SHEREX_UPDATE_TIMEOUT:-15}" --progress
        exit $?
    fi

    if [[ "$MODE" == "install_proton" ]]; then
        run_updater install-proton --root "$HERE" --base "$BASE" \
            --lang "$LANG_CODE" --timeout 20 --progress
        exit $?
    fi

    if [[ "$MODE" == "check" ]]; then
        check_all "$GAME_ARG"
        exit 0
    fi

    # Jogar/Preparar/Setup pelo CLI ou Heroic: com a opcao ligada, garante a
    # ultima versao do GE-Proton antes de escolher o Proton (fail-soft).
    if [[ "$DRY" -eq 0 ]]; then
        maybe_install_latest_proton
    fi

    local PROTON; PROTON="$(find_proton)" || die "nenhum Proton encontrado. Rode '$SELF --install-proton' (GE-Proton recomendado), use o botao na GUI, ou instale GE-Proton 11-16+/Proton Experimental."
    warn_if_old_proton "$PROTON"
    export PROTONPATH="$PROTON"
    export WINEPREFIX="$PREFIX"
    export GAMEID="${GAMEID:-umu-default}"

    if [[ "$MODE" == "setup" ]]; then
        setup_prefix
        say "pronto: $PROTON"
        exit 0
    fi

    GAME_EXE="$(detect_game "$GAME_ARG")" || GAME_EXE=""
    [[ -n "$GAME_EXE" ]] || die "pasta do jogo nao configurada. Use: $SELF --set-game \"/mnt/disco/pasta\""
    GAME_DIR="$(dirname -- "$GAME_EXE")"

    ensure_config "$GAME_DIR"
    sync_data_cache_from_cfg
    # Antes do sherex-plan: o plano ja nasce no perfil certo (inclusive no
    # fallback legado, em que o config ainda nao tem sherexCustom=true).
    export_sherex_profile

    if [[ "$DRY" -eq 1 ]]; then
        local kind="play"
        [[ "$MODE" == "prepare" ]] && kind="shaders"
        local dry_plan
        dry_plan="$("$PLAN_BIN" "$kind" --config "$CFG" --root "$HERE" --game-dir "$GAME_DIR" \
            --data-dir "$DATA" --cache-dir "$CACHE" --lang "$LANG_CODE" --wine-paths --no-effects)" \
            || die "falha ao gerar plano dry-run"
        while IFS= read -r key; do
            [[ -n "$key" ]] && unset "$key"
        done < <(jq -r '.unset[]' <<<"$dry_plan")
        while IFS= read -r -d '' key && IFS= read -r -d '' val; do
            export "$key=$val"
        done < <(jq -j '.env | to_entries[] | "\(.key)\u0000\(.value)\u0000"' <<<"$dry_plan")
        apply_sherex_2528_overrides "$dry_plan" "$kind" ""
        printf '=== Plano (%s, dry-run) ===\n%s\n' "$kind" "$dry_plan"
        printf '=== Overrides Sherex 2.5.28 ===\n'
        printf 'SHEREX_PROFILE=%s\n' "${SHEREX_PROFILE:-}"
        printf 'LARP_SHADER_REPLACE=%s\n' "${LARP_SHADER_REPLACE:-}"
        printf 'LARP_LIGHTING=%s LARP_AMBIENT=%s LARP_AMBIENT_LEVEL=%s\n' "${LARP_LIGHTING:-}" "${LARP_AMBIENT:-}" "${LARP_AMBIENT_LEVEL:-}"
        printf 'LARP_SUN_TILE_PACK=%s LARP_LAZY_PIPELINES=%s LARP_DRAW_SCALE=%s\n' "${LARP_SUN_TILE_PACK:-}" "${LARP_LAZY_PIPELINES:-}" "${LARP_DRAW_SCALE:-}"
        printf 'PROTONPATH=%s\nWINEPREFIX=%s\n' "$PROTON" "$PREFIX"
        printf 'Comando: umu-run %s' "$(jq -r '.program' <<<"$dry_plan")"
        jq -r '.args[]' <<<"$dry_plan" | while IFS= read -r a; do printf ' %q' "$a"; done
        printf '\n'
        exit 0
    fi

    mkdir -p "$DATA" "$CACHE" "$LOGDIR"
    prefix_ready || setup_prefix >&2 || die "falha ao preparar o prefixo."
    if ! sha_ok "$COMPILER" "$COMPILER_SHA"; then
        install_compiler >&2 || die "falha ao conferir d3dcompiler_47.dll"
    fi

    local STAMP LOG
    STAMP="$(date +%Y%m%d-%H%M%S)"
    LOG="$LOGDIR/sherex-$STAMP.log"
    : > "$LOG"

    if [[ "$NO_UPDATE" -eq 0 && "${SHEREX_NO_UPDATE:-0}" != "1" ]]; then
        check_and_maybe_update "$LOG" "$LANG_CODE" "$NOTIFY_ENABLED"
    fi

    local KIND="play"
    if [[ "$MODE" == "prepare" ]]; then
        KIND="shaders"
        PLAN_FILE="$BASE/plan-shaders.json"
    else
        PLAN_FILE="$BASE/plan-play.json"
    fi

    "$PLAN_BIN" "$KIND" --config "$CFG" --root "$HERE" --game-dir "$GAME_DIR" \
        --data-dir "$DATA" --cache-dir "$CACHE" --lang "$LANG_CODE" --wine-paths \
        --output "$PLAN_FILE" || die "falha ao gerar o plano ($KIND)."

    jq -r '.notes[]?' "$PLAN_FILE" | while IFS= read -r note; do
        printf 'Sherex: %s\n' "$note" | tee -a "$LOG" >/dev/null
        say "$note"
    done

    # Contrato da secao 5: limpar unset[] -> exportar env{} -> aplicar overrides Linux/Proton.
    local key val
    while IFS= read -r key; do
        [[ -n "$key" ]] && unset "$key"
    done < <(jq -r '.unset[]' "$PLAN_FILE")

    while IFS= read -r -d '' key && IFS= read -r -d '' val; do
        export "$key=$val"
    done < <(jq -j '.env | to_entries[] | "\(.key)\u0000\(.value)\u0000"' "$PLAN_FILE")

    apply_sherex_2528_overrides "$(cat "$PLAN_FILE")" "$KIND" "$LOG"

    local PROGRAM
    local -a ARGS
    PROGRAM="$(jq -r '.program' "$PLAN_FILE")"
    mapfile -t ARGS < <(jq -r '.args[]' "$PLAN_FILE")

    export PROTONPATH="$PROTON"
    export WINEPREFIX="$PREFIX"
    export GAMEID="${GAMEID:-umu-default}"
    export STEAM_COMPAT_INSTALL_PATH="$HERE"
    export AMD_VULKAN_ICD="${AMD_VULKAN_ICD:-RADV}"
    export RADV_EXPERIMENTAL="${RADV_EXPERIMENTAL:-transfer_queue}"
    export VKD3D_CONFIG="${VKD3D_CONFIG:-pipeline_library_app_cache}"
    append_dll_override "d3dcompiler_47=n"
    export PROTON_FSR4_UPGRADE="${PROTON_FSR4_UPGRADE:-0}"

    expose_all_from_cfg

    local VER
    VER="$(detect_installed_version)"
    say "Sherex AMD $VER - F10 = menu, F9 = desempenho"
    say "jogo:   $GAME_EXE"
    say "proton: $PROTON"
    say "log:    $LOG"
    {
        printf 'Sherex AMD %s (%s)\n' "$VER" "$KIND"
        printf 'PROTONPATH=%s\nWINEPREFIX=%s\n' "$PROTON" "$PREFIX"
        printf 'PROGRAM=%s\n' "$PROGRAM"
    } >>"$LOG"

    local TAILPID="" UMUPID="" FULLPID=""
    cleanup() {
        [[ -n ${TAILPID:-} ]] && kill "$TAILPID" 2>/dev/null || true
        [[ -n ${FULLPID:-} ]] && kill "$FULLPID" 2>/dev/null || true
        if [[ -n ${UMUPID:-} ]]; then
            kill -TERM "-$UMUPID" 2>/dev/null || kill "$UMUPID" 2>/dev/null || true
        fi
    }
    trap cleanup EXIT
    trap 'cleanup; exit 143' TERM INT HUP

    if [[ $NOTAIL -eq 0 ]]; then
        tail -n +1 -f "$LOG" 2>/dev/null &
        TAILPID=$!
    fi

    local U; U="$(umu)"
    [[ -n $U ]] || die "umu-run nao encontrado."

    cd -- "$HERE" || die "nao foi possivel acessar $HERE"

    if command -v setsid >/dev/null 2>&1; then
        setsid "$U" "$PROGRAM" "${ARGS[@]}" >>"$LOG" 2>&1 &
    else
        "$U" "$PROGRAM" "${ARGS[@]}" >>"$LOG" 2>&1 &
    fi
    UMUPID=$!

    local FS_PY=""
    if [[ -x "$BASE/venv/bin/python" ]]; then
        FS_PY="$BASE/venv/bin/python"
    elif command -v python3 >/dev/null 2>&1; then
        FS_PY="python3"
    fi
    if [[ "$MODE" == "run" && "$FULLSCREEN_ENABLED" != "0" && -f "$FULLSCREEN_HELPER" && -n "$FS_PY" ]]; then
        "$FS_PY" "$FULLSCREEN_HELPER" --parent "$UMUPID" --class "vodka|scarlett" \
            --display "${DISPLAY:-:0}" >/dev/null 2>&1 &
        FULLPID=$!
    fi

    wait "$UMUPID"
    local RC=$?
    UMUPID=""

    if [[ -n $TAILPID ]]; then
        kill "$TAILPID" 2>/dev/null || true
        wait "$TAILPID" 2>/dev/null || true
        TAILPID=""
    fi

    if [[ $RC -ne 0 ]]; then
        say "o jogo fechou com codigo $RC. Ultimas linhas:"
        tail -n 20 "$LOG"
    fi
    exit "$RC"
}

main "$@"
