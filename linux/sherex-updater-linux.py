#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""
Sherex AMD — Atualizador nativo Linux (Python 3 stdlib).

Implementa os subcomandos `list-releases`, `check-update`, `update` e
`install-proton` (GE-Proton recomendado/ultimo, com SHA-512) com o mesmo
contrato JSON do `sherex-plan`, mas:
- Ignora releases exclusivas do launcher Windows (`*-launcher`, ponte de 1 GB);
- Suporta pacotes de ate 2 GiB (sem o limite antigo de ~256 MB do sherex-plan 2.4.28);
- Protege os scripts/binarios do Port Sherex Linux e preserva arquivos de usuario.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import platform
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
import zipfile
from pathlib import Path
from typing import Any

REPO = "lyrio4148-code/Sherex-AMD"
REPO_GIT_URL = f"https://github.com/{REPO}.git"
RAW_BASE_URL = f"https://raw.githubusercontent.com/{REPO}"
SYNC_MANIFEST_NAME = "linux-launcher-sync.json"
GITHUB_API_RELEASES = f"https://api.github.com/repos/{REPO}/releases?per_page=100"
GITHUB_API_TAG = f"https://api.github.com/repos/{REPO}/releases/tags/{{tag}}"
USER_AGENT = "Sherex-AMD-Linux-Launcher/1.0"

MAX_ARCHIVE_BYTES = 2 * 1024 * 1024 * 1024  # 2 GiB
MAX_MEMBER_BYTES = 512 * 1024 * 1024  # 512 MiB
DOWNLOAD_CHUNK_BYTES = 256 * 1024

ALLOWED_DOWNLOAD_HOSTS = {
    "github.com",
    "api.github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
    "raw.githubusercontent.com",
}

PROTECTED_LINUX_FILES = {
    "sherex-launcher-linux.py",
    "sherex-launcher-linux.sh",
    "sherex-linux.sh",
    "sherex-updater-linux.py",
    "sherex-plan",
    "sherex-fullscreen.py",
    "sherex-heroic-fullscreen.sh",
    "d3dcompiler_47.dll",
    "jogo.txt",
    "heroic-cover.jpg",
    "heroic-square.jpg",
    "leia-me-linux.md",
    "rtxmfg-universal.json",
    "linux-launcher-sync.json",
}

PRESERVED_USER_FILES = {
    "bindings.ini",
    "vise.ini",
    "plugins/vise-menu-settings.json",
    "plugins/vise-mnk.ini",
}

PRESERVED_USER_PREFIXES = (
    "data/",
    "plugins/locales/",
)

_SHEREX_FILES_HEADER_RE = re.compile(
    r"^\s*#\s*Sherex\s+(AMD|RDNA)\s+([0-9][^\s:]*)",
    re.IGNORECASE,
)


def is_windows_launcher_only(tag: str, asset_name: str = "") -> bool:
    """Retorna True se a release/asset for ponte exclusiva do launcher Windows."""
    t = (tag or "").strip().lower()
    a = (asset_name or "").strip().lower()
    return (
        t.endswith("-launcher")
        or "-launcher-win64.zip" in a
        or "-launcher-" in a
    )


def normalize_rel_path(raw: str) -> str:
    """Normaliza caminhos relativos com `/` sem prefixos `./` ou `/`."""
    cleaned = raw.replace("\\", "/").strip()
    while cleaned.startswith("./"):
        cleaned = cleaned[2:]
    return cleaned.lstrip("/")


def is_protected_path(rel_path: str) -> bool:
    """Indica se o arquivo pertence ao Port Linux e nunca deve ser sobrescrito/podado."""
    low = normalize_rel_path(rel_path).lower()
    if not low:
        return True
    if low in PROTECTED_LINUX_FILES:
        return True
    if low.startswith("linux/"):
        sub = low[len("linux/"):]
        if sub in PROTECTED_LINUX_FILES or sub.startswith("__pycache__/"):
            return True
    if low == "tools/sherex-plan" or low.startswith("tools/sherex-plan/"):
        return True
    if low == "__pycache__" or low.startswith("__pycache__/"):
        return True
    if low == "pr-linux-launcher" or low.startswith("pr-linux-launcher/"):
        return True
    if "/" not in low and low.endswith(".log"):
        return True
    return False


def is_preserved_user_path(rel_path: str) -> bool:
    """Indica se o arquivo contem preferencias/dados do usuario que devem ser preservados."""
    low = normalize_rel_path(rel_path).lower()
    if low in PRESERVED_USER_FILES:
        return True
    return any(low.startswith(prefix) for prefix in PRESERVED_USER_PREFIXES)


def version_key(ver: str) -> tuple[tuple[int, ...], int, str]:
    """Chave de comparacao semantica onde estavel > pre-release."""
    s = (ver or "").strip()
    low = s.lower()
    if low.startswith("rdna-"):
        s = s[5:]
    if s.lower().startswith("v"):
        s = s[1:]
    if "-" in s:
        core, suffix = s.split("-", 1)
        stable_flag = 0
    else:
        core, suffix = s, ""
        stable_flag = 1
    nums: list[int] = []
    for part in core.split("."):
        m = re.match(r"^(\d+)", part.strip())
        nums.append(int(m.group(1)) if m else 0)
    return (tuple(nums), stable_flag, suffix.lower())


def parse_tag_edition_version(tag: str) -> tuple[str, str]:
    """Extrai (edition, version) de uma tag como `2.5.28` ou `rdna-1.13.28`."""
    t = (tag or "").strip()
    if t.lower().startswith("rdna-"):
        return "rdna", t[5:]
    if t.lower().startswith("v"):
        t = t[1:]
    return "amd", t


def resolve_plan_bin(plan_bin_arg: str | None, root: Path, base: Path) -> str | None:
    """Encontra o executavel `sherex-plan` disponivel, ou None."""
    candidates = [
        plan_bin_arg or "",
        os.environ.get("SHEREX_PLAN_BIN", ""),
        str(root / "sherex-plan"),
        str(base / "bin" / "sherex-plan"),
        shutil.which("sherex-plan") or "",
    ]
    for cand in candidates:
        if cand and Path(cand).is_file() and os.access(cand, os.X_OK):
            return str(Path(cand).resolve())
    return None


def run_plan_bootstrap(
    plan_bin: str | None,
    root: Path,
    base: Path,
    config_path: Path | None = None,
) -> dict[str, Any]:
    """Executa `sherex-plan bootstrap` em modo best-effort para obter metadados e hardware."""
    if not plan_bin:
        return {}
    cmd = [plan_bin, "bootstrap", "--root", str(root), "--base", str(base)]
    if config_path and config_path.is_file():
        cmd.extend(["--config", str(config_path)])
    try:
        proc = subprocess.run(cmd, text=True, capture_output=True, timeout=10)
        if proc.returncode == 0 and proc.stdout.strip():
            data = json.loads(proc.stdout)
            if isinstance(data, dict):
                return data
    except Exception:
        pass
    return {}


def detect_installed(
    root: Path,
    base: Path,
    plan_bin: str | None,
    bootstrap: dict[str, Any] | None = None,
) -> tuple[str, str, str]:
    """Detecta (installed_version, installed_edition, planner_version)."""
    ver = ""
    edition = ""

    ver_file = root / ".sherex-version"
    if ver_file.is_file():
        try:
            for line in ver_file.read_text(encoding="utf-8", errors="ignore").splitlines():
                line = line.strip()
                if line:
                    edition, ver = parse_tag_edition_version(line)
                    break
        except Exception:
            pass

    files_txt = root / "sherex-files.txt"
    if (not ver or not edition) and files_txt.is_file():
        try:
            first_line = files_txt.read_text(encoding="utf-8", errors="ignore").splitlines()[0]
            m = _SHEREX_FILES_HEADER_RE.match(first_line)
            if m:
                if not edition:
                    edition = m.group(1).lower()
                if not ver:
                    ver = m.group(2).strip()
        except Exception:
            pass

    boot = bootstrap if bootstrap is not None else run_plan_bootstrap(plan_bin, root, base)
    planner_ver = str(boot.get("appVersion") or "").strip()
    if not ver:
        boot_ver = str(boot.get("installedVersion") or "").strip()
        if boot_ver:
            ver = boot_ver
    if not edition:
        boot_ed = str(boot.get("installedEdition") or "").strip().lower()
        if boot_ed in ("amd", "rdna"):
            edition = boot_ed

    if not planner_ver and plan_bin:
        try:
            proc = subprocess.run([plan_bin, "--version"], text=True, capture_output=True, timeout=5)
            if proc.returncode == 0:
                m = re.search(r"(\d+\.\d+(?:\.\d+)?)", proc.stdout)
                if m:
                    planner_ver = m.group(1)
        except Exception:
            pass

    return (ver or "0.0.0", edition or "amd", planner_ver)


def read_config_channel(config_path: Path | None) -> str:
    """Le `launch.updateChannel` do `launcher-config.json` (padrao `stable`)."""
    if not config_path or not config_path.is_file():
        return "stable"
    try:
        data = json.loads(config_path.read_text(encoding="utf-8"))
        ch = str(data.get("launch", {}).get("updateChannel", "stable")).strip().lower()
        if ch in ("stable", "test"):
            return ch
    except Exception:
        pass
    return "stable"


def send_notification(title: str, body: str) -> None:
    """Envia notificacao desktop Linux via `notify-send` (best-effort)."""
    if not shutil.which("notify-send"):
        return
    try:
        subprocess.run(
            [
                "notify-send",
                "--app-name=Sherex AMD",
                "--expire-time=10000",
                title,
                body,
            ],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            timeout=5,
        )
    except Exception:
        pass


class _SafeRedirectHandler(urllib.request.HTTPRedirectHandler):
    """Valida que redirecionamentos permaneçam em hosts/esquemas permitidos."""

    def redirect_request(self, req: urllib.request.Request, fp: Any, code: int, msg: str, headers: Any, newurl: str):
        validate_url(newurl)
        return super().redirect_request(req, fp, code, msg, headers, newurl)


def validate_url(url: str) -> None:
    """Garante HTTPS e host permitido (permite localhost apenas para testes locais explicitos)."""
    parsed = urllib.parse.urlparse(url)
    host = (parsed.hostname or "").lower()
    allow_local = os.environ.get("SHEREX_ALLOW_LOCAL_UPDATE_URL") == "1"
    if allow_local and parsed.scheme in ("http", "https") and host in ("127.0.0.1", "localhost"):
        return
    if parsed.scheme != "https":
        raise RuntimeError(f"Esquema de URL nao permitido: {url}")
    if host not in ALLOWED_DOWNLOAD_HOSTS:
        raise RuntimeError(f"Host de download nao permitido: {host}")


def _build_opener() -> urllib.request.OpenerDirector:
    return urllib.request.build_opener(_SafeRedirectHandler())


def _http_get_json(url: str, timeout: int) -> Any:
    validate_url(url)
    req = urllib.request.Request(
        url,
        headers={
            "Accept": "application/vnd.github+json",
            "X-GitHub-Api-Version": "2022-11-28",
            "User-Agent": USER_AGENT,
        },
    )
    opener = _build_opener()
    with opener.open(req, timeout=timeout) as resp:
        return json.loads(resp.read().decode("utf-8"))


def _http_get_text(url: str, timeout: int) -> str:
    validate_url(url)
    req = urllib.request.Request(url, headers={"User-Agent": USER_AGENT})
    opener = _build_opener()
    with opener.open(req, timeout=timeout) as resp:
        return resp.read().decode("utf-8", errors="replace")


def _release_from_github_obj(rel: dict[str, Any]) -> dict[str, Any] | None:
    """Converte um objeto JSON da API de releases do GitHub no schema `ReleaseItem`."""
    if rel.get("draft"):
        return None
    tag = str(rel.get("tag_name") or "").strip()
    if not tag:
        return None
    edition, ver = parse_tag_edition_version(tag)
    assets = rel.get("assets") or []

    chosen_asset: dict[str, Any] | None = None
    checksum_asset: dict[str, Any] | None = None
    for asset in assets:
        aname = str(asset.get("name") or "")
        low = aname.lower()
        if low == "sha256sums.txt":
            checksum_asset = asset
        elif low.endswith("-win64.zip"):
            chosen_asset = asset

    if chosen_asset is None:
        for asset in assets:
            aname = str(asset.get("name") or "")
            if aname.lower().endswith(".zip") and "-update.zip" not in aname.lower():
                chosen_asset = asset
                break

    if chosen_asset is None:
        return None

    return {
        "tag": tag,
        "version": ver,
        "edition": edition,
        "prerelease": bool(rel.get("prerelease")),
        "name": str(rel.get("name") or f"Sherex {edition.upper()} {ver}"),
        "published": str(rel.get("published_at") or ""),
        "notes": str(rel.get("body") or ""),
        "url": str(rel.get("html_url") or f"https://github.com/{REPO}/releases/tag/{tag}"),
        "assetUrl": str(chosen_asset.get("browser_download_url") or ""),
        "assetName": str(chosen_asset.get("name") or ""),
        "assetSize": chosen_asset.get("size"),
        "checksumsUrl": str(checksum_asset.get("browser_download_url") or "") if checksum_asset else "",
        "installed": False,
    }


def fetch_releases(
    root: Path,
    base: Path,
    plan_bin: str | None,
    timeout: int,
    current_version: str,
    current_edition: str,
) -> list[dict[str, Any]]:
    """Lista releases filtrando pacotes exclusivos de launcher Windows."""
    raw_items: list[dict[str, Any]] | None = None

    if plan_bin:
        try:
            proc = subprocess.run(
                [plan_bin, "list-releases", "--root", str(root), "--base", str(base)],
                text=True,
                capture_output=True,
                timeout=max(timeout, 15),
            )
            if proc.returncode == 0 and proc.stdout.strip():
                parsed = json.loads(proc.stdout)
                if isinstance(parsed, list):
                    raw_items = parsed
        except Exception:
            raw_items = None

    if raw_items is None:
        gh_data = _http_get_json(GITHUB_API_RELEASES, timeout=max(timeout, 15))
        if not isinstance(gh_data, list):
            raise RuntimeError("Resposta inesperada da API de releases do GitHub.")
        raw_items = []
        for rel in gh_data:
            if isinstance(rel, dict):
                item = _release_from_github_obj(rel)
                if item is not None:
                    raw_items.append(item)

    filtered: list[dict[str, Any]] = []
    for item in raw_items:
        if not isinstance(item, dict):
            continue
        tag = str(item.get("tag") or "")
        asset_name = str(item.get("assetName") or "")
        if is_windows_launcher_only(tag, asset_name):
            continue
        item_ed = str(item.get("edition") or "amd").lower()
        item_ver = str(item.get("version") or tag)
        item_copy = dict(item)
        item_copy["installed"] = (item_ed == current_edition.lower() and item_ver == current_version)
        filtered.append(item_copy)

    return filtered


def load_compat_rules(base: Path) -> list[dict[str, Any]]:
    """Le regras de compatibilidade em `<base>/sherex-compat.json` (best-effort)."""
    compat_path = base / "sherex-compat.json"
    if not compat_path.is_file():
        return []
    try:
        data = json.loads(compat_path.read_text(encoding="utf-8"))
        rules = data.get("rules")
        if isinstance(rules, list):
            return [r for r in rules if isinstance(r, dict)]
    except Exception:
        pass
    return []


def _infer_gpu_vendor(gpu_name: str) -> str:
    low = (gpu_name or "").lower()
    if any(k in low for k in ("amd", "radeon", "radv", "amdgpu")):
        return "amd"
    if any(k in low for k in ("nvidia", "geforce", "rtx", "gtx", "quadro")):
        return "nvidia"
    if any(k in low for k in ("intel", "arc", "uhd", "iris")):
        return "intel"
    return ""


def match_compat_rule(rules: list[dict[str, Any]], hw: dict[str, Any]) -> dict[str, Any] | None:
    """Seleciona a primeira regra compativel, ignorando regras de launcher Windows."""
    gpu_name = str(hw.get("gpu") or "")
    vendor = _infer_gpu_vendor(gpu_name)
    vram_bytes = hw.get("vramBytes")
    ram_bytes = hw.get("ramBytes")
    cores = hw.get("logicalCores")

    vram_gb = (float(vram_bytes) / (1024 ** 3)) if isinstance(vram_bytes, (int, float)) and vram_bytes > 0 else None
    ram_gb = (float(ram_bytes) / (1024 ** 3)) if isinstance(ram_bytes, (int, float)) and ram_bytes > 0 else None

    for rule in rules:
        when = rule.get("when")
        if not isinstance(when, dict):
            continue
        if "maxLauncherVersion" in when:
            continue
        target_ver = str(rule.get("version") or "").strip()
        if target_ver and is_windows_launcher_only(target_ver):
            continue

        req_vendor = str(when.get("vendor") or "").strip().lower()
        if req_vendor and vendor != req_vendor:
            continue

        req_gpus = when.get("gpu")
        if isinstance(req_gpus, list) and req_gpus:
            gpu_low = gpu_name.lower()
            if not any(str(tok).lower() in gpu_low for tok in req_gpus):
                continue

        if "minVramGb" in when and (vram_gb is None or vram_gb < float(when["minVramGb"])):
            continue
        if "maxVramGb" in when and (vram_gb is None or vram_gb > float(when["maxVramGb"])):
            continue
        if "minRamGb" in when and (ram_gb is None or ram_gb < float(when["minRamGb"])):
            continue
        if "maxRamGb" in when and (ram_gb is None or ram_gb > float(when["maxRamGb"])):
            continue
        if "minCores" in when and (not isinstance(cores, (int, float)) or cores < float(when["minCores"])):
            continue
        if "maxCores" in when and (not isinstance(cores, (int, float)) or cores > float(when["maxCores"])):
            continue

        return rule
    return None


def _release_to_update_info(
    rel: dict[str, Any],
    *,
    current_version: str,
    current_edition: str,
    update_available: bool,
    recommended: bool,
    downgrade: bool,
    why_pt: str = "",
    why_en: str = "",
) -> dict[str, Any]:
    return {
        "currentVersion": current_version,
        "latestVersion": str(rel.get("version") or rel.get("tag") or ""),
        "updateAvailable": update_available,
        "releaseName": str(rel.get("name") or ""),
        "releaseUrl": str(rel.get("url") or ""),
        "notes": str(rel.get("notes") or ""),
        "assetUrl": str(rel.get("assetUrl") or ""),
        "assetName": str(rel.get("assetName") or ""),
        "assetSize": rel.get("assetSize"),
        "checksumsUrl": str(rel.get("checksumsUrl") or ""),
        "source": "GitHub",
        "recommended": recommended,
        "downgrade": downgrade,
        "whyPt": why_pt,
        "whyEn": why_en,
        "edition": str(rel.get("edition") or current_edition),
        "currentEdition": current_edition,
        "prerelease": bool(rel.get("prerelease")),
        "suggestRdna": False,
    }


def compute_check_update(
    *,
    root: Path,
    base: Path,
    config_path: Path | None,
    plan_bin: str | None,
    channel: str,
    timeout: int,
    override_version: str | None,
    override_edition: str | None,
) -> tuple[dict[str, Any], str, list[dict[str, Any]]]:
    """Calcula `UpdateInfo` ignorando releases/regras de ponte do launcher Windows."""
    bootstrap = run_plan_bootstrap(plan_bin, root, base, config_path)
    det_ver, det_ed, planner_ver = detect_installed(root, base, plan_bin, bootstrap)
    cur_ver = override_version or det_ver
    cur_ed = (override_edition or det_ed or "amd").lower()
    if cur_ed not in ("amd", "rdna"):
        raise RuntimeError(f"--edition deve ser 'amd' ou 'rdna' (recebido '{cur_ed}')")

    releases = fetch_releases(root, base, plan_bin, timeout, cur_ver, cur_ed)
    if not releases:
        raise RuntimeError("Nenhuma release disponivel encontrada no GitHub.")

    candidates = [
        r for r in releases
        if str(r.get("edition") or "amd").lower() == cur_ed
        and (channel == "test" or not r.get("prerelease"))
    ]
    if not candidates:
        candidates = [r for r in releases if str(r.get("edition") or "amd").lower() == cur_ed]
    if not candidates:
        candidates = releases

    hw = bootstrap.get("hardware") if isinstance(bootstrap.get("hardware"), dict) else {}
    rules = load_compat_rules(base)
    matched = match_compat_rule(rules, hw)
    why_pt = str(matched.get("whyPt") or "") if matched else ""
    why_en = str(matched.get("whyEn") or "") if matched else ""
    rec_tag = str(matched.get("version") or "").strip() if matched else ""

    target: dict[str, Any] | None = None
    recommended = False
    if rec_tag:
        for r in releases:
            if str(r.get("tag") or "") == rec_tag:
                target = r
                recommended = True
                break

    if target is None:
        target = max(candidates, key=lambda r: version_key(str(r.get("version") or r.get("tag") or "")))

    cur_key = version_key(cur_ver)
    lat_ver = str(target.get("version") or target.get("tag") or "")
    lat_key = version_key(lat_ver)
    downgrade = lat_key < cur_key
    update_available = (lat_key > cur_key) or (recommended and lat_ver != cur_ver)

    info = _release_to_update_info(
        target,
        current_version=cur_ver,
        current_edition=cur_ed,
        update_available=update_available,
        recommended=recommended,
        downgrade=downgrade,
        why_pt=why_pt,
        why_en=why_en,
    )
    return info, planner_ver, releases


def _parse_checksums_text(text: str, asset_name: str) -> str | None:
    target_low = asset_name.lower()
    for line in text.splitlines():
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        m = re.match(r"^([0-9a-fA-F]{64})\s+\*?(.+)$", line)
        if not m:
            continue
        digest, fname = m.group(1).lower(), m.group(2).strip()
        if Path(fname).name.lower() == target_low or fname.lower() == target_low:
            return digest
    return None


def _emit_progress(enabled: bool, msg: str) -> None:
    if enabled:
        print(msg, file=sys.stderr, flush=True)


def _download_and_verify(
    *,
    info: dict[str, Any],
    tmp_dir: Path,
    timeout: int,
    progress: bool,
    lang: str,
) -> Path:
    asset_url = str(info.get("assetUrl") or "")
    asset_name = str(info.get("assetName") or "update.zip")
    checksums_url = str(info.get("checksumsUrl") or "")
    lat_ver = str(info.get("latestVersion") or "?")
    ed = str(info.get("edition") or "amd").upper()

    if not asset_url:
        raise RuntimeError(f"Release v{lat_ver} nao possui pacote para download.")

    expected_sha256: str | None = None
    if checksums_url:
        _emit_progress(
            progress,
            f"[checking] Buscando checksums de v{lat_ver}… (0%)"
            if lang == "pt"
            else f"[checking] Fetching checksums for v{lat_ver}… (0%)",
        )
        csum_text = _http_get_text(checksums_url, timeout=max(timeout, 15))
        expected_sha256 = _parse_checksums_text(csum_text, asset_name)
        if not expected_sha256:
            raise RuntimeError(f"SHA256SUMS.txt nao contem hash para {asset_name}.")

    validate_url(asset_url)
    req = urllib.request.Request(asset_url, headers={"User-Agent": USER_AGENT})
    opener = _build_opener()
    archive_path = tmp_dir / asset_name

    _emit_progress(
        progress,
        f"[downloading] Baixando Sherex {ed} v{lat_ver}… (0%)"
        if lang == "pt"
        else f"[downloading] Downloading Sherex {ed} v{lat_ver}… (0%)",
    )

    hasher = hashlib.sha256()
    downloaded = 0
    last_emit = 0.0

    with opener.open(req, timeout=max(timeout, 60)) as resp, archive_path.open("wb") as out_fh:
        hdr_len = resp.headers.get("Content-Length")
        total = int(hdr_len) if hdr_len and hdr_len.isdigit() else int(info.get("assetSize") or 0)
        if total > MAX_ARCHIVE_BYTES:
            raise RuntimeError(f"Pacote excede o limite de {MAX_ARCHIVE_BYTES // (1024 ** 2)} MiB.")

        while True:
            chunk = resp.read(DOWNLOAD_CHUNK_BYTES)
            if not chunk:
                break
            downloaded += len(chunk)
            if downloaded > MAX_ARCHIVE_BYTES:
                raise RuntimeError(f"Download excedeu o limite de {MAX_ARCHIVE_BYTES // (1024 ** 2)} MiB.")
            hasher.update(chunk)
            out_fh.write(chunk)

            now = time.monotonic()
            if progress and (now - last_emit >= 0.35 or (total > 0 and downloaded >= total)):
                last_emit = now
                if total > 0:
                    pct = min(100, int(downloaded * 100 / total))
                    dl_mib = downloaded / (1024 * 1024)
                    tot_mib = total / (1024 * 1024)
                    msg = (
                        f"[downloading] Baixando Sherex {ed} v{lat_ver}… ({pct}% · {dl_mib:.1f}/{tot_mib:.1f} MiB)"
                        if lang == "pt"
                        else f"[downloading] Downloading Sherex {ed} v{lat_ver}… ({pct}% · {dl_mib:.1f}/{tot_mib:.1f} MiB)"
                    )
                else:
                    dl_mib = downloaded / (1024 * 1024)
                    msg = f"[downloading] Baixando Sherex {ed} v{lat_ver}… ({dl_mib:.1f} MiB)"
                _emit_progress(True, msg)

    actual_sha256 = hasher.hexdigest().lower()
    if expected_sha256 and actual_sha256 != expected_sha256:
        raise RuntimeError(
            f"SHA-256 invalido para {asset_name}. Esperado {expected_sha256}, obtido {actual_sha256}."
        )
    return archive_path


def _read_manifest_lines(manifest_path: Path) -> set[str]:
    if not manifest_path.is_file():
        return set()
    entries: set[str] = set()
    for line in manifest_path.read_text(encoding="utf-8", errors="ignore").splitlines():
        s = line.strip()
        if not s or s.startswith("#"):
            continue
        norm = normalize_rel_path(s)
        if norm:
            entries.add(norm)
    return entries


def _detect_common_top_prefix(file_infos: list[zipfile.ZipInfo]) -> str:
    """Detecta pasta raiz unica comum no ZIP (ex.: `Sherex-AMD-2.5.28/`)."""
    first_parts: set[str] = set()
    for zi in file_infos:
        norm = zi.filename.replace("\\", "/").lstrip("/")
        if "/" not in norm:
            return ""
        first_parts.add(norm.split("/", 1)[0])
        if len(first_parts) > 1:
            return ""
    if len(first_parts) == 1:
        top = next(iter(first_parts))
        return f"{top}/"
    return ""


def _validate_zip_member(zi: zipfile.ZipInfo, rel_path: str) -> None:
    if not rel_path or rel_path.startswith("/") or ":" in rel_path.split("/", 1)[0]:
        raise RuntimeError(f"Entrada ZIP invalida: {zi.filename}")
    parts = Path(rel_path).parts
    if any(p in ("", ".", "..") for p in parts):
        raise RuntimeError(f"Entrada ZIP insegura: {zi.filename}")
    unix_mode = (zi.external_attr >> 16) & 0o170000
    if unix_mode == 0o120000:
        raise RuntimeError(f"Symlink nao permitido no ZIP: {zi.filename}")
    if zi.file_size > MAX_MEMBER_BYTES:
        raise RuntimeError(f"Arquivo no ZIP excede o limite de tamanho: {zi.filename}")


def _extract_and_prune(
    *,
    archive_path: Path,
    root: Path,
    target_version: str,
    progress: bool,
    lang: str,
) -> tuple[bool, bool, int]:
    manifest_path = root / "sherex-files.txt"
    old_manifest = _read_manifest_lines(manifest_path)
    root_resolved = root.resolve()

    installed_vodka = False
    installed_launcher = False

    with zipfile.ZipFile(archive_path, "r") as zf:
        file_infos = [zi for zi in zf.infolist() if not zi.is_dir()]
        if not file_infos:
            raise RuntimeError("Arquivo ZIP de atualizacao nao contem arquivos.")

        prefix = _detect_common_top_prefix(file_infos)
        total_files = len(file_infos)
        last_emit = 0.0

        _emit_progress(
            progress,
            "[extracting] Extraindo arquivos… (0%)" if lang == "pt" else "[extracting] Extracting files… (0%)",
        )

        for idx, zi in enumerate(file_infos, start=1):
            raw_name = zi.filename.replace("\\", "/").lstrip("/")
            rel = raw_name[len(prefix):] if (prefix and raw_name.startswith(prefix)) else raw_name
            rel = normalize_rel_path(rel)
            _validate_zip_member(zi, rel)

            if is_protected_path(rel):
                continue

            dest = (root / rel).resolve()
            if root_resolved not in dest.parents:
                raise RuntimeError(f"Caminho fora da pasta raiz: {rel}")

            if dest.exists() and is_preserved_user_path(rel):
                continue

            dest.parent.mkdir(parents=True, exist_ok=True)
            tmp_fd, tmp_name = tempfile.mkstemp(prefix=".sherex-part-", dir=str(dest.parent))
            tmp_file = Path(tmp_name)
            try:
                with os.fdopen(tmp_fd, "wb") as out_f, zf.open(zi, "r") as in_f:
                    shutil.copyfileobj(in_f, out_f, length=DOWNLOAD_CHUNK_BYTES)
                os.replace(tmp_file, dest)
            except Exception:
                tmp_file.unlink(missing_ok=True)
                raise

            rel_low = rel.lower()
            if rel_low == "vodka.exe":
                installed_vodka = True
            elif rel_low == "sherex-launcher.exe":
                installed_launcher = True

            now = time.monotonic()
            if progress and (now - last_emit >= 0.25 or idx == total_files):
                last_emit = now
                pct = int(idx * 100 / total_files)
                _emit_progress(
                    True,
                    f"[extracting] Extraindo arquivos… ({pct}%)"
                    if lang == "pt"
                    else f"[extracting] Extracting files… ({pct}%)",
                )

    new_manifest = _read_manifest_lines(manifest_path)
    pruned_files = 0
    if old_manifest and new_manifest:
        old_by_low = {p.lower(): p for p in old_manifest}
        new_low = {p.lower() for p in new_manifest}
        for low_p, orig_rel in old_by_low.items():
            if low_p in new_low:
                continue
            if is_protected_path(orig_rel) or is_preserved_user_path(orig_rel):
                continue
            candidate = (root / orig_rel).resolve()
            if root_resolved not in candidate.parents:
                continue
            if candidate.is_file():
                candidate.unlink()
                pruned_files += 1
                parent = candidate.parent
                while parent != root_resolved:
                    try:
                        parent.rmdir()
                    except OSError:
                        break
                    parent = parent.parent

    ver_file = root / ".sherex-version"
    if ver_file.is_file() or not manifest_path.is_file():
        ver_file.write_text(f"{target_version}\n", encoding="utf-8")

    return installed_vodka, installed_launcher, pruned_files


def _clean_cache(plan_bin: str | None, cache_dir: Path | None) -> tuple[bool, int]:
    if not plan_bin or not cache_dir:
        return False, 0
    try:
        proc = subprocess.run(
            [plan_bin, "clean-cache", "--cache-dir", str(cache_dir)],
            text=True,
            capture_output=True,
            timeout=30,
        )
        if proc.returncode == 0 and proc.stdout.strip():
            data = json.loads(proc.stdout)
            return bool(data.get("cleaned")), int(data.get("freedBytes") or 0)
    except Exception:
        pass
    return False, 0


def cmd_list_releases(args: argparse.Namespace) -> int:
    root = Path(args.root).resolve()
    base = Path(args.base).resolve()
    plan_bin = resolve_plan_bin(args.plan_bin, root, base)
    det_ver, det_ed, _ = detect_installed(root, base, plan_bin)
    cur_ver = args.current_version or det_ver
    cur_ed = (args.edition or det_ed or "amd").lower()
    items = fetch_releases(root, base, plan_bin, args.timeout, cur_ver, cur_ed)
    print(json.dumps(items, indent=2, ensure_ascii=False))
    return 0


def cmd_check_update(args: argparse.Namespace) -> int:
    root = Path(args.root).resolve()
    base = Path(args.base).resolve()
    config_path = Path(args.config).resolve() if args.config else None
    plan_bin = resolve_plan_bin(args.plan_bin, root, base)
    channel = "test" if args.test else (args.channel or read_config_channel(config_path))

    info, _, _ = compute_check_update(
        root=root,
        base=base,
        config_path=config_path,
        plan_bin=plan_bin,
        channel=channel,
        timeout=args.timeout,
        override_version=args.current_version,
        override_edition=args.edition,
    )

    if args.notify and info.get("updateAvailable"):
        ed = str(info.get("edition") or "amd").upper()
        lat = info.get("latestVersion")
        cur = info.get("currentVersion")
        if args.lang == "en":
            send_notification(
                f"Sherex {ed} update available",
                f"Version v{lat} is available (installed: v{cur}).",
            )
        else:
            send_notification(
                f"Atualizacao Sherex {ed} disponivel",
                f"Versao v{lat} disponivel (instalada: v{cur}).",
            )

    print(json.dumps(info, indent=2, ensure_ascii=False))
    return 0


def cmd_update(args: argparse.Namespace) -> int:
    root = Path(args.root).resolve()
    base = Path(args.base).resolve()
    config_path = Path(args.config).resolve() if args.config else None
    cache_dir = Path(args.cache_dir).resolve() if args.cache_dir else None
    plan_bin = resolve_plan_bin(args.plan_bin, root, base)
    channel = "test" if args.test else (args.channel or read_config_channel(config_path))

    bootstrap = run_plan_bootstrap(plan_bin, root, base, config_path)
    det_ver, det_ed, planner_ver = detect_installed(root, base, plan_bin, bootstrap)
    cur_ver = args.current_version or det_ver
    cur_ed = (args.edition or det_ed or "amd").lower()

    if args.tag:
        tag = args.tag.strip()
        if is_windows_launcher_only(tag):
            msg = (
                f"Release '{tag}' is Windows-only (1 GB launcher bridge) and does not apply to Port Sherex Linux, which already supports packages up to 2 GB."
                if args.lang == "en"
                else f"A release '{tag}' é exclusiva do launcher Windows (ponte de 1 GB) e não se aplica ao Port Sherex Linux, que já suporta pacotes de até 2 GB."
            )
            print(msg, file=sys.stderr)
            return 1

        releases = fetch_releases(root, base, plan_bin, args.timeout, cur_ver, cur_ed)
        chosen = next((r for r in releases if str(r.get("tag") or "") == tag), None)
        if chosen is None:
            gh_rel = _http_get_json(GITHUB_API_TAG.format(tag=urllib.parse.quote(tag)), timeout=max(args.timeout, 15))
            chosen = _release_from_github_obj(gh_rel)
        if chosen is None:
            print(f"Release '{tag}' nao encontrada no repositorio.", file=sys.stderr)
            return 1

        lat_ver = str(chosen.get("version") or tag)
        info = _release_to_update_info(
            chosen,
            current_version=cur_ver,
            current_edition=cur_ed,
            update_available=True,
            recommended=False,
            downgrade=version_key(lat_ver) < version_key(cur_ver),
        )
    else:
        info, planner_ver, _ = compute_check_update(
            root=root,
            base=base,
            config_path=config_path,
            plan_bin=plan_bin,
            channel=channel,
            timeout=args.timeout,
            override_version=args.current_version,
            override_edition=args.edition,
        )
        skipped_reason: str | None = None
        if not info["updateAvailable"] and not args.force:
            skipped_reason = "up-to-date"
        elif info["downgrade"] and not args.allow_downgrade:
            skipped_reason = "downgrade-requires-flag"
        elif info["edition"] != info["currentEdition"] and not args.allow_edition_switch:
            skipped_reason = "edition-switch-requires-flag"

        if skipped_reason is not None:
            out = {
                "info": info,
                "updated": False,
                "skippedReason": skipped_reason,
                "installedVodkaExe": False,
                "installedLauncherExe": False,
                "prunedFiles": 0,
                "cacheCleaned": False,
                "cacheFreedBytes": 0,
                "plannerVersion": planner_ver,
                "plannerOutdated": bool(
                    planner_ver and version_key(str(info.get("latestVersion") or "")) > version_key(planner_ver)
                ),
            }
            print(json.dumps(out, indent=2, ensure_ascii=False))
            return 0

    root.mkdir(parents=True, exist_ok=True)
    stage_parent = root / ".sherex-update-tmp"
    try:
        stage_parent.mkdir(parents=True, exist_ok=True)
    except OSError:
        stage_parent = base / "tmp"
        stage_parent.mkdir(parents=True, exist_ok=True)

    tmp_dir = Path(tempfile.mkdtemp(prefix="run-", dir=str(stage_parent)))
    try:
        archive_path = _download_and_verify(
            info=info,
            tmp_dir=tmp_dir,
            timeout=args.timeout,
            progress=args.progress,
            lang=args.lang,
        )
        installed_vodka, installed_launcher, pruned_files = _extract_and_prune(
            archive_path=archive_path,
            root=root,
            target_version=str(info.get("latestVersion") or ""),
            progress=args.progress,
            lang=args.lang,
        )
    finally:
        shutil.rmtree(tmp_dir, ignore_errors=True)
        try:
            if stage_parent.is_dir() and not any(stage_parent.iterdir()):
                stage_parent.rmdir()
        except OSError:
            pass

    cache_cleaned = False
    cache_freed = 0
    if args.clean_cache and cache_dir:
        cache_cleaned, cache_freed = _clean_cache(plan_bin, cache_dir)

    lat_ver = str(info.get("latestVersion") or "")
    ed = str(info.get("edition") or "amd").upper()
    if args.notify:
        if args.lang == "en":
            send_notification("Sherex AMD updated", f"Updated to Sherex {ed} v{lat_ver}.")
        else:
            send_notification("Sherex AMD atualizado", f"Atualizado para Sherex {ed} v{lat_ver}.")

    planner_outdated = bool(planner_ver and version_key(lat_ver) > version_key(planner_ver))
    res = {
        "info": info,
        "updated": True,
        "skippedReason": None,
        "installedVodkaExe": installed_vodka,
        "installedLauncherExe": installed_launcher,
        "prunedFiles": pruned_files,
        "cacheCleaned": cache_cleaned,
        "cacheFreedBytes": cache_freed,
        "plannerVersion": planner_ver,
        "plannerOutdated": planner_outdated,
    }
    print(json.dumps(res, indent=2, ensure_ascii=False))
    return 0


def _read_sync_manifest(root: Path) -> dict[str, Any]:
    sync_path = root / SYNC_MANIFEST_NAME
    if not sync_path.is_file():
        return {}
    try:
        data = json.loads(sync_path.read_text(encoding="utf-8"))
        return data if isinstance(data, dict) else {}
    except Exception:
        return {}


def discover_upstream_launcher_branch(
    timeout: int,
    requested_branch: str | None = None,
) -> tuple[str, str, str]:
    """Descobre a branch oficial mais recente (`sherex-X.Y.Z`) via `git ls-remote`."""
    proc = subprocess.run(
        ["git", "ls-remote", "--heads", REPO_GIT_URL],
        text=True,
        capture_output=True,
        timeout=max(timeout, 15),
    )
    if proc.returncode != 0:
        raise RuntimeError(proc.stderr.strip() or f"git ls-remote falhou (codigo {proc.returncode})")

    heads: dict[str, str] = {}
    sherex_branches: list[tuple[str, str, str]] = []
    for line in proc.stdout.splitlines():
        parts = line.split()
        if len(parts) < 2:
            continue
        sha, ref = parts[0].strip(), parts[1].strip()
        if not ref.startswith("refs/heads/"):
            continue
        bname = ref[len("refs/heads/"):]
        heads[bname] = sha
        m = re.match(r"^sherex-([0-9][^\s]*)$", bname)
        if m:
            sherex_branches.append((bname, m.group(1), sha))

    if requested_branch:
        req = requested_branch.strip()
        cand = req if req in heads else (f"sherex-{req}" if f"sherex-{req}" in heads else "")
        if not cand:
            raise RuntimeError(f"Branch '{requested_branch}' nao encontrada em {REPO_GIT_URL}.")
        ver = cand[len("sherex-"):] if cand.startswith("sherex-") else cand
        return cand, ver, heads[cand]

    if sherex_branches:
        best_branch, best_ver, best_sha = max(
            sherex_branches,
            key=lambda item: version_key(item[1]),
        )
        return best_branch, best_ver, best_sha

    if "main" in heads:
        return "main", "main", heads["main"]
    raise RuntimeError(f"Nenhuma branch encontrada em {REPO_GIT_URL}.")


def _fetch_upstream_file(
    branch: str,
    rel_candidates: list[str],
    timeout: int,
) -> tuple[str, str] | None:
    for rel in rel_candidates:
        url = f"{RAW_BASE_URL}/{urllib.parse.quote(branch)}/{rel.lstrip('/')}"
        try:
            text = _http_get_text(url, timeout=max(timeout, 15))
            return rel, text
        except urllib.error.HTTPError as exc:
            if exc.code == 404:
                continue
            raise
    return None


def parse_upstream_presets_rs(text: str) -> dict[str, list[list[str]]]:
    presets: dict[str, list[list[str]]] = {}
    blocks = re.findall(
        r"const\s+([A-Z0-9_]+)\s*:\s*&\[\(&str,\s*&str\)\]\s*=\s*&\[(.*?)\];",
        text,
        re.DOTALL,
    )
    for name, body in blocks:
        pairs = re.findall(r'\(\s*"([^"]+)"\s*,\s*"([^"]+)"\s*\)', body)
        if pairs:
            presets[name.lower()] = [[k, v] for k, v in pairs]
    return presets


def _unescape_ts_single_quoted(raw: str) -> str:
    return (
        raw.replace("\\'", "'")
        .replace('\\"', '"')
        .replace("\\n", "\n")
        .replace("\\\\", "\\")
    )


def parse_upstream_controls_ts(text: str) -> dict[str, dict[str, str]]:
    controls: dict[str, dict[str, str]] = {}
    pattern = re.compile(
        r"\{\s*key:\s*'([^']+)'\s*,\s*label:\s*'((?:\\.|[^'\\])*)'\s*,\s*description:\s*'((?:\\.|[^'\\])*)'",
        re.DOTALL,
    )
    for m in pattern.finditer(text):
        key = m.group(1).strip()
        controls[key] = {
            "label": _unescape_ts_single_quoted(m.group(2)),
            "description": _unescape_ts_single_quoted(m.group(3)),
        }
    return controls


def parse_upstream_process_rs(text: str) -> dict[str, Any]:
    shader_replace_076 = "shader-replace" if ("sherex-076.marker" in text and "shader-replace" in text) else ""
    luzes_env: dict[str, str] = {}
    if "LARP_LIGHTING" in text:
        luzes_env = {
            "LARP_LIGHTING": "own",
            "LARP_AMBIENT": "1",
            "LARP_AMBIENT_LEVEL": "2.0",
        }
    opti_no_amdxc64 = "Fsr4DoNotLoadAmdxc64=true" in text
    sun_tile_pack_zero = '"LARP_SUN_TILE_PACK", "0"' in text
    unset_076: list[str] = []
    for k in (
        "LARP_DSTORAGE_WORKERS",
        "LARP_SEND_AS_PREPARED_MIN_WEIGHT",
        "LARP_SEND_AS_PREPARED",
        "LARP_FSR_VERSION",
        "LARP_RT_FAST_TRACE",
    ):
        if k in text:
            unset_076.append(k)
    return {
        "shaderReplace076": shader_replace_076,
        "luzesSherexEnv": luzes_env,
        "optiscalerFsr4NoAmdxc64": opti_no_amdxc64,
        "stableLightSunTilePackZero": sun_tile_pack_zero,
        "unset076Keys": unset_076,
    }


def _ensure_optiscaler_fsr4_guard(root: Path) -> bool:
    ini_path = root / "optiscaler" / "OptiScaler.ini"
    if not ini_path.is_file():
        return False
    raw = ini_path.read_text(encoding="utf-8", errors="ignore")
    if "fsr4donotloadamdxc64" in raw.lower():
        return False
    newline = "\r\n" if "\r\n" in raw else "\n"
    if "[FSR]" in raw:
        updated = re.sub(r"(\[FSR\]\r?\n)", rf"\1Fsr4DoNotLoadAmdxc64=true{newline}", raw, count=1)
    else:
        suffix = "" if (not raw or raw.endswith("\n")) else newline
        updated = f"{raw}{suffix}{newline}[FSR]{newline}Fsr4DoNotLoadAmdxc64=true{newline}"
    ini_path.write_text(updated, encoding="utf-8")
    return True


def find_local_plan_source(root: Path, port_dir_arg: str | None) -> Path | None:
    candidates: list[Path] = []
    if port_dir_arg:
        p = Path(port_dir_arg).expanduser()
        candidates.extend([p, p / "tools" / "sherex-plan"])
    env_port = os.environ.get("SHEREX_PORT", "").strip()
    if env_port:
        p = Path(env_port).expanduser()
        candidates.extend([p, p / "tools" / "sherex-plan"])
    candidates.extend([
        root / "tools" / "sherex-plan",
        root.parent / "tools" / "sherex-plan",
    ])
    for cand in candidates:
        if (cand / "Cargo.toml").is_file():
            return cand.resolve()
    return None


def recompile_sherex_plan(
    plan_src_dir: Path,
    root: Path,
    base: Path,
    progress: bool,
    lang: str,
) -> dict[str, Any]:
    cargo = shutil.which("cargo")
    if not cargo:
        raise RuntimeError("cargo nao encontrado no PATH para recompilar sherex-plan.")
    manifest = plan_src_dir / "Cargo.toml"
    _emit_progress(
        progress,
        "[launcher] Recompilando sherex-plan via cargo… (80%)"
        if lang == "pt"
        else "[launcher] Rebuilding sherex-plan via cargo… (80%)",
    )
    proc = subprocess.run(
        [cargo, "build", "--release", "--manifest-path", str(manifest)],
        text=True,
        capture_output=True,
    )
    if proc.returncode != 0:
        raise RuntimeError(proc.stderr.strip() or f"cargo build falhou (codigo {proc.returncode})")

    built_bin = plan_src_dir / "target" / "release" / "sherex-plan"
    if not built_bin.is_file():
        raise RuntimeError(f"Binario compilado nao encontrado em {built_bin}")

    targets: list[Path] = [base / "bin" / "sherex-plan"]
    # Em arvore de fontes (repo) nao grava o binario na raiz; no pacote portatil grava ao lado do vodka.exe.
    if not (root / ".git").exists() and not (root / "tools" / "sherex-plan").is_dir():
        targets.insert(0, root / "sherex-plan")

    for dst in targets:
        dst.parent.mkdir(parents=True, exist_ok=True)
        if dst.is_file():
            bak = dst.with_name(dst.name + ".bak")
            shutil.copy2(dst, bak)
        tmp_fd, tmp_name = tempfile.mkstemp(prefix=".sherex-plan-", dir=str(dst.parent))
        os.close(tmp_fd)
        tmp_path = Path(tmp_name)
        try:
            shutil.copy2(built_bin, tmp_path)
            tmp_path.chmod(0o755)
            os.replace(tmp_path, dst)
        except Exception:
            tmp_path.unlink(missing_ok=True)
            raise

    new_ver = ""
    ver_proc = subprocess.run([str(root / "sherex-plan"), "--version"], text=True, capture_output=True, timeout=5)
    if ver_proc.returncode == 0:
        m = re.search(r"(\d+\.\d+(?:\.\d+)?)", ver_proc.stdout)
        if m:
            new_ver = m.group(1)

    return {
        "recompiled": True,
        "sourceDir": str(plan_src_dir),
        "newPlannerVersion": new_ver,
    }


def cmd_check_launcher_update(args: argparse.Namespace) -> int:
    root = Path(args.root).resolve()
    base = Path(args.base).resolve()
    plan_bin = resolve_plan_bin(args.plan_bin, root, base)
    det_ver, _, planner_ver = detect_installed(root, base, plan_bin)

    sync = _read_sync_manifest(root)
    cur_ver = str(sync.get("version") or planner_ver or det_ver or "2.5.28")
    cur_branch = str(sync.get("branch") or "")
    cur_commit = str(sync.get("commit") or "")

    latest_branch, latest_ver, latest_commit = discover_upstream_launcher_branch(
        args.timeout,
        requested_branch=args.branch,
    )
    plan_src = find_local_plan_source(root, args.port_dir)

    if sync:
        update_available = (
            version_key(latest_ver) > version_key(cur_ver)
            or (latest_branch == cur_branch and bool(cur_commit) and latest_commit != cur_commit)
        )
    else:
        update_available = version_key(latest_ver) >= version_key(cur_ver)

    out = {
        "currentLauncherVersion": cur_ver,
        "currentBranch": cur_branch,
        "currentCommit": cur_commit,
        "latestLauncherVersion": latest_ver,
        "latestBranch": latest_branch,
        "latestCommit": latest_commit,
        "updateAvailable": update_available,
        "plannerVersion": planner_ver,
        "canRecompilePlan": bool(plan_src and shutil.which("cargo")),
        "planSourceDir": str(plan_src) if plan_src else None,
    }
    print(json.dumps(out, indent=2, ensure_ascii=False))
    return 0


def cmd_update_launcher(args: argparse.Namespace) -> int:
    root = Path(args.root).resolve()
    base = Path(args.base).resolve()
    plan_bin = resolve_plan_bin(args.plan_bin, root, base)
    _, _, planner_ver = detect_installed(root, base, plan_bin)

    _emit_progress(
        args.progress,
        f"[launcher] Consultando repositório oficial {REPO}… (10%)"
        if args.lang == "pt"
        else f"[launcher] Checking official repository {REPO}… (10%)",
    )
    branch, ver, commit_sha = discover_upstream_launcher_branch(args.timeout, requested_branch=args.branch)

    _emit_progress(
        args.progress,
        f"[launcher] Baixando presets, controles e políticas de {branch}… (35%)"
        if args.lang == "pt"
        else f"[launcher] Fetching presets, controls, and policies from {branch}… (35%)",
    )

    presets_res = _fetch_upstream_file(
        branch,
        ["sherex/launcher/src-tauri/src/presets.rs", "launcher/src-tauri/src/presets.rs"],
        args.timeout,
    )
    controls_res = _fetch_upstream_file(
        branch,
        ["sherex/launcher/src/controls.ts", "launcher/src/controls.ts"],
        args.timeout,
    )
    process_res = _fetch_upstream_file(
        branch,
        ["sherex/launcher/src-tauri/src/process.rs", "launcher/src-tauri/src/process.rs"],
        args.timeout,
    )
    compat_res = _fetch_upstream_file(
        branch,
        ["sherex-compat.json", "sherex/sherex-compat.json"],
        args.timeout,
    )

    presets = parse_upstream_presets_rs(presets_res[1]) if presets_res else {}
    controls = parse_upstream_controls_ts(controls_res[1]) if controls_res else {}
    policies = parse_upstream_process_rs(process_res[1]) if process_res else {}

    if compat_res:
        try:
            compat_json = json.loads(compat_res[1])
            if isinstance(compat_json, dict):
                base.mkdir(parents=True, exist_ok=True)
                (base / "sherex-compat.json").write_text(compat_res[1], encoding="utf-8")
        except Exception:
            pass

    if policies.get("optiscalerFsr4NoAmdxc64"):
        _ensure_optiscaler_fsr4_guard(root)

    _emit_progress(
        args.progress,
        f"[launcher] Gravando {SYNC_MANIFEST_NAME}… (65%)"
        if args.lang == "pt"
        else f"[launcher] Writing {SYNC_MANIFEST_NAME}… (65%)",
    )

    sync_payload = {
        "schema": 1,
        "repo": REPO,
        "branch": branch,
        "version": ver,
        "commit": commit_sha,
        "syncedAt": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "presets": presets,
        "controls": controls,
        "policies": policies,
    }
    root.mkdir(parents=True, exist_ok=True)
    sync_path = root / SYNC_MANIFEST_NAME
    tmp_fd, tmp_name = tempfile.mkstemp(prefix=".sherex-sync-", dir=str(root))
    os.close(tmp_fd)
    tmp_path = Path(tmp_name)
    try:
        tmp_path.write_text(json.dumps(sync_payload, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
        os.replace(tmp_path, sync_path)
    except Exception:
        tmp_path.unlink(missing_ok=True)
        raise

    recompiled_plan = False
    new_planner_ver = planner_ver
    plan_src = find_local_plan_source(root, args.port_dir)
    if plan_src and shutil.which("cargo"):
        recomp = recompile_sherex_plan(plan_src, root, base, args.progress, args.lang)
        recompiled_plan = bool(recomp.get("recompiled"))
        if recomp.get("newPlannerVersion"):
            new_planner_ver = str(recomp["newPlannerVersion"])

    _emit_progress(
        args.progress,
        "[launcher] Sincronização concluída… (100%)"
        if args.lang == "pt"
        else "[launcher] Sync complete… (100%)",
    )

    if args.notify:
        if args.lang == "en":
            send_notification("Sherex Linux Launcher updated", f"Synced with {branch} ({commit_sha[:8]}).")
        else:
            send_notification("Launcher Linux atualizado", f"Sincronizado com {branch} ({commit_sha[:8]}).")

    note = (
        "Presets, controles, regras de compatibilidade e políticas de execução atualizados."
        if not recompiled_plan
        else "Sincronização concluída e sherex-plan recompilado."
    )
    out = {
        "updated": True,
        "version": ver,
        "branch": branch,
        "commit": commit_sha,
        "presetsCount": len(presets),
        "presetTiers": list(presets.keys()),
        "controlsCount": len(controls),
        "optiscalerFsr4NoAmdxc64": bool(policies.get("optiscalerFsr4NoAmdxc64")),
        "recompiledPlan": recompiled_plan,
        "plannerVersion": new_planner_ver,
        "syncFile": str(sync_path),
        "note": note,
    }
    print(json.dumps(out, indent=2, ensure_ascii=False))
    return 0


# ---------------------------------------------------------------------------
# GE-Proton recomendado / última versão (GloriousEggroll/proton-ge-custom)
# ---------------------------------------------------------------------------

GE_PROTON_REPO = "GloriousEggroll/proton-ge-custom"
GE_PROTON_API_LATEST = f"https://api.github.com/repos/{GE_PROTON_REPO}/releases/latest"
GE_PROTON_MIN_VERSION = (11, 16)
GE_PROTON_MIN_LABEL = "11-16"
# Tarball real ~600 MiB; extraído passa de 1,5 GiB. Limites folgados, mas
# ainda protegem contra asset trocado/corrompido gigante.
GE_PROTON_MAX_ARCHIVE_BYTES = 2 * 1024 * 1024 * 1024
GE_PROTON_MAX_EXTRACTED_BYTES = 6 * 1024 * 1024 * 1024
GE_PROTON_MAX_MEMBER_BYTES = 2 * 1024 * 1024 * 1024

_GE_PROTON_TAG_RE = re.compile(r"^GE-Proton(\d+)-(\d+)(?:-(\d+))?$", re.IGNORECASE)
_GE_PROTON_NAME_RE = re.compile(r"^GE-Proton(\d+)-(\d+)(?:-(\d+))?", re.IGNORECASE)


def ge_proton_version_key(tag_or_name: str) -> tuple[int, int, int] | None:
    """Extrai (major, minor, patch) de `GE-Proton11-19`/`GE-Proton11-19-x86_64`."""
    m = _GE_PROTON_NAME_RE.match((tag_or_name or "").strip())
    if not m:
        return None
    return (int(m.group(1)), int(m.group(2)), int(m.group(3) or 0))


def ge_proton_meets_minimum(tag_or_name: str) -> bool:
    key = ge_proton_version_key(tag_or_name)
    return key is not None and key[:2] >= GE_PROTON_MIN_VERSION


def normalize_machine_arch(machine: str | None = None) -> str:
    """Normaliza a arquitetura para o sufixo usado nos assets do GE-Proton."""
    raw = (machine if machine is not None else platform.machine() or "").strip().lower()
    if raw in ("x86_64", "amd64", "x64"):
        return "x86_64"
    if raw in ("aarch64", "arm64"):
        return "aarch64"
    return raw or "x86_64"


def select_ge_proton_assets(
    release: dict[str, Any], arch: str | None = None
) -> tuple[dict[str, Any], dict[str, Any]]:
    """Escolhe (tarball, sha512sum) da release para a arquitetura da máquina.

    Prefere `GE-Proton<ver>-<arch>.tar.gz`; aceita o formato antigo sem
    sufixo de arquitetura (`GE-Proton<ver>.tar.gz`). Nunca escolhe asset de
    outra arquitetura. O `.sha512sum` correspondente é obrigatório.
    """
    want_arch = normalize_machine_arch(arch)
    assets = [a for a in (release.get("assets") or []) if isinstance(a, dict)]
    tarballs: list[dict[str, Any]] = []
    for asset in assets:
        name = str(asset.get("name") or "")
        low = name.lower()
        if not low.endswith(".tar.gz") or "ge-proton" not in low:
            continue
        tarballs.append(asset)
    if not tarballs:
        raise RuntimeError("A release do GE-Proton não traz nenhum tarball .tar.gz.")

    def arch_of(name: str) -> str:
        low = name.lower()
        if low.endswith("-x86_64.tar.gz"):
            return "x86_64"
        if low.endswith("-aarch64.tar.gz") or low.endswith("-arm64.tar.gz"):
            return "aarch64"
        return ""

    chosen: dict[str, Any] | None = None
    for asset in tarballs:
        if arch_of(str(asset.get("name") or "")) == want_arch:
            chosen = asset
            break
    if chosen is None:
        for asset in tarballs:
            if arch_of(str(asset.get("name") or "")) == "":
                chosen = asset
                break
    if chosen is None:
        available = ", ".join(sorted(str(a.get("name") or "") for a in tarballs))
        raise RuntimeError(
            f"A última release do GE-Proton não tem pacote para a arquitetura "
            f"{want_arch} (disponíveis: {available}). Nada foi instalado."
        )

    tar_name = str(chosen.get("name") or "")
    sha_name = tar_name[: -len(".tar.gz")] + ".sha512sum"
    sha_asset: dict[str, Any] | None = None
    for asset in assets:
        if str(asset.get("name") or "").lower() == sha_name.lower():
            sha_asset = asset
            break
    if sha_asset is None:
        raise RuntimeError(
            f"A release do GE-Proton não traz {sha_name}; sem verificação "
            "SHA-512 eu não instalo. Nada foi alterado."
        )
    return chosen, sha_asset


def parse_sha512sum_text(text: str, asset_name: str) -> str | None:
    """Extrai o SHA-512 esperado de um arquivo `.sha512sum`."""
    target_low = asset_name.lower()
    fallback: str | None = None
    for line in text.splitlines():
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        m = re.match(r"^([0-9a-fA-F]{128})\s+\*?(.+)$", line)
        if not m:
            continue
        digest, fname = m.group(1).lower(), m.group(2).strip()
        if Path(fname).name.lower() == target_low:
            return digest
        if fallback is None:
            fallback = digest
    # Arquivo .sha512sum de asset único: aceita a única linha mesmo se o nome
    # interno divergir em caixa/caminho, mas só quando há exatamente um hash.
    hashes = re.findall(r"\b[0-9a-fA-F]{128}\b", text)
    if len(hashes) == 1 and fallback is not None:
        return fallback
    return None


def ge_proton_search_dirs(install_dir: Path) -> list[Path]:
    """Pastas varridas em busca de um GE-Proton já instalado (mesmas da GUI/wrapper)."""
    home = Path.home()
    dirs = [
        install_dir,
        home / ".local/share/Steam/compatibilitytools.d",
        home / ".steam/root/compatibilitytools.d",
        home / ".steam/steam/compatibilitytools.d",
        home / ".config/heroic/tools/proton",
        Path("/usr/share/steam/compatibilitytools.d"),
    ]
    seen: set[str] = set()
    out: list[Path] = []
    for d in dirs:
        key = str(d)
        if key not in seen:
            seen.add(key)
            out.append(d)
    return out


def find_installed_ge_proton(name: str, install_dir: Path) -> Path | None:
    """Retorna a pasta de `GE-Proton<ver>` já instalada e válida, ou None."""
    for parent in ge_proton_search_dirs(install_dir):
        cand = parent / name
        proton_bin = cand / "proton"
        if proton_bin.is_file() and os.access(proton_bin, os.X_OK):
            return cand
    return None


_GE_PROTON_DIR_RE = re.compile(
    r"^GE-Proton(\d+)-(\d+)(?:-(\d+))?(?:-(?:x86_64|aarch64|arm64))?$",
    re.IGNORECASE,
)


def remove_older_ge_proton_versions(
    install_dir: Path, keep_name: str
) -> tuple[list[str], list[str]]:
    """Apaga GE-Proton antigos/duplicados de `install_dir`, mantendo `keep_name`.

    Só mexe em pastas diretas de `install_dir` com nome `GE-Proton<versão>`
    (sufixo de arquitetura opcional) que pareçam uma instalação de verdade
    (têm `proton` ou `compatibilitytool.vdf`) e sejam mais antigas que a
    versão mantida — ou duplicata da mesma versão com outro nome. Versões
    mais novas, symlinks, `LegacyRuntime` e qualquer outra ferramenta ficam
    intactos. Retorna (removidas, erros); erro ao apagar uma não impede as
    outras nem invalida a instalação nova.
    """
    keep_key = ge_proton_version_key(keep_name)
    if keep_key is None or not install_dir.is_dir():
        return [], []
    removed: list[str] = []
    errors: list[str] = []
    for cand in sorted(install_dir.iterdir(), key=lambda p: p.name.lower()):
        if cand.name == keep_name or cand.is_symlink() or not cand.is_dir():
            continue
        m = _GE_PROTON_DIR_RE.match(cand.name)
        if not m:
            continue
        key = (int(m.group(1)), int(m.group(2)), int(m.group(3) or 0))
        if key > keep_key:
            continue
        if not (
            (cand / "proton").is_file()
            or (cand / "compatibilitytool.vdf").is_file()
        ):
            continue
        try:
            shutil.rmtree(cand)
            removed.append(cand.name)
        except OSError as exc:
            errors.append(f"{cand.name}: {exc}")
    return removed, errors


def default_ge_proton_install_dir() -> Path:
    return Path.home() / ".local/share/Steam/compatibilitytools.d"


def _friendly_http_error(exc: Exception, what: str) -> RuntimeError:
    if isinstance(exc, urllib.error.HTTPError):
        if exc.code in (403, 429):
            return RuntimeError(
                f"GitHub limitou as consultas agora (HTTP {exc.code}) ao {what}. "
                "Tente de novo daqui a pouco; o Proton já instalado continua valendo."
            )
        return RuntimeError(f"GitHub respondeu HTTP {exc.code} ao {what}. Nada foi instalado.")
    if isinstance(exc, (urllib.error.URLError, TimeoutError, OSError)):
        return RuntimeError(
            f"Sem conexão para {what} ({exc}). Verifique a internet e tente de novo; "
            "o Proton já instalado continua valendo."
        )
    return RuntimeError(f"Falha ao {what}: {exc}")


def fetch_latest_ge_proton_release(timeout: int) -> dict[str, Any]:
    """Busca a última release estável oficial do GE-Proton (só metadados)."""
    url = os.environ.get("SHEREX_GE_PROTON_LATEST_URL", "").strip() or GE_PROTON_API_LATEST
    try:
        data = _http_get_json(url, timeout=max(timeout, 10))
    except Exception as exc:
        raise _friendly_http_error(exc, "consultar a última versão do GE-Proton") from exc
    if not isinstance(data, dict):
        raise RuntimeError("Resposta inesperada da API do GitHub para o GE-Proton.")
    if data.get("draft") or data.get("prerelease"):
        raise RuntimeError(
            "A release mais recente do GE-Proton está marcada como rascunho/pré-release; "
            "não instalo como recomendada."
        )
    tag = str(data.get("tag_name") or "").strip()
    if not _GE_PROTON_TAG_RE.match(tag):
        raise RuntimeError(f"Tag inesperada na última release do GE-Proton: {tag!r}.")
    return data


def _download_ge_proton_tarball(
    *,
    url: str,
    asset_name: str,
    asset_size: int,
    expected_sha512: str,
    dest: Path,
    timeout: int,
    progress: bool,
    lang: str,
    label: str,
) -> None:
    validate_url(url)
    req = urllib.request.Request(url, headers={"User-Agent": USER_AGENT})
    opener = _build_opener()
    hasher = hashlib.sha512()
    downloaded = 0
    last_emit = 0.0
    _emit_progress(
        progress,
        f"[downloading] Baixando {label}… (0%)"
        if lang == "pt"
        else f"[downloading] Downloading {label}… (0%)",
    )
    try:
        with opener.open(req, timeout=max(timeout, 60)) as resp, dest.open("wb") as out_fh:
            hdr_len = resp.headers.get("Content-Length")
            total = int(hdr_len) if hdr_len and hdr_len.isdigit() else int(asset_size or 0)
            if total > GE_PROTON_MAX_ARCHIVE_BYTES:
                raise RuntimeError(
                    f"Pacote do GE-Proton excede o limite de "
                    f"{GE_PROTON_MAX_ARCHIVE_BYTES // (1024 ** 2)} MiB; nada foi instalado."
                )
            while True:
                chunk = resp.read(DOWNLOAD_CHUNK_BYTES)
                if not chunk:
                    break
                downloaded += len(chunk)
                if downloaded > GE_PROTON_MAX_ARCHIVE_BYTES:
                    raise RuntimeError("Download do GE-Proton excedeu o limite de tamanho; abortado.")
                hasher.update(chunk)
                out_fh.write(chunk)
                now = time.monotonic()
                if progress and (now - last_emit >= 0.35 or (total > 0 and downloaded >= total)):
                    last_emit = now
                    if total > 0:
                        pct = min(100, int(downloaded * 100 / total))
                        msg = (
                            f"[downloading] Baixando {label}… "
                            f"({pct}% · {downloaded / (1024 * 1024):.1f}/{total / (1024 * 1024):.1f} MiB)"
                        )
                    else:
                        msg = f"[downloading] Baixando {label}… ({downloaded / (1024 * 1024):.1f} MiB)"
                    _emit_progress(True, msg)
    except RuntimeError:
        raise
    except Exception as exc:
        raise _friendly_http_error(exc, f"baixar {label}") from exc
    actual = hasher.hexdigest().lower()
    if actual != expected_sha512.lower():
        raise RuntimeError(
            f"SHA-512 inválido para {asset_name}. Esperado {expected_sha512}, obtido {actual}. "
            "Download descartado; nada foi instalado."
        )


def _safe_extract_ge_proton_tarball(archive: Path, extract_root: Path) -> Path:
    """Extrai o tarball com validação anti path-traversal/links escapando.

    Retorna a pasta raiz extraída (a que contém o executável `proton`).
    """
    extract_root.mkdir(parents=True, exist_ok=True)
    root_resolved = extract_root.resolve()
    total_extracted = 0
    with tarfile.open(archive, "r:gz") as tf:
        members = tf.getmembers()
        if not members:
            raise RuntimeError("Tarball do GE-Proton vazio; nada foi instalado.")
        for member in members:
            name = member.name.replace("\\", "/")
            if not name or name in (".", "./"):
                continue
            if name.startswith("/") or re.match(r"^[a-zA-Z]:", name):
                raise RuntimeError(f"Caminho absoluto no tarball do GE-Proton: {member.name!r}. Abortado.")
            parts = [p for p in name.split("/") if p not in ("", ".")]
            if any(p == ".." for p in parts):
                raise RuntimeError(f"Caminho escapando no tarball do GE-Proton: {member.name!r}. Abortado.")
            if member.isdev() or member.isfifo():
                raise RuntimeError(f"Arquivo especial não permitido no tarball: {member.name!r}. Abortado.")
            if member.issym() or member.islnk():
                link = (member.linkname or "").replace("\\", "/")
                if link.startswith("/") or re.match(r"^[a-zA-Z]:", link):
                    raise RuntimeError(f"Link absoluto no tarball do GE-Proton: {member.name!r}. Abortado.")
                base = Path(*parts[:-1]) if len(parts) > 1 else Path(".")
                target = (extract_root / base / link).resolve()
                if target != root_resolved and root_resolved not in target.parents:
                    raise RuntimeError(f"Link escapando no tarball do GE-Proton: {member.name!r}. Abortado.")
            if member.isfile():
                if member.size > GE_PROTON_MAX_MEMBER_BYTES:
                    raise RuntimeError(f"Arquivo grande demais no tarball: {member.name!r}. Abortado.")
                total_extracted += member.size
                if total_extracted > GE_PROTON_MAX_EXTRACTED_BYTES:
                    raise RuntimeError("Tarball do GE-Proton extraído excederia o limite; abortado.")
        # Segunda passagem: extração manual (sem tarfile.extractall).
        for member in members:
            name = member.name.replace("\\", "/")
            parts = [p for p in name.split("/") if p not in ("", ".")]
            if not parts:
                continue
            dest = extract_root.joinpath(*parts)
            if member.isdir():
                dest.mkdir(parents=True, exist_ok=True)
                continue
            dest.parent.mkdir(parents=True, exist_ok=True)
            if member.issym():
                if dest.exists() or dest.is_symlink():
                    dest.unlink()
                dest.symlink_to(member.linkname)
                continue
            if member.islnk():
                link_parts = [p for p in member.linkname.replace("\\", "/").split("/") if p not in ("", ".")]
                src = extract_root.joinpath(*link_parts)
                if dest.exists() or dest.is_symlink():
                    dest.unlink()
                if src.is_file():
                    os.link(src, dest)
                continue
            if member.isfile():
                src_fh = tf.extractfile(member)
                if src_fh is None:
                    raise RuntimeError(f"Não consegui ler {member.name!r} do tarball; abortado.")
                with src_fh, dest.open("wb") as out_fh:
                    shutil.copyfileobj(src_fh, out_fh, length=DOWNLOAD_CHUNK_BYTES)
                mode = member.mode & 0o777
                if mode:
                    dest.chmod(mode)
    # Raiz extraída: pasta única com `proton`, ou a própria raiz.
    if (extract_root / "proton").is_file():
        return extract_root
    candidates = [p for p in sorted(extract_root.iterdir()) if p.is_dir() and (p / "proton").is_file()]
    if len(candidates) == 1:
        return candidates[0]
    raise RuntimeError(
        "Tarball do GE-Proton não contém uma pasta única com o executável `proton`; nada foi instalado."
    )


def cmd_install_proton(args: argparse.Namespace) -> int:
    """Instala (ou só verifica, com --check) o GE-Proton recomendado/último."""
    lang = str(getattr(args, "lang", "pt") or "pt")
    timeout = int(getattr(args, "timeout", 15) or 15)
    progress = bool(getattr(args, "progress", False))
    check_only = bool(getattr(args, "check", False))
    arch = normalize_machine_arch(getattr(args, "arch", None))
    install_dir = Path(
        getattr(args, "install_dir", None) or default_ge_proton_install_dir()
    ).expanduser()

    _emit_progress(
        progress,
        "[checking] Verificando a última versão do GE-Proton… (0%)"
        if lang == "pt"
        else "[checking] Checking the latest GE-Proton… (0%)",
    )
    release = fetch_latest_ge_proton_release(timeout)
    tag = str(release.get("tag_name") or "").strip()
    name = tag  # ex.: GE-Proton11-19 (nome da pasta instalada)
    version_key = ge_proton_version_key(tag)
    version_label = f"{version_key[0]}-{version_key[1]}" if version_key else tag
    meets_minimum = ge_proton_meets_minimum(tag)
    tar_asset, sha_asset = select_ge_proton_assets(release, arch)
    asset_name = str(tar_asset.get("name") or "")
    asset_size = int(tar_asset.get("size") or 0)
    existing = find_installed_ge_proton(name, install_dir)
    dest = install_dir / name

    out: dict[str, Any] = {
        "ok": True,
        "checkOnly": check_only,
        "name": name,
        "tag": tag,
        "version": version_label,
        "latestVersion": version_label,
        "minimumVersion": GE_PROTON_MIN_LABEL,
        "meetsMinimum": meets_minimum,
        "arch": arch,
        "assetName": asset_name,
        "assetSize": asset_size,
        "installDir": str(install_dir),
        "path": str(existing or dest),
        "alreadyInstalled": existing is not None,
        "installed": existing is not None,
        "installedNow": False,
        "reused": existing is not None,
        "published": str(release.get("published_at") or ""),
        "url": str(release.get("html_url") or f"https://github.com/{GE_PROTON_REPO}/releases/tag/{tag}"),
        "removedOldVersions": [],
    }

    def cleanup_old_versions() -> None:
        """Depois do novo garantido, apaga os GE-Proton anteriores da pasta.

        Nunca roda em --check nem antes da instalação nova estar válida:
        se algo falhar no caminho, o Proton anterior continua lá.
        """
        removed, errors = remove_older_ge_proton_versions(install_dir, name)
        out["removedOldVersions"] = removed
        if errors:
            out["removalErrors"] = errors
        if removed:
            _emit_progress(
                progress,
                f"[cleanup] Versões anteriores removidas: {', '.join(removed)} (100%)"
                if lang == "pt"
                else f"[cleanup] Previous versions removed: {', '.join(removed)} (100%)",
            )
        if errors:
            _emit_progress(
                progress,
                f"[cleanup] Não consegui remover: {'; '.join(errors)} (100%)"
                if lang == "pt"
                else f"[cleanup] Could not remove: {'; '.join(errors)} (100%)",
            )

    if not meets_minimum:
        msg = (
            f"A última versão disponível do GE-Proton é a {version_label}, abaixo do mínimo "
            f"recomendado ({GE_PROTON_MIN_LABEL}+, vkd3d-proton 3.2). Não instalo como recomendada."
        )
        if check_only:
            out["ok"] = False
            out["error"] = msg
            print(json.dumps(out, indent=2, ensure_ascii=False))
            return 0
        raise RuntimeError(msg)

    if check_only or existing is not None:
        if existing is not None and not check_only:
            # Última já instalada: ainda assim limpa as anteriores que
            # ficaram acumuladas na pasta de destino.
            cleanup_old_versions()
        if existing is not None:
            _emit_progress(
                progress,
                f"[done] {name} já está instalado em {existing} (100%)"
                if lang == "pt"
                else f"[done] {name} already installed at {existing} (100%)",
            )
        print(json.dumps(out, indent=2, ensure_ascii=False))
        return 0

    # Espaço em disco: tarball + extraído (~2,5x o tarball) com folga.
    install_dir.mkdir(parents=True, exist_ok=True)
    needed = int(asset_size * 3.5) if asset_size else 2 * 1024 * 1024 * 1024
    free = shutil.disk_usage(install_dir).free
    if free < needed:
        raise RuntimeError(
            f"Espaço insuficiente para instalar o {name}: preciso de ~{needed / (1024 ** 3):.1f} GiB "
            f"livres em {install_dir} e há {free / (1024 ** 3):.1f} GiB. Nada foi instalado."
        )

    # Checksum oficial primeiro: sem ele, nem baixa.
    sha_url = str(sha_asset.get("browser_download_url") or "")
    if not sha_url:
        raise RuntimeError("Asset .sha512sum sem URL de download; nada foi instalado.")
    try:
        sha_text = _http_get_text(sha_url, timeout=max(timeout, 15))
    except Exception as exc:
        raise _friendly_http_error(exc, "buscar o checksum SHA-512 do GE-Proton") from exc
    expected_sha512 = parse_sha512sum_text(sha_text, asset_name)
    if not expected_sha512:
        raise RuntimeError(
            f"O arquivo {sha_asset.get('name')} não contém o SHA-512 de {asset_name}; nada foi instalado."
        )

    asset_url = str(tar_asset.get("browser_download_url") or "")
    if not asset_url:
        raise RuntimeError("Tarball do GE-Proton sem URL de download; nada foi instalado.")

    tmp_root = Path(tempfile.mkdtemp(prefix=".sherex-proton-", dir=str(install_dir)))
    try:
        archive = tmp_root / asset_name
        _download_ge_proton_tarball(
            url=asset_url,
            asset_name=asset_name,
            asset_size=asset_size,
            expected_sha512=expected_sha512,
            dest=archive,
            timeout=timeout,
            progress=progress,
            lang=lang,
            label=name,
        )
        _emit_progress(
            progress,
            f"[extracting] Extraindo {name}… (100%)"
            if lang == "pt"
            else f"[extracting] Extracting {name}… (100%)",
        )
        extracted = _safe_extract_ge_proton_tarball(archive, tmp_root / "extracted")
        proton_bin = extracted / "proton"
        if not proton_bin.is_file():
            raise RuntimeError(f"{name} extraído sem o executável `proton`; nada foi instalado.")
        proton_bin.chmod(proton_bin.stat().st_mode | 0o111)

        if dest.exists():
            # Corrida/outra instalação válida apareceu: reaproveita.
            winner = find_installed_ge_proton(name, install_dir)
            if winner is not None:
                out.update(
                    {"path": str(winner), "alreadyInstalled": True, "installed": True, "reused": True}
                )
                cleanup_old_versions()
                print(json.dumps(out, indent=2, ensure_ascii=False))
                return 0
            # Pasta incompleta com o mesmo nome: preserva renomeando, sem apagar.
            backup = install_dir / f"{name}.incompleto-{time.strftime('%Y%m%d%H%M%S')}"
            dest.rename(backup)
            out["replacedIncomplete"] = str(backup)
        os.rename(extracted, dest)
    finally:
        shutil.rmtree(tmp_root, ignore_errors=True)

    if not (dest / "proton").is_file():
        raise RuntimeError(f"Instalação do {name} não confirmou o executável `proton` em {dest}.")
    out.update(
        {
            "path": str(dest),
            "alreadyInstalled": False,
            "installed": True,
            "installedNow": True,
            "reused": False,
        }
    )
    cleanup_old_versions()
    _emit_progress(
        progress,
        f"[done] {name} instalado em {dest} (100%)"
        if lang == "pt"
        else f"[done] {name} installed at {dest} (100%)",
    )
    if bool(getattr(args, "notify", False)):
        send_notification("Sherex AMD", f"{name} instalado e selecionado.")
    print(json.dumps(out, indent=2, ensure_ascii=False))
    return 0



def default_root_dir() -> str:
    script_dir = Path(__file__).resolve().parent
    if (script_dir / "vodka.exe").is_file():
        return str(script_dir)
    if script_dir.name == "linux":
        return str(script_dir.parent.resolve())
    return str(script_dir)


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description="Sherex AMD Linux updater helper")
    sub = parser.add_subparsers(dest="command", required=True)

    def add_common(p: argparse.ArgumentParser) -> None:
        p.add_argument("--plan-bin", default=None)
        p.add_argument("--config", default=None)
        p.add_argument("--root", default=default_root_dir())
        p.add_argument("--base", default=str(Path.home() / ".local/share/sherex-amd"))
        p.add_argument("--lang", default="pt")
        p.add_argument("--timeout", type=int, default=15)
        p.add_argument("--current-version", default=None)
        p.add_argument("--edition", default=None)

    p_list = sub.add_parser("list-releases")
    add_common(p_list)

    p_chk = sub.add_parser("check-update")
    add_common(p_chk)
    p_chk.add_argument("--channel", default=None)
    p_chk.add_argument("--test", action="store_true")
    p_chk.add_argument("--notify", action="store_true")

    p_upd = sub.add_parser("update")
    add_common(p_upd)
    p_upd.add_argument("--cache-dir", default=None)
    p_upd.add_argument("--game-dir", default=None)
    p_upd.add_argument("--channel", default=None)
    p_upd.add_argument("--test", action="store_true")
    p_upd.add_argument("--tag", default=None)
    p_upd.add_argument("--force", action="store_true")
    p_upd.add_argument("--allow-downgrade", action="store_true")
    p_upd.add_argument("--allow-edition-switch", action="store_true")
    p_upd.add_argument("--clean-cache", action="store_true")
    p_upd.add_argument("--progress", action="store_true")
    p_upd.add_argument("--notify", action="store_true")

    p_lchk = sub.add_parser("check-launcher-update")
    add_common(p_lchk)
    p_lchk.add_argument("--branch", default=None)
    p_lchk.add_argument("--port-dir", default=None)

    p_lupd = sub.add_parser("update-launcher")
    add_common(p_lupd)
    p_lupd.add_argument("--branch", default=None)
    p_lupd.add_argument("--port-dir", default=None)
    p_lupd.add_argument("--progress", action="store_true")
    p_lupd.add_argument("--notify", action="store_true")

    p_proton = sub.add_parser(
        "install-proton",
        help="instala o GE-Proton recomendado (ultima release estavel oficial)",
    )
    add_common(p_proton)
    p_proton.add_argument("--check", action="store_true", help="so verifica a ultima versao, sem baixar")
    p_proton.add_argument("--progress", action="store_true")
    p_proton.add_argument("--notify", action="store_true")
    p_proton.add_argument("--install-dir", default=None,
                          help="pasta compatibilitytools.d de destino")
    p_proton.add_argument("--arch", default=None, help="arquitetura do asset (padrao: a da maquina)")

    return parser


def main(argv: list[str] | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)
    try:
        if args.command == "list-releases":
            return cmd_list_releases(args)
        if args.command == "check-update":
            return cmd_check_update(args)
        if args.command == "update":
            return cmd_update(args)
        if args.command == "check-launcher-update":
            return cmd_check_launcher_update(args)
        if args.command == "update-launcher":
            return cmd_update_launcher(args)
        if args.command == "install-proton":
            return cmd_install_proton(args)
        parser.error(f"Subcomando desconhecido: {args.command}")
        return 2
    except Exception as exc:
        print(f"sherex-updater-linux: {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
