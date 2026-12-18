#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""
Sherex AMD 2.5.28 — Launcher grafico leve para Linux (PyQt6).

Dirigido inteiramente pelos subcomandos JSON do `sherex-plan` (bootstrap,
presets, settings, config, bindings, clean-cache, check-update, update,
list-releases, add-heroic) e pelo wrapper independente `sherex-linux.sh`.
Nao depende do Heroic Games Launcher para jogar.
"""

from __future__ import annotations

import argparse
import glob
import hashlib
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
import unicodedata
from pathlib import Path
from typing import Any

from PyQt6.QtCore import QEvent, QObject, QPointF, Qt, QThread, QTimer, pyqtSignal
from PyQt6.QtGui import QAction, QFont, QTextCursor, QWheelEvent
from PyQt6.QtWidgets import (
    QAbstractSpinBox,
    QApplication,
    QCheckBox,
    QComboBox,
    QDoubleSpinBox,
    QFileDialog,
    QFormLayout,
    QFrame,
    QGridLayout,
    QGroupBox,
    QHBoxLayout,
    QHeaderView,
    QLabel,
    QLineEdit,
    QMainWindow,
    QMenu,
    QMessageBox,
    QPlainTextEdit,
    QProgressBar,
    QPushButton,
    QScrollArea,
    QSizePolicy,
    QSlider,
    QSpinBox,
    QTableWidget,
    QTableWidgetItem,
    QTabWidget,
    QVBoxLayout,
    QWidget,
)

COMPILER_SHA = "3e56c1a0867aa04cbca948b3664fcac5d51275865cd044a45a3fd6ce636ee914"
DEFAULT_LAUNCHER_PORT_VERSION = "2.5.28"

PRESET_LABELS = {
    "maximo": "Máximo",
    "ultra": "Ultra",
    "alto": "Alto",
    "medio": "Médio",
    "baixo": "Baixo",
    "minimo": "Mínimo",
    "cidade": "Cidade · Texturas próximas",
    "cidade30": "Cidade · Meta 30 FPS",
}


def _preset_text_norm(s: str) -> str:
    decomposed = unicodedata.normalize("NFD", str(s).casefold())
    return "".join(c for c in decomposed if unicodedata.category(c) != "Mn")


# Aceita tier ("medio") ou nome exibido com/sem acento ("Médio", "Medio") do
# marcador sherex-plan/data/sherex-preset-applied.txt.
PRESET_MATCH_BY_NORM: dict[str, str] = {}
for _tier, _label in PRESET_LABELS.items():
    PRESET_MATCH_BY_NORM.setdefault(_preset_text_norm(_tier), _tier)
    PRESET_MATCH_BY_NORM.setdefault(_preset_text_norm(_label), _tier)


PRESET_HINTS = {
    "maximo": "Placas de topo: RX 6800 XT a 6950 XT, RX 7900, RX 9070 (imagem mais nítida)",
    "ultra": "Placas de 16 GB (RX 6800, RX 7800 XT)",
    "alto": "Placas de 10 a 12 GB, RX 7600 XT, RX 9060 XT",
    "medio": "Placas de 8 GB (testado na RX 6600)",
    "baixo": "Placas antigas ou de 6 GB",
    "minimo": "Placas de 4 GB (RX 6500 XT): textura simples, sem engasgar",
    "cidade": (
        "Radeon City (RX 7600 8 GB): cidade em 75%, textura um nível abaixo "
        "com a de perto inteira, sem geração de quadros"
    ),
    "cidade30": "Radeon City: o mesmo com FSR equilibrado, para 30 fps de verdade",
}

# Sherex AMD: changing any of these switches the graphics profile to "Personalizado"
# (same rule as the Windows launcher's saveTitleSetting / setLaunchOptionValue).
RT_KEYS = frozenset({
    "rt_directional_shadows",
    "rt_local_shadows",
    "rt_lod_light_shadows",
    "rt_dynamic_shadows",
    "bvh_quality",
})
SETTING_PROFILE_KEYS = RT_KEYS | frozenset({
    "upscaler",
    "upscaler_mode",
    "scaling_mode",
    "frame_generation",
    "frame_generator",
})
LAUNCH_PROFILE_KEYS = frozenset({"resolution", "ultrawide", "useMfgUnlocker", "xemfgNvidia"})

PROFILE_STANDARD_NOTE = (
    "Aplicado ao iniciar o jogo. A geração de quadros depende da placa e dos runtimes."
)
PROFILE_CUSTOM_NOTE = (
    "O preset grava as opções dele no F10; tudo que você mudar depois no launcher ou no F10 "
    "fica salvo e nunca mais é sobrescrito."
)

BUILTIN_EXTRA_PRESETS: dict[str, dict[str, str]] = {
    "cidade": {
        "upscaler": "fsr",
        "upscaler_mode": "quality",
        "texture_detail": "1 level down",
        "directional_shadow_quality": "medium",
        "mirror_quality": "low",
        "particle_quality": "low",
        "reflection_quality": "low",
        "volumetrics_quality": "medium",
        "water_quality": "medium",
        "alpha_transmission": "medium",
        "decal_quality": "medium",
        "deepsurface_quality": "medium",
        "grass_lod": "0.5",
        "depth_of_field": "off",
        "reflex": "off",
        "draw_scale": "80%",
        "crowd_density": "75%",
        "traffic_density": "75%",
        "frame_generation": "off",
    },
    "cidade30": {
        "upscaler": "fsr",
        "upscaler_mode": "balanced",
        "texture_detail": "1 level down",
        "directional_shadow_quality": "medium",
        "mirror_quality": "low",
        "particle_quality": "low",
        "reflection_quality": "low",
        "volumetrics_quality": "medium",
        "water_quality": "medium",
        "alpha_transmission": "medium",
        "decal_quality": "medium",
        "deepsurface_quality": "medium",
        "grass_lod": "0.5",
        "depth_of_field": "off",
        "reflex": "off",
        "draw_scale": "80%",
        "crowd_density": "75%",
        "traffic_density": "75%",
        "frame_generation": "off",
    },
}

LUZES_SHEREX_DEFAULT_DESC = (
    "Experimental. Liga a iluminação própria do Sherex no lugar do ray tracing: o motor não monta as estruturas de raios "
    "(libera de 600 a 960 MB da placa) e a luz dos interiores, a névoa, os reflexos e a luz rebatida passam a ser feitos "
    "pelo Sherex, com uma memória de luz de 150 MB. No jogo, F10, aba Luzes (depois de Controls): 37 ajustes ao vivo de "
    "cada parte da luz, gravados no settings.ini. F9 mostra a memória de luz. Enquanto estiver ligada, as opções de ray "
    "tracing do F10 ficam no mínimo; ao desligar, o ray tracing e as suas configurações de antes voltam."
)

UPSCALING_SETTING_KEYS = (
    "upscaler",
    "upscaler_mode",
    "upscaler_sharpening",
    "frame_generation",
    "frame_generator",
)

SETTING_VALUE_LABELS = {
    "off": "Desligado",
    "fsr": "FSR",
    "xess": "XeSS",
    "dlss": "DLSS",
    "native": "Nativo",
    "ultra quality": "Ultra Qualidade",
    "quality": "Qualidade",
    "balanced": "Equilibrado",
    "performance": "Desempenho",
    "ultra performance": "Ultra Desempenho",
    "2x": "2×",
    "3x": "3×",
    "4x": "4×",
}

I18N_PT_EN: dict[str, str] = {'<b>Configuração recomendada (padrão oficial AMD):</b> FSR Qualidade + Intel XeSS Frame Generation 2× (envia <code>LARP_XESS_FG=2</code> ao jogo e ao Heroic; usa o runtime em <code>xess/</code>).': '<b>Recommended configuration (official AMD default):</b> FSR Quality + Intel XeSS Frame Generation 2× (sends <code>LARP_XESS_FG=2</code> to the game and to Heroic; uses the runtime in <code>xess/</code>).', '<b>Runtime Intel XeSS 3.0.2 necessário:</b> XeSS ou XeMFG está selecionado, mas as DLLs (libxess.dll, libxess_fg.dll, libxell.dll) não estão instaladas em xess/.': '<b>Intel XeSS 3.0.2 runtime required:</b> XeSS or XeMFG is selected, but the DLLs (libxess.dll, libxess_fg.dll, libxell.dll) are not installed in xess/.', '<b>XeSS acima de 2× (XeMFG via OptiScaler, experimental):</b> o OptiScaler v10 carrega o MFG-Unlocker para desbloquear XeSS FG de 2× a 6× na AMD (só testado no Windows; requer runtime Intel XeSS 3.0.2).': '<b>XeSS above 2× (XeMFG via OptiScaler, experimental):</b> OptiScaler v10 loads MFG-Unlocker to unlock XeSS FG from 2× to 6× on AMD (only tested on Windows; requires the Intel XeSS 3.0.2 runtime).', 'Abrir arquivo de log': 'Open log file', 'Abrir pasta de logs': 'Open logs folder', 'Abrir pasta de saves': 'Open saves folder', 'Aguardando início...': 'Waiting to start...', 'Alterações em launcher-config.json e bindings.ini são salvas automaticamente.': 'Changes to launcher-config.json and bindings.ini are saved automatically.', 'Alto': 'High', 'Ambiente e Manutenção': 'Environment and Maintenance', 'Aplica o layout Classic PC do launcher Windows: LT = Mouse2, A = Space/Enter, LS = Shift, B = Ctrl/Backspace, X = B, Y = F, DpadRight = E/Right, InvertY = 0 e ativa LARP_MNK=1.': 'Applies the Classic PC layout from the Windows launcher: LT = Mouse2, A = Space/Enter, LS = Shift, B = Ctrl/Backspace, X = B, Y = F, DpadRight = E/Right, InvertY = 0 and enables LARP_MNK=1.', 'Aplicar Classic PC (padrão Windows)': 'Apply Classic PC (Windows default)', 'Aplicar XeSS 2× (padrão)': 'Apply XeSS 2× (default)', 'Armazenamento do jogo:': 'Game storage:', 'Armazenamento: HD (DirectStorage anti-gargalo)': 'Storage: HDD (DirectStorage anti-bottleneck)', 'Armazenamento: SSD (padrão)': 'Storage: SSD (default)', 'Atalho detectado no Heroic (execução direta via sherex-linux.sh — igual ao botão Jogar).': 'Shortcut detected in Heroic (direct launch via sherex-linux.sh — same as the Play button).', 'Ativar XeMFG': 'Enable XeMFG', 'Atualizar Diagnóstico': 'Refresh Diagnostics', 'Atualizar Launcher Linux': 'Update Linux Launcher', 'Atualizar agora': 'Update now', 'Atualizar automaticamente ao iniciar': 'Update automatically on startup', 'Atualizar jogo no Heroic': 'Update game in Heroic', 'Atualização': 'Update', 'Atualização concluída': 'Update complete', 'Atualização de shaders obrigatória': 'Mandatory shader update', 'Atualizações (repositório oficial lyrio4148-code/Sherex-AMD)': 'Updates (official lyrio4148-code/Sherex-AMD repository)', 'Auto-centralizar veículo:': 'Vehicle auto-centering:', 'Automático (prioriza GE-Proton mais novo)': 'Automatic (prefers the newest GE-Proton)', 'Avançado': 'Advanced', 'Aviso: com Economia de VRAM (vramSaver) ligada, waterFix não tem efeito (mantém economia de VRAM em 8 GB).': 'Warning: with VRAM Saving (vramSaver) on, waterFix has no effect (keeps VRAM saving at 8 GB).', 'Aviso: estas opções vêm desligadas no Linux por padrão e só foram exercitadas no Windows. Opções exclusivas de driver Windows (Anti-Lag 2 e Tela cheia exclusiva RSR) ficam ocultas e travadas em false.': 'Warning: these options are off by default on Linux and have only been tested on Windows. Windows-driver-only options (Anti-Lag 2 and RSR exclusive fullscreen) are hidden and locked to false.', 'Ação': 'Action', 'Ações nativas (NativeActions)': 'Native actions (NativeActions)', 'Baixa a última versão estável oficial do GE-Proton (GloriousEggroll/proton-ge-custom, mín. 11-16+), verifica o SHA-512, instala em ~/.local/share/Steam/compatibilitytools.d e já deixa selecionada acima. Depois de instalar, as versões anteriores do GE-Proton são removidas da pasta.': 'Downloads the latest official stable version of GE-Proton (GloriousEggroll/proton-ge-custom, min. 11-16+), verifies the SHA-512, installs it to ~/.local/share/Steam/compatibilitytools.d and leaves it selected above. After installing, previous GE-Proton versions are removed from the folder.', 'Baixo': 'Low', 'Cache limpo': 'Cache cleared', 'Caminho inválido': 'Invalid path', 'Caminhos (launcher-config.json)': 'Paths (launcher-config.json)', 'Caminhos salvos': 'Paths saved', 'Canal:': 'Channel:', 'Cancelar': 'Cancel', 'Carregando metadados via sherex-plan...': 'Loading metadata via sherex-plan...', 'Carregando versões do repositório oficial...': 'Loading versions from the official repository...', 'Carregando...': 'Loading...', 'Cidade · Meta 30 FPS': 'City · 30 FPS Target', 'Cidade · Texturas próximas': 'City · Nearby Textures', "Clique em 'Listar versões' e escolha uma versão primeiro.": "Click 'List versions' and choose a version first.", 'Configuração rápida salva': 'Quick configuration saved', 'Configuração salva': 'Configuration saved', 'Consultando repositório oficial do launcher...': 'Checking the official launcher repository...', 'Controle (Xbox / PS)': 'Controller (Xbox / PS)', 'Controles e DualSense (launcher-config.json)': 'Controls and DualSense (launcher-config.json)', 'Copiar': 'Copy', 'Criar atalho no menu (.desktop)': 'Create menu shortcut (.desktop)', 'Criar jogo no Heroic Games Launcher': 'Create game in Heroic Games Launcher', 'Desempenho': 'Performance', 'Desenha em resolução menor e amplia a imagem.': 'Renders at a lower resolution and upscales the image.', 'Desligado': 'Off', 'Detectar': 'Detect', 'Diagnóstico do ambiente Linux': 'Linux environment diagnostics', 'Direção no teclado (KeyboardDriving)': 'Keyboard driving (KeyboardDriving)', 'Em execução': 'Running', 'Equilibrado': 'Balanced', 'Erro ao aplicar XeSS 2×': 'Error applying XeSS 2×', 'Erro ao aplicar perfil Classic PC': 'Error applying Classic PC profile', 'Erro ao aplicar preset': 'Error applying preset', 'Erro ao instalar runtime': 'Error installing runtime', 'Erro ao limpar cache': 'Error clearing cache', 'Erro ao restaurar bindings.ini': 'Error restoring bindings.ini', 'Erro ao salvar Upscaling': 'Error saving Upscaling', 'Erro ao salvar XeMFG': 'Error saving XeMFG', 'Erro ao salvar ajuste gráfico': 'Error saving graphics adjustment', 'Erro ao salvar armazenamento': 'Error saving storage', 'Erro ao salvar bindings.ini': 'Error saving bindings.ini', 'Erro ao salvar gráfico': 'Error saving graphic', 'Erro ao salvar gráficos': 'Error saving graphics', 'Erro ao salvar local do jogo': 'Error saving game location', 'Erro ao salvar opção rápida': 'Error saving quick option', 'Erro ao salvar perfil': 'Error saving profile', 'Erro de inicialização': 'Startup error', 'Erro nos caminhos': 'Error in paths', 'Escolher pasta...': 'Choose folder...', 'Estável (stable)': 'Stable (stable)', 'Executar --setup (Prefixo + d3dcompiler_47.dll)': 'Run --setup (Prefix + d3dcompiler_47.dll)', 'Execução direta (independente do Heroic)': 'Direct launch (independent of Heroic)', 'Execução e Controles': 'Launch and Controls', 'Execução no Linux': 'Launch on Linux', 'Experimental no Linux': 'Experimental on Linux', 'Fechar': 'Close', 'Filtrar linhas exibidas...': 'Filter displayed lines...', 'Filtro:': 'Filter:', 'GE-Proton (mín. 11-16+):': 'GE-Proton (min. 11-16+):', 'GE-Proton recomendado': 'Recommended GE-Proton', 'GE-Proton: seguindo com o atual': 'GE-Proton: continuing with the current one', 'Gerador:': 'Generator:', 'Gráficos': 'Graphics', 'Gráficos rápidos (salva imediatamente)': 'Quick graphics (saves immediately)', 'Gráficos salvos': 'Graphics saved', 'HD (disco mecânico — anti-gargalo)': 'HDD (mechanical drive — anti-bottleneck)', 'Hardware detectado no Linux': 'Hardware detected on Linux', 'Idioma do menu F10 / notificações:': 'F10 menu / notifications language:', 'Iniciando Proton e analisando arquivos de shader (~1–2 min na 1ª vez)...': 'Starting Proton and analyzing shader files (~1–2 min the first time)...', 'Insere quadros gerados entre os quadros renderizados.': 'Inserts generated frames between rendered frames.', 'Instalar GE-Proton recomendado': 'Install recommended GE-Proton', 'Instalar XeSS 3.0.2': 'Install XeSS 3.0.2', 'Instalar selecionada': 'Install selected', 'Inverter eixo Y (InvertY)': 'Invert Y axis (InvertY)', 'Jogabilidade:': 'Gameplay:', 'Jogar': 'Play', 'Jogar (prepare os shaders)': 'Play (prepare the shaders)', 'Já existe uma execução em andamento.': 'A run is already in progress.', 'Launcher Linux atualizado': 'Linux launcher updated', 'Ligada, verifica e instala automaticamente a última versão estável do GE-Proton ao abrir o launcher e antes de Jogar/Preparar shaders (também pelo wrapper/Heroic). Se estiver offline, segue com o Proton já instalado.': 'When on, automatically checks for and installs the latest stable version of GE-Proton when opening the launcher and before Play/Prepare Shaders (also via the wrapper/Heroic). If offline, it continues with the Proton already installed.', 'Limite de FPS:': 'FPS limit:', 'Limpar': 'Clear', 'Limpar cache de shaders': 'Clear shader cache', 'Limpar cache de shaders (preserva saves)': 'Clear shader cache (keeps saves)', 'Listar versões': 'List versions', 'Local do jogo inválido': 'Invalid game location', 'Local do jogo salvo': 'Game location saved', 'Local do jogo:': 'Game location:', 'Manutenção e Atalhos': 'Maintenance & Shortcuts', 'Mapeamento de teclas (bindings.ini)': 'Key mapping (bindings.ini)', 'Mira 1:1 nativa (NativeAim)': 'Native 1:1 aiming (NativeAim)', 'Modo de Corrida (SprintMode):': 'Sprint Mode (SprintMode):', 'Modo:': 'Mode:', 'Mouse e teclado': 'Mouse and keyboard', 'Mouse nos menus (MenuMouse)': 'Mouse in menus (MenuMouse)', 'Máximo': 'Maximum', 'Médio': 'Medium', 'Mínimo': 'Minimum', 'Nativo': 'Native', 'Nenhum atalho no Heroic criado ainda.': 'No Heroic shortcut created yet.', 'Nenhum pacote listado.': 'No packages listed.', 'Nenhum resquício do TrueKeys encontrado na pasta do jogo.': 'No trace of TrueKeys found in the game folder.', 'Notificações desktop (notify-send)': 'Desktop notifications (notify-send)', 'Núcleos lógicos:': 'Logical cores:', 'O botão Jogar executa sherex-linux.sh → sherex-plan → umu-run/GE-Proton diretamente, sem abrir nem depender do Heroic.': 'The Play button runs sherex-linux.sh → sherex-plan → umu-run/GE-Proton directly, without opening or depending on Heroic.', 'Obrigatório preparar os shaders após atualizar a versão.': 'You must prepare the shaders after updating the version.', 'Opções principais': 'Main options', 'Pacotes oficiais baixados com verificação SHA-256 para a pasta raiz do port.': "Official packages downloaded with SHA-256 verification to the port's root folder.", 'Padrão (monitor/jogo)': 'Standard (monitor/game)', 'Padrão Sherex\n1920 × 1080 · RT baixo\nFSR Qualidade · XeSS FG 2×': 'Sherex Standard\n1920 × 1080 · Low RT\nFSR Quality · XeSS FG 2×', 'Parar': 'Stop', 'Pasta do jogo não definida.': 'Game folder not set.', 'Pasta...': 'Folder...', 'Perfil Classic PC aplicado': 'Classic PC profile applied', 'Perfil de console:': 'Console profile:', 'Perfil gráfico': 'Graphics profile', 'Perfil padrão do Sherex: 1920x1080, sem ultrawide/MFG, FSR Qualidade + XeSS FG 2×. Luzes Sherex continua livre como escolha sua nos dois perfis.': 'Sherex standard profile: 1920x1080, no ultrawide/MFG, FSR Quality + XeSS FG 2×. Sherex Lights remains your free choice in both profiles.', 'Personalizado\nUse seus ajustes salvos ou escolha um nível de qualidade.': 'Custom\nUse your saved settings or choose a quality level.', 'Placas antigas ou de 6 GB': 'Older or 6 GB GPUs', 'Placas de 10 a 12 GB, RX 7600 XT, RX 9060 XT': '10 to 12 GB GPUs, RX 7600 XT, RX 9060 XT', 'Placas de 16 GB (RX 6800, RX 7800 XT)': '16 GB GPUs (RX 6800, RX 7800 XT)', 'Placas de 4 GB (RX 6500 XT): textura simples, sem engasgar': '4 GB GPUs (RX 6500 XT): simple textures, no stuttering', 'Placas de 8 GB (testado na RX 6600)': '8 GB GPUs (tested on the RX 6600)', 'Placas de topo: RX 6800 XT a 6950 XT, RX 7900, RX 9070 (imagem mais nítida)': 'High-end GPUs: RX 6800 XT to 6950 XT, RX 7900, RX 9070 (sharper image)', 'Preferências Linux salvas': 'Linux preferences saved', 'Preparar Shaders': 'Prepare Shaders', 'Preparar Shaders agora': 'Prepare Shaders now', 'Preparação de Shaders': 'Shader Preparation', 'Preparação de shaders concluída com sucesso.': 'Shader preparation completed successfully.', 'Presets gráficos (settings.ini)': 'Graphics presets (settings.ini)', 'Progresso: — · Cache: — · Pipelines: — · Tempo: 00:00': 'Progress: — · Cache: — · Pipelines: — · Time: 00:00', 'Pronto': 'Ready', 'Proton e Tela cheia (Linux)': 'Proton and Fullscreen (Linux)', 'Qual Xbox o jogo simula. Series S exige menos da GPU.': 'Which Xbox the game simulates. Series S is less demanding on the GPU.', 'Qualidade': 'Quality', 'Radeon City (RX 7600 8 GB): cidade em 75%, textura um nível abaixo com a de perto inteira, sem geração de quadros': 'Radeon City (RX 7600 8 GB): city at 75%, textures one level lower with nearby textures at full quality, no frame generation', 'Radeon City: o mesmo com FSR equilibrado, para 30 fps de verdade': 'Radeon City: the same with Balanced FSR, for a true 30 fps', 'Recarregar': 'Reload', 'Recomendado para este PC: ...': 'Recommended for this PC: ...', 'Remover TrueKeys': 'Remove TrueKeys', 'Remover TrueKeys da pasta do jogo': 'Remove TrueKeys from the game folder', 'Remover atalho do menu (.desktop)': 'Remove menu shortcut (.desktop)', 'Resolução:': 'Resolution:', 'Restaura o loader original do jogo se o TrueKeys tiver ficado na pasta compartilhada (preserva truekeys.ini).': "Restores the game's original loader if TrueKeys was left in the shared folder (keeps truekeys.ini).", 'Restaurar Padrão Sherex/VODKA': 'Restore Sherex Standard/VODKA', 'Reverificar': 'Re-check', 'Roda de armas (WheelWeaponSwitch)': 'Weapon wheel (WheelWeaponSwitch)', 'Runtime instalado': 'Runtime installed', 'Runtimes verificados': 'Runtimes verified', 'Runtimes verificados (FSR, XeSS, MFG-Unlocker, D3D12)': 'Verified runtimes (FSR, XeSS, MFG-Unlocker, D3D12)', 'SSD (padrão — leitura paralela)': 'SSD (standard — parallel reads)', 'Selecione a pasta que contém game_scarlett_master.exe': 'Select the folder containing game_scarlett_master.exe', 'Sempre instalar a última versão disponível': 'Always install the latest available version', 'Sensibilidade (Sensitivity):': 'Sensitivity (Sensitivity):', 'Sensibilidade de mira (AimSensitivity):': 'Aim sensitivity (AimSensitivity):', 'Sincroniza presets, descrições, regras de compatibilidade e políticas do repositório oficial lyrio4148-code/Sherex-AMD (e recompila sherex-plan se o código-fonte local estiver disponível).': 'Syncs presets, descriptions, compatibility rules, and policies from the official lyrio4148-code/Sherex-AMD repository (and rebuilds sherex-plan if the local source code is available).', 'Sincronizar alterações de execução no Heroic automaticamente': 'Automatically sync run changes in Heroic', 'Sistema:': 'System:', 'Tamanho da janela do jogo.': 'Game window size.', 'Taxa de quadros máxima do jogo.': 'Maximum game frame rate.', 'Teclas (separadas por vírgula)': 'Keys (comma-separated)', 'Tela cheia automática via sherex-fullscreen.py (EWMH, lançamento direto e Heroic)': 'Automatic fullscreen via sherex-fullscreen.py (EWMH, direct launch and Heroic)', 'Teste / Pré-release (test)': 'Test / Pre-release (test)', 'Ultra Desempenho': 'Ultra Performance', 'Ultra Qualidade': 'Ultra Quality', 'Uma nova versão do Sherex foi instalada. É obrigatório preparar os shaders antes de jogar.\n\nA preparação de shaders será iniciada agora.': 'A new version of Sherex has been installed. You must prepare the shaders before playing.\n\nShader preparation will start now.', 'Upscaling e Frame Generation': 'Upscaling and Frame Generation', 'Usa seus ajustes salvos e libera resolução, upscaler, frame generation e presets.': 'Uses your saved settings and unlocks resolution, upscaler, frame generation, and presets.', 'Valor inválido / incompleto': 'Invalid / incomplete value', 'Ver Console': 'View Console', 'Verificando GE-Proton…': 'Checking GE-Proton…', 'Verificando atualização...': 'Checking for updates...', 'Verificar': 'Check', 'Versão instalada: ...': 'Installed version: ...', 'Versões': 'Versions', 'Wrapper ausente': 'Wrapper missing', 'XeMFG atualizado': 'XeMFG updated', 'bindings.ini restaurado': 'bindings.ini restored', 'bindings.ini salvo': 'bindings.ini saved', 'settings.ini: ... (salva automaticamente)': 'settings.ini: ... (saves automatically)', '▸ Experimental no Linux (recursos novos testados no Windows)': '▸ Experimental on Linux (new features tested on Windows)', 'Automático': 'Auto', 'Automático (do PC)': 'Automatic (PC)', 'Idioma': 'Language', 'Idioma do launcher': 'Launcher language', 'Resolução (launch):': 'Resolution (launch):', 'Pular introdução (-skipToIIS)': 'Skip intro (-skipToIIS)', 'Stream Budget (MB, vazio = auto):': 'Stream Budget (MB, blank = auto):', 'Card Budget (MB, vazio = auto):': 'Card Budget (MB, blank = auto):', 'Segurar VRAM (vramHold):': 'Hold VRAM (vramHold):', 'Cenas': 'Scenes', 'Jogo': 'Game', 'Limite vramHoldMb (MB >= 1024, vazio = auto):': 'vramHoldMb limit (MB >= 1024, blank = auto):', 'Governador de Detalhe:': 'Detail Governor:', 'Ligado': 'On', 'Preencher a tela:': 'Fill screen:', 'Esticar (sem bordas)': 'Stretch (borderless)', 'Cortar': 'Crop', 'Bordas pretas': 'Black bars', 'RT Hold Frames (vazio = padrão):': 'RT Hold Frames (blank = default):', 'Mip Bias (vazio = padrão):': 'Mip Bias (blank = default):', 'Tipo de armazenamento (DirectStorage):': 'Storage type (DirectStorage):', 'DirectStorage Cache (GB, vazio = auto):': 'DirectStorage Cache (GB, blank = auto):', 'Economia de VRAM (vramSaver)': 'VRAM Saver (vramSaver)', 'Correção de água/vidro (waterFix)': 'Water/glass fix (waterFix)', 'Correção de clima (weatherFix)': 'Weather fix (weatherFix)', 'Allow Tearing (VRR / Baixa latência)': 'Allow Tearing (VRR / Low latency)', 'Defer Lists (tradução em threads)': 'Defer Lists (threaded translation)', 'Async Compute (não recomendado em AMD)': 'Async Compute (not recommended on AMD)', 'Overlay de desempenho (F9)': 'Performance overlay (F9)', 'Teclado e Mouse no jogador (LARP_MNK)': 'Keyboard and mouse for the player (LARP_MNK)', 'Ícones dos botões:': 'Button icons:', 'Teclado': 'Keyboard', 'Controle PlayStation (DualShock/DualSense):': 'PlayStation controller (DualShock/DualSense):', 'Direto (HID)': 'Direct (HID)', 'Gatilhos adaptativos DualSense': 'DualSense adaptive triggers', 'Força dos gatilhos:': 'Trigger strength:', 'Forte (PS5)': 'Strong (PS5)', 'Fraco': 'Weak', 'Barra de luz DualSense:': 'DualSense light bar:', 'Dinâmica (jogo)': 'Dynamic (game)', 'Desligada': 'Off', 'Azul': 'Blue', 'Vermelho': 'Red', 'Âmbar': 'Amber', 'Branco': 'White', 'Hápticos DualSense (USB)': 'DualSense haptics (USB)', 'TrueKeys (teclado/mouse nativo)': 'TrueKeys (native keyboard/mouse)', 'Lafy Music (rádio customizada)': 'Lafy Music (custom radio)', 'Kerosene (mod menu)': 'Kerosene (mod menu)', 'XeMFG Multiplicador (2-6):': 'XeMFG multiplier (2-6):', 'XeSS FG 2x-6x em NVIDIA': 'XeSS FG 2x-6x on NVIDIA', 'Pasta do jogo (gameDir):': 'Game folder (gameDir):', 'Executável VODKA (larpExe):': 'VODKA executable (larpExe):', 'Dados / Saves (dataDir):': 'Data / Saves (dataDir):', 'Cache de shaders (cacheDir):': 'Shader cache (cacheDir):', 'Arquivo bindings.ini (opcional):': 'bindings.ini file (optional):', 'Pasta shaderReplace (opcional):': 'shaderReplace folder (optional):', 'Padrão': 'Default', 'Personalizado': 'Custom', 'Perfil: Padrão Sherex': 'Profile: Sherex Standard', 'Perfil: Personalizado': 'Profile: Custom', 'Aplicado ao iniciar o jogo. A geração de quadros depende da placa e dos runtimes.': 'Applied when the game starts. Frame generation depends on the GPU and runtimes.', 'O preset grava as opções dele no F10; tudo que você mudar depois no launcher ou no F10 fica salvo e nunca mais é sobrescrito.': 'The preset writes its options to the F10; anything you change later in the launcher or the F10 stays saved and is never overwritten again.', 'Selecionado:': 'Selected:', 'Última disponível:': 'Latest available:', 'verificando…': 'checking…', 'não verificada (offline?)': 'not checked (offline?)', 'nenhum Proton selecionado': 'no Proton selected', '[Recomendado]': '[Recommended]', 'Raiz:': 'Root:', 'Instalado:': 'Installed:', 'sincronizado com': 'synced with', 'port local': 'local port', 'Nova versão:': 'New version:', 'Nova versão oficial disponível:': 'New official version available:', 'Recomendado para esta GPU:': 'Recommended for this GPU:', 'Recomendado para este PC:': 'Recommended for this PC:', 'Preset ativo:': 'Active preset:', 'Executável encontrado:': 'Executable found:', 'Aviso: game_scarlett_master.exe não encontrado em': 'Warning: game_scarlett_master.exe not found in', 'settings.ini:': 'settings.ini:', '(salva automaticamente)': '(saves automatically)', 'bindings.ini:': 'bindings.ini:', 'Etapa 1/3 — Escaneando arquivos do jogo': 'Step 1/3 — Scanning game files', 'Etapa 2/3 — Traduzindo shaders': 'Step 2/3 — Translating shaders', 'Etapa 3/3 — Compilando pipelines do jogo': 'Step 3/3 — Compiling game pipelines', 'Escaneando': 'Scanning', 'Traduzindo': 'Translating', 'Finalizado (código': 'Finished (code', 'Preparação interrompida ou falhou (código': 'Preparation stopped or failed (code', 'Instalando runtime': 'Installing runtime', 'instalado': 'installed', 'selecionado': 'selected', 'aplicado': 'applied', 'Ative Frame Generation para escolher o gerador (Intel XeSS 2× recomendado na AMD).': 'Enable Frame Generation to pick the generator (Intel XeSS 2× recommended on AMD).', 'O XeSS gera 2× em NVIDIA/AMD (3×/4× nas Intel Arc); no Linux usa xess/libxess_fg.dll (LARP_XESS_FG=2).': 'XeSS generates 2× on NVIDIA/AMD (3×/4× on Intel Arc); on Linux it uses xess/libxess_fg.dll (LARP_XESS_FG=2).', 'FSR da AMD: 2× em qualquer placa; 3×/4× com quadros do Sherex (experimental).': 'AMD FSR: 2× on any GPU; 3×/4× with Sherex-generated frames (experimental).', 'Desative Economia de VRAM (vramSaver) para usar waterFix.': 'Turn off VRAM Saver (vramSaver) to use waterFix.', 'Disco da pasta atual detectado: HD mecânico': 'Current folder disk detected: mechanical HDD', 'Disco da pasta atual detectado: SSD': 'Current folder disk detected: SSD', 'workers paralelos + cache automático em RAM.': 'parallel workers + automatic RAM cache.', 'encontrado(s)': 'found', 'AUSENTE': 'MISSING', 'HASH INVÁLIDO': 'INVALID HASH', 'não detectado (exigido pelo motor)': 'not detected (required by the engine)', 'FALTANDO (use --setup)': 'MISSING (use --setup)', 'sim': 'yes', 'não': 'no', 'automático': 'automatic', 'vazio = automático': 'blank = automatic', 'vazio = padrão': 'blank = default', 'em RAM': 'in RAM'}



I18N_PT_EN.update({
    "Instalar": "Install",
    "Versões anteriores removidas:": "Previous versions removed:",
    "Padrão (": "Default (",
    "Padrão (do jogo/monitor)": "Default (game/monitor)",
    "Não detectada": "Not detected",
    "Máximo ★": "Maximum ★",
    "Ultra ★": "Ultra ★",
    "Alto ★": "High ★",
    "Médio ★": "Medium ★",
    "Baixo ★": "Low ★",
    "Mínimo ★": "Minimum ★",
    "Cidade · Texturas próximas ★": "City · Nearby textures ★",
    "Cidade · Meta 30 FPS ★": "City · 30 FPS target ★",
    LUZES_SHEREX_DEFAULT_DESC: (
        "Experimental. Turns on Sherex's own lighting instead of ray tracing: the engine "
        "does not build the ray structures (frees 600 to 960 MB of VRAM) and interior "
        "light, fog, reflections and bounced light are done by Sherex, with a 150 MB "
        "light memory. In game, F10, Lights tab (after Controls): 37 live adjustments "
        "for each part of the light, saved in settings.ini. F9 shows the light memory. "
        "While it is on, the F10 ray tracing options stay at minimum; turning it off "
        "brings ray tracing and your previous settings back."
    ),
})

# ---------------------------------------------------------------------------
# Idioma (igual ao launcher Windows): Português/English, com "Automático
# (do PC)" seguindo o locale (pt-* -> português, resto -> inglês). A escolha
# fica em linux-prefs.json ("lang": auto|pt|en) e vale para a UI inteira do
# launcher e para o menu F10/notificações (SHEREX_LANG/--lang resolvidos).
# Como no Windows (i18n.ts), os textos são traduzidos por tabela pt<->en;
# aqui a troca é imediata, sem recarregar a janela.
# ---------------------------------------------------------------------------

def system_lang() -> str:
    for var in ("LANGUAGE", "LC_ALL", "LC_MESSAGES", "LANG"):
        val = os.environ.get(var, "").strip().lower()
        if val:
            return "pt" if val.startswith("pt") else "en"
    return "en"


def resolve_lang(pref: str) -> str:
    pref = str(pref or "auto").strip().lower()
    if pref in ("pt", "en"):
        return pref
    return system_lang()


_I18N_EN_PT: dict[str, str] = {}
for _pt, _en in I18N_PT_EN.items():
    _I18N_EN_PT.setdefault(_en, _pt)

# Frases dinâmicas (com valores no meio): prefixos/trechos conhecidos.
_I18N_FRAGMENTS: list[tuple[str, str]] = sorted(
    ((k, v) for k, v in I18N_PT_EN.items() if len(k) >= 7),
    key=lambda kv: -len(kv[0]),
)


def translate_text(text: str, lang: str) -> str:
    """Traduz `text` para `lang` (pt|en) pela tabela; sem tradução, devolve igual."""
    if not text or not text.strip():
        return text
    table = I18N_PT_EN if lang == "en" else _I18N_EN_PT
    if text in table:
        return table[text]
    if "\n" in text:
        parts = [translate_text(part, lang) for part in text.split("\n")]
        joined = "\n".join(parts)
        if joined != text:
            return joined
    out = text
    for src, dst in _I18N_FRAGMENTS:
        a, b = (src, dst) if lang == "en" else (dst, src)
        # Fronteira de palavra: sem isso, o fragmento EN "Detect" casa dentro
        # do PT "Detectar" e cada retradução acrescenta um "ar".
        out = re.sub(r"(?<!\w)" + re.escape(a) + r"(?!\w)", lambda _m: b, out)
    return out


EMBER_QSS = """
QMainWindow, QWidget {
    background-color: #141110;
    color: #f0e8e3;
    font-size: 10pt;
}
QTabWidget::pane {
    border: 1px solid #352a26;
    background-color: #191514;
    border-radius: 6px;
}
QTabBar::tab {
    background-color: #211b19;
    color: #b7a8a0;
    padding: 8px 16px;
    margin-right: 4px;
    border-top-left-radius: 6px;
    border-top-right-radius: 6px;
    border: 1px solid #352a26;
    border-bottom: none;
}
QTabBar::tab:selected {
    background-color: #2c221e;
    color: #ffffff;
    border-color: #e05d25;
    font-weight: bold;
}
QGroupBox {
    border: 1px solid #352a26;
    border-radius: 6px;
    margin-top: 10px;
    padding: 12px 10px 10px 10px;
    font-weight: bold;
    color: #f3c4a7;
}
QGroupBox::title {
    subcontrol-origin: margin;
    left: 10px;
    padding: 0 6px;
}
QPushButton {
    background-color: #2a221f;
    border: 1px solid #473832;
    border-radius: 5px;
    padding: 7px 14px;
    color: #f0e8e3;
}
QPushButton:hover {
    background-color: #362b27;
    border-color: #e05d25;
}
QPushButton:disabled {
    background-color: #1d1816;
    color: #776a63;
    border-color: #2c2420;
}
QPushButton#PlayButton {
    background-color: #e05d25;
    border-color: #f0723b;
    color: #ffffff;
    font-size: 12pt;
    font-weight: bold;
    padding: 12px 24px;
}
QPushButton#PlayButton:hover {
    background-color: #f06c33;
}
QPushButton#StopButton {
    background-color: #b93829;
    border-color: #d64736;
    color: #ffffff;
    font-size: 12pt;
    font-weight: bold;
    padding: 12px 24px;
}
QPushButton#AccentButton {
    background-color: #8f3915;
    border-color: #e05d25;
    color: #ffffff;
    font-weight: bold;
}
QPushButton#PresetButton:checked {
    background-color: #8f3915;
    border-color: #e05d25;
    color: #ffffff;
    font-weight: bold;
}
QPushButton#ProfileButton {
    padding: 10px 12px;
    min-height: 78px;
    text-align: center;
}
QPushButton#ProfileButton:hover {
    background-color: #362b27;
    border-color: #e05d25;
}
QPushButton#ProfileButton:checked {
    background-color: #3f2217;
    border-color: #e05d25;
}
QLineEdit, QComboBox, QSpinBox, QDoubleSpinBox, QPlainTextEdit, QTableWidget {
    background-color: #100d0c;
    border: 1px solid #3c2f2a;
    border-radius: 4px;
    padding: 4px 8px;
    color: #f0e8e3;
}
QComboBox QAbstractItemView {
    background-color: #1c1715;
    selection-background-color: #e05d25;
}
QHeaderView::section {
    background-color: #241d1a;
    color: #f3c4a7;
    padding: 5px;
    border: 1px solid #352a26;
}
QFrame#BannerFrame {
    background-color: #2a1a12;
    border: 1px solid #e05d25;
    border-radius: 6px;
    padding: 8px;
}
QFrame#WarningFrame {
    background-color: #291c14;
    border: 1px solid #c9862c;
    border-radius: 6px;
    padding: 8px;
}
QProgressBar {
    background-color: #100d0c;
    border: 1px solid #3c2f2a;
    border-radius: 5px;
    text-align: center;
    color: #ffffff;
    font-weight: bold;
}
QProgressBar::chunk {
    background-color: #e05d25;
    border-radius: 4px;
}
"""


CLASSIC_PC_BINDINGS: dict[str, Any] = {
    "sensitivity": 0.135,
    "nativeAim": True,
    "aimSensitivity": 0.0015,
    "invertY": False,
    "menuMouse": True,
    "prompts": "auto",
    "keyboardDriving": True,
    "vehicleAutoCenter": "auto",
    "nativeActions": True,
    "wheelWeaponSwitch": True,
    "sprintMode": "tap",
    "keys": {
        "A": ["Space", "Enter"],
        "AircraftYawLeft": ["Q"],
        "AircraftYawRight": ["E"],
        "B": ["Ctrl", "Backspace"],
        "Dive": ["Ctrl"],
        "DpadDown": ["Down"],
        "DpadLeft": ["Left"],
        "DpadRight": ["E", "Right"],
        "DpadUp": ["Up"],
        "Focus": ["CapsLock", "Mouse4"],
        "Handbrake": ["Space"],
        "Headlights": ["H"],
        "LB": ["Tab"],
        "LS": ["Shift"],
        "LT": ["Mouse2"],
        "LookDown": ["K"],
        "LookLeft": ["J"],
        "LookRight": ["L"],
        "LookUp": ["I"],
        "Menu": ["Esc"],
        "MoveDown": ["S"],
        "MoveLeft": ["A"],
        "MoveRight": ["D"],
        "MoveUp": ["W"],
        "QuickThrow": ["G"],
        "RB": ["Q", "Mouse5"],
        "RS": ["C", "Mouse3"],
        "RT": ["Mouse1"],
        "RightStickMouse": ["Alt"],
        "Sprint": [],
        "SwitchShoulder": ["X"],
        "VehicleAim": ["Mouse2"],
        "View": ["V"],
        "X": ["B"],
        "Y": ["F"],
    },
}


def format_bytes(n: int) -> str:
    if n <= 0:
        return "0 B"
    units = ["B", "KiB", "MiB", "GiB", "TiB"]
    val = float(n)
    for unit in units:
        if val < 1024.0 or unit == units[-1]:
            return f"{val:.1f} {unit}" if unit != "B" else f"{int(val)} B"
        val /= 1024.0
    return f"{n} B"


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as fh:
        while True:
            chunk = fh.read(65536)
            if not chunk:
                break
            h.update(chunk)
    return h.hexdigest()


def resolve_root_dir(script_dir: Path) -> Path:
    """Raiz do pacote (onde fica vodka.exe), aceitando layout flat ou <pacote>/linux/."""
    env_root = os.environ.get("SHEREX_ROOT", "").strip()
    if env_root:
        return Path(env_root).expanduser().resolve()
    if (script_dir / "vodka.exe").is_file():
        return script_dir.resolve()
    if script_dir.name == "linux":
        return script_dir.parent.resolve()
    return script_dir.resolve()


def _build_plan_from_source(candidates: list[Path], base: Path) -> Path | None:
    cargo = shutil.which("cargo")
    if not cargo:
        return None
    for src in candidates:
        manifest = src / "Cargo.toml"
        if not manifest.is_file():
            continue
        print(f"Sherex: compilando sherex-plan de {src} (primeira vez pode demorar)...", file=sys.stderr)
        proc = subprocess.run(
            [cargo, "build", "--release", "--locked", "--manifest-path", str(manifest)],
            text=True,
            capture_output=True,
        )
        if proc.returncode != 0:
            print(proc.stderr.strip(), file=sys.stderr)
            continue
        built = src / "target" / "release" / "sherex-plan"
        if not built.is_file():
            continue
        dst_dir = base / "bin"
        dst_dir.mkdir(parents=True, exist_ok=True)
        dst = dst_dir / "sherex-plan"
        tmp = dst.with_name(".sherex-plan.tmp")
        shutil.copy2(built, tmp)
        tmp.chmod(0o755)
        os.replace(tmp, dst)
        return dst
    return None


def discover_paths() -> dict[str, Path]:
    script_dir = Path(__file__).resolve().parent
    root = resolve_root_dir(script_dir)
    base = Path(os.environ.get("SHEREX_BASE", str(Path.home() / ".local/share/sherex-amd"))).resolve()
    cfg = Path(os.environ.get("SHEREX_CONFIG", str(base / "launcher-config.json"))).resolve()
    prefs = Path(os.environ.get("SHEREX_LINUX_PREFS", str(base / "linux-prefs.json"))).resolve()

    plan_candidates = [
        os.environ.get("SHEREX_PLAN_BIN", ""),
        str(root / "sherex-plan"),
        str(script_dir / "sherex-plan"),
        str(base / "bin/sherex-plan"),
        str(root / "tools/sherex-plan/target/release/sherex-plan"),
        str(script_dir.parent / "tools/sherex-plan/target/release/sherex-plan"),
        str(Path(os.environ["SHEREX_PORT"]) / "tools/sherex-plan/target/release/sherex-plan")
        if os.environ.get("SHEREX_PORT", "").strip()
        else "",
        shutil.which("sherex-plan") or "",
    ]
    plan_bin = Path("sherex-plan")
    for cand in plan_candidates:
        if cand and Path(cand).is_file() and os.access(cand, os.X_OK):
            plan_bin = Path(cand).resolve()
            break
    else:
        built = _build_plan_from_source(
            [root / "tools/sherex-plan", script_dir.parent / "tools/sherex-plan", script_dir / "tools/sherex-plan"],
            base,
        )
        if built is not None:
            plan_bin = built

    wrapper = root / "sherex-linux.sh"
    if not wrapper.is_file():
        cand_wrapper = script_dir / "sherex-linux.sh"
        if cand_wrapper.is_file():
            wrapper = cand_wrapper

    updater = script_dir / "sherex-updater-linux.py"
    if not updater.is_file():
        updater = root / "sherex-updater-linux.py"

    return {
        "root": root,
        "script_dir": script_dir,
        "base": base,
        "cfg": cfg,
        "prefs": prefs,
        "plan_bin": plan_bin,
        "wrapper": wrapper,
        "updater": updater,
    }


def detect_protons() -> list[tuple[str, str]]:
    """Retorna lista de (label, path) para instalacoes Proton detectadas."""
    dirs = [
        Path.home() / ".local/share/Steam/compatibilitytools.d",
        Path.home() / ".steam/root/compatibilitytools.d",
        Path.home() / ".steam/steam/compatibilitytools.d",
        Path.home() / ".config/heroic/tools/proton",
        Path("/usr/share/steam/compatibilitytools.d"),
        Path.home() / ".local/share/Steam/steamapps/common",
        Path.home() / ".steam/steam/steamapps/common",
    ]
    seen_real: set[Path] = set()
    found: list[tuple[str, str]] = []
    for parent in dirs:
        if not parent.is_dir():
            continue
        for child in sorted(parent.iterdir(), reverse=True):
            proton_bin = child / "proton"
            if proton_bin.is_file() and os.access(proton_bin, os.X_OK):
                real = child.resolve()
                if real in seen_real:
                    continue
                seen_real.add(real)
                name = child.name
                tag = ""
                if name.startswith("GE-Proton"):
                    tag = " [Recomendado]"
                found.append((f"{name}{tag} ({child})", str(child)))
    return found


HEROIC_GAME_TITLE = "Sherex AMD"


def detect_heroic_entry(root: Path, expected_title: str = HEROIC_GAME_TITLE) -> tuple[Path, dict[str, Any]] | None:
    """Procura entrada existente do Sherex na biblioteca sideload do Heroic."""
    candidates: list[Path] = []
    xdg = os.environ.get("XDG_CONFIG_HOME", "").strip()
    if xdg:
        candidates.append(Path(xdg) / "heroic")
    candidates.append(Path.home() / ".config" / "heroic")
    candidates.append(Path.home() / ".var/app/com.heroicgameslauncher.hgl/config/heroic")

    root_str = str(root)
    for heroic_dir in candidates:
        lib_path = heroic_dir / "sideload_apps" / "library.json"
        if not lib_path.is_file():
            continue
        try:
            data = json.loads(lib_path.read_text(encoding="utf-8"))
        except Exception:
            continue
        for game in data.get("games", []):
            if not isinstance(game, dict):
                continue
            app_name = str(game.get("app_name", "")).lower()
            folder = str(game.get("folder_name", ""))
            title = str(game.get("title", "")).lower()
            if app_name == "sherex-amd" or folder == root_str or title in ("sherex amd", expected_title.lower()):
                return lib_path, game
    return None


def finalize_heroic_direct_entry(root: Path, res: dict[str, Any], title: str = HEROIC_GAME_TITLE) -> None:
    """Garante capa/miniatura e configura o atalho do Heroic para execução direta via sherex-linux.sh."""
    heroic_dir_str = str(res.get("heroicConfigDir") or "").strip()
    lib_path_str = str(res.get("libraryPath") or "").strip()
    app_name = str(res.get("appName") or "").strip()
    if not heroic_dir_str or not lib_path_str or not app_name:
        return

    heroic_dir = Path(heroic_dir_str)
    lib_path = Path(lib_path_str)
    icons_dir = heroic_dir / "icons"
    icons_dir.mkdir(parents=True, exist_ok=True)

    cover_src = root / "heroic-cover.jpg"
    square_src = root / "heroic-square.jpg"
    cover_dst = icons_dir / f"{app_name}-cover.jpg"
    square_dst = icons_dir / f"{app_name}.jpg"

    for src, dst in ((cover_src, cover_dst), (square_src, square_dst)):
        if src.is_file():
            try:
                if not dst.exists() or src.resolve() != dst.resolve():
                    shutil.copy2(src, dst)
            except OSError:
                shutil.copy2(src, dst)

    art_cover_uri = cover_dst.resolve().as_uri() if cover_dst.is_file() else ""
    art_square_uri = square_dst.resolve().as_uri() if square_dst.is_file() else art_cover_uri

    if lib_path.is_file():
        lib_data = json.loads(lib_path.read_text(encoding="utf-8"))
        games = lib_data.get("games", [])
        changed = False
        root_str = str(root)
        same_exes = {str(root / "sherex-linux.sh"), str(root / "vodka.exe")}
        deduped_games: list[Any] = []
        dup_apps: list[str] = []
        for game in games:
            if not isinstance(game, dict):
                deduped_games.append(game)
                continue
            g_app = str(game.get("app_name") or "").strip()
            if g_app == app_name:
                target_title = (title or HEROIC_GAME_TITLE).strip() or HEROIC_GAME_TITLE
                if game.get("title") != target_title:
                    game["title"] = target_title
                    changed = True
                if art_cover_uri and game.get("art_cover") != art_cover_uri:
                    game["art_cover"] = art_cover_uri
                    changed = True
                if art_square_uri and game.get("art_square") != art_square_uri:
                    game["art_square"] = art_square_uri
                    changed = True
                deduped_games.append(game)
                continue
            g_folder = str(game.get("folder_name") or "")
            g_exe = str((game.get("install") or {}).get("executable") or "")
            if g_folder == root_str or g_exe in same_exes:
                if g_app:
                    dup_apps.append(g_app)
                changed = True
                continue
            deduped_games.append(game)
        if changed:
            lib_data["games"] = deduped_games
            lib_path.write_text(json.dumps(lib_data, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
        for dup_app in dup_apps:
            for orphan in (
                heroic_dir / "GamesConfig" / f"{dup_app}.json",
                icons_dir / f"{dup_app}-cover.jpg",
                icons_dir / f"{dup_app}.jpg",
            ):
                if orphan.is_file():
                    try:
                        orphan.unlink()
                    except OSError:
                        pass

    gc_dir = heroic_dir / "GamesConfig"
    gc_dir.mkdir(parents=True, exist_ok=True)
    gc_path = gc_dir / f"{app_name}.json"
    if gc_path.is_file():
        try:
            gc_data = json.loads(gc_path.read_text(encoding="utf-8"))
        except Exception:
            gc_data = {}
    else:
        gc_data = {}
    if not isinstance(gc_data, dict):
        gc_data = {}

    gc_data.setdefault("explicit", True)
    gc_data.setdefault("version", "v0")
    entry = gc_data.get(app_name)
    if not isinstance(entry, dict):
        entry = {}
    gc_data[app_name] = entry

    entry["launcherArgs"] = "--no-tail --no-update"
    entry["enviromentOptions"] = []

    wrappers = entry.get("wrapperOptions")
    if isinstance(wrappers, list):
        entry["wrapperOptions"] = [
            w
            for w in wrappers
            if not (isinstance(w, dict) and str(w.get("exe", "")).endswith("sherex-heroic-fullscreen.sh"))
        ]
    else:
        entry["wrapperOptions"] = []

    for wine_key in (
        "winePrefix",
        "wineVersion",
        "wineCrossoverBottle",
        "autoInstallDxvk",
        "autoInstallDxvkNvapi",
        "autoInstallVkd3d",
        "enableEsync",
        "enableFsync",
        "enableMsync",
        "enableWineWayland",
        "enableWoW64",
    ):
        entry.pop(wine_key, None)

    gc_path.write_text(json.dumps(gc_data, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")


def detect_path_storage_kind(path: Path) -> str | None:
    """Detecta via sysfs Linux se o disco do caminho é 'hdd', 'ssd' ou None."""
    try:
        cur = path
        while not cur.exists() and cur != cur.parent:
            cur = cur.parent
        st = os.stat(cur)
        maj, min_ = os.major(st.st_dev), os.minor(st.st_dev)
        sys_blk = Path(f"/sys/dev/block/{maj}:{min_}").resolve()
        for cand in (sys_blk / "queue" / "rotational", sys_blk.parent / "queue" / "rotational"):
            if cand.is_file():
                val = cand.read_text(encoding="utf-8", errors="ignore").strip()
                if val == "1":
                    return "hdd"
                if val == "0":
                    return "ssd"
    except Exception:
        pass
    return None


def load_launcher_sync_meta(root: Path) -> dict[str, Any]:
    """Carrega metadados sincronizados do launcher oficial (`linux-launcher-sync.json`)."""
    p = root / "linux-launcher-sync.json"
    if not p.is_file():
        return {}
    try:
        data = json.loads(p.read_text(encoding="utf-8"))
        return data if isinstance(data, dict) else {}
    except Exception:
        return {}


def cleanup_truekeys_in_game_dir(game_dir: Path) -> str:
    """Remove TrueKeys da pasta do jogo quando desativado (preserva truekeys.ini)."""
    if not game_dir or not game_dir.is_dir():
        return "off"
    loader = game_dir / "amd_fidelityfx_loader_xbox.dll"
    original = game_dir / "amd_fidelityfx_loader_xbox_original.dll"
    library = game_dir / "input_icons_truekeys.gfx"
    if not original.is_file():
        return "off"

    def _same_bytes(a: Path, b: Path) -> bool:
        try:
            return a.stat().st_size == b.stat().st_size and a.read_bytes() == b.read_bytes()
        except OSError:
            return False

    if loader.is_file() and not _same_bytes(loader, original):
        loader.unlink()
    if loader.is_file():
        original.unlink()
    else:
        original.replace(loader)
    if library.is_file():
        library.unlink()
    return "off: loader FidelityFX original restaurado na pasta do jogo (truekeys.ini preservado)"


def ensure_optiscaler_fsr4_guard(root: Path) -> bool:
    """Garante Fsr4DoNotLoadAmdxc64=true em optiscaler/OptiScaler.ini quando existir."""
    ini_path = root / "optiscaler" / "OptiScaler.ini"
    if not ini_path.is_file():
        return False
    try:
        raw = ini_path.read_text(encoding="utf-8", errors="ignore")
        if "fsr4donotloadamdxc64" in raw.lower():
            return False
        nl = "\r\n" if "\r\n" in raw else "\n"
        if "[FSR]" in raw:
            updated = re.sub(r"(\[FSR\]\r?\n)", rf"\1Fsr4DoNotLoadAmdxc64=true{nl}", raw, count=1)
        else:
            suffix = "" if (not raw or raw.endswith("\n")) else nl
            updated = f"{raw}{suffix}{nl}[FSR]{nl}Fsr4DoNotLoadAmdxc64=true{nl}"
        ini_path.write_text(updated, encoding="utf-8")
        return True
    except OSError:
        return False


class WorkerTask(QObject):
    finished = pyqtSignal(int, str, str)
    line = pyqtSignal(str)

    def __init__(self, cmd: list[str], stdin_text: str | None = None, cwd: str | None = None):
        super().__init__()
        self.cmd = cmd
        self.stdin_text = stdin_text
        self.cwd = cwd

    def run(self) -> None:
        try:
            if self.stdin_text is not None:
                proc = subprocess.run(
                    self.cmd,
                    input=self.stdin_text,
                    text=True,
                    capture_output=True,
                    cwd=self.cwd,
                )
                self.finished.emit(proc.returncode, proc.stdout, proc.stderr)
                return

            proc = subprocess.Popen(
                self.cmd,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                text=True,
                cwd=self.cwd,
            )
            assert proc.stdout is not None and proc.stderr is not None
            stdout_chunks: list[str] = []

            def _drain_stdout() -> None:
                assert proc.stdout is not None
                stdout_chunks.append(proc.stdout.read())

            out_thread = threading.Thread(target=_drain_stdout, daemon=True)
            out_thread.start()

            stderr_lines: list[str] = []
            for err_line in proc.stderr:
                stderr_lines.append(err_line)
                self.line.emit(err_line.rstrip("\n"))
            out_thread.join()
            rc = proc.wait()
            self.finished.emit(rc, "".join(stdout_chunks), "".join(stderr_lines))
        except Exception as exc:
            self.finished.emit(1, "", str(exc))


class GameRunner(QObject):
    output = pyqtSignal(str)
    finished = pyqtSignal(int)

    def __init__(self, cmd: list[str], env: dict[str, str], cwd: str):
        super().__init__()
        self.cmd = cmd
        self.env = env
        self.cwd = cwd
        self.proc: subprocess.Popen[str] | None = None

    def start_process(self) -> None:
        try:
            self.proc = subprocess.Popen(
                self.cmd,
                stdout=subprocess.PIPE,
                stderr=subprocess.STDOUT,
                text=True,
                cwd=self.cwd,
                env=self.env,
                start_new_session=True,
            )
            assert self.proc.stdout is not None
            for line in self.proc.stdout:
                self.output.emit(line.rstrip("\n"))
            rc = self.proc.wait()
            self.finished.emit(rc)
        except Exception as exc:
            self.output.emit(f"Sherex UI: erro ao iniciar processo: {exc}")
            self.finished.emit(1)

    def stop(self) -> None:
        if self.proc and self.proc.poll() is None:
            try:
                os.killpg(self.proc.pid, signal.SIGTERM)
            except ProcessLookupError:
                pass
            except Exception:
                self.proc.terminate()


class NoWheelSettingsFilter(QObject):
    """Bloqueia scroll do mouse em combos, spinboxes e sliders para evitar alterações acidentais ao rolar a página."""

    _BLOCKED_TYPES = (QComboBox, QAbstractSpinBox, QSlider)

    def eventFilter(self, obj: QObject, event: QEvent) -> bool:
        if event.type() == QEvent.Type.Wheel and isinstance(obj, self._BLOCKED_TYPES):
            event.ignore()
            return True
        return super().eventFilter(obj, event)


class SherexLauncherWindow(QMainWindow):
    def __init__(self, smoke_test: bool = False):
        super().__init__()
        self._wheel_filter = NoWheelSettingsFilter(self)
        app = QApplication.instance()
        if app is not None:
            app.installEventFilter(self._wheel_filter)
        self.smoke_test = smoke_test
        self.paths = discover_paths()
        self.launcher_sync = load_launcher_sync_meta(self.paths["root"])
        self.prefs = self._load_prefs()
        self.bootstrap: dict[str, Any] = {}
        self.active_tasks: list[tuple[QThread, WorkerTask]] = []
        self.game_thread: QThread | None = None
        self.game_runner: GameRunner | None = None
        self.running_mode: str | None = None
        self._run_started_at: float | None = None
        self._active_run_log: Path | None = None
        self._shader_stats: dict[str, Any] = self._empty_shader_stats()
        self.releases_cache: list[dict[str, Any]] = []
        self.latest_update_info: dict[str, Any] | None = None

        self.setting_widgets: dict[str, QComboBox] = {}
        self.launch_widgets: dict[str, Any] = {}
        self.path_widgets: dict[str, QLineEdit] = {}
        self.preset_buttons: dict[str, QPushButton] = {}
        self.binding_action_order: list[str] = []
        self._syncing_ui: bool = False
        self._runtime_busy: bool = False
        self._heroic_sync_running: bool = False
        self._proton_install_running: bool = False
        self._proton_check_running: bool = False
        self._proton_pending_callbacks: list = []
        self._proton_auto_done_version: str = ""

        self._tmr_save_launch = QTimer(self)
        self._tmr_save_launch.setSingleShot(True)
        self._tmr_save_launch.timeout.connect(self._save_launch_config)

        self._tmr_save_bindings = QTimer(self)
        self._tmr_save_bindings.setSingleShot(True)
        self._tmr_save_bindings.timeout.connect(self._save_bindings)

        self._tmr_save_linux_prefs = QTimer(self)
        self._tmr_save_linux_prefs.setSingleShot(True)
        self._tmr_save_linux_prefs.timeout.connect(self._save_linux_prefs_from_ui)

        self._tmr_save_game_dir = QTimer(self)
        self._tmr_save_game_dir.setSingleShot(True)
        self._tmr_save_game_dir.timeout.connect(self._auto_save_game_dir_from_play)

        self._last_log_file: Path | None = None
        self._last_log_pos: int = 0

        self.setWindowTitle("Sherex AMD — Linux")
        target_w, target_h = 1140, 800
        screen = app.primaryScreen() if app is not None else None
        if screen is not None:
            avail = screen.availableGeometry()
            if avail.width() > 200 and avail.height() > 200:
                target_w = min(target_w, max(640, avail.width() - 40))
                target_h = min(target_h, max(480, avail.height() - 40))
        self.resize(target_w, target_h)
        self.setMinimumSize(min(940, target_w), min(640, target_h))
        self.setStyleSheet(EMBER_QSS)

        self._build_ui()
        self._apply_language()
        self._load_bootstrap()
        self._apply_language()
        self._refresh_diagnostics()
        self._setup_log_timer()

        if not self.smoke_test:
            QTimer.singleShot(150, self._check_updates_background)
            QTimer.singleShot(300, lambda: self._load_releases(quiet=True))
            QTimer.singleShot(450, self._check_launcher_update_background)
            QTimer.singleShot(700, self._check_proton_latest_background)

    # ------------------------------------------------------------------
    # Config / Prefs / CLI helpers
    # ------------------------------------------------------------------

    def _lang_pref(self) -> str:
        pref = str(self.prefs.get("lang", "auto") or "auto").strip().lower()
        return pref if pref in ("auto", "pt", "en") else "auto"

    def _lang(self) -> str:
        """Idioma efetivo (pt|en): a preferência resolvida, como no Windows."""
        return resolve_lang(self._lang_pref())

    def _tr(self, text: str) -> str:
        return translate_text(text, self._lang())


    def _refresh_language_button(self) -> None:
        pref = self._lang_pref()
        lang = self._lang()
        names = {
            "auto": "Automático (do PC)" if lang == "pt" else "Automatic (PC)",
            "pt": "Português",
            "en": "English",
        }
        label = "Idioma" if lang == "pt" else "Language"
        if hasattr(self, "btn_language"):
            self.btn_language.setText(f"{label}: {names[pref]} ▾")
            self.btn_language.setToolTip(
                "Idioma do launcher e do menu F10 / notificações"
                if lang == "pt"
                else "Launcher and F10 menu / notifications language"
            )
        for key, act in getattr(self, "_lang_actions", {}).items():
            act.setChecked(key == pref)
            if key == "auto":
                act.setText(names["auto"])

    def _set_language(self, pref: str) -> None:
        """Troca o idioma (auto|pt|en), persiste e retraduz na hora."""
        pref = str(pref or "auto").strip().lower()
        if pref not in ("auto", "pt", "en"):
            pref = "auto"
        self.prefs["lang"] = pref
        self._save_prefs()
        if hasattr(self, "cmb_menu_lang"):
            idx = self.cmb_menu_lang.findData(pref)
            if idx >= 0 and idx != self.cmb_menu_lang.currentIndex():
                self.cmb_menu_lang.blockSignals(True)
                self.cmb_menu_lang.setCurrentIndex(idx)
                self.cmb_menu_lang.blockSignals(False)
        self._apply_language()
        self._log_console(
            f"Sherex UI: idioma = {pref} (efetivo: {self._lang()})."
        )

    def _on_menu_lang_changed(self, _index: int = 0) -> None:
        if self._syncing_ui:
            return
        self._set_language(str(self.cmb_menu_lang.currentData() or "auto"))

    def _apply_language(self) -> None:
        """Retraduz a UI inteira para o idioma efetivo (sem reiniciar)."""
        lang = self._lang()
        self._refresh_language_button()
        skip = {
            id(getattr(self, name, None))
            for name in ("txt_console", "lbl_diag", "txt_log_filter")
        }
        for widget in self.findChildren(QWidget):
            if id(widget) in skip:
                continue
            tip = widget.toolTip()
            if tip:
                new_tip = translate_text(tip, lang)
                if new_tip != tip:
                    widget.setToolTip(new_tip)
            if isinstance(widget, QGroupBox):
                title = widget.title()
                new_title = translate_text(title, lang)
                if new_title != title:
                    widget.setTitle(new_title)
            elif isinstance(widget, (QLabel, QPushButton, QCheckBox)):
                if widget is getattr(self, "btn_language", None):
                    continue
                text = widget.text()
                if text:
                    new_text = translate_text(text, lang)
                    if new_text != text:
                        widget.setText(new_text)
            elif isinstance(widget, QLineEdit):
                ph = widget.placeholderText()
                if ph:
                    new_ph = translate_text(ph, lang)
                    if new_ph != ph:
                        widget.setPlaceholderText(new_ph)
            elif isinstance(widget, QComboBox):
                edit_text = widget.currentText()
                widget.blockSignals(True)
                try:
                    for i in range(widget.count()):
                        item = widget.itemText(i)
                        new_item = translate_text(item, lang)
                        if new_item != item:
                            widget.setItemText(i, new_item)
                finally:
                    widget.blockSignals(False)
                if widget.isEditable() and edit_text.startswith("/"):
                    widget.setEditText(edit_text)
            elif isinstance(widget, QTabWidget):
                for i in range(widget.count()):
                    tab_text = widget.tabText(i)
                    new_tab = translate_text(tab_text, lang)
                    if new_tab != tab_text:
                        widget.setTabText(i, new_tab)
            elif isinstance(widget, QTableWidget):
                for i in range(widget.columnCount()):
                    item = widget.horizontalHeaderItem(i)
                    if item is not None:
                        new_h = translate_text(item.text(), lang)
                        if new_h != item.text():
                            item.setText(new_h)
        # Diagnóstico é texto técnico gerado: retraduz as linhas conhecidas.
        if hasattr(self, "lbl_diag"):
            diag = self.lbl_diag.toPlainText()
            if diag:
                self.lbl_diag.setPlainText(translate_text(diag, lang))

    def _notify_enabled(self) -> bool:
        return bool(self.prefs.get("notify", True))

    def _load_prefs(self) -> dict[str, Any]:
        p = self.paths["prefs"]
        self._prefs_file_existed = p.is_file()
        self._prefs_had_profile_key = False
        defaults = {
            "protonPath": "",
            "protonAutoUpdateLatest": False,
            "protonLatestKnown": "",
            "fullscreen": True,
            "notify": True,
            "autoUpdateMode": "auto",
            "autoSyncHeroic": True,
            "lang": "auto",
            "shadersRequired": False,
            "shadersRequiredVersion": "",
            "lastInstalledVersion": "",
            "sherexProfile": "standard",
            "sherexProfileMigrated": False,
            "heroicTitle": "",
        }
        if p.is_file():
            try:
                data = json.loads(p.read_text(encoding="utf-8"))
                if isinstance(data, dict):
                    self._prefs_had_profile_key = "sherexProfile" in data
                    defaults.update(data)
            except Exception:
                pass
        return defaults

    def _save_prefs(self) -> None:
        p = self.paths["prefs"]
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(json.dumps(self.prefs, indent=2) + "\n", encoding="utf-8")

    def _heroic_title(self) -> str:
        title = (
            os.environ.get("SHEREX_HEROIC_TITLE", "").strip()
            or str(self.prefs.get("heroicTitle") or "").strip()
            or HEROIC_GAME_TITLE
        )
        return title

    def _plan_cmd(self, *args: str) -> list[str]:
        return [str(self.paths["plan_bin"]), *args]

    def _updater_cmd(self, *args: str) -> list[str]:
        updater = Path(self.paths.get("updater", self.paths["root"] / "sherex-updater-linux.py"))
        if updater.is_file():
            return [sys.executable, str(updater), *args, "--plan-bin", str(self.paths["plan_bin"])]
        return self._plan_cmd(*args)

    def _schedule_save(self, timer: QTimer, delay_ms: int = 0) -> None:
        if self._syncing_ui or self.smoke_test:
            return
        if delay_ms <= 0:
            timer.stop()
            timer.timeout.emit()
        else:
            timer.start(delay_ms)

    def _run_plan_sync(self, args: list[str], stdin_text: str | None = None) -> dict[str, Any]:
        proc = subprocess.run(
            self._plan_cmd(*args),
            input=stdin_text,
            text=True,
            capture_output=True,
        )
        if proc.returncode != 0:
            raise RuntimeError(proc.stderr.strip() or f"sherex-plan falhou (código {proc.returncode})")
        return json.loads(proc.stdout)

    def _run_bg(self, cmd: list[str], on_done, stdin_text: str | None = None, on_line=None) -> None:
        thread = QThread(self)
        worker = WorkerTask(cmd, stdin_text=stdin_text, cwd=str(self.paths["root"]))
        worker.moveToThread(thread)
        task = (thread, worker)
        self.active_tasks.append(task)
        thread.started.connect(worker.run)
        if on_line is not None:
            worker.line.connect(on_line)
        worker.finished.connect(on_done)
        worker.finished.connect(thread.quit)
        worker.finished.connect(worker.deleteLater)
        thread.finished.connect(thread.deleteLater)
        thread.finished.connect(lambda: self.active_tasks.remove(task) if task in self.active_tasks else None)
        thread.start()

    def _ensure_initial_config(self) -> None:
        cfg = self.paths["cfg"]
        if cfg.is_file():
            return
        game_dir = str(self.paths["root"].parent)
        jogo_txt = self.paths["root"] / "jogo.txt"
        if jogo_txt.is_file():
            lines = [ln.strip() for ln in jogo_txt.read_text(encoding="utf-8", errors="ignore").splitlines() if ln.strip()]
            if lines:
                p = Path(lines[0])
                game_dir = str(p.parent if p.is_file() else p)

        boot = self._run_plan_sync([
            "bootstrap",
            "--root",
            str(self.paths["root"]),
            "--base",
            str(self.paths["base"]),
        ])
        data = boot.get("config", {})

        paths_obj = data.setdefault("paths", {})
        paths_obj["gameDir"] = game_dir
        paths_obj["bindings"] = str(Path(game_dir) / "bindings.ini")
        paths_obj["larpExe"] = str(self.paths["root"] / "vodka.exe")
        paths_obj["dataDir"] = str(self.paths["base"] / "data")
        paths_obj["cacheDir"] = str(self.paths["base"] / "cache")
        launch_obj = data.setdefault("launch", {})
        launch_obj["antiLag"] = False
        launch_obj["exclusiveFullscreen"] = False
        launch_obj["keyboardMouse"] = True
        launch_obj["autoUpdate"] = True
        cfg.parent.mkdir(parents=True, exist_ok=True)
        cfg.write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")

    def _data_dir(self) -> Path:
        d = self.bootstrap.get("config", {}).get("paths", {}).get("dataDir", "")
        return Path(d) if d else (self.paths["base"] / "data")

    def _cache_dir(self) -> Path:
        c = self.bootstrap.get("config", {}).get("paths", {}).get("cacheDir", "")
        return Path(c) if c else (self.paths["base"] / "cache")

    def _game_dir(self) -> Path:
        g = self.bootstrap.get("config", {}).get("paths", {}).get("gameDir", "")
        return Path(g) if g else self.paths["root"].parent

    # ------------------------------------------------------------------
    # Graphics profile (Padrão Sherex / Personalizado)
    # ------------------------------------------------------------------

    def _profile_is_custom(self) -> bool:
        launch = self.bootstrap.get("config", {}).get("launch", {})
        return bool(launch.get("sherexCustom", False))

    def _persist_sherex_custom(self, custom: bool) -> None:
        res = self._run_plan_sync([
            "config",
            "--config",
            str(self.paths["cfg"]),
            "--set",
            f"launch.sherexCustom={'true' if custom else 'false'}",
        ])
        self.bootstrap["config"] = res.get("config", self.bootstrap.get("config", {}))
        self.prefs["sherexProfile"] = "custom" if custom else "standard"
        self.prefs["sherexProfileMigrated"] = True
        self._save_prefs()

    def _migrate_sherex_profile(self) -> None:
        updated = False
        if not bool(self.prefs.get("sherexProfileMigrated", False)):
            custom = self._profile_is_custom()
            if self._prefs_file_existed:
                legacy = str(self.prefs.get("sherexProfile", "custom") or "").strip().lower()
                if legacy == "standard":
                    custom = False
                elif legacy == "custom" or not self._prefs_had_profile_key:
                    custom = True
            if custom != self._profile_is_custom():
                self._persist_sherex_custom(custom)
                self._log_console(
                    "Sherex UI: perfil gráfico migrado das preferências antigas para "
                    f"{'Personalizado' if custom else 'Padrão Sherex'} "
                    f"(launch.sherexCustom={str(custom).lower()})."
                )
            updated = True
        desired_pref = "custom" if self._profile_is_custom() else "standard"
        if (
            self.prefs.get("sherexProfile") != desired_pref
            or not bool(self.prefs.get("sherexProfileMigrated", False))
        ):
            self.prefs["sherexProfile"] = desired_pref
            self.prefs["sherexProfileMigrated"] = True
            updated = True
        if updated and not self.smoke_test:
            self._save_prefs()

    def _ensure_custom_profile_for_keys(self, keys) -> bool:
        """Troca para Personalizado ao mudar um ajuste controlado pelo perfil.

        Mesma regra do launcher Windows (saveTitleSetting/setLaunchOptionValue):
        upscaler/modo, scaling, frame generation/gerador e chaves de RT nos
        settings; resolução, ultrawide, useMfgUnlocker e xemfgNvidia no launch.
        Luzes Sherex (rtOff) NÃO troca o perfil: é escolha livre nos dois.
        Quem chama passa só as chaves cujo valor realmente mudou.
        """
        if self._profile_is_custom():
            return False
        if not any(str(k) in SETTING_PROFILE_KEYS or str(k) in LAUNCH_PROFILE_KEYS for k in keys):
            return False
        self._persist_sherex_custom(True)
        self._log_console(
            "Sherex UI: perfil alterado para Personalizado (ajuste salvo fora do Padrão Sherex)."
        )
        return True

    def _changed_setting_keys(self, changes: dict[str, str]) -> list[str]:
        cur = self.bootstrap.get("settings", {})
        return [
            str(k)
            for k, v in changes.items()
            if str(cur.get(k, "default")) != str(v)
        ]

    def _refresh_profile_ui(self) -> None:
        if not hasattr(self, "btn_sherex_standard"):
            return
        custom = self._profile_is_custom()
        for btn, checked in (
            (self.btn_sherex_standard, not custom),
            (self.btn_sherex_custom, custom),
        ):
            btn.blockSignals(True)
            btn.setChecked(checked)
            btn.blockSignals(False)
        self.lbl_profile_note.setText(PROFILE_CUSTOM_NOTE if custom else PROFILE_STANDARD_NOTE)
        self.lbl_profile_note.setVisible(True)
        for label_widget, field_widget in self.quick_custom_rows:
            label_widget.setVisible(custom)
            field_widget.setVisible(custom)
        self.lbl_quick_fg_hint.setVisible(custom)
        self.preset_box.setVisible(custom)
        self.lbl_preset_now.setVisible(custom)

    def _set_sherex_custom(self, custom: bool, reason: str = "") -> bool:
        if self._profile_is_custom() == custom:
            self._refresh_profile_ui()
            return False
        try:
            self._persist_sherex_custom(custom)
        except Exception:
            self._refresh_profile_ui()
            raise
        self._populate_quick_graphics()
        self._refresh_xess_ui()
        self._refresh_preset_ui()
        label = "Personalizado" if custom else "Padrão Sherex"
        self.lbl_status_pill.setText(f"Perfil: {label}")
        self._log_console(
            f"Perfil gráfico alterado para {label} (launch.sherexCustom={str(custom).lower()})."
        )
        self._maybe_auto_sync_heroic(reason or "perfil gráfico")
        return True

    def _on_profile_button_clicked(self, custom: bool) -> None:
        if self._syncing_ui:
            self._refresh_profile_ui()
            return
        try:
            self._set_sherex_custom(custom, reason="perfil gráfico")
        except Exception as exc:
            QMessageBox.critical(self, "Erro ao salvar perfil", str(exc))

    # ------------------------------------------------------------------
    # UI Construction
    # ------------------------------------------------------------------

    def _build_ui(self) -> None:
        central = QWidget()
        root_layout = QVBoxLayout(central)
        root_layout.setContentsMargins(10, 10, 10, 10)
        root_layout.setSpacing(8)

        # Top header
        header = QHBoxLayout()
        title_box = QVBoxLayout()
        self.lbl_title = QLabel("Sherex AMD — Launcher Linux")
        title_font = QFont()
        title_font.setPointSize(14)
        title_font.setBold(True)
        self.lbl_title.setFont(title_font)
        self.lbl_subtitle = QLabel("Carregando metadados via sherex-plan...")
        self.lbl_subtitle.setStyleSheet("color: #b7a8a0;")
        self.lbl_subtitle.setWordWrap(True)
        title_box.addWidget(self.lbl_title)
        title_box.addWidget(self.lbl_subtitle)
        header.addLayout(title_box, 1)

        # Botão de idioma (igual ao seletor "Idioma" do menu lateral do
        # launcher Windows): Automático (do PC) / Português / English.
        self.btn_language = QPushButton()
        self.btn_language.setToolTip(
            "Idioma do launcher e do menu F10 / notificações"
        )
        lang_menu = QMenu(self.btn_language)
        self._lang_actions: dict[str, QAction] = {}
        for pref, label in (
            ("auto", "Automático (do PC)"),
            ("pt", "Português"),
            ("en", "English"),
        ):
            act = QAction(label, lang_menu)
            act.setCheckable(True)
            act.triggered.connect(
                lambda _checked=False, p=pref: self._set_language(p)
            )
            lang_menu.addAction(act)
            self._lang_actions[pref] = act
        self.btn_language.setMenu(lang_menu)
        header.addWidget(self.btn_language, 0, Qt.AlignmentFlag.AlignVCenter)

        self.lbl_status_pill = QLabel("Pronto")
        self.lbl_status_pill.setStyleSheet(
            "background-color: #251e1b; border: 1px solid #4a3a33; border-radius: 12px; padding: 4px 12px;"
        )
        header.addWidget(self.lbl_status_pill, 0, Qt.AlignmentFlag.AlignVCenter)
        root_layout.addLayout(header)

        self.tabs = QTabWidget()
        root_layout.addWidget(self.tabs, 1)

        self._build_tab_play()
        self._build_tab_graphics()
        self._build_tab_exec_controls()
        self._build_tab_env()
        self._build_tab_console()

        self.setCentralWidget(central)

    def _build_tab_play(self) -> None:
        tab = QWidget()
        outer = QVBoxLayout(tab)
        outer.setContentsMargins(0, 0, 0, 0)
        scroll = QScrollArea()
        scroll.setWidgetResizable(True)
        scroll.setHorizontalScrollBarPolicy(Qt.ScrollBarPolicy.ScrollBarAlwaysOff)
        content = QWidget()
        layout = QVBoxLayout(content)
        layout.setSpacing(10)

        # Update banner (hidden unless update available)
        self.update_banner = QFrame()
        self.update_banner.setObjectName("BannerFrame")
        self.update_banner.setVisible(False)
        banner_lay = QHBoxLayout(self.update_banner)
        self.lbl_update_banner = QLabel()
        self.lbl_update_banner.setWordWrap(True)
        self.btn_banner_update = QPushButton("Atualizar agora")
        self.btn_banner_update.setObjectName("AccentButton")
        self.btn_banner_update.clicked.connect(lambda: self._install_update(None))
        banner_lay.addWidget(self.lbl_update_banner, 1)
        banner_lay.addWidget(self.btn_banner_update)
        layout.addWidget(self.update_banner)

        # Conditional Intel XeSS runtime banner (visible when XeSS/XeMFG is active and xess/ is missing)
        self.xess_banner = QFrame()
        self.xess_banner.setObjectName("BannerFrame")
        self.xess_banner.setVisible(False)
        xess_lay = QHBoxLayout(self.xess_banner)
        self.lbl_xess_banner = QLabel(
            "<b>Runtime Intel XeSS 3.0.2 necessário:</b> "
            "XeSS ou XeMFG está selecionado, mas as DLLs (libxess.dll, libxess_fg.dll, libxell.dll) "
            "não estão instaladas em xess/."
        )
        self.lbl_xess_banner.setWordWrap(True)
        self.btn_install_xess_play = QPushButton("Instalar XeSS 3.0.2")
        self.btn_install_xess_play.setObjectName("AccentButton")
        self.btn_install_xess_play.clicked.connect(lambda: self._install_runtime("xess"))
        xess_lay.addWidget(self.lbl_xess_banner, 1)
        xess_lay.addWidget(self.btn_install_xess_play)
        layout.addWidget(self.xess_banner)

        # Mandatory shader preparation banner (visible after version update until --prepare succeeds)
        self.shaders_required_banner = QFrame()
        self.shaders_required_banner.setObjectName("BannerFrame")
        self.shaders_required_banner.setVisible(False)
        sh_req_lay = QHBoxLayout(self.shaders_required_banner)
        self.lbl_shaders_required_banner = QLabel()
        self.lbl_shaders_required_banner.setWordWrap(True)
        self.btn_prepare_required = QPushButton("Preparar Shaders agora")
        self.btn_prepare_required.setObjectName("AccentButton")
        self.btn_prepare_required.clicked.connect(self._on_prepare_shaders)
        sh_req_lay.addWidget(self.lbl_shaders_required_banner, 1)
        sh_req_lay.addWidget(self.btn_prepare_required)
        layout.addWidget(self.shaders_required_banner)

        # Primary actions
        actions_box = QGroupBox("Execução direta (independente do Heroic)")
        actions_lay = QVBoxLayout(actions_box)

        row_game = QHBoxLayout()
        row_game.addWidget(QLabel("Local do jogo:"))
        self.txt_game_dir = QLineEdit()
        self.txt_game_dir.setPlaceholderText("Selecione a pasta que contém game_scarlett_master.exe")
        self.txt_game_dir.textChanged.connect(lambda _text: self._on_game_dir_text_changed())
        self.txt_game_dir.editingFinished.connect(self._auto_save_game_dir_from_play)
        btn_browse_game = QPushButton("Escolher pasta...")
        btn_browse_game.clicked.connect(self._browse_game_dir)
        row_game.addWidget(self.txt_game_dir, 1)
        row_game.addWidget(btn_browse_game)
        actions_lay.addLayout(row_game)

        self.lbl_game_status = QLabel("")
        self.lbl_game_status.setWordWrap(True)
        actions_lay.addWidget(self.lbl_game_status)

        row_storage = QHBoxLayout()
        row_storage.addWidget(QLabel("Armazenamento do jogo:"))
        self.cmb_play_storage = QComboBox()
        self.cmb_play_storage.addItem("SSD (padrão — leitura paralela)", "ssd")
        self.cmb_play_storage.addItem("HD (disco mecânico — anti-gargalo)", "hdd")
        self.cmb_play_storage.currentIndexChanged.connect(self._on_play_storage_changed)
        row_storage.addWidget(self.cmb_play_storage, 1)
        actions_lay.addLayout(row_storage)

        self.lbl_storage_hint = QLabel("")
        self.lbl_storage_hint.setStyleSheet("color: #b7a8a0;")
        self.lbl_storage_hint.setWordWrap(True)
        actions_lay.addWidget(self.lbl_storage_hint)

        row_main = QHBoxLayout()
        self.btn_play = QPushButton("Jogar")
        self.btn_play.setObjectName("PlayButton")
        self.btn_play.clicked.connect(self._on_play_or_stop)
        self.btn_prepare = QPushButton("Preparar Shaders")
        self.btn_prepare.clicked.connect(self._on_prepare_shaders)
        self.btn_heroic = QPushButton("Criar jogo no Heroic Games Launcher")
        self.btn_heroic.clicked.connect(self._on_add_heroic)
        row_main.addWidget(self.btn_play, 2)
        row_main.addWidget(self.btn_prepare, 1)
        row_main.addWidget(self.btn_heroic, 1)
        actions_lay.addLayout(row_main)

        self.chk_auto_sync_heroic = QCheckBox(
            "Sincronizar alterações de execução no Heroic automaticamente"
        )
        self.chk_auto_sync_heroic.toggled.connect(self._on_auto_sync_heroic_toggled)
        self.lbl_heroic_status = QLabel("")
        self.lbl_heroic_status.setStyleSheet("color: #b7a8a0;")
        self.lbl_heroic_status.setWordWrap(True)
        actions_lay.addWidget(self.chk_auto_sync_heroic)
        actions_lay.addWidget(self.lbl_heroic_status)

        self.lbl_play_hint = QLabel(
            "O botão Jogar executa sherex-linux.sh → sherex-plan → umu-run/GE-Proton diretamente, sem abrir nem depender do Heroic."
        )
        self.lbl_play_hint.setStyleSheet("color: #b7a8a0;")
        self.lbl_play_hint.setWordWrap(True)
        actions_lay.addWidget(self.lbl_play_hint)
        layout.addWidget(actions_box)

        # Graphics profile card (mirrors Windows launcher's "Padrão Sherex" / "Personalizado" buttons)
        profile_box = QGroupBox("Perfil gráfico")
        profile_lay = QVBoxLayout(profile_box)
        self.btn_sherex_standard = QPushButton(
            "Padrão Sherex\n1920 × 1080 · RT baixo\nFSR Qualidade · XeSS FG 2×"
        )
        self.btn_sherex_standard.setObjectName("ProfileButton")
        self.btn_sherex_standard.setCheckable(True)
        self.btn_sherex_standard.setToolTip(
            "Perfil padrão do Sherex: 1920x1080, sem ultrawide/MFG, FSR Qualidade + XeSS FG 2×. "
            "Luzes Sherex continua livre como escolha sua nos dois perfis."
        )
        self.btn_sherex_standard.clicked.connect(lambda: self._on_profile_button_clicked(False))

        self.btn_sherex_custom = QPushButton(
            "Personalizado\nUse seus ajustes salvos ou escolha um nível de qualidade."
        )
        self.btn_sherex_custom.setObjectName("ProfileButton")
        self.btn_sherex_custom.setCheckable(True)
        self.btn_sherex_custom.setToolTip(
            "Usa seus ajustes salvos e libera resolução, upscaler, frame generation e presets."
        )
        self.btn_sherex_custom.clicked.connect(lambda: self._on_profile_button_clicked(True))
        profiles_row = QHBoxLayout()
        profiles_row.addWidget(self.btn_sherex_standard, 1)
        profiles_row.addWidget(self.btn_sherex_custom, 1)
        profile_lay.addLayout(profiles_row)

        self.lbl_profile_note = QLabel(PROFILE_STANDARD_NOTE)
        self.lbl_profile_note.setStyleSheet("color: #b7a8a0;")
        self.lbl_profile_note.setWordWrap(True)
        profile_lay.addWidget(self.lbl_profile_note)
        layout.addWidget(profile_box)

        # Quick Graphics card (mirrors Windows launcher's Quick Graphics panel)
        quick_box = QGroupBox("Gráficos rápidos (salva imediatamente)")
        quick_form = QFormLayout(quick_box)
        quick_form.setFieldGrowthPolicy(QFormLayout.FieldGrowthPolicy.ExpandingFieldsGrow)

        self.cmb_quick_console = QComboBox()
        self.cmb_quick_console.addItem("Xbox Series S", "series-s")
        self.cmb_quick_console.addItem("Xbox Series X", "series-x")
        self.cmb_quick_console.currentIndexChanged.connect(self._on_quick_launch_changed)
        self.cmb_quick_console.setToolTip("Qual Xbox o jogo simula. Series S exige menos da GPU.")
        quick_form.addRow("Perfil de console:", self.cmb_quick_console)

        self.cmb_quick_input = QComboBox()
        self.cmb_quick_input.addItem("Controle (Xbox / PS)", False)
        self.cmb_quick_input.addItem("Mouse e teclado", True)
        self.cmb_quick_input.currentIndexChanged.connect(self._on_quick_launch_changed)
        quick_form.addRow("Jogabilidade:", self.cmb_quick_input)

        self.cmb_quick_res = QComboBox()
        self.cmb_quick_res.addItem("Padrão (monitor/jogo)", "default")
        self.cmb_quick_res.currentIndexChanged.connect(self._on_quick_launch_changed)
        self.lbl_quick_res = QLabel("Resolução:")
        self.lbl_quick_res.setToolTip("Tamanho da janela do jogo.")
        self.cmb_quick_res.setToolTip("Tamanho da janela do jogo.")
        quick_form.addRow(self.lbl_quick_res, self.cmb_quick_res)

        self.quick_upscaler_widget = QWidget()
        row_upscaler = QHBoxLayout(self.quick_upscaler_widget)
        row_upscaler.setContentsMargins(0, 0, 0, 0)
        self.cmb_quick_upscaler = QComboBox()
        self.cmb_quick_upscaler_mode = QComboBox()
        self.cmb_quick_upscaler.currentIndexChanged.connect(lambda: self._on_quick_setting_changed("upscaler"))
        self.cmb_quick_upscaler_mode.currentIndexChanged.connect(lambda: self._on_quick_setting_changed("upscaler_mode"))
        row_upscaler.addWidget(self.cmb_quick_upscaler, 1)
        row_upscaler.addWidget(QLabel("Modo:"))
        row_upscaler.addWidget(self.cmb_quick_upscaler_mode, 1)
        self.lbl_quick_upscaler = QLabel("Upscaler:")
        self.lbl_quick_upscaler.setToolTip("Desenha em resolução menor e amplia a imagem.")
        quick_form.addRow(self.lbl_quick_upscaler, self.quick_upscaler_widget)

        self.quick_fg_widget = QWidget()
        row_fg = QHBoxLayout(self.quick_fg_widget)
        row_fg.setContentsMargins(0, 0, 0, 0)
        self.cmb_quick_fg = QComboBox()
        self.cmb_quick_fg_gen = QComboBox()
        self.cmb_quick_fg.currentIndexChanged.connect(lambda: self._on_quick_setting_changed("frame_generation"))
        self.cmb_quick_fg_gen.currentIndexChanged.connect(lambda: self._on_quick_setting_changed("frame_generator"))
        row_fg.addWidget(self.cmb_quick_fg, 1)
        row_fg.addWidget(QLabel("Gerador:"))
        row_fg.addWidget(self.cmb_quick_fg_gen, 1)
        self.lbl_quick_fg_row = QLabel("Frame Generation:")
        self.lbl_quick_fg_row.setToolTip("Insere quadros gerados entre os quadros renderizados.")
        quick_form.addRow(self.lbl_quick_fg_row, self.quick_fg_widget)

        self.cmb_quick_fps = QComboBox()
        self.cmb_quick_fps.currentIndexChanged.connect(lambda: self._on_quick_setting_changed("frame_rate"))
        self.lbl_quick_fps = QLabel("Limite de FPS:")
        self.lbl_quick_fps.setToolTip("Taxa de quadros máxima do jogo.")
        quick_form.addRow(self.lbl_quick_fps, self.cmb_quick_fps)

        self.lbl_quick_fg_hint = QLabel("")
        self.lbl_quick_fg_hint.setStyleSheet("color: #b7a8a0;")
        self.lbl_quick_fg_hint.setWordWrap(True)
        quick_form.addRow("", self.lbl_quick_fg_hint)
        self.quick_custom_rows: list[tuple[QWidget, QWidget]] = [
            (self.lbl_quick_res, self.cmb_quick_res),
            (self.lbl_quick_upscaler, self.quick_upscaler_widget),
            (self.lbl_quick_fg_row, self.quick_fg_widget),
        ]
        layout.addWidget(quick_box)

        # Shader preparation progress card (visible during/after --prepare)
        self.shader_panel = QGroupBox("Preparação de Shaders")
        self.shader_panel.setVisible(False)
        shader_lay = QVBoxLayout(self.shader_panel)

        self.lbl_shader_stage = QLabel("Aguardando início...")
        shader_lay.addWidget(self.lbl_shader_stage)

        self.shader_progress = QProgressBar()
        self.shader_progress.setMinimumHeight(24)
        self.shader_progress.setRange(0, 0)
        self.shader_progress.setTextVisible(True)
        shader_lay.addWidget(self.shader_progress)

        shader_bottom = QHBoxLayout()
        self.lbl_shader_metrics = QLabel("Progresso: — · Cache: — · Pipelines: — · Tempo: 00:00")
        self.lbl_shader_metrics.setStyleSheet("color: #b7a8a0;")
        self.btn_shader_console = QPushButton("Ver Console")
        self.btn_shader_console.clicked.connect(lambda: self.tabs.setCurrentIndex(4))
        self.btn_shader_action = QPushButton("Cancelar")
        self.btn_shader_action.clicked.connect(self._on_shader_panel_action)
        shader_bottom.addWidget(self.lbl_shader_metrics, 1)
        shader_bottom.addWidget(self.btn_shader_console)
        shader_bottom.addWidget(self.btn_shader_action)
        shader_lay.addLayout(shader_bottom)
        layout.addWidget(self.shader_panel)

        # Graphics Presets (visible in Personalizado mode, like on Windows)
        self.preset_box = QGroupBox("Presets gráficos (settings.ini)")
        preset_lay = QVBoxLayout(self.preset_box)
        preset_banner = QFrame()
        preset_banner.setObjectName("BannerFrame")
        preset_banner_lay = QVBoxLayout(preset_banner)
        preset_banner_lay.setContentsMargins(10, 8, 10, 8)
        self.lbl_preset_status = QLabel("Preset ativo: ...")
        self.lbl_preset_status.setWordWrap(True)
        self.lbl_preset_fps = QLabel("Limite de FPS: ...")
        self.lbl_preset_fps.setWordWrap(True)
        self.lbl_preset_fps.setStyleSheet("color: #d9c8bd;")
        self.lbl_preset_warn = QLabel("")
        self.lbl_preset_warn.setWordWrap(True)
        self.lbl_preset_warn.setStyleSheet("color: #f2b06e; font-weight: bold;")
        self.lbl_preset_warn.setVisible(False)
        preset_banner_lay.addWidget(self.lbl_preset_status)
        preset_banner_lay.addWidget(self.lbl_preset_fps)
        preset_banner_lay.addWidget(self.lbl_preset_warn)
        preset_lay.addWidget(preset_banner)
        self.lbl_preset_rec = QLabel("Recomendado para este PC: ...")
        self.lbl_preset_rec.setWordWrap(True)
        preset_lay.addWidget(self.lbl_preset_rec)
        preset_grid = QGridLayout()
        tiers_order = ("maximo", "ultra", "alto", "medio", "baixo", "minimo", "cidade", "cidade30")
        for idx, tier in enumerate(tiers_order):
            btn = QPushButton(PRESET_LABELS[tier])
            btn.setObjectName("PresetButton")
            btn.setCheckable(True)
            btn.setSizePolicy(QSizePolicy.Policy.Expanding, QSizePolicy.Policy.Fixed)
            btn.setFixedHeight(46)
            if tier in PRESET_HINTS:
                btn.setToolTip(PRESET_HINTS[tier])
            btn.clicked.connect(lambda _=False, t=tier: self._apply_preset(t))
            self.preset_buttons[tier] = btn
            preset_grid.addWidget(btn, idx // 4, idx % 4)
        longest = max(
            btn.fontMetrics().horizontalAdvance(f"{PRESET_LABELS[tier]} ★")
            for tier, btn in self.preset_buttons.items()
        ) + 40
        for col in range(4):
            preset_grid.setColumnStretch(col, 1)
            preset_grid.setColumnMinimumWidth(col, longest)
        preset_lay.addLayout(preset_grid)
        self.lbl_preset_now = QLabel(PROFILE_CUSTOM_NOTE)
        self.lbl_preset_now.setStyleSheet("color: #b7a8a0;")
        self.lbl_preset_now.setWordWrap(True)
        preset_lay.addWidget(self.lbl_preset_now)
        layout.addWidget(self.preset_box)

        # Updates
        upd_box = QGroupBox("Atualizações (repositório oficial lyrio4148-code/Sherex-AMD)")
        upd_lay = QVBoxLayout(upd_box)

        row_upd_top = QHBoxLayout()
        self.lbl_upd_status = QLabel("Versão instalada: ...")
        self.lbl_upd_status.setWordWrap(True)
        self.btn_check_upd = QPushButton("Verificar")
        self.btn_check_upd.clicked.connect(self._check_updates_background)
        self.btn_upd_now = QPushButton("Atualizar agora")
        self.btn_upd_now.clicked.connect(lambda: self._install_update(None))
        row_upd_top.addWidget(self.lbl_upd_status, 1)
        row_upd_top.addWidget(self.btn_check_upd)
        row_upd_top.addWidget(self.btn_upd_now)
        upd_lay.addLayout(row_upd_top)

        row_upd_opts = QHBoxLayout()
        row_upd_opts.addWidget(QLabel("Canal:"))
        self.cmb_channel = QComboBox()
        self.cmb_channel.addItem("Estável (stable)", "stable")
        self.cmb_channel.addItem("Teste / Pré-release (test)", "test")
        self.cmb_channel.currentIndexChanged.connect(self._on_update_opts_changed)
        row_upd_opts.addWidget(self.cmb_channel)

        self.chk_auto_update = QCheckBox("Atualizar automaticamente ao iniciar")
        self.chk_auto_update.toggled.connect(self._on_update_opts_changed)
        self.chk_notify = QCheckBox("Notificações desktop (notify-send)")
        self.chk_notify.toggled.connect(self._on_notify_toggled)
        row_upd_opts.addWidget(self.chk_auto_update)
        row_upd_opts.addWidget(self.chk_notify)
        row_upd_opts.addStretch(1)
        upd_lay.addLayout(row_upd_opts)

        row_rel = QHBoxLayout()
        self.cmb_releases = QComboBox()
        self.cmb_releases.setSizeAdjustPolicy(QComboBox.SizeAdjustPolicy.AdjustToMinimumContentsLengthWithIcon)
        self.cmb_releases.setMinimumContentsLength(24)
        self.cmb_releases.setSizePolicy(QSizePolicy.Policy.Expanding, QSizePolicy.Policy.Fixed)
        self.btn_load_releases = QPushButton("Listar versões")
        self.btn_load_releases.clicked.connect(lambda: self._load_releases(quiet=False))
        self.btn_install_tag = QPushButton("Instalar selecionada")
        self.btn_install_tag.clicked.connect(self._install_selected_tag)
        row_rel.addWidget(self.cmb_releases, 1)
        row_rel.addWidget(self.btn_load_releases)
        row_rel.addWidget(self.btn_install_tag)
        upd_lay.addLayout(row_rel)

        row_launcher_upd = QHBoxLayout()
        self.lbl_launcher_upd = QLabel(f"Launcher Linux: v{DEFAULT_LAUNCHER_PORT_VERSION}")
        self.lbl_launcher_upd.setStyleSheet("color: #b7a8a0;")
        self.lbl_launcher_upd.setWordWrap(True)
        self.btn_upd_launcher = QPushButton("Atualizar Launcher Linux")
        self.btn_upd_launcher.setToolTip(
            "Sincroniza presets, descrições, regras de compatibilidade e políticas do repositório oficial "
            "lyrio4148-code/Sherex-AMD (e recompila sherex-plan se o código-fonte local estiver disponível)."
        )
        self.btn_upd_launcher.clicked.connect(self._on_update_launcher_linux)
        row_launcher_upd.addWidget(self.lbl_launcher_upd, 1)
        row_launcher_upd.addWidget(self.btn_upd_launcher)
        upd_lay.addLayout(row_launcher_upd)

        self.lbl_upd_progress = QLabel("")
        self.lbl_upd_progress.setStyleSheet("color: #b7a8a0;")
        self.lbl_upd_progress.setWordWrap(True)
        self.lbl_upd_progress.setVisible(False)
        upd_lay.addWidget(self.lbl_upd_progress)
        self.upd_progress = QProgressBar()
        self.upd_progress.setRange(0, 0)
        self.upd_progress.setVisible(False)
        upd_lay.addWidget(self.upd_progress)
        layout.addWidget(upd_box)

        # Hardware summary
        hw_box = QGroupBox("Hardware detectado no Linux")
        hw_lay = QFormLayout(hw_box)
        self.lbl_hw_gpu = QLabel("-")
        self.lbl_hw_vram = QLabel("-")
        self.lbl_hw_ram = QLabel("-")
        self.lbl_hw_cores = QLabel("-")
        self.lbl_hw_os = QLabel("-")
        hw_lay.addRow("GPU:", self.lbl_hw_gpu)
        hw_lay.addRow("VRAM:", self.lbl_hw_vram)
        hw_lay.addRow("RAM:", self.lbl_hw_ram)
        hw_lay.addRow("Núcleos lógicos:", self.lbl_hw_cores)
        hw_lay.addRow("Sistema:", self.lbl_hw_os)
        layout.addWidget(hw_box)

        layout.addStretch(1)
        scroll.setWidget(content)
        outer.addWidget(scroll, 1)
        self.tabs.addTab(tab, "Jogar")

    def _build_tab_graphics(self) -> None:
        tab = QWidget()
        outer = QVBoxLayout(tab)

        top_bar = QHBoxLayout()
        self.lbl_settings_path = QLabel("settings.ini: ... (salva automaticamente)")
        self.lbl_settings_path.setStyleSheet("color: #b7a8a0;")
        btn_reload = QPushButton("Recarregar")
        btn_reload.clicked.connect(self._load_bootstrap)
        top_bar.addWidget(self.lbl_settings_path, 1)
        top_bar.addWidget(btn_reload)
        outer.addLayout(top_bar)

        scroll = QScrollArea()
        scroll.setWidgetResizable(True)
        scroll.setHorizontalScrollBarPolicy(Qt.ScrollBarPolicy.ScrollBarAlwaysOff)
        self.graphics_container = QWidget()
        self.graphics_layout = QVBoxLayout(self.graphics_container)
        scroll.setWidget(self.graphics_container)
        outer.addWidget(scroll, 1)

        self.tabs.addTab(tab, "Gráficos")

    def _build_tab_exec_controls(self) -> None:
        tab = QWidget()
        outer = QVBoxLayout(tab)

        top_bar = QHBoxLayout()
        lbl_info = QLabel("Alterações em launcher-config.json e bindings.ini são salvas automaticamente.")
        lbl_info.setStyleSheet("color: #b7a8a0;")
        top_bar.addWidget(lbl_info, 1)
        outer.addLayout(top_bar)

        scroll = QScrollArea()
        scroll.setWidgetResizable(True)
        scroll.setHorizontalScrollBarPolicy(Qt.ScrollBarPolicy.ScrollBarAlwaysOff)
        content = QWidget()
        lay = QVBoxLayout(content)

        # Execution options
        exec_box = QGroupBox("Execução no Linux")
        self.exec_form = QFormLayout(exec_box)
        self._add_launch_select("console", "Console:", [("series-s", "Xbox Series S"), ("series-x", "Xbox Series X")])
        self._add_launch_select("resolution", "Resolução (launch):", [("default", "Padrão")])
        self._add_launch_check("skipIntro", "Pular introdução (-skipToIIS)")
        self._add_launch_opt_int("streamBudget", "Stream Budget (MB, vazio = auto):", 512, 32768)
        self._add_launch_opt_int("cardBudget", "Card Budget (MB, vazio = auto):", 512, 65536)
        self._add_launch_spin("subrenderWorkers", "Subrender Workers (5-8):", 5, 8)
        self._add_launch_select(
            "vramHold",
            "Segurar VRAM (vramHold):",
            [("auto", "Automático"), ("off", "Desligado"), ("scenes", "Cenas"), ("game", "Jogo"), ("total", "Total")],
        )
        self._add_launch_opt_int("vramHoldMb", "Limite vramHoldMb (MB >= 1024, vazio = auto):", 1024, 65536)
        self._add_launch_select(
            "detailGovernor",
            "Governador de Detalhe:",
            [("auto", "Automático"), ("on", "Ligado"), ("off", "Desligado")],
        )
        self._add_launch_select(
            "fillScreen",
            "Preencher a tela:",
            [("stretch", "Esticar (sem bordas)"), ("crop", "Cortar"), ("bars", "Bordas pretas")],
        )
        self._add_launch_select("dlssPreset", "DLSS Preset:", [(x, x) for x in ("default", "M", "L", "K", "J", "E", "D", "C", "B", "A")])
        self._add_launch_opt_int("rtHoldFrames", "RT Hold Frames (vazio = padrão):", 0, 10000)
        self._add_launch_opt_float("mipBias", "Mip Bias (vazio = padrão):", -4.0, 4.0, 0.25)
        self._add_launch_select(
            "storageType",
            "Tipo de armazenamento (DirectStorage):",
            [("ssd", "SSD (padrão — leitura paralela)"), ("hdd", "HD (disco mecânico — anti-gargalo)")],
        )
        self._add_launch_opt_int("dstorageCacheGb", "DirectStorage Cache (GB, vazio = auto):", 0, 1024)
        self._add_launch_check("vramSaver", "Economia de VRAM (vramSaver)")
        self._add_launch_check("waterFix", "Correção de água/vidro (waterFix)")
        self.lbl_waterfix_hint = QLabel(
            "Aviso: com Economia de VRAM (vramSaver) ligada, waterFix não tem efeito (mantém economia de VRAM em 8 GB)."
        )
        self.lbl_waterfix_hint.setWordWrap(True)
        self.lbl_waterfix_hint.setStyleSheet("color: #e3b37a;")
        self.exec_form.addRow("", self.lbl_waterfix_hint)
        self.launch_widgets["vramSaver"][1].toggled.connect(lambda _c: self._refresh_waterfix_ui())
        self._add_launch_check("weatherFix", "Correção de clima (weatherFix)")
        self._add_launch_check("rtOff", "Luzes Sherex (experimental)")
        self.launch_widgets["rtOff"][1].setToolTip(LUZES_SHEREX_DEFAULT_DESC)
        self._add_launch_check("ultrawide", "Ultrawide (21:9 / 32:9)")
        self._add_launch_check("vsync", "VSync")
        self._add_launch_check("allowTearing", "Allow Tearing (VRR / Baixa latência)")
        self._add_launch_check("deferLists", "Defer Lists (tradução em threads)")
        self._add_launch_check("asyncCompute", "Async Compute (não recomendado em AMD)")
        self._add_launch_check("lazyPipelines", "Lazy Pipelines")
        self._add_launch_check("perfOverlay", "Overlay de desempenho (F9)")
        self._add_launch_check("ultimateEdition", "Ultimate Edition")
        self._add_launch_check("viceCityPack", "Vice City Pack")

        self.cmb_menu_lang = QComboBox()
        self.cmb_menu_lang.addItem("Automático (do PC)", "auto")
        self.cmb_menu_lang.addItem("Português (pt)", "pt")
        self.cmb_menu_lang.addItem("English (en)", "en")
        self.cmb_menu_lang.currentIndexChanged.connect(self._on_menu_lang_changed)
        self.exec_form.addRow("Idioma do menu F10 / notificações:", self.cmb_menu_lang)
        lay.addWidget(exec_box)

        # Controller options in config
        pad_box = QGroupBox("Controles e DualSense (launcher-config.json)")
        self.pad_form = QFormLayout(pad_box)
        self._add_launch_check_to(self.pad_form, "keyboardMouse", "Teclado e Mouse no jogador (LARP_MNK)")
        self._add_launch_select_to(
            self.pad_form,
            "prompts",
            "Ícones dos botões:",
            [("auto", "Automático"), ("playstation", "PlayStation"), ("xbox", "Xbox"), ("keys", "Teclado")],
        )
        self._add_launch_select_to(
            self.pad_form,
            "psPad",
            "Controle PlayStation (DualShock/DualSense):",
            [("auto", "Automático"), ("direct", "Direto (HID)"), ("remapper", "Remapper (Steam/DS4W)")],
        )
        self._add_launch_check_to(self.pad_form, "dsTriggers", "Gatilhos adaptativos DualSense")
        self._add_launch_select_to(
            self.pad_form,
            "dsTriggerStrength",
            "Força dos gatilhos:",
            [("strong", "Forte (PS5)"), ("medium", "Médio"), ("weak", "Fraco"), ("off", "Desligado")],
        )
        self._add_launch_select_to(
            self.pad_form,
            "dsLightbar",
            "Barra de luz DualSense:",
            [
                ("dynamic", "Dinâmica (jogo)"),
                ("off", "Desligada"),
                ("blue", "Azul"),
                ("red", "Vermelho"),
                ("amber", "Âmbar"),
                ("magenta", "Magenta"),
                ("white", "Branco"),
            ],
        )
        self._add_launch_check_to(self.pad_form, "dsHaptics", "Hápticos DualSense (USB)")
        lay.addWidget(pad_box)

        # Collapsible Experimental on Linux section
        self.btn_toggle_exp = QPushButton("▸ Experimental no Linux (recursos novos testados no Windows)")
        self.btn_toggle_exp.setCheckable(True)
        self.btn_toggle_exp.toggled.connect(self._toggle_experimental)
        lay.addWidget(self.btn_toggle_exp)

        self.exp_box = QGroupBox("Experimental no Linux")
        self.exp_box.setVisible(False)
        exp_lay = QVBoxLayout(self.exp_box)
        warn = QFrame()
        warn.setObjectName("WarningFrame")
        warn_lay = QVBoxLayout(warn)
        lbl_warn = QLabel(
            "Aviso: estas opções vêm desligadas no Linux por padrão e só foram exercitadas no Windows. "
            "Opções exclusivas de driver Windows (Anti-Lag 2 e Tela cheia exclusiva RSR) ficam ocultas e travadas em false."
        )
        lbl_warn.setWordWrap(True)
        warn_lay.addWidget(lbl_warn)
        exp_lay.addWidget(warn)
        self.exp_form = QFormLayout()
        self._add_launch_check_to(self.exp_form, "trueKeys", "TrueKeys (teclado/mouse nativo)")
        self._add_launch_check_to(self.exp_form, "lafyMusic", "Lafy Music (rádio customizada)")
        self._add_launch_check_to(self.exp_form, "kerosene", "Kerosene (mod menu)")
        self._add_launch_check_to(self.exp_form, "useMfgUnlocker", "XeMFG / MFG Unlocker (OptiScaler)")
        self._add_launch_spin_to(self.exp_form, "xemfgFrames", "XeMFG Multiplicador (2-6):", 2, 6)
        self._add_launch_check_to(self.exp_form, "xemfgNvidia", "XeSS FG 2x-6x em NVIDIA")
        self._add_launch_select_to(
            self.exp_form,
            "dlssInt8",
            "DLSS INT8:",
            [(x, x) for x in ("off", "auto-precision", "auto-performance", "m-int8", "m-perf", "l-int8", "l-perf")],
        )
        exp_lay.addLayout(self.exp_form)
        lay.addWidget(self.exp_box)

        # bindings.ini editor
        bind_box = QGroupBox("Mapeamento de teclas (bindings.ini)")
        bind_lay = QVBoxLayout(bind_box)
        self.lbl_bindings_path = QLabel("bindings.ini: ...")
        self.lbl_bindings_path.setStyleSheet("color: #b7a8a0;")
        bind_lay.addWidget(self.lbl_bindings_path)

        bind_form = QFormLayout()
        self.spn_bind_sens = QDoubleSpinBox()
        self.spn_bind_sens.setRange(0.005, 5.0)
        self.spn_bind_sens.setDecimals(4)
        self.spn_bind_sens.setSingleStep(0.01)
        self.spn_bind_sens.valueChanged.connect(lambda _v: self._schedule_save(self._tmr_save_bindings, 250))
        self.spn_bind_aim = QDoubleSpinBox()
        self.spn_bind_aim.setRange(0.00005, 0.05)
        self.spn_bind_aim.setDecimals(5)
        self.spn_bind_aim.setSingleStep(0.0001)
        self.spn_bind_aim.valueChanged.connect(lambda _v: self._schedule_save(self._tmr_save_bindings, 250))
        self.chk_bind_native_aim = QCheckBox("Mira 1:1 nativa (NativeAim)")
        self.chk_bind_native_aim.toggled.connect(lambda _c: self._schedule_save(self._tmr_save_bindings, 0))
        self.chk_bind_invert_y = QCheckBox("Inverter eixo Y (InvertY)")
        self.chk_bind_invert_y.toggled.connect(lambda _c: self._schedule_save(self._tmr_save_bindings, 0))
        self.chk_bind_menu_mouse = QCheckBox("Mouse nos menus (MenuMouse)")
        self.chk_bind_menu_mouse.toggled.connect(lambda _c: self._schedule_save(self._tmr_save_bindings, 0))
        self.chk_bind_kbd_driving = QCheckBox("Direção no teclado (KeyboardDriving)")
        self.chk_bind_kbd_driving.toggled.connect(lambda _c: self._schedule_save(self._tmr_save_bindings, 0))
        self.chk_bind_native_actions = QCheckBox("Ações nativas (NativeActions)")
        self.chk_bind_native_actions.toggled.connect(lambda _c: self._schedule_save(self._tmr_save_bindings, 0))
        self.chk_bind_wheel_weapon = QCheckBox("Roda de armas (WheelWeaponSwitch)")
        self.chk_bind_wheel_weapon.toggled.connect(lambda _c: self._schedule_save(self._tmr_save_bindings, 0))

        self.cmb_bind_prompts = QComboBox()
        for val in ("auto", "keys", "xbox", "playstation"):
            self.cmb_bind_prompts.addItem(val, val)
        self.cmb_bind_prompts.currentIndexChanged.connect(lambda _i: self._schedule_save(self._tmr_save_bindings, 0))
        self.cmb_bind_autocenter = QComboBox()
        for val in ("auto", "off", "on"):
            self.cmb_bind_autocenter.addItem(val, val)
        self.cmb_bind_autocenter.currentIndexChanged.connect(lambda _i: self._schedule_save(self._tmr_save_bindings, 0))
        self.cmb_bind_sprint = QComboBox()
        for val in ("tap", "hold", "click", "holda"):
            self.cmb_bind_sprint.addItem(val, val)
        self.cmb_bind_sprint.currentIndexChanged.connect(lambda _i: self._schedule_save(self._tmr_save_bindings, 0))

        bind_form.addRow("Sensibilidade (Sensitivity):", self.spn_bind_sens)
        bind_form.addRow("Sensibilidade de mira (AimSensitivity):", self.spn_bind_aim)
        bind_form.addRow("", self.chk_bind_native_aim)
        bind_form.addRow("", self.chk_bind_invert_y)
        bind_form.addRow("", self.chk_bind_menu_mouse)
        bind_form.addRow("", self.chk_bind_kbd_driving)
        bind_form.addRow("", self.chk_bind_native_actions)
        bind_form.addRow("", self.chk_bind_wheel_weapon)
        bind_form.addRow("Prompts (bindings.ini):", self.cmb_bind_prompts)
        bind_form.addRow("Auto-centralizar veículo:", self.cmb_bind_autocenter)
        bind_form.addRow("Modo de Corrida (SprintMode):", self.cmb_bind_sprint)
        bind_lay.addLayout(bind_form)

        self.tbl_bindings = QTableWidget(0, 2)
        self.tbl_bindings.setHorizontalHeaderLabels(["Ação", "Teclas (separadas por vírgula)"])
        self.tbl_bindings.horizontalHeader().setSectionResizeMode(0, QHeaderView.ResizeMode.ResizeToContents)
        self.tbl_bindings.horizontalHeader().setSectionResizeMode(1, QHeaderView.ResizeMode.Stretch)
        self.tbl_bindings.setMinimumHeight(260)
        self.tbl_bindings.itemChanged.connect(lambda _item: self._schedule_save(self._tmr_save_bindings, 200))
        bind_lay.addWidget(self.tbl_bindings)

        bind_btns = QHBoxLayout()
        self.btn_classic_pc_bind = QPushButton("Aplicar Classic PC (padrão Windows)")
        self.btn_classic_pc_bind.setObjectName("AccentButton")
        self.btn_classic_pc_bind.setToolTip(
            "Aplica o layout Classic PC do launcher Windows: LT = Mouse2, A = Space/Enter, "
            "LS = Shift, B = Ctrl/Backspace, X = B, Y = F, DpadRight = E/Right, InvertY = 0 e ativa LARP_MNK=1."
        )
        self.btn_classic_pc_bind.clicked.connect(self._apply_classic_pc_bindings)
        bind_btns.addWidget(self.btn_classic_pc_bind)

        self.btn_reset_bind = QPushButton("Restaurar Padrão Sherex/VODKA")
        self.btn_reset_bind.clicked.connect(self._reset_bindings)
        bind_btns.addWidget(self.btn_reset_bind)
        bind_btns.addStretch(1)
        bind_lay.addLayout(bind_btns)
        lay.addWidget(bind_box)

        scroll.setWidget(content)
        outer.addWidget(scroll, 1)
        self.tabs.addTab(tab, "Execução e Controles")

    def _build_tab_env(self) -> None:
        tab = QWidget()
        scroll = QScrollArea()
        scroll.setWidgetResizable(True)
        scroll.setHorizontalScrollBarPolicy(Qt.ScrollBarPolicy.ScrollBarAlwaysOff)
        content = QWidget()
        lay = QVBoxLayout(content)

        # Proton + Fullscreen
        proton_box = QGroupBox("Proton e Tela cheia (Linux)")
        proton_form = QFormLayout(proton_box)
        proton_form.setFieldGrowthPolicy(QFormLayout.FieldGrowthPolicy.ExpandingFieldsGrow)
        row_p = QHBoxLayout()
        self.cmb_proton = QComboBox()
        self.cmb_proton.setEditable(True)
        self.cmb_proton.setSizeAdjustPolicy(QComboBox.SizeAdjustPolicy.AdjustToMinimumContentsLengthWithIcon)
        self.cmb_proton.setMinimumContentsLength(24)
        self.cmb_proton.setSizePolicy(QSizePolicy.Policy.Expanding, QSizePolicy.Policy.Fixed)
        self.cmb_proton.currentIndexChanged.connect(lambda _i: self._schedule_save(self._tmr_save_linux_prefs, 0))
        self.cmb_proton.editTextChanged.connect(lambda _t: self._schedule_save(self._tmr_save_linux_prefs, 450))
        self.btn_browse_proton = QPushButton("Pasta...")
        self.btn_browse_proton.clicked.connect(self._browse_proton)
        self.btn_refresh_proton = QPushButton("Detectar")
        self.btn_refresh_proton.clicked.connect(self._populate_protons)
        row_p.addWidget(self.cmb_proton, 1)
        row_p.addWidget(self.btn_browse_proton)
        row_p.addWidget(self.btn_refresh_proton)
        proton_form.addRow("GE-Proton (mín. 11-16+):", row_p)

        row_proton_install = QHBoxLayout()
        self.btn_install_proton = QPushButton("Instalar GE-Proton recomendado")
        self.btn_install_proton.setObjectName("AccentButton")
        self.btn_install_proton.setToolTip(
            "Baixa a última versão estável oficial do GE-Proton "
            "(GloriousEggroll/proton-ge-custom, mín. 11-16+), verifica o "
            "SHA-512, instala em ~/.local/share/Steam/compatibilitytools.d "
            "e já deixa selecionada acima. Depois de instalar, as versões anteriores do GE-Proton são removidas da pasta."
        )
        self.btn_install_proton.clicked.connect(
            lambda: self._install_proton_latest(auto=False)
        )
        row_proton_install.addWidget(self.btn_install_proton)
        row_proton_install.addStretch(1)
        proton_form.addRow("", row_proton_install)

        self.chk_proton_auto = QCheckBox(
            "Sempre instalar a última versão disponível"
        )
        self.chk_proton_auto.setToolTip(
            "Ligada, verifica e instala automaticamente a última versão "
            "estável do GE-Proton ao abrir o launcher e antes de Jogar/"
            "Preparar shaders (também pelo wrapper/Heroic). Se estiver "
            "offline, segue com o Proton já instalado."
        )
        self.chk_proton_auto.toggled.connect(self._on_proton_auto_toggled)
        proton_form.addRow("", self.chk_proton_auto)

        self.lbl_proton_status = QLabel("")
        self.lbl_proton_status.setStyleSheet("color: #b7a8a0;")
        self.lbl_proton_status.setWordWrap(True)
        proton_form.addRow("", self.lbl_proton_status)

        self.chk_fullscreen = QCheckBox("Tela cheia automática via sherex-fullscreen.py (EWMH, lançamento direto e Heroic)")
        self.chk_fullscreen.toggled.connect(lambda _c: self._schedule_save(self._tmr_save_linux_prefs, 0))
        proton_form.addRow("", self.chk_fullscreen)
        lay.addWidget(proton_box)

        # Diagnostics
        diag_box = QGroupBox("Diagnóstico do ambiente Linux")
        diag_lay = QVBoxLayout(diag_box)
        self.lbl_diag = QPlainTextEdit()
        self.lbl_diag.setReadOnly(True)
        self.lbl_diag.setMaximumHeight(160)
        diag_lay.addWidget(self.lbl_diag)
        diag_btns = QHBoxLayout()
        btn_refresh_diag = QPushButton("Atualizar Diagnóstico")
        btn_refresh_diag.clicked.connect(self._refresh_diagnostics)
        btn_run_setup = QPushButton("Executar --setup (Prefixo + d3dcompiler_47.dll)")
        btn_run_setup.clicked.connect(self._run_setup)
        diag_btns.addWidget(btn_refresh_diag)
        diag_btns.addWidget(btn_run_setup)
        diag_btns.addStretch(1)
        diag_lay.addLayout(diag_btns)
        lay.addWidget(diag_box)

        # Verified Runtimes (FSR, XeSS, MFG, D3D12, etc.)
        rt_box = QGroupBox("Runtimes verificados (FSR, XeSS, MFG-Unlocker, D3D12)")
        rt_outer = QVBoxLayout(rt_box)
        rt_top = QHBoxLayout()
        lbl_rt_hint = QLabel(
            "Pacotes oficiais baixados com verificação SHA-256 para a pasta raiz do port."
        )
        lbl_rt_hint.setStyleSheet("color: #b7a8a0;")
        lbl_rt_hint.setWordWrap(True)
        self.btn_refresh_runtimes = QPushButton("Reverificar")
        self.btn_refresh_runtimes.clicked.connect(self._refresh_runtimes)
        rt_top.addWidget(lbl_rt_hint, 1)
        rt_top.addWidget(self.btn_refresh_runtimes)
        rt_outer.addLayout(rt_top)

        self.runtimes_lay = QVBoxLayout()
        rt_outer.addLayout(self.runtimes_lay)
        lay.addWidget(rt_box)

        # Paths
        paths_box = QGroupBox("Caminhos (launcher-config.json)")
        paths_form = QFormLayout(paths_box)
        paths_form.setFieldGrowthPolicy(QFormLayout.FieldGrowthPolicy.ExpandingFieldsGrow)
        for key, label, is_file in [
            ("gameDir", "Pasta do jogo (gameDir):", False),
            ("larpExe", "Executável VODKA (larpExe):", True),
            ("dataDir", "Dados / Saves (dataDir):", False),
            ("cacheDir", "Cache de shaders (cacheDir):", False),
            ("bindings", "Arquivo bindings.ini (opcional):", True),
            ("shaderReplace", "Pasta shaderReplace (opcional):", False),
        ]:
            row = QHBoxLayout()
            edit = QLineEdit()
            edit.editingFinished.connect(lambda: self._save_paths(silent=True))
            btn = QPushButton("...")
            btn.setMaximumWidth(40)
            btn.clicked.connect(lambda _=False, k=key, f=is_file: self._browse_path(k, f))
            row.addWidget(edit, 1)
            row.addWidget(btn)
            self.path_widgets[key] = edit
            paths_form.addRow(label, row)

        lay.addWidget(paths_box)

        # Maintenance
        maint_box = QGroupBox("Manutenção e Atalhos")
        maint_grid = QGridLayout(maint_box)
        btn_clean_cache = QPushButton("Limpar cache de shaders (preserva saves)")
        btn_clean_cache.clicked.connect(self._on_clean_cache)
        btn_open_saves = QPushButton("Abrir pasta de saves")
        btn_open_saves.clicked.connect(self._open_saves_dir)
        btn_open_logs = QPushButton("Abrir pasta de logs")
        btn_open_logs.clicked.connect(self._open_logs_dir)
        self.btn_desktop = QPushButton("Criar atalho no menu (.desktop)")
        self.btn_desktop.clicked.connect(self._toggle_desktop_entry)
        self.btn_remove_truekeys = QPushButton("Remover TrueKeys da pasta do jogo")
        self.btn_remove_truekeys.setToolTip(
            "Restaura o loader original do jogo se o TrueKeys tiver ficado na pasta compartilhada (preserva truekeys.ini)."
        )
        self.btn_remove_truekeys.clicked.connect(self._on_remove_truekeys_clicked)

        maint_grid.addWidget(btn_clean_cache, 0, 0)
        maint_grid.addWidget(self.btn_desktop, 0, 1)
        maint_grid.addWidget(btn_open_saves, 1, 0)
        maint_grid.addWidget(btn_open_logs, 1, 1)
        maint_grid.addWidget(self.btn_remove_truekeys, 2, 0, 1, 2)
        lay.addWidget(maint_box)

        lay.addStretch(1)
        scroll.setWidget(content)
        outer = QVBoxLayout(tab)
        outer.addWidget(scroll)
        self.tabs.addTab(tab, "Ambiente e Manutenção")

    def _build_tab_console(self) -> None:
        tab = QWidget()
        lay = QVBoxLayout(tab)

        bar = QHBoxLayout()
        bar.addWidget(QLabel("Filtro:"))
        self.txt_log_filter = QLineEdit()
        self.txt_log_filter.setPlaceholderText("Filtrar linhas exibidas...")
        self.txt_log_filter.textChanged.connect(self._apply_log_filter)
        self.chk_autoscroll = QCheckBox("Auto-scroll")
        self.chk_autoscroll.setChecked(True)
        btn_copy = QPushButton("Copiar")
        btn_copy.clicked.connect(self._copy_console)
        btn_clear = QPushButton("Limpar")
        btn_clear.clicked.connect(self._clear_console)
        btn_open = QPushButton("Abrir arquivo de log")
        btn_open.clicked.connect(self._open_latest_log)
        bar.addWidget(self.txt_log_filter, 1)
        bar.addWidget(self.chk_autoscroll)
        bar.addWidget(btn_copy)
        bar.addWidget(btn_clear)
        bar.addWidget(btn_open)
        lay.addLayout(bar)

        self.console_lines: list[str] = []
        self.txt_console = QPlainTextEdit()
        self.txt_console.setReadOnly(True)
        mono = QFont("Monospace")
        mono.setStyleHint(QFont.StyleHint.TypeWriter)
        self.txt_console.setFont(mono)
        lay.addWidget(self.txt_console, 1)

        self.tabs.addTab(tab, "Console")

    # ------------------------------------------------------------------
    # Launch option widget builders
    # ------------------------------------------------------------------

    def _add_launch_check(self, key: str, label: str) -> None:
        self._add_launch_check_to(self.exec_form, key, label)

    def _add_launch_check_to(self, form: QFormLayout, key: str, label: str) -> None:
        chk = QCheckBox(label)
        chk.toggled.connect(lambda _c: self._schedule_save(self._tmr_save_launch, 0))
        self.launch_widgets[key] = ("bool", chk)
        form.addRow("", chk)

    def _add_launch_select(self, key: str, label: str, choices: list[tuple[str, str]]) -> None:
        self._add_launch_select_to(self.exec_form, key, label, choices)

    def _add_launch_select_to(self, form: QFormLayout, key: str, label: str, choices: list[tuple[str, str]]) -> None:
        cmb = QComboBox()
        for val, text in choices:
            cmb.addItem(text, val)
        cmb.currentIndexChanged.connect(lambda _i: self._schedule_save(self._tmr_save_launch, 0))
        self.launch_widgets[key] = ("select", cmb)
        form.addRow(label, cmb)

    def _add_launch_spin(self, key: str, label: str, min_v: int, max_v: int) -> None:
        self._add_launch_spin_to(self.exec_form, key, label, min_v, max_v)

    def _add_launch_spin_to(self, form: QFormLayout, key: str, label: str, min_v: int, max_v: int) -> None:
        spn = QSpinBox()
        spn.setRange(min_v, max_v)
        spn.valueChanged.connect(lambda _v: self._schedule_save(self._tmr_save_launch, 250))
        self.launch_widgets[key] = ("int", spn)
        form.addRow(label, spn)

    def _add_launch_opt_int(self, key: str, label: str, min_v: int, max_v: int) -> None:
        edit = QLineEdit()
        edit.setPlaceholderText(f"vazio = automático ({min_v}..{max_v})")
        edit.textChanged.connect(lambda _t: self._schedule_save(self._tmr_save_launch, 450))
        edit.editingFinished.connect(lambda: self._schedule_save(self._tmr_save_launch, 0))
        self.launch_widgets[key] = ("opt_int", edit)
        self.exec_form.addRow(label, edit)

    def _add_launch_opt_float(self, key: str, label: str, min_v: float, max_v: float, _step: float) -> None:
        edit = QLineEdit()
        edit.setPlaceholderText(f"vazio = padrão ({min_v}..{max_v})")
        edit.textChanged.connect(lambda _t: self._schedule_save(self._tmr_save_launch, 450))
        edit.editingFinished.connect(lambda: self._schedule_save(self._tmr_save_launch, 0))
        self.launch_widgets[key] = ("opt_float", edit)
        self.exec_form.addRow(label, edit)

    # ------------------------------------------------------------------
    # Data population from `sherex-plan bootstrap`
    # ------------------------------------------------------------------

    def _load_bootstrap(self) -> None:
        try:
            plan_bin = Path(self.paths["plan_bin"])
            if not plan_bin.is_file() or not os.access(plan_bin, os.X_OK):
                raise RuntimeError(
                    "sherex-plan não encontrado. Compile com "
                    "'cargo build --release --locked --manifest-path tools/sherex-plan/Cargo.toml' "
                    "(requer cargo) ou defina SHEREX_PLAN_BIN apontando para o binário."
                )
            self._ensure_initial_config()
            args = [
                "bootstrap",
                "--config",
                str(self.paths["cfg"]),
                "--root",
                str(self.paths["root"]),
                "--base",
                str(self.paths["base"]),
            ]
            self.bootstrap = self._run_plan_sync(args)
        except Exception as exc:
            self._log_console(f"Erro ao executar sherex-plan bootstrap: {exc}")
            if not self.smoke_test:
                QMessageBox.critical(self, "Erro de inicialização", str(exc))
            return

        try:
            self._migrate_sherex_profile()
        except Exception as exc:
            self._log_console(f"Aviso ao migrar perfil gráfico: {exc}")

        seeded_xess = False
        cur_settings = self.bootstrap.get("settings", {})
        if (
            cur_settings.get("frame_generator", "default") == "default"
            and cur_settings.get("frame_generation", "default") == "default"
        ):
            try:
                res = self._run_plan_sync([
                    "settings",
                    "--config",
                    str(self.paths["cfg"]),
                    "--data-dir",
                    str(self._data_dir()),
                    "--set",
                    "upscaler=fsr",
                    "--set",
                    "upscaler_mode=quality",
                    "--set",
                    "frame_generation=2x",
                    "--set",
                    "frame_generator=xess",
                ])
                self.bootstrap["settings"] = res.get("values", cur_settings)
                seeded_xess = True
                self._log_console(
                    "Sherex UI: configuração inicial oficial aplicada (FSR Qualidade + XeSS FG 2× / LARP_XESS_FG=2)."
                )
            except Exception as exc:
                self._log_console(f"Aviso ao aplicar padrão XeSS 2× inicial: {exc}")

        seeded_classic_pc = False
        if not self.bootstrap.get("bindings", {}).get("exists", False):
            try:
                res = self._run_plan_sync(
                    ["bindings", "--config", str(self.paths["cfg"]), "--input", "-"],
                    stdin_text=json.dumps(CLASSIC_PC_BINDINGS),
                )
                self.bootstrap["bindings"] = res
                seeded_classic_pc = True
                self._log_console(
                    "Sherex UI: perfil Classic PC (padrão Windows) aplicado no bindings.ini inicial."
                )
            except Exception as exc:
                self._log_console(f"Aviso ao aplicar Classic PC inicial: {exc}")

        if not self.smoke_test:
            ensure_optiscaler_fsr4_guard(self.paths["root"])
            if not bool(self.bootstrap.get("config", {}).get("launch", {}).get("trueKeys", False)):
                try:
                    tk_res = cleanup_truekeys_in_game_dir(self._game_dir())
                    if tk_res != "off":
                        self._log_console(f"TrueKeys: {tk_res}")
                except Exception as exc:
                    self._log_console(f"Aviso ao limpar TrueKeys: {exc}")

        self._populate_from_bootstrap()
        if seeded_xess or seeded_classic_pc:
            reason = "XeSS 2x e Classic PC iniciais" if (seeded_xess and seeded_classic_pc) else (
                "XeSS 2x padrão inicial" if seeded_xess else "Classic PC inicial"
            )
            self._maybe_auto_sync_heroic(reason)

    def _populate_from_bootstrap(self) -> None:
        self._syncing_ui = True
        try:
            b = self.bootstrap
            ver = str(b.get("installedVersion", "?")).strip()
            ed = b.get("installedEdition", "amd").upper()
            app_ver = b.get("appVersion", "?")
            if ver and ver != "?":
                prev_ver = str(self.prefs.get("lastInstalledVersion") or "").strip()
                if not prev_ver:
                    self.prefs["lastInstalledVersion"] = ver
                    if not self.smoke_test:
                        self._save_prefs()
                elif prev_ver != ver:
                    self.prefs["lastInstalledVersion"] = ver
                    self.prefs["shadersRequired"] = True
                    self.prefs["shadersRequiredVersion"] = ver
                    if not self.smoke_test:
                        self._save_prefs()
                    self._log_console(
                        f"Sherex UI: versão alterada ({prev_ver} -> {ver}); atualização de shaders marcada como obrigatória."
                    )
            sync_ver = str(self.launcher_sync.get("version") or DEFAULT_LAUNCHER_PORT_VERSION)
            sync_branch = str(self.launcher_sync.get("branch") or "")
            self.lbl_title.setText(f"Sherex {ed} — Launcher Linux v{sync_ver}")
            self.lbl_subtitle.setText(f"Raiz: {self.paths['root']}")
            self.lbl_upd_status.setText(f"Instalado: Sherex {ed} v{ver} (planejador v{app_ver})")
            if sync_branch:
                commit_short = str(self.launcher_sync.get("commit") or "")[:8]
                suffix = f" · {commit_short}" if commit_short else ""
                self.lbl_launcher_upd.setText(f"Launcher Linux: v{sync_ver} (sincronizado com {sync_branch}{suffix})")
            else:
                self.lbl_launcher_upd.setText(f"Launcher Linux: v{sync_ver} (port local)")

            # Hardware
            hw = b.get("hardware", {})
            self.lbl_hw_gpu.setText(str(hw.get("gpu") or "Não detectada"))
            self.lbl_hw_vram.setText(format_bytes(int(hw.get("vramBytes") or 0)))
            self.lbl_hw_ram.setText(format_bytes(int(hw.get("ramBytes") or 0)))
            self.lbl_hw_cores.setText(str(hw.get("logicalCores", "?")))
            self.lbl_hw_os.setText(str(hw.get("os", "Linux")))

            # Presets
            self._refresh_preset_ui()

            # Update controls
            cfg = b.get("config", {})
            launch = cfg.get("launch", {})
            ch_idx = self.cmb_channel.findData(launch.get("updateChannel", "stable"))
            self.cmb_channel.blockSignals(True)
            if ch_idx >= 0:
                self.cmb_channel.setCurrentIndex(ch_idx)
            self.cmb_channel.blockSignals(False)

            self.chk_auto_update.blockSignals(True)
            self.chk_auto_update.setChecked(bool(launch.get("autoUpdate", True)))
            self.chk_auto_update.blockSignals(False)

            self.chk_notify.blockSignals(True)
            self.chk_notify.setChecked(self._notify_enabled())
            self.chk_notify.blockSignals(False)

            # Graphics tab (definitions + settings)
            self._rebuild_graphics_form()

            # Resolution choices in Execution tab from definitions
            res_choices = [("default", "Padrão (do jogo/monitor)")]
            for d in b.get("definitions", []):
                if d.get("key") == "resolution":
                    for c in d.get("choices", []):
                        res_choices.append((c, c))
                    break
            _, res_cmb = self.launch_widgets["resolution"]
            res_cmb.clear()
            for val, text in res_choices:
                res_cmb.addItem(text, val)

            # Populate launch options
            for key, (kind, widget) in self.launch_widgets.items():
                val = launch.get(key)
                if kind == "bool":
                    widget.setChecked(bool(val))
                elif kind == "select":
                    idx = widget.findData(val)
                    if idx >= 0:
                        widget.setCurrentIndex(idx)
                elif kind == "int":
                    if val is not None:
                        widget.setValue(int(val))
                elif kind in ("opt_int", "opt_float"):
                    widget.setText("" if val is None else str(val))

            lang_idx = self.cmb_menu_lang.findData(self._lang_pref())
            if lang_idx >= 0:
                self.cmb_menu_lang.setCurrentIndex(lang_idx)

            # Populate bindings
            self._populate_bindings(b.get("bindings", {}))

            # Populate paths & Linux prefs
            paths_cfg = cfg.get("paths", {})
            for key, edit in self.path_widgets.items():
                edit.setText(str(paths_cfg.get(key, "")))
            self.txt_game_dir.blockSignals(True)
            self.txt_game_dir.setText(str(paths_cfg.get("gameDir", "")))
            self.txt_game_dir.blockSignals(False)
            self._update_game_dir_status()

            self._populate_protons()
            self.chk_proton_auto.setChecked(self._proton_auto_update_enabled())
            self._refresh_proton_status()
            self.chk_fullscreen.setChecked(bool(self.prefs.get("fullscreen", True)))
            self.chk_auto_sync_heroic.setChecked(bool(self.prefs.get("autoSyncHeroic", True)))
            synced_controls = self.launcher_sync.get("controls", {})
            if isinstance(synced_controls, dict):
                rt_meta = synced_controls.get("rtOff")
                if isinstance(rt_meta, dict) and "rtOff" in self.launch_widgets:
                    rt_chk = self.launch_widgets["rtOff"][1]
                    if rt_meta.get("label"):
                        rt_chk.setText(str(rt_meta["label"]))
                    if rt_meta.get("description"):
                        rt_chk.setToolTip(str(rt_meta["description"]))
            self._update_desktop_button_text()
            self._populate_quick_graphics()
            self._populate_runtimes()
            self._refresh_heroic_status()
            self._refresh_xess_ui()
            self._refresh_storage_ui()
            self._refresh_waterfix_ui()
            self._refresh_shaders_required_ui()
        finally:
            self._syncing_ui = False

    def _setting_choice_label(self, choice: str) -> str:
        return SETTING_VALUE_LABELS.get(choice, choice)

    def _make_setting_combo(self, definition: dict[str, Any], cur: str) -> QComboBox:
        desc = definition.get("description", "")
        default_detail = definition.get("defaultDetail")
        cmb = QComboBox()
        cmb.addItem(f"Padrão ({default_detail})" if default_detail else "Padrão", "default")
        for choice in definition.get("choices", []):
            cmb.addItem(self._setting_choice_label(choice), choice)
        idx = cmb.findData(cur)
        if idx >= 0:
            cmb.setCurrentIndex(idx)
        cmb.setToolTip(desc)
        return cmb

    def _rebuild_graphics_form(self) -> None:
        prev_sync = self._syncing_ui
        self._syncing_ui = True
        try:
            self._rebuild_graphics_form_inner()
        finally:
            self._syncing_ui = prev_sync
        self._apply_language()

    def _rebuild_graphics_form_inner(self) -> None:
        while self.graphics_layout.count():
            item = self.graphics_layout.takeAt(0)
            w = item.widget()
            if w is not None:
                w.deleteLater()
        self.setting_widgets.clear()

        self.lbl_settings_path.setText(
            f"settings.ini: {self.bootstrap.get('settingsPath', '')} (salva automaticamente)"
        )
        values = self.bootstrap.get("settings", {})
        launch = self.bootstrap.get("config", {}).get("launch", {})
        defs = [d for d in self.bootstrap.get("definitions", []) if not d.get("launchOnly", False)]
        defs_by_key = {d["key"]: d for d in defs}

        # Dedicated Upscaling & Frame Generation card (mirrors Windows Upscaling & Frame Gen tab)
        up_box = QGroupBox("Upscaling e Frame Generation")
        up_lay = QVBoxLayout(up_box)

        rec_frame = QFrame()
        rec_frame.setObjectName("BannerFrame")
        rec_lay = QHBoxLayout(rec_frame)
        lbl_rec = QLabel(
            "<b>Configuração recomendada (padrão oficial AMD):</b> FSR Qualidade + Intel XeSS Frame Generation 2× "
            "(envia <code>LARP_XESS_FG=2</code> ao jogo e ao Heroic; usa o runtime em <code>xess/</code>)."
        )
        lbl_rec.setWordWrap(True)
        self.btn_apply_recommended_fg = QPushButton("Aplicar XeSS 2× (padrão)")
        self.btn_apply_recommended_fg.setObjectName("AccentButton")
        self.btn_apply_recommended_fg.clicked.connect(self._apply_recommended_xess_2x)
        rec_lay.addWidget(lbl_rec, 1)
        rec_lay.addWidget(self.btn_apply_recommended_fg)
        up_lay.addWidget(rec_frame)

        up_form = QFormLayout()
        up_form.setFieldGrowthPolicy(QFormLayout.FieldGrowthPolicy.ExpandingFieldsGrow)
        for key in UPSCALING_SETTING_KEYS:
            d = defs_by_key.get(key)
            if not d:
                continue
            cmb = self._make_setting_combo(d, values.get(key, "default"))
            cmb.currentIndexChanged.connect(self._on_upscaling_form_changed)
            self.setting_widgets[key] = cmb
            lbl = QLabel(f"{d.get('label', key)}:")
            lbl.setToolTip(d.get("description", ""))
            up_form.addRow(lbl, cmb)
        up_lay.addLayout(up_form)

        xemfg_frame = QFrame()
        xemfg_frame.setObjectName("WarningFrame")
        xemfg_lay = QHBoxLayout(xemfg_frame)
        lbl_xemfg = QLabel(
            "<b>XeSS acima de 2× (XeMFG via OptiScaler, experimental):</b> "
            "o OptiScaler v10 carrega o MFG-Unlocker para desbloquear XeSS FG de 2× a 6× na AMD "
            "(só testado no Windows; requer runtime Intel XeSS 3.0.2)."
        )
        lbl_xemfg.setWordWrap(True)
        self.chk_gfx_xemfg = QCheckBox("Ativar XeMFG")
        self.chk_gfx_xemfg.setChecked(bool(launch.get("useMfgUnlocker", False)))
        self.chk_gfx_xemfg.toggled.connect(self._on_gfx_xemfg_changed)

        self.cmb_gfx_xemfg_frames = QComboBox()
        for n in range(2, 7):
            self.cmb_gfx_xemfg_frames.addItem(f"{n}×", n)
        x_idx = self.cmb_gfx_xemfg_frames.findData(int(launch.get("xemfgFrames", 3) or 3))
        if x_idx >= 0:
            self.cmb_gfx_xemfg_frames.setCurrentIndex(x_idx)
        self.cmb_gfx_xemfg_frames.setEnabled(self.chk_gfx_xemfg.isChecked())
        self.cmb_gfx_xemfg_frames.currentIndexChanged.connect(self._on_gfx_xemfg_changed)

        self.btn_install_xess_gfx = QPushButton("Instalar XeSS 3.0.2")
        self.btn_install_xess_gfx.clicked.connect(lambda: self._install_runtime("xess"))

        xemfg_lay.addWidget(lbl_xemfg, 1)
        xemfg_lay.addWidget(self.chk_gfx_xemfg)
        xemfg_lay.addWidget(self.cmb_gfx_xemfg_frames)
        xemfg_lay.addWidget(self.btn_install_xess_gfx)
        up_lay.addWidget(xemfg_frame)
        self.graphics_layout.addWidget(up_box)

        basic_box = QGroupBox("Opções principais")
        basic_form = QFormLayout(basic_box)
        adv_box = QGroupBox("Avançado")
        adv_form = QFormLayout(adv_box)

        for d in defs:
            key = d["key"]
            if key in UPSCALING_SETTING_KEYS:
                continue
            label = d.get("label", key)
            desc = d.get("description", "")
            cmb = self._make_setting_combo(d, values.get(key, "default"))
            cmb.currentIndexChanged.connect(
                lambda _i=0, k=key, w=cmb: self._on_single_setting_changed(k, w)
            )
            self.setting_widgets[key] = cmb

            target_form = adv_form if d.get("advanced", False) else basic_form
            lbl = QLabel(f"{label}:")
            lbl.setToolTip(desc)
            target_form.addRow(lbl, cmb)

        self.graphics_layout.addWidget(basic_box)
        self.graphics_layout.addWidget(adv_box)
        self.graphics_layout.addStretch(1)
        self._apply_upscaling_dimming()

    def _refresh_heroic_status(self) -> None:
        existing = detect_heroic_entry(self.paths["root"], self._heroic_title())
        if existing is not None:
            self.btn_heroic.setText("Atualizar jogo no Heroic")
            self.lbl_heroic_status.setText(
                "Atalho detectado no Heroic (execução direta via sherex-linux.sh — igual ao botão Jogar)."
            )
        else:
            self.btn_heroic.setText("Criar jogo no Heroic Games Launcher")
            self.lbl_heroic_status.setText("Nenhum atalho no Heroic criado ainda.")

    def _on_auto_sync_heroic_toggled(self, checked: bool) -> None:
        if self._syncing_ui:
            return
        self.prefs["autoSyncHeroic"] = bool(checked)
        self._save_prefs()
        self._log_console(
            f"Sincronização automática com o Heroic {'ativada' if checked else 'desativada'}."
        )
        if checked:
            self._maybe_auto_sync_heroic("ativação da sincronização")

    def _heroic_plan_args(self, notify: bool) -> list[str]:
        args = [
            "add-heroic",
            "--platform",
            "linux",
            "--title",
            self._heroic_title(),
            "--executable",
            str(self.paths["wrapper"]),
            "--config",
            str(self.paths["cfg"]),
            "--root",
            str(self.paths["root"]),
            "--base",
            str(self.paths["base"]),
            "--game-dir",
            str(self._game_dir()),
            "--data-dir",
            str(self._data_dir()),
            "--cache-dir",
            str(self._cache_dir()),
            "--lang",
            self._lang(),
        ]
        existing = detect_heroic_entry(self.paths["root"], self._heroic_title())
        if existing is not None:
            existing_app = str(existing[1].get("app_name") or "").strip()
            if existing_app:
                args.extend(["--app-name", existing_app])
        cover_path = self.paths["root"] / "heroic-cover.jpg"
        if cover_path.is_file():
            args.extend(["--cover", cover_path.resolve().as_uri()])
        if notify:
            args.append("--notify")
        return args

    def _maybe_auto_sync_heroic(self, reason: str) -> None:
        if self.smoke_test or self._heroic_sync_running:
            return
        if not bool(self.prefs.get("autoSyncHeroic", True)):
            return
        if detect_heroic_entry(self.paths["root"], self._heroic_title()) is None:
            return
        self._heroic_sync_running = True
        args = self._heroic_plan_args(notify=False)

        def done(rc: int, out: str, err: str) -> None:
            self._heroic_sync_running = False
            if rc != 0:
                self._log_console(f"Heroic auto-sync ({reason}) falhou: {err}")
            else:
                try:
                    res = json.loads(out)
                    finalize_heroic_direct_entry(self.paths["root"], res, self._heroic_title())
                except Exception as exc:
                    self._log_console(f"Heroic auto-sync ({reason}) aviso ao aplicar capa/args: {exc}")
                self._log_console(f"Heroic sincronizado automaticamente ({reason}).")
                self._refresh_heroic_status()

        self._run_bg(self._plan_cmd(*args), done)

    def _runtime_status(self, runtime_id: str) -> str:
        for rt in self.bootstrap.get("runtimes", []):
            if rt.get("id") == runtime_id:
                return str(rt.get("status", "Missing"))
        return "Missing"

    def _wants_xess(self) -> bool:
        values = self.bootstrap.get("settings", {})
        launch = self.bootstrap.get("config", {}).get("launch", {})
        up = str(values.get("upscaler", "default"))
        fg = str(values.get("frame_generation", "default"))
        gen = str(values.get("frame_generator", "default"))
        fg_active = fg not in ("default", "off", "0")
        return up == "xess" or (fg_active and gen == "xess") or bool(launch.get("useMfgUnlocker", False))

    def _refresh_xess_ui(self) -> None:
        xess_missing = self._runtime_status("xess") == "Missing"
        show_banner = self._wants_xess() and xess_missing
        self.xess_banner.setVisible(show_banner)
        self.btn_install_xess_play.setEnabled(not self._runtime_busy)
        if hasattr(self, "btn_install_xess_gfx"):
            self.btn_install_xess_gfx.setVisible(xess_missing)
            self.btn_install_xess_gfx.setEnabled(not self._runtime_busy)

    def _refresh_storage_ui(self) -> None:
        if not hasattr(self, "cmb_play_storage"):
            return
        launch = self.bootstrap.get("config", {}).get("launch", {})
        storage = str(launch.get("storageType", "ssd") or "ssd").strip().lower()
        if storage not in ("ssd", "hdd"):
            storage = "ssd"
        prev = self._syncing_ui
        self._syncing_ui = True
        try:
            idx = self.cmb_play_storage.findData(storage)
            if idx >= 0:
                self.cmb_play_storage.setCurrentIndex(idx)
        finally:
            self._syncing_ui = prev

        hw = self.bootstrap.get("hardware", {})
        cores = int(hw.get("logicalCores", 12) or 12)
        ssd_workers = max(2, min(8, cores // 2))
        ram_bytes = int(hw.get("ramBytes", 0) or 0)
        gib = 1 << 30
        if ram_bytes >= 24 * gib:
            inflate_txt = "1024 MB em RAM"
        elif ram_bytes >= 15 * gib:
            inflate_txt = "256 MB em RAM"
        else:
            inflate_txt = "automático"

        detected = detect_path_storage_kind(self._game_dir())
        if detected == "hdd":
            detected_suffix = " · Disco da pasta atual detectado: HD mecânico"
        elif detected == "ssd":
            detected_suffix = " · Disco da pasta atual detectado: SSD"
        else:
            detected_suffix = ""

        if storage == "hdd":
            self.lbl_storage_hint.setText(
                f"DirectStorage (HD): 2 workers (reduz fila/gargalo em disco mecânico) + "
                f"cache de descompressão ampliado ({inflate_txt}).{detected_suffix}"
            )
        else:
            self.lbl_storage_hint.setText(
                f"DirectStorage (SSD): {ssd_workers} workers paralelos + "
                f"cache automático em RAM.{detected_suffix}"
            )

    def _on_play_storage_changed(self) -> None:
        if self._syncing_ui or self.smoke_test:
            return
        storage = str(self.cmb_play_storage.currentData() or "ssd")
        try:
            res = self._run_plan_sync([
                "config",
                "--config",
                str(self.paths["cfg"]),
                "--set",
                f"launch.storageType={storage}",
            ])
            self.bootstrap["config"] = res.get("config", self.bootstrap.get("config", {}))
            self._sync_launch_widgets_from_config()
            self._refresh_storage_ui()
            if storage == "hdd":
                self.lbl_status_pill.setText("Armazenamento: HD (DirectStorage anti-gargalo)")
            else:
                self.lbl_status_pill.setText("Armazenamento: SSD (padrão)")
            self._log_console(f"Armazenamento DirectStorage atualizado: storageType={storage}.")
            self._maybe_auto_sync_heroic(f"armazenamento {storage.upper()}")
        except Exception as exc:
            self.lbl_status_pill.setText("Erro ao salvar armazenamento")
            self._log_console(f"Erro ao salvar storageType: {exc}")

    def _populate_quick_graphics(self) -> None:
        b = self.bootstrap
        cfg = b.get("config", {})
        launch = cfg.get("launch", {})
        values = b.get("settings", {})
        defs_by_key = {d["key"]: d for d in b.get("definitions", [])}

        prev = self._syncing_ui
        self._syncing_ui = True
        try:
            res_choices = [("default", "Padrão (monitor/jogo)")]
            res_def = defs_by_key.get("resolution")
            if res_def:
                for c in res_def.get("choices", []):
                    res_choices.append((c, c))

            for cmb, val in [
                (self.cmb_quick_console, launch.get("console", "series-s")),
                (self.cmb_quick_input, bool(launch.get("keyboardMouse", False))),
            ]:
                idx = cmb.findData(val)
                if idx >= 0:
                    cmb.setCurrentIndex(idx)

            self.cmb_quick_res.clear()
            for v, lbl in res_choices:
                self.cmb_quick_res.addItem(lbl, v)
            r_idx = self.cmb_quick_res.findData(launch.get("resolution", "default"))
            if r_idx >= 0:
                self.cmb_quick_res.setCurrentIndex(r_idx)

            for cmb, key in [
                (self.cmb_quick_upscaler, "upscaler"),
                (self.cmb_quick_upscaler_mode, "upscaler_mode"),
                (self.cmb_quick_fg, "frame_generation"),
                (self.cmb_quick_fg_gen, "frame_generator"),
                (self.cmb_quick_fps, "frame_rate"),
            ]:
                cmb.clear()
                d = defs_by_key.get(key)
                if d:
                    default_detail = d.get("defaultDetail")
                    cmb.addItem(f"Padrão ({default_detail})" if default_detail else "Padrão", "default")
                    for c in d.get("choices", []):
                        cmb.addItem(self._setting_choice_label(c), c)
                cur = values.get(key, "default")
                idx = cmb.findData(cur)
                if idx >= 0:
                    cmb.setCurrentIndex(idx)

            up = str(values.get("upscaler", "default"))
            fg = str(values.get("frame_generation", "default"))
            gen = str(values.get("frame_generator", "default"))
            fg_off = fg in ("default", "off", "0")
            self.cmb_quick_upscaler_mode.setEnabled(up != "off")
            self.cmb_quick_fg_gen.setEnabled(not fg_off)

            if bool(launch.get("useMfgUnlocker", False)):
                frames = int(launch.get("xemfgFrames", 3) or 3)
                hint = (
                    f"XeMFG experimental ativo ({frames}× via OptiScaler + MFG-Unlocker). "
                    "Requer runtime Intel XeSS 3.0.2."
                )
            elif not fg_off and gen == "xess":
                hint = (
                    "O XeSS gera 2× em NVIDIA/AMD (3×/4× nas Intel Arc); "
                    "no Linux usa xess/libxess_fg.dll (LARP_XESS_FG=2)."
                )
            elif not fg_off and gen == "fsr":
                hint = (
                    "FSR da AMD: 2× em qualquer placa; 3×/4× com quadros do Sherex (experimental)."
                )
            elif fg_off:
                hint = "Ative Frame Generation para escolher o gerador (Intel XeSS 2× recomendado na AMD)."
            else:
                hint = "Insere quadros gerados entre os quadros renderizados."
            self.lbl_quick_fg_hint.setText(hint)
        finally:
            self._syncing_ui = prev
        self._refresh_profile_ui()

    def _apply_upscaling_dimming(self) -> None:
        up_cmb = self.setting_widgets.get("upscaler")
        up_mode_cmb = self.setting_widgets.get("upscaler_mode")
        up_sharp_cmb = self.setting_widgets.get("upscaler_sharpening")
        fg_cmb = self.setting_widgets.get("frame_generation")
        gen_cmb = self.setting_widgets.get("frame_generator")
        if up_cmb:
            up_val = str(up_cmb.currentData() or "default")
            if up_mode_cmb:
                up_mode_cmb.setEnabled(up_val != "off")
            if up_sharp_cmb:
                up_sharp_cmb.setEnabled(up_val != "off")
        if fg_cmb and gen_cmb:
            fg_val = str(fg_cmb.currentData() or "default")
            gen_cmb.setEnabled(fg_val not in ("default", "off", "0"))

    def _populate_runtimes(self) -> None:
        while self.runtimes_lay.count():
            item = self.runtimes_lay.takeAt(0)
            w = item.widget()
            if w is not None:
                w.deleteLater()

        runtimes = self.bootstrap.get("runtimes", [])
        if not runtimes:
            self.runtimes_lay.addWidget(QLabel("Nenhum pacote listado."))
            return

        badge_styles = {
            "Verified": ("Verificado", "#1b3322", "#8fd19e"),
            "Installed": ("Instalado (hash diferente)", "#332814", "#e6a23c"),
            "Missing": ("Ausente", "#26201e", "#b7a8a0"),
        }
        for rt in runtimes:
            rt_id = str(rt.get("id", ""))
            title = str(rt.get("title", rt_id))
            folder = str(rt.get("folder", "")) or "."
            detail = str(rt.get("detail", ""))
            status = str(rt.get("status", "Missing"))
            st_text, bg, fg = badge_styles.get(status, (status, "#26201e", "#b7a8a0"))

            row_frame = QFrame()
            row_lay = QHBoxLayout(row_frame)
            row_lay.setContentsMargins(6, 4, 6, 4)

            lbl_info = QLabel(f"<b>{title}</b> <span style='color:#b7a8a0'>({folder}/)</span> — {detail}")
            lbl_info.setWordWrap(True)

            lbl_badge = QLabel(st_text)
            lbl_badge.setStyleSheet(
                f"background-color: {bg}; color: {fg}; border-radius: 10px; padding: 3px 10px;"
            )

            btn_text = "Verificado" if status == "Verified" else ("Atualizar" if status == "Installed" else "Instalar")
            btn = QPushButton(btn_text)
            btn.setEnabled(status != "Verified" and not self._runtime_busy)
            btn.clicked.connect(lambda _=False, rid=rt_id: self._install_runtime(rid))

            row_lay.addWidget(lbl_info, 1)
            row_lay.addWidget(lbl_badge, 0)
            row_lay.addWidget(btn, 0)
            self.runtimes_lay.addWidget(row_frame)

    def _refresh_runtimes(self) -> None:
        try:
            rts = self._run_plan_sync(["runtimes", "--root", str(self.paths["root"])])
            if isinstance(rts, list):
                self.bootstrap["runtimes"] = rts
                self._populate_runtimes()
                self._refresh_xess_ui()
                self.lbl_status_pill.setText("Runtimes verificados")
        except Exception as exc:
            QMessageBox.warning(self, "Runtimes", str(exc))

    def _install_runtime(self, runtime_id: str) -> None:
        if self._runtime_busy:
            return
        self._runtime_busy = True
        self._populate_runtimes()
        self._refresh_xess_ui()
        self.lbl_status_pill.setText(f"Instalando runtime {runtime_id}...")
        self._log_console(f"Sherex UI: instalando runtime '{runtime_id}'...")

        args = [
            "install-runtime",
            "--root",
            str(self.paths["root"]),
            "--id",
            runtime_id,
            "--progress",
        ]

        def done(rc: int, out: str, err: str) -> None:
            self._runtime_busy = False
            if rc != 0:
                self._log_console(f"install-runtime erro ({runtime_id}): {err}")
                self._populate_runtimes()
                self._refresh_xess_ui()
                QMessageBox.warning(self, "Erro ao instalar runtime", err or f"Falha ao instalar {runtime_id}.")
                return
            try:
                res = json.loads(out)
                self.bootstrap["runtimes"] = res.get("runtimes", [])
                self._populate_runtimes()
                self._refresh_xess_ui()
                self.lbl_status_pill.setText(f"Runtime {runtime_id} instalado")
                self._log_console(f"Runtime '{runtime_id}' verificado e instalado em {res.get('root')}.")
                QMessageBox.information(
                    self,
                    "Runtime instalado",
                    f"Pacote '{runtime_id}' baixado, verificado via SHA-256 e instalado com sucesso.",
                )
            except Exception as exc:
                self._populate_runtimes()
                self._refresh_xess_ui()
                QMessageBox.warning(self, "Runtime", str(exc))

        self._run_bg(self._plan_cmd(*args), done, on_line=self._log_console)
        self._apply_upscaling_dimming()

    def _populate_bindings(self, payload: dict[str, Any]) -> None:
        prev_sync = self._syncing_ui
        self._syncing_ui = True
        try:
            self.lbl_bindings_path.setText(
                f"bindings.ini: {payload.get('path', '')} ({'existente' if payload.get('exists') else 'será criado automaticamente'})"
            )
            b = payload.get("bindings", {})
            self.spn_bind_sens.setValue(float(b.get("sensitivity", 0.135)))
            self.spn_bind_aim.setValue(float(b.get("aimSensitivity", 0.0015)))
            self.chk_bind_native_aim.setChecked(bool(b.get("nativeAim", True)))
            self.chk_bind_invert_y.setChecked(bool(b.get("invertY", False)))
            self.chk_bind_menu_mouse.setChecked(bool(b.get("menuMouse", True)))
            self.chk_bind_kbd_driving.setChecked(bool(b.get("keyboardDriving", True)))
            self.chk_bind_native_actions.setChecked(bool(b.get("nativeActions", True)))
            self.chk_bind_wheel_weapon.setChecked(bool(b.get("wheelWeaponSwitch", True)))

            for cmb, val in [
                (self.cmb_bind_prompts, b.get("prompts", "auto")),
                (self.cmb_bind_autocenter, b.get("vehicleAutoCenter", "auto")),
                (self.cmb_bind_sprint, b.get("sprintMode", "tap")),
            ]:
                idx = cmb.findData(val)
                if idx >= 0:
                    cmb.setCurrentIndex(idx)

            keys_map: dict[str, list[str]] = b.get("keys", {})
            self.binding_action_order = list(keys_map.keys())
            self.tbl_bindings.setRowCount(len(self.binding_action_order))
            for row, action in enumerate(self.binding_action_order):
                action_item = QTableWidgetItem(action)
                action_item.setFlags(action_item.flags() & ~Qt.ItemFlag.ItemIsEditable)
                keys_item = QTableWidgetItem(", ".join(keys_map.get(action, [])))
                self.tbl_bindings.setItem(row, 0, action_item)
                self.tbl_bindings.setItem(row, 1, keys_item)
        finally:
            self._syncing_ui = prev_sync

    def _populate_protons(self) -> None:
        prev_sync = self._syncing_ui
        self._syncing_ui = True
        try:
            self.cmb_proton.clear()
            self.cmb_proton.addItem("Automático (prioriza GE-Proton mais novo)", "")
            for label, path in detect_protons():
                self.cmb_proton.addItem(label, path)
            saved = str(self.prefs.get("protonPath", ""))
            if saved:
                idx = self.cmb_proton.findData(saved)
                if idx >= 0:
                    self.cmb_proton.setCurrentIndex(idx)
                else:
                    self.cmb_proton.setEditText(saved)
        finally:
            self._syncing_ui = prev_sync
        self._refresh_proton_status()

    # ------------------------------------------------------------------
    # GE-Proton recomendado / sempre a última versão
    # ------------------------------------------------------------------

    def _proton_auto_update_enabled(self) -> bool:
        return bool(self.prefs.get("protonAutoUpdateLatest", False))

    def _selected_proton_path(self) -> str:
        data = self.cmb_proton.currentData() if hasattr(self, "cmb_proton") else ""
        if isinstance(data, str) and data:
            return data
        text = self.cmb_proton.currentText().strip() if hasattr(self, "cmb_proton") else ""
        return text if text.startswith("/") else ""

    def _refresh_proton_status(self, note: str = "") -> None:
        if not hasattr(self, "lbl_proton_status"):
            return
        selected = self._selected_proton_path()
        if selected:
            sel_txt = Path(selected).name
        else:
            detected = [Path(p).name for _lbl, p in detect_protons()
                        if Path(p).name.startswith("GE-Proton")]
            sel_txt = f"automático ({detected[0]})" if detected else "nenhum GE-Proton detectado"
        latest = str(self.prefs.get("protonLatestKnown") or "").strip()
        parts = [f"Selecionado: {sel_txt}"]
        if latest:
            parts.append(f"Última disponível: GE-Proton{latest}")
        if self._proton_auto_update_enabled():
            parts.append("auto-instalação da última versão: ligada")
        if note:
            parts.append(note)
        self.lbl_proton_status.setText(" · ".join(parts))

    def _set_proton_controls_enabled(self, enabled: bool) -> None:
        for widget in (
            getattr(self, "btn_install_proton", None),
            getattr(self, "btn_browse_proton", None),
            getattr(self, "btn_refresh_proton", None),
            getattr(self, "chk_proton_auto", None),
            getattr(self, "cmb_proton", None),
        ):
            if widget is not None:
                widget.setEnabled(enabled)

    def _set_proton_auto_update(self, checked: bool, *, install: bool = True) -> None:
        """Persiste a opção; ao ligar, já verifica/instala a última versão."""
        self.prefs["protonAutoUpdateLatest"] = bool(checked)
        if not self.smoke_test:
            self._save_prefs()
        self._refresh_proton_status()
        self._log_console(
            "GE-Proton: opção 'sempre instalar a última versão disponível' "
            + ("ligada." if checked else "desligada.")
        )
        if checked and install and not self.smoke_test:
            self._install_proton_latest(auto=True)

    def _on_proton_auto_toggled(self, checked: bool) -> None:
        if self._syncing_ui or self.smoke_test:
            return
        self._set_proton_auto_update(bool(checked), install=True)

    def _proton_updater_args(self, check_only: bool) -> list[str]:
        args = [
            "install-proton",
            "--root", str(self.paths["root"]),
            "--base", str(self.paths["base"]),
            "--lang", self._lang(),
            "--timeout", "20",
            "--progress",
        ]
        if check_only:
            args.append("--check")
        return args

    def _check_proton_latest_background(self) -> None:
        """Ao abrir: com auto ligado instala a última; sem, só verifica p/ status."""
        if self.smoke_test:
            return
        if self._proton_auto_update_enabled():
            self._install_proton_latest(auto=True)
            return
        if self._proton_install_running or self._proton_check_running:
            return
        self._proton_check_running = True
        self._refresh_proton_status("verificando a última versão…")

        def done(rc: int, out: str, err: str) -> None:
            self._proton_check_running = False
            info: dict[str, Any] = {}
            try:
                info = json.loads(out) if out.strip() else {}
            except Exception:
                info = {}
            if rc == 0 and info.get("latestVersion"):
                self.prefs["protonLatestKnown"] = str(info["latestVersion"])
                if not self.smoke_test:
                    self._save_prefs()
                note = ""
                if info.get("meetsMinimum") is False:
                    note = f"abaixo do mínimo {info.get('minimumVersion', '11-16')}+ (não recomendada)"
                elif info.get("alreadyInstalled"):
                    note = "já instalada"
                self._refresh_proton_status(note)
            else:
                # Offline/rate limit não bloqueia nada: só registra.
                detail = (err or "").strip().splitlines()
                self._log_console(
                    "GE-Proton: não consegui verificar a última versão agora"
                    + (f" ({detail[-1]})" if detail else "")
                    + ". Seguindo com o Proton já instalado."
                )
                self._refresh_proton_status("última versão não verificada (offline?)")

        self._run_bg(self._updater_cmd(*self._proton_updater_args(check_only=True)), done)

    def _install_proton_latest(self, *, auto: bool = False, then=None) -> None:
        """Instala o GE-Proton recomendado (última estável) e seleciona no combo.

        `then` (Jogar/Preparar) roda ao final mesmo se falhar, desde que já
        exista um Proton válido — falha de rede nunca impede jogar.
        """
        if then is not None:
            self._proton_pending_callbacks.append(then)
        if self._proton_install_running:
            return
        self._proton_install_running = True
        self._set_proton_controls_enabled(False)
        self._refresh_proton_status("instalando a última versão…")
        self.lbl_status_pill.setText("Verificando GE-Proton…")
        self._log_console(
            "GE-Proton: verificando/instalando a última versão recomendada "
            "(download oficial com verificação SHA-512)…"
        )

        def on_line(line: str) -> None:
            text = line.strip()
            if not text:
                return
            self._log_console(text)
            m = re.search(r"\((\d+)%", text)
            if m:
                self.lbl_status_pill.setText(f"GE-Proton: {m.group(1)}%")
                self._refresh_proton_status(text)

        def done(rc: int, out: str, err: str) -> None:
            self._proton_install_running = False
            self._set_proton_controls_enabled(True)
            callbacks = self._proton_pending_callbacks
            self._proton_pending_callbacks = []
            info: dict[str, Any] = {}
            try:
                info = json.loads(out) if out.strip() else {}
            except Exception:
                info = {}
            if rc == 0 and info.get("path"):
                path = str(info["path"])
                name = str(info.get("name") or Path(path).name)
                if info.get("latestVersion"):
                    self.prefs["protonLatestKnown"] = str(info["latestVersion"])
                self.prefs["protonPath"] = path
                self._proton_auto_done_version = str(info.get("latestVersion") or name)
                if not self.smoke_test:
                    self._save_prefs()
                self._populate_protons()
                idx = self.cmb_proton.findData(path)
                if idx >= 0:
                    prev = self._syncing_ui
                    self._syncing_ui = True
                    try:
                        self.cmb_proton.setCurrentIndex(idx)
                    finally:
                        self._syncing_ui = prev
                verb = "já estava instalado" if info.get("alreadyInstalled") else "instalado"
                self._log_console(f"GE-Proton: {name} {verb} e selecionado ({path}).")
                removed_old = [str(x) for x in (info.get("removedOldVersions") or [])]
                if removed_old:
                    self._log_console(
                        f"GE-Proton: versões anteriores removidas: {', '.join(removed_old)}."
                    )
                for removal_error in info.get("removalErrors") or []:
                    self._log_console(f"GE-Proton: não consegui remover {removal_error}")
                self.lbl_status_pill.setText(f"{name} selecionado")
                self._refresh_proton_status("já instalada" if info.get("alreadyInstalled") else "instalada agora")
                self._refresh_diagnostics()
                if not auto:
                    msg = f"{name} {verb} e já está selecionado.\n\n{path}"
                    if removed_old:
                        msg += f"\n\nVersões anteriores removidas: {', '.join(removed_old)}"
                    QMessageBox.information(
                        self,
                        "GE-Proton recomendado",
                        msg,
                    )
            else:
                detail = (err or "").strip()
                # Última linha costuma ser a mensagem amigável do updater.
                msg = detail.splitlines()[-1] if detail else "Falha desconhecida ao instalar o GE-Proton."
                msg = msg.removeprefix("sherex-updater-linux: ").strip()
                self._log_console(f"GE-Proton: {msg}")
                self.lbl_status_pill.setText("GE-Proton: seguindo com o atual")
                self._refresh_proton_status("falha ao atualizar (seguindo com o atual)")
                if not auto:
                    QMessageBox.warning(self, "Instalar GE-Proton recomendado", msg)
            for cb in callbacks:
                cb()

        self._run_bg(
            self._updater_cmd(*self._proton_updater_args(check_only=False)),
            done,
            on_line=on_line,
        )

    def _ensure_proton_latest_then(self, callback) -> None:
        """Antes de Jogar/Preparar: com auto ligado, garante a última versão.

        Se já garantiu nesta sessão, segue direto. Falha não bloqueia: o
        callback roda de qualquer forma (o wrapper decide se há Proton válido).
        """
        if not self._proton_auto_update_enabled() or self.smoke_test:
            callback()
            return
        if self._proton_auto_done_version:
            callback()
            return
        self._install_proton_latest(auto=True, then=callback)

    # ------------------------------------------------------------------
    # Actions: Play / Stop / Shaders / Heroic
    # ------------------------------------------------------------------

    def _build_child_env(self) -> dict[str, str]:
        env = os.environ.copy()
        proton_data = self.cmb_proton.currentData()
        proton_path = proton_data if isinstance(proton_data, str) and proton_data else ""
        if not proton_path and self.cmb_proton.currentText().startswith("/"):
            proton_path = self.cmb_proton.currentText().strip()
        if proton_path:
            env["PROTONPATH"] = proton_path
        else:
            env.pop("PROTONPATH", None)
        env["SHEREX_BASE"] = str(self.paths["base"])
        env["SHEREX_CONFIG"] = str(self.paths["cfg"])
        env["SHEREX_LINUX_PREFS"] = str(self.paths["prefs"])
        # Perfil atual; o wrapper confirma no config (fonte única) ao iniciar.
        env["SHEREX_PROFILE"] = "custom" if self._profile_is_custom() else "standard"
        env["SHEREX_PLAN_BIN"] = str(self.paths["plan_bin"])
        env["SHEREX_FULLSCREEN"] = "1" if self.chk_fullscreen.isChecked() else "0"
        if self._proton_auto_done_version:
            # GUI já garantiu a última versão nesta sessão: wrapper não repete.
            env["SHEREX_PROTON_AUTO_DONE"] = "1"
        env["SHEREX_UPDATE_NOTIFY"] = "1" if self._notify_enabled() else "0"
        env["SHEREX_LANG"] = self._lang()
        return env

    def _shaders_update_required(self) -> bool:
        return bool(self.prefs.get("shadersRequired", False))

    def _set_shaders_required(self, required: bool, version: str = "", save: bool = True) -> None:
        self.prefs["shadersRequired"] = bool(required)
        self.prefs["shadersRequiredVersion"] = version if required else ""
        if save and not self.smoke_test:
            self._save_prefs()
        self._refresh_shaders_required_ui()

    def _refresh_shaders_required_ui(self) -> None:
        req = self._shaders_update_required()
        ver = str(self.prefs.get("shadersRequiredVersion") or self.bootstrap.get("installedVersion") or "").strip()
        ver_txt = f"v{ver}" if ver and ver != "?" else "nova versão"
        running = self.game_runner is not None
        self.shaders_required_banner.setVisible(req)
        if req:
            self.lbl_shaders_required_banner.setText(
                f"<b>Atualização de shaders obrigatória:</b> a versão {ver_txt} foi instalada. "
                "Execute <b>Preparar Shaders</b> até concluir para liberar o botão Jogar."
            )
            self.btn_prepare_required.setEnabled(not running)
        if not running:
            if req:
                self.btn_play.setEnabled(False)
                self.btn_play.setText("Jogar (prepare os shaders)")
                self.btn_play.setToolTip("Obrigatório preparar os shaders após atualizar a versão.")
                self.btn_prepare.setObjectName("AccentButton")
            else:
                self.btn_play.setEnabled(True)
                self.btn_play.setText("Jogar")
                self.btn_play.setToolTip("")
                self.btn_prepare.setObjectName("")
            self.btn_prepare.style().unpolish(self.btn_prepare)
            self.btn_prepare.style().polish(self.btn_prepare)
        else:
            self.btn_play.setEnabled(True)
            self.btn_prepare_required.setEnabled(False)

    def _on_play_or_stop(self) -> None:
        if self.game_runner is not None:
            self._log_console("Sherex UI: solicitando encerramento do grupo de processos do jogo...")
            self.game_runner.stop()
            return

        if self._shaders_update_required():
            self._refresh_shaders_required_ui()
            QMessageBox.warning(
                self,
                "Atualização de shaders obrigatória",
                "Uma nova versão do Sherex foi instalada. É obrigatório preparar os shaders antes de jogar.\n\n"
                "A preparação de shaders será iniciada agora.",
            )
            self.tabs.setCurrentIndex(0)
            self._on_prepare_shaders()
            return

        wrapper = self.paths["wrapper"]
        if not wrapper.is_file():
            QMessageBox.critical(self, "Wrapper ausente", f"Não encontrado: {wrapper}")
            return

        def _start_play() -> None:
            cmd = [str(wrapper), "--no-tail", "--no-update", "--lang", self._lang()]
            self._start_wrapper_process(cmd, label="Jogando", mode="play")

        self._ensure_proton_latest_then(_start_play)

    def _on_prepare_shaders(self) -> None:
        if self.game_runner is not None:
            QMessageBox.information(self, "Em execução", "Já existe uma execução em andamento.")
            return
        wrapper = self.paths["wrapper"]
        if not wrapper.is_file():
            QMessageBox.critical(self, "Wrapper ausente", f"Não encontrado: {wrapper}")
            return

        def _start_prepare() -> None:
            cmd = [str(wrapper), "--prepare", "--no-tail", "--no-update", "--lang", self._lang()]
            self._start_wrapper_process(cmd, label="Preparando shaders", mode="shaders")

        self._ensure_proton_latest_then(_start_prepare)

    def _empty_shader_stats(self) -> dict[str, Any]:
        return {
            "stage": "starting",
            "done": None,
            "total": None,
            "cached": None,
            "pipelines": None,
            "pipe_done": None,
            "pipe_total": None,
            "scan_done": None,
            "scan_total": None,
        }

    def _format_elapsed(self) -> str:
        if self._run_started_at is None:
            return "00:00"
        secs = max(0, int(time.monotonic() - self._run_started_at))
        mins, rem = divmod(secs, 60)
        hours, mins = divmod(mins, 60)
        if hours > 0:
            return f"{hours:02d}:{mins:02d}:{rem:02d}"
        return f"{mins:02d}:{rem:02d}"

    def _on_shader_panel_action(self) -> None:
        if self.game_runner is not None and self.running_mode == "shaders":
            self._log_console("Sherex UI: cancelando preparação de shaders...")
            self.game_runner.stop()
        else:
            self.shader_panel.setVisible(False)

    def _refresh_shader_ui(self) -> None:
        if self.shader_panel.isHidden():
            return
        st = self._shader_stats
        stage = st["stage"]
        elapsed = self._format_elapsed()

        done = st["done"]
        total = st["total"]
        cached = st["cached"]
        pipelines = st["pipelines"]

        if stage == "pipelines" and st["pipe_total"]:
            p_done = st["pipe_done"] or 0
            p_tot = st["pipe_total"]
            pct = min(100, int((min(p_done, p_tot) * 100) / p_tot))
            self.shader_progress.setRange(0, 100)
            self.shader_progress.setValue(pct)
            self.shader_progress.setFormat(f"Pipelines · {pct}%")
            self.lbl_shader_stage.setText(f"Etapa 3/3 — Compilando pipelines do jogo ({p_done:,} / {p_tot:,})...")
            if self.running_mode == "shaders" and self.game_runner is not None:
                self.lbl_status_pill.setText(f"Pipelines · {pct}%")
        elif stage == "translating" and total and total > 0:
            d = done or 0
            pct = min(100, int((min(d, total) * 100) / total))
            self.shader_progress.setRange(0, 100)
            self.shader_progress.setValue(pct)
            self.shader_progress.setFormat(f"Shaders · {pct}%")
            self.lbl_shader_stage.setText(f"Etapa 2/3 — Traduzindo shaders ({d:,} / {total:,})...")
            if self.running_mode == "shaders" and self.game_runner is not None:
                self.lbl_status_pill.setText(f"Shaders · {pct}%")
        elif stage == "scanning" and st["scan_total"]:
            s_done = st["scan_done"] or 0
            s_tot = st["scan_total"]
            pct = min(100, int((min(s_done, s_tot) * 100) / s_tot))
            self.shader_progress.setRange(0, 100)
            self.shader_progress.setValue(pct)
            self.shader_progress.setFormat(f"Escaneando · {pct}%")
            self.lbl_shader_stage.setText(f"Etapa 1/3 — Escaneando arquivos do jogo ({s_done:,} / {s_tot:,})...")
            if self.running_mode == "shaders" and self.game_runner is not None:
                self.lbl_status_pill.setText(f"Escaneando · {pct}%")
        elif stage == "starting":
            self.shader_progress.setRange(0, 0)
            self.shader_progress.setFormat("Iniciando...")
            self.lbl_shader_stage.setText("Iniciando Proton e analisando arquivos de shader (~1–2 min na 1ª vez)...")

        if done is not None and total is not None:
            prog_txt = f"{done:,} / {total:,}"
        elif done is not None:
            prog_txt = f"{done:,}"
        else:
            prog_txt = "—"
        cached_txt = f"{cached:,}" if cached is not None else "—"
        pipe_txt = f"{pipelines:,}" if pipelines is not None else "—"
        if st["pipe_total"] is not None:
            pipe_txt = f"{(st['pipe_done'] or 0):,} / {st['pipe_total']:,}"
        self.lbl_shader_metrics.setText(
            f"Shaders: {prog_txt} · Cache: {cached_txt} · Pipelines: {pipe_txt} · Tempo: {elapsed}"
        )

    def _ingest_shader_line(self, line: str) -> None:
        text = line.strip()
        if not text:
            return
        st = self._shader_stats
        changed = False

        m = re.match(r"^SCAN\s+(\d+)/(\d+)\b", text, re.IGNORECASE)
        if m:
            d, t = int(m.group(1)), int(m.group(2))
            if t > 0:
                st["scan_done"] = min(d, t)
                st["scan_total"] = t
                if st["stage"] == "starting":
                    st["stage"] = "scanning"
                changed = True

        m = re.match(r"^PROGRESS\s+(\d+)/(\d+)\b", text, re.IGNORECASE)
        if m:
            d, t = int(m.group(1)), int(m.group(2))
            if t > 0:
                st["stage"] = "translating"
                st["done"] = min(d, t)
                st["total"] = t
                changed = True

        m = re.match(r"^programs\s+(\d+)\s+translated\s+of\s+(\d+)\b", text, re.IGNORECASE)
        if m:
            d, t = int(m.group(1)), int(m.group(2))
            if t > 0:
                st["stage"] = "translating"
                st["done"] = min(d, t)
                st["total"] = t
                changed = True

        m = re.match(r"^prepared\s+(\d+)/(\d+)\s+shaders\s*\(([^)]*)\)", text, re.IGNORECASE)
        if m:
            st["done"] = int(m.group(1))
            st["total"] = int(m.group(2))
            details = m.group(3)
            mc = re.search(r"(\d+)\s+cached", details, re.IGNORECASE)
            mp = re.search(r"(\d+)\s+pipelines?", details, re.IGNORECASE)
            if mc:
                st["cached"] = int(mc.group(1))
            if mp:
                st["pipelines"] = int(mp.group(1))
            if st["total"]:
                st["stage"] = "translating"
            changed = True

        m = re.match(r"^PIPELINES\s+(\d+)/(\d+)\b", text, re.IGNORECASE)
        if m:
            d, t = int(m.group(1)), int(m.group(2))
            if t > 0:
                st["stage"] = "pipelines"
                st["pipe_done"] = min(d, t)
                st["pipe_total"] = t
                st["pipelines"] = min(d, t)
                changed = True

        m = re.match(r"^pipelines\s+(\d+)/(\d+)\s+of\s+the\s+game's\s+pipelines\s+made", text, re.IGNORECASE)
        if m:
            d, t = int(m.group(1)), int(m.group(2))
            if t > 0:
                st["stage"] = "pipelines"
                st["pipe_done"] = min(d, t)
                st["pipe_total"] = t
                st["pipelines"] = min(d, t)
                changed = True

        if changed:
            self._refresh_shader_ui()

    def _on_wrapper_output(self, text: str) -> None:
        self._log_console(text)
        for line in text.splitlines():
            m = re.match(r"^Sherex:\s*log:\s*(.+)$", line.strip())
            if m:
                log_path = Path(m.group(1).strip())
                self._active_run_log = log_path
                self._last_log_file = log_path
                self._last_log_pos = 0
            if self.running_mode == "shaders":
                self._ingest_shader_line(line)

    def _start_wrapper_process(self, cmd: list[str], label: str, mode: str = "play") -> None:
        self._log_console(f"Sherex UI: iniciando {' '.join(cmd)}")
        self.running_mode = mode
        self._run_started_at = time.monotonic()
        self._active_run_log = None
        self.btn_play.setText("Parar")
        self.btn_play.setObjectName("StopButton")
        self.btn_play.style().unpolish(self.btn_play)
        self.btn_play.style().polish(self.btn_play)
        self.btn_prepare.setEnabled(False)
        self.lbl_status_pill.setText(label)

        if mode == "shaders":
            self._shader_stats = self._empty_shader_stats()
            self.btn_shader_action.setText("Cancelar")
            self.shader_panel.setVisible(True)
            self._refresh_shader_ui()
            self.log_timer.setInterval(250)
            self.shader_elapsed_timer.start(1000)

        self.game_thread = QThread(self)
        self.game_runner = GameRunner(cmd, self._build_child_env(), str(self.paths["root"]))
        self._refresh_shaders_required_ui()
        self.game_runner.moveToThread(self.game_thread)
        self.game_thread.started.connect(self.game_runner.start_process)
        self.game_runner.output.connect(self._on_wrapper_output)
        self.game_runner.finished.connect(self._on_wrapper_finished)
        self.game_runner.finished.connect(self.game_thread.quit)
        self.game_thread.finished.connect(self.game_thread.deleteLater)
        self.game_thread.start()

    def _on_wrapper_finished(self, rc: int) -> None:
        self._poll_latest_log()
        finished_mode = self.running_mode
        self.log_timer.setInterval(800)
        self.shader_elapsed_timer.stop()

        self._log_console(f"Sherex UI: processo finalizado com código {rc}.")
        self.game_runner = None
        self.game_thread = None
        self.running_mode = None
        self.btn_play.setText("Jogar")
        self.btn_play.setObjectName("PlayButton")
        self.btn_play.style().unpolish(self.btn_play)
        self.btn_play.style().polish(self.btn_play)
        self.btn_prepare.setEnabled(True)
        self.lbl_status_pill.setText("Pronto" if rc == 0 else f"Finalizado (código {rc})")

        if finished_mode == "shaders":
            self.btn_shader_action.setText("Fechar")
            self._refresh_shader_ui()
            if rc == 0:
                self.shader_progress.setRange(0, 100)
                self.shader_progress.setValue(100)
                self.shader_progress.setFormat("Concluído · 100%")
                self.lbl_shader_stage.setText("Preparação de shaders concluída com sucesso.")
                cur_ver = str(self.bootstrap.get("installedVersion") or "").strip()
                if cur_ver and cur_ver != "?":
                    self.prefs["lastInstalledVersion"] = cur_ver
                self._set_shaders_required(False, save=True)
                self._log_console("Sherex UI: shaders preparados com sucesso; botão Jogar liberado.")
            else:
                if self.shader_progress.maximum() == 0:
                    self.shader_progress.setRange(0, 100)
                    self.shader_progress.setValue(0)
                self.shader_progress.setFormat(f"Interrompido (código {rc})")
                if self._shaders_update_required():
                    self.lbl_shader_stage.setText(
                        f"Preparação interrompida (código {rc}). É obrigatório concluir antes de jogar."
                    )
                else:
                    self.lbl_shader_stage.setText(f"Preparação interrompida ou falhou (código {rc}).")
        self._refresh_shaders_required_ui()

    def _on_add_heroic(self) -> None:
        self.btn_heroic.setEnabled(False)
        args = self._heroic_plan_args(notify=self._notify_enabled())

        def done(rc: int, out: str, err: str) -> None:
            self.btn_heroic.setEnabled(True)
            if rc != 0:
                self._log_console(f"add-heroic erro: {err}")
                QMessageBox.warning(self, "Heroic Games Launcher", err or "Falha ao atualizar Heroic.")
                return
            try:
                res = json.loads(out)
                finalize_heroic_direct_entry(self.paths["root"], res, self._heroic_title())
                msg = (
                    f"Ação: {res.get('action')}\n"
                    f"Modo: execução direta (sherex-linux.sh, igual ao botão Jogar)\n"
                    f"Plataforma: {res.get('platform')}\n"
                    f"Título: {res.get('title')}\n"
                    f"Executável: {res.get('executable')}\n"
                    f"Capa: aplicada\n"
                    f"Biblioteca: {res.get('libraryPath')}\n"
                    f"Backup biblioteca: {res.get('backupPath') or 'N/A'}\n\n"
                    f"{res.get('note', '')}"
                )
                self._log_console(
                    f"Heroic atualizado ({res.get('platform')}): {res.get('action')} -> {res.get('libraryPath')}"
                )
                self._refresh_heroic_status()
                QMessageBox.information(self, "Heroic Games Launcher", msg)
            except Exception as exc:
                QMessageBox.warning(self, "Heroic", str(exc))

        self._run_bg(self._plan_cmd(*args), done)

    # ------------------------------------------------------------------
    # Actions: Quick Graphics, Upscaling/XeMFG, Presets, Settings, Config, Bindings
    # ------------------------------------------------------------------

    def _on_quick_launch_changed(self) -> None:
        if self._syncing_ui:
            return
        console = str(self.cmb_quick_console.currentData() or "series-s")
        km = "true" if bool(self.cmb_quick_input.currentData()) else "false"
        resolution = str(self.cmb_quick_res.currentData() or "default")
        old_resolution = str(
            self.bootstrap.get("config", {}).get("launch", {}).get("resolution", "default")
        )
        # Resolução é controlada pelo perfil: mudar fora do padrão vira Personalizado.
        flip_custom = resolution != old_resolution and not self._profile_is_custom()
        try:
            args = [
                "config",
                "--config",
                str(self.paths["cfg"]),
                "--set",
                f"launch.console={console}",
                "--set",
                f"launch.keyboardMouse={km}",
                "--set",
                f"launch.resolution={resolution}",
            ]
            if flip_custom:
                args.extend(["--set", "launch.sherexCustom=true"])
            res = self._run_plan_sync(args)
            self.bootstrap["config"] = res.get("config", self.bootstrap.get("config", {}))
            if flip_custom:
                self.prefs["sherexProfile"] = "custom"
                self.prefs["sherexProfileMigrated"] = True
                self._save_prefs()
                self._log_console(
                    "Sherex UI: perfil alterado para Personalizado (resolução alterada)."
                )
            self._sync_launch_widgets_from_config()
            self._populate_quick_graphics()
            self._refresh_preset_ui()
            self.lbl_status_pill.setText("Configuração rápida salva")
            self._log_console(f"Gráficos rápidos salvos (console={console}, mnk={km}, res={resolution}).")
            self._maybe_auto_sync_heroic("gráficos rápidos")
        except Exception as exc:
            QMessageBox.critical(self, "Erro ao salvar opção rápida", str(exc))

    def _sync_launch_widgets_from_config(self) -> None:
        launch = self.bootstrap.get("config", {}).get("launch", {})
        prev = self._syncing_ui
        self._syncing_ui = True
        try:
            for key in ("console", "keyboardMouse", "resolution", "useMfgUnlocker", "xemfgFrames"):
                if key not in self.launch_widgets:
                    continue
                kind, widget = self.launch_widgets[key]
                val = launch.get(key)
                if kind == "bool":
                    widget.setChecked(bool(val))
                elif kind == "select":
                    idx = widget.findData(val)
                    if idx >= 0:
                        widget.setCurrentIndex(idx)
                elif kind == "int" and val is not None:
                    widget.setValue(int(val))
        finally:
            self._syncing_ui = prev

    def _get_all_preset_pairs(self) -> list[tuple[str, list[tuple[str, str]]]]:
        merged: dict[str, list[tuple[str, str]]] = {}
        for tier, pairs in self.bootstrap.get("presets", {}).get("presets", []):
            merged[str(tier)] = [(str(k), str(v)) for k, v in pairs]
        for tier, pairs_dict in BUILTIN_EXTRA_PRESETS.items():
            merged.setdefault(tier, [(str(k), str(v)) for k, v in pairs_dict.items()])
        synced_presets = self.launcher_sync.get("presets", {})
        if isinstance(synced_presets, dict):
            for tier, pairs in synced_presets.items():
                if isinstance(pairs, list) and pairs:
                    merged[str(tier)] = [(str(p[0]), str(p[1])) for p in pairs if isinstance(p, (list, tuple)) and len(p) >= 2]
        return list(merged.items())

    def _detect_active_preset(self) -> str | None:
        cur = self.bootstrap.get("settings", {})
        for tier, pairs in self._get_all_preset_pairs():
            if pairs and all(str(cur.get(k, "default")) == str(v) for k, v in pairs):
                return str(tier)
        return None

    def _preset_marker_info(self) -> tuple[str | None, str]:
        """Base preset anotada pelo sherex-plan em data/sherex-preset-applied.txt.
        O conteúdo é o nome exibido do preset (ex.: 'Medio'), não o tier."""
        raw = ""
        try:
            marker = self._data_dir() / "sherex-preset-applied.txt"
            if marker.is_file():
                raw = marker.read_text(encoding="utf-8", errors="replace").strip()
        except OSError:
            raw = ""
        if not raw:
            return None, ""
        return PRESET_MATCH_BY_NORM.get(_preset_text_norm(raw)), raw

    def _preset_diff(self, tier: str) -> list[tuple[str, str, str]]:
        """(rótulo, valor atual, valor do preset) para cada chave do tier que difere."""
        cur = self.bootstrap.get("settings", {})
        defs_by_key = {str(d.get("key")): d for d in self.bootstrap.get("definitions", [])}
        pairs: dict[str, str] = {}
        for t, ps in self._get_all_preset_pairs():
            if str(t) == str(tier):
                pairs = dict(ps)
        out: list[tuple[str, str, str]] = []
        for key, want in pairs.items():
            got = str(cur.get(key, "default"))
            if got != str(want):
                label = str(defs_by_key.get(key, {}).get("label", key))
                got_label = "padrão" if got == "default" else self._setting_choice_label(got)
                want_label = "padrão" if str(want) == "default" else self._setting_choice_label(str(want))
                out.append((label, got_label, want_label))
        return out

    def _refresh_preset_ui(self, explicit_tier: str | None = None) -> None:
        presets = self.bootstrap.get("presets", {})
        rec = str(presets.get("recommended", "medio"))
        rec_label = PRESET_LABELS.get(rec, rec)
        active = self._detect_active_preset() or explicit_tier

        if active:
            rec_note = " — recomendado para esta GPU ★" if str(active) == rec else ""
            self.lbl_preset_status.setText(
                f"<b>Preset ativo: {PRESET_LABELS.get(active, active)}</b>{rec_note} · "
                "configurações atuais idênticas ao preset."
            )
        else:
            base_tier, base_raw = self._preset_marker_info()
            if base_tier:
                diff = self._preset_diff(base_tier)
                base_label = PRESET_LABELS.get(base_tier, base_tier)
                if diff:
                    shown = " · ".join(
                        f"{lbl}: {got} (preset: {want})" for lbl, got, want in diff[:4]
                    )
                    more = f" · mais {len(diff) - 4}" if len(diff) > 4 else ""
                    self.lbl_preset_status.setText(
                        f"<b>Personalizado</b> · base: último preset aplicado foi {base_label} "
                        f"(marcador sherex-plan) · {len(diff)} opção(ões) diferente(s): {shown}{more}"
                    )
                else:
                    self.lbl_preset_status.setText(
                        f"<b>Personalizado</b> · base: último preset aplicado foi {base_label} "
                        "(marcador sherex-plan; nenhuma chave do preset difere agora)."
                    )
            else:
                detail = f" (marcador desconhecido: '{base_raw}')" if base_raw else ""
                self.lbl_preset_status.setText(
                    f"<b>Personalizado</b> · nenhuma correspondência exata com os presets{detail}."
                )

        frame_rate = str(self.bootstrap.get("settings", {}).get("frame_rate", "default")).strip()
        if frame_rate in ("", "default"):
            self.lbl_preset_fps.setText("Limite de FPS: padrão (sem cap explícito no settings.ini).")
        else:
            self.lbl_preset_fps.setText(f"Limite de FPS: {frame_rate} (frame_rate no settings.ini).")

        settings_path = str(self.bootstrap.get("settingsPath", ""))
        read_only = bool(settings_path) and os.path.isfile(settings_path) and not os.access(settings_path, os.W_OK)
        self.lbl_preset_warn.setVisible(read_only)
        if read_only:
            self.lbl_preset_warn.setText(
                "Aviso: settings.ini está somente leitura — o jogo, o F10 e o launcher podem não "
                "conseguir salvar alterações (libere com chmod u+w no arquivo)."
            )

        self.lbl_preset_rec.setText(f"Recomendado para esta GPU: {rec_label} ★")
        self.lbl_preset_now.setText(PROFILE_CUSTOM_NOTE)
        for tier, btn in self.preset_buttons.items():
            label = PRESET_LABELS[tier]
            title = f"{label} ★" if tier == rec else label
            hint = PRESET_HINTS.get(tier, "")
            btn.setText(title)
            if hint:
                btn.setToolTip(hint)
            btn.blockSignals(True)
            btn.setChecked(tier == active)
            btn.blockSignals(False)

    def _refresh_waterfix_ui(self) -> None:
        vram_item = self.launch_widgets.get("vramSaver")
        water_item = self.launch_widgets.get("waterFix")
        if not vram_item or not water_item:
            return
        vram_on = vram_item[1].isChecked()
        water_chk = water_item[1]
        water_chk.setEnabled(not vram_on)
        self.lbl_waterfix_hint.setVisible(vram_on)
        water_chk.setToolTip(
            "Desative Economia de VRAM (vramSaver) para usar waterFix." if vram_on else ""
        )

    def _save_setting_changes(self, changes: dict[str, str], pill: str, rebuild_form: bool = True) -> None:
        # Ajuste controlado pelo perfil (upscaler/FG/RT...) fora do padrão
        # troca para Personalizado, como no Windows. Só conta valor que mudou,
        # para salvar a aba inteira sem mexer nesses itens não trocar o perfil.
        self._ensure_custom_profile_for_keys(self._changed_setting_keys(changes))
        res = self._run_plan_sync(
            [
                "settings",
                "--config",
                str(self.paths["cfg"]),
                "--data-dir",
                str(self._data_dir()),
                "--input",
                "-",
            ],
            stdin_text=json.dumps(changes),
        )
        self.bootstrap["settings"] = res.get("values", {})
        if rebuild_form:
            self._rebuild_graphics_form()
        else:
            self._apply_upscaling_dimming()
        self._populate_quick_graphics()
        self._refresh_xess_ui()
        self._refresh_preset_ui()
        self.lbl_status_pill.setText(pill)
        self._log_console(f"settings.ini atualizado em {res.get('path')}.")

    def _on_single_setting_changed(self, key: str, cmb: QComboBox) -> None:
        if self._syncing_ui or self.smoke_test:
            return
        val = str(cmb.currentData() or "default")
        try:
            self._save_setting_changes(
                {key: val},
                f"{key} salvo",
                rebuild_form=False,
            )
        except Exception as exc:
            self.lbl_status_pill.setText("Erro ao salvar gráfico")
            self._log_console(f"Erro ao salvar {key}: {exc}")

    def _on_quick_setting_changed(self, changed_key: str) -> None:
        if self._syncing_ui:
            return
        mapping = {
            "upscaler": str(self.cmb_quick_upscaler.currentData() or "default"),
            "upscaler_mode": str(self.cmb_quick_upscaler_mode.currentData() or "default"),
            "frame_generation": str(self.cmb_quick_fg.currentData() or "default"),
            "frame_generator": str(self.cmb_quick_fg_gen.currentData() or "default"),
            "frame_rate": str(self.cmb_quick_fps.currentData() or "default"),
        }
        try:
            self._save_setting_changes(
                {changed_key: mapping[changed_key]},
                f"{changed_key} atualizado",
            )
            if changed_key in ("frame_generation", "frame_generator"):
                self._maybe_auto_sync_heroic("frame generation")
        except Exception as exc:
            QMessageBox.critical(self, "Erro ao salvar ajuste gráfico", str(exc))

    def _on_upscaling_form_changed(self) -> None:
        if self._syncing_ui or self.smoke_test:
            return
        payload: dict[str, str] = {}
        for key in UPSCALING_SETTING_KEYS:
            cmb = self.setting_widgets.get(key)
            if cmb is not None:
                payload[key] = str(cmb.currentData() or "default")
        try:
            self._save_setting_changes(payload, "Upscaling / Frame Gen salvo", rebuild_form=False)
            self._maybe_auto_sync_heroic("upscaling/frame gen")
        except Exception as exc:
            self.lbl_status_pill.setText("Erro ao salvar Upscaling")
            self._log_console(f"Erro ao salvar Upscaling: {exc}")

    def _apply_recommended_xess_2x(self) -> None:
        try:
            if bool(self.bootstrap.get("config", {}).get("launch", {}).get("useMfgUnlocker", False)):
                res = self._run_plan_sync([
                    "config",
                    "--config",
                    str(self.paths["cfg"]),
                    "--set",
                    "launch.useMfgUnlocker=false",
                ])
                self.bootstrap["config"] = res.get("config", self.bootstrap.get("config", {}))
                self._sync_launch_widgets_from_config()
                self._sync_gfx_xemfg_from_config()
            self._save_setting_changes(
                {
                    "upscaler": "fsr",
                    "upscaler_mode": "quality",
                    "frame_generation": "2x",
                    "frame_generator": "xess",
                },
                "Configuração oficial XeSS 2× aplicada (LARP_XESS_FG=2)",
            )
            self._maybe_auto_sync_heroic("XeSS 2x padrão")
        except Exception as exc:
            QMessageBox.critical(self, "Erro ao aplicar XeSS 2×", str(exc))

    def _apply_recommended_fsr_2x(self) -> None:
        self._apply_recommended_xess_2x()

    def _on_gfx_xemfg_changed(self) -> None:
        if self._syncing_ui:
            return
        enabled = self.chk_gfx_xemfg.isChecked()
        self.cmb_gfx_xemfg_frames.setEnabled(enabled)
        frames = int(self.cmb_gfx_xemfg_frames.currentData() or 3)
        old_launch = self.bootstrap.get("config", {}).get("launch", {})
        # useMfgUnlocker é controlado pelo perfil (regra do Windows).
        flip_custom = (
            bool(old_launch.get("useMfgUnlocker", False)) != enabled
            and not self._profile_is_custom()
        )
        try:
            args = [
                "config",
                "--config",
                str(self.paths["cfg"]),
                "--set",
                f"launch.useMfgUnlocker={'true' if enabled else 'false'}",
                "--set",
                f"launch.xemfgFrames={frames}",
            ]
            if flip_custom:
                args.extend(["--set", "launch.sherexCustom=true"])
            res = self._run_plan_sync(args)
            self.bootstrap["config"] = res.get("config", self.bootstrap.get("config", {}))
            if flip_custom:
                self.prefs["sherexProfile"] = "custom"
                self.prefs["sherexProfileMigrated"] = True
                self._save_prefs()
                self._log_console(
                    "Sherex UI: perfil alterado para Personalizado (XeMFG/MFG Unlocker alterado)."
                )
            self._sync_launch_widgets_from_config()
            self._populate_quick_graphics()
            self._refresh_preset_ui()
            self._refresh_xess_ui()
            self.lbl_status_pill.setText("XeMFG atualizado")
            self._log_console(f"XeMFG salvo: useMfgUnlocker={enabled}, xemfgFrames={frames}x.")
            self._maybe_auto_sync_heroic("XeMFG")
        except Exception as exc:
            QMessageBox.critical(self, "Erro ao salvar XeMFG", str(exc))

    def _apply_preset(self, tier: str) -> None:
        try:
            # Presets só existem no Personalizado (como no Windows).
            self._ensure_custom_profile_for_keys(["upscaler"])
            synced_presets = self.launcher_sync.get("presets", {})
            if isinstance(synced_presets, dict) and tier in synced_presets and isinstance(synced_presets[tier], list):
                payload = {str(p[0]): str(p[1]) for p in synced_presets[tier] if isinstance(p, (list, tuple)) and len(p) >= 2}
                self._save_setting_changes(
                    payload,
                    f"Preset {PRESET_LABELS.get(tier, tier)} aplicado",
                    rebuild_form=True,
                )
                self._refresh_preset_ui(explicit_tier=tier)
                self._maybe_auto_sync_heroic(f"preset {tier}")
                return
            if tier in BUILTIN_EXTRA_PRESETS:
                self._save_setting_changes(
                    dict(BUILTIN_EXTRA_PRESETS[tier]),
                    f"Preset {PRESET_LABELS.get(tier, tier)} aplicado",
                    rebuild_form=True,
                )
                self._refresh_preset_ui(explicit_tier=tier)
                self._maybe_auto_sync_heroic(f"preset {tier}")
                return
            res = self._run_plan_sync([
                "settings",
                "--config",
                str(self.paths["cfg"]),
                "--data-dir",
                str(self._data_dir()),
                "--preset",
                tier,
            ])
            self.bootstrap["settings"] = res.get("values", {})
            self._rebuild_graphics_form()
            self._populate_quick_graphics()
            self._refresh_xess_ui()
            self._refresh_preset_ui(explicit_tier=tier)
            self.lbl_status_pill.setText(f"Preset {PRESET_LABELS.get(tier, tier)} aplicado")
            self._log_console(f"Preset '{tier}' aplicado em {res.get('path')}.")
            self._maybe_auto_sync_heroic(f"preset {tier}")
        except Exception as exc:
            QMessageBox.critical(self, "Erro ao aplicar preset", str(exc))

    def _save_graphics_settings(self) -> None:
        payload = {key: cmb.currentData() for key, cmb in self.setting_widgets.items()}
        try:
            self._ensure_custom_profile_for_keys(
                self._changed_setting_keys({str(k): str(v) for k, v in payload.items()})
            )
            res = self._run_plan_sync(
                [
                    "settings",
                    "--config",
                    str(self.paths["cfg"]),
                    "--data-dir",
                    str(self._data_dir()),
                    "--input",
                    "-",
                ],
                stdin_text=json.dumps(payload),
            )
            self.bootstrap["settings"] = res.get("values", {})
            self._rebuild_graphics_form()
            self._populate_quick_graphics()
            self._refresh_xess_ui()
            self._refresh_preset_ui()
            self.lbl_status_pill.setText("Gráficos salvos")
            self._log_console(f"settings.ini salvo em {res.get('path')}.")
            self._maybe_auto_sync_heroic("gráficos")
        except Exception as exc:
            QMessageBox.critical(self, "Erro ao salvar gráficos", str(exc))

    def _collect_launch_config(self) -> dict[str, Any]:
        cfg = json.loads(json.dumps(self.bootstrap.get("config", {})))
        launch = cfg.setdefault("launch", {})
        for key, (kind, widget) in self.launch_widgets.items():
            if kind == "bool":
                launch[key] = bool(widget.isChecked())
            elif kind == "select":
                launch[key] = widget.currentData()
            elif kind == "int":
                launch[key] = int(widget.value())
            elif kind == "opt_int":
                txt = widget.text().strip()
                launch[key] = int(txt) if txt else None
            elif kind == "opt_float":
                txt = widget.text().strip()
                launch[key] = float(txt) if txt else None

        # Windows-only fields stay hidden and forced to false on Linux.
        for win_field in self.bootstrap.get("windowsOnlyLaunchFields", ["antiLag", "exclusiveFullscreen"]):
            launch[win_field] = False
        return cfg

    def _sync_gfx_xemfg_from_config(self) -> None:
        if not hasattr(self, "chk_gfx_xemfg"):
            return
        launch = self.bootstrap.get("config", {}).get("launch", {})
        prev = self._syncing_ui
        self._syncing_ui = True
        try:
            enabled = bool(launch.get("useMfgUnlocker", False))
            self.chk_gfx_xemfg.setChecked(enabled)
            self.cmb_gfx_xemfg_frames.setEnabled(enabled)
            x_idx = self.cmb_gfx_xemfg_frames.findData(int(launch.get("xemfgFrames", 3) or 3))
            if x_idx >= 0:
                self.cmb_gfx_xemfg_frames.setCurrentIndex(x_idx)
        finally:
            self._syncing_ui = prev

    def _save_launch_config(self) -> None:
        if self._syncing_ui or self.smoke_test:
            return
        try:
            cfg = self._collect_launch_config()
            new_lang = str(self.cmb_menu_lang.currentData() or "auto")
            old_launch = self.bootstrap.get("config", {}).get("launch", {})
            # Resolução/ultrawide/MFG fora do padrão viram Personalizado (Windows).
            flip_custom = False
            if not bool(old_launch.get("sherexCustom", False)) and any(
                cfg.get("launch", {}).get(k) != old_launch.get(k)
                for k in LAUNCH_PROFILE_KEYS
            ):
                cfg["launch"]["sherexCustom"] = True
                flip_custom = True
            if cfg.get("launch") == old_launch and new_lang == self._lang_pref():
                return
            res = self._run_plan_sync(
                ["config", "--config", str(self.paths["cfg"]), "--input", "-"],
                stdin_text=json.dumps(cfg),
            )
            self.bootstrap["config"] = res.get("config", cfg)
            self.prefs["lang"] = new_lang
            if flip_custom:
                self.prefs["sherexProfile"] = "custom"
                self.prefs["sherexProfileMigrated"] = True
                self._log_console(
                    "Sherex UI: perfil alterado para Personalizado (opção de execução alterada)."
                )
            self._save_prefs()
            self._sync_gfx_xemfg_from_config()
            self._populate_quick_graphics()
            self._refresh_preset_ui()
            self._refresh_xess_ui()
            self._refresh_storage_ui()
            self._refresh_waterfix_ui()
            if not bool(cfg.get("launch", {}).get("trueKeys", False)):
                try:
                    tk_res = cleanup_truekeys_in_game_dir(self._game_dir())
                    if tk_res != "off":
                        self._log_console(f"TrueKeys: {tk_res}")
                except Exception as exc:
                    self._log_console(f"Aviso ao limpar TrueKeys: {exc}")
            self.lbl_status_pill.setText("Configuração salva")
            self._log_console(f"launcher-config.json salvo em {res.get('path')}.")
            self._maybe_auto_sync_heroic("execução e controles")
        except Exception as exc:
            self.lbl_status_pill.setText("Valor inválido / incompleto")
            self._log_console(f"Aviso ao salvar configuração: {exc}")

    def _toggle_experimental(self, checked: bool) -> None:
        self.exp_box.setVisible(checked)
        self.btn_toggle_exp.setText(
            ("▾ " if checked else "▸ ") + "Experimental no Linux (recursos novos testados no Windows)"
        )

    def _save_bindings(self) -> None:
        if self._syncing_ui or self.smoke_test:
            return
        keys: dict[str, list[str]] = {}
        for row, action in enumerate(self.binding_action_order):
            item = self.tbl_bindings.item(row, 1)
            raw = item.text() if item else ""
            tokens = [t.strip() for t in raw.split(",") if t.strip()]
            keys[action] = tokens

        payload = {
            "sensitivity": float(self.spn_bind_sens.value()),
            "nativeAim": self.chk_bind_native_aim.isChecked(),
            "aimSensitivity": float(self.spn_bind_aim.value()),
            "invertY": self.chk_bind_invert_y.isChecked(),
            "menuMouse": self.chk_bind_menu_mouse.isChecked(),
            "prompts": self.cmb_bind_prompts.currentData(),
            "keyboardDriving": self.chk_bind_kbd_driving.isChecked(),
            "vehicleAutoCenter": self.cmb_bind_autocenter.currentData(),
            "nativeActions": self.chk_bind_native_actions.isChecked(),
            "wheelWeaponSwitch": self.chk_bind_wheel_weapon.isChecked(),
            "sprintMode": self.cmb_bind_sprint.currentData(),
            "keys": keys,
        }
        old_b = self.bootstrap.get("bindings", {}).get("bindings")
        if payload == old_b:
            return
        try:
            res = self._run_plan_sync(
                ["bindings", "--config", str(self.paths["cfg"]), "--input", "-"],
                stdin_text=json.dumps(payload),
            )
            self.bootstrap["bindings"] = res
            self.lbl_bindings_path.setText(
                f"bindings.ini: {res.get('path', '')} ({'existente' if res.get('exists') else 'será criado automaticamente'})"
            )
            self.lbl_status_pill.setText("bindings.ini salvo")
            self._log_console(f"bindings.ini salvo em {res.get('path')}.")
            self._maybe_auto_sync_heroic("bindings.ini")
        except Exception as exc:
            self.lbl_status_pill.setText("Erro ao salvar bindings.ini")
            self._log_console(f"Erro ao salvar bindings.ini: {exc}")

    def _apply_classic_pc_bindings(self) -> None:
        try:
            res = self._run_plan_sync(
                ["bindings", "--config", str(self.paths["cfg"]), "--input", "-"],
                stdin_text=json.dumps(CLASSIC_PC_BINDINGS),
            )
            self.bootstrap["bindings"] = res
            self._populate_bindings(res)
            if not bool(self.bootstrap.get("config", {}).get("launch", {}).get("keyboardMouse", False)):
                cfg_res = self._run_plan_sync([
                    "config",
                    "--config",
                    str(self.paths["cfg"]),
                    "--set",
                    "launch.keyboardMouse=true",
                ])
                self.bootstrap["config"] = cfg_res.get("config", self.bootstrap.get("config", {}))
                self._sync_launch_widgets_from_config()
                self._populate_quick_graphics()
            self.lbl_status_pill.setText("Perfil Classic PC aplicado")
            self._log_console("Perfil Classic PC (padrão Windows) aplicado em bindings.ini e LARP_MNK=1 ativado.")
            self._maybe_auto_sync_heroic("perfil Classic PC")
        except Exception as exc:
            QMessageBox.critical(self, "Erro ao aplicar perfil Classic PC", str(exc))

    def _reset_bindings(self) -> None:
        try:
            res = self._run_plan_sync(["bindings", "--config", str(self.paths["cfg"]), "--reset"])
            self.bootstrap["bindings"] = res
            self._populate_bindings(res)
            self.lbl_status_pill.setText("bindings.ini restaurado")
            self._log_console("bindings.ini restaurado para os padrões.")
        except Exception as exc:
            QMessageBox.critical(self, "Erro ao restaurar bindings.ini", str(exc))

    # ------------------------------------------------------------------
    # Actions: Updates
    # ------------------------------------------------------------------

    def _on_update_opts_changed(self) -> None:
        channel = str(self.cmb_channel.currentData() or "stable")
        auto_upd = "true" if self.chk_auto_update.isChecked() else "false"
        try:
            res = self._run_plan_sync([
                "config",
                "--config",
                str(self.paths["cfg"]),
                "--set",
                f"launch.updateChannel={channel}",
                "--set",
                f"launch.autoUpdate={auto_upd}",
            ])
            self.bootstrap["config"] = res.get("config", self.bootstrap.get("config", {}))
            self._log_console(f"Preferências de atualização salvas (channel={channel}, autoUpdate={auto_upd}).")
        except Exception as exc:
            self._log_console(f"Erro ao salvar preferências de atualização: {exc}")

    def _on_notify_toggled(self, checked: bool) -> None:
        self.prefs["notify"] = bool(checked)
        self._save_prefs()

    def _check_updates_background(self) -> None:
        self.btn_check_upd.setEnabled(False)
        args = [
            "check-update",
            "--config",
            str(self.paths["cfg"]),
            "--root",
            str(self.paths["root"]),
            "--base",
            str(self.paths["base"]),
            "--lang",
            self._lang(),
            "--timeout",
            "5",
        ]
        if self._notify_enabled():
            args.append("--notify")

        def done(rc: int, out: str, err: str) -> None:
            self.btn_check_upd.setEnabled(True)
            if rc != 0:
                self._log_console(f"check-update (offline/aviso): {err.strip()}")
                return
            try:
                info = json.loads(out)
            except Exception as exc:
                self._log_console(f"check-update resposta inválida: {exc}")
                return
            self.latest_update_info = info
            avail = bool(info.get("updateAvailable"))
            cur_v = info.get("currentVersion", "?")
            lat_v = info.get("latestVersion", "?")
            ed = info.get("edition", "amd").upper()
            if avail:
                why = info.get("whyPt") or info.get("whyEn") or ""
                self.lbl_update_banner.setText(
                    f"Atualização disponível: Sherex {ed} v{lat_v} (instalada: v{cur_v}). {why}"
                )
                self.update_banner.setVisible(True)
                self.lbl_upd_status.setText(f"Instalado: v{cur_v} · Nova versão: v{lat_v} ({info.get('source', 'GitHub')})")
            else:
                self.update_banner.setVisible(False)
                self.lbl_upd_status.setText(f"Atualizado: Sherex {ed} v{cur_v}")

        self._run_bg(self._updater_cmd(*args), done)

    def _load_releases(self, quiet: bool = False) -> None:
        self.btn_load_releases.setEnabled(False)
        self.btn_load_releases.setText("Carregando...")
        if self.cmb_releases.count() == 0:
            self.cmb_releases.addItem("Carregando versões do repositório oficial...", "")

        def done(rc: int, out: str, err: str) -> None:
            self.btn_load_releases.setEnabled(True)
            self.btn_load_releases.setText("Listar versões")
            if rc != 0:
                self._log_console(f"list-releases erro: {err.strip()}")
                if self.cmb_releases.count() == 1 and self.cmb_releases.itemData(0) == "":
                    self.cmb_releases.clear()
                if not quiet:
                    QMessageBox.warning(self, "Releases", err or "Falha ao listar versões.")
                return
            try:
                items = json.loads(out)
                self.releases_cache = items
                self.cmb_releases.clear()
                selected_idx = 0
                for idx, item in enumerate(items):
                    tag = item.get("tag", "")
                    ed = item.get("edition", "amd").upper()
                    ver = item.get("version", tag)
                    flags = []
                    if item.get("installed"):
                        flags.append("instalada")
                        selected_idx = idx
                    if item.get("prerelease"):
                        flags.append("teste")
                    suffix = f" ({', '.join(flags)})" if flags else ""
                    self.cmb_releases.addItem(f"Sherex {ed} v{ver}{suffix} [{tag}]", tag)
                if self.cmb_releases.count() > 0:
                    self.cmb_releases.setCurrentIndex(selected_idx)
                self._log_console(f"{len(items)} versões carregadas do repositório oficial.")
            except Exception as exc:
                self._log_console(f"list-releases erro ao processar JSON: {exc}")
                if not quiet:
                    QMessageBox.warning(self, "Releases", str(exc))

        self._run_bg(
            self._updater_cmd("list-releases", "--root", str(self.paths["root"]), "--base", str(self.paths["base"])),
            done,
        )

    def _install_selected_tag(self) -> None:
        tag = self.cmb_releases.currentData()
        if not tag:
            QMessageBox.information(self, "Versões", "Clique em 'Listar versões' e escolha uma versão primeiro.")
            return
        self._install_update(str(tag))

    def _install_update(self, tag: str | None) -> None:
        self.lbl_upd_progress.setText("Verificando atualização...")
        self.lbl_upd_progress.setVisible(True)
        self.upd_progress.setRange(0, 0)
        self.upd_progress.setVisible(True)
        self.btn_upd_now.setEnabled(False)
        self.btn_banner_update.setEnabled(False)
        self.btn_install_tag.setEnabled(False)

        args = [
            "update",
            "--config",
            str(self.paths["cfg"]),
            "--root",
            str(self.paths["root"]),
            "--base",
            str(self.paths["base"]),
            "--cache-dir",
            str(self._cache_dir()),
            "--game-dir",
            str(self._game_dir()),
            "--lang",
            self._lang(),
            "--clean-cache",
            "--progress",
        ]
        if self._notify_enabled():
            args.append("--notify")
        if tag:
            args.extend(["--tag", tag, "--allow-downgrade", "--allow-edition-switch", "--force"])

        def on_progress_line(line: str) -> None:
            self._log_console(line)
            if line.strip():
                self.lbl_upd_progress.setText(line.strip())
            m = re.search(r"\((\d+)%", line)
            if m:
                pct = max(0, min(100, int(m.group(1))))
                self.upd_progress.setRange(0, 100)
                self.upd_progress.setValue(pct)

        def done(rc: int, out: str, err: str) -> None:
            self.upd_progress.setVisible(False)
            self.lbl_upd_progress.setVisible(False)
            self.btn_upd_now.setEnabled(True)
            self.btn_banner_update.setEnabled(True)
            self.btn_install_tag.setEnabled(True)
            if rc != 0:
                self._log_console(f"update erro: {err}")
                QMessageBox.warning(self, "Atualização", err or "Falha ao atualizar.")
                return
            try:
                res = json.loads(out)
                if res.get("updated"):
                    new_ver = str(res.get("info", {}).get("latestVersion") or "").strip()
                    self.prefs["shadersRequired"] = True
                    self.prefs["shadersRequiredVersion"] = new_ver
                    if new_ver:
                        self.prefs["lastInstalledVersion"] = new_ver
                    if not self.smoke_test:
                        self._save_prefs()
                self._load_bootstrap()
                self._check_updates_background()
                if res.get("updated"):
                    self._maybe_auto_sync_heroic("atualização de versão")
                    note = ""
                    if res.get("plannerOutdated"):
                        note = (
                            f"\n\nAviso: sherex-plan está na v{res.get('plannerVersion')}; "
                            "recompile o port se a nova release adicionar opções."
                        )
                    QMessageBox.information(
                        self,
                        "Atualização concluída",
                        f"Atualizado para v{res['info']['latestVersion']}. "
                        f"Arquivos removidos: {res.get('prunedFiles', 0)}. "
                        f"Cache limpo: {format_bytes(int(res.get('cacheFreedBytes', 0)))}.{note}\n\n"
                        "A atualização obrigatória de shaders será iniciada agora automaticamente.",
                    )
                    self.tabs.setCurrentIndex(0)
                    if self.game_runner is None and not self.smoke_test:
                        self._on_prepare_shaders()
                else:
                    reason = res.get("skippedReason")
                    info_obj = res.get("info", {})
                    ed = str(info_obj.get("edition") or "amd").upper()
                    cur_v = str(info_obj.get("currentVersion") or "?")
                    if reason == "up-to-date":
                        msg = f"Você já está na versão mais recente (Sherex {ed} v{cur_v})."
                    elif reason == "downgrade-requires-flag":
                        msg = (
                            "A atualização sugerida é uma versão anterior (downgrade). "
                            "Se quiser instalá-la, selecione-a na lista abaixo e clique em 'Instalar selecionada'."
                        )
                    elif reason == "edition-switch-requires-flag":
                        msg = (
                            "A atualização sugerida troca a edição (AMD/RDNA). "
                            "Selecione a versão desejada na lista abaixo e clique em 'Instalar selecionada'."
                        )
                    else:
                        msg = reason or "Nenhuma alteração aplicada."
                    QMessageBox.information(self, "Atualização", msg)
            except Exception as exc:
                QMessageBox.warning(self, "Atualização", str(exc))

        self._run_bg(self._updater_cmd(*args), done, on_line=on_progress_line)

    def _on_remove_truekeys_clicked(self) -> None:
        try:
            res = cleanup_truekeys_in_game_dir(self._game_dir())
            if res == "off":
                QMessageBox.information(
                    self,
                    "Remover TrueKeys",
                    "Nenhum resquício do TrueKeys encontrado na pasta do jogo.",
                )
            else:
                self._log_console(f"TrueKeys: {res}")
                QMessageBox.information(self, "Remover TrueKeys", res)
        except Exception as exc:
            QMessageBox.warning(self, "Remover TrueKeys", str(exc))

    def _check_launcher_update_background(self) -> None:
        args = [
            "check-launcher-update",
            "--root",
            str(self.paths["root"]),
            "--base",
            str(self.paths["base"]),
            "--timeout",
            "10",
        ]

        def done(rc: int, out: str, err: str) -> None:
            if rc != 0:
                self._log_console(f"check-launcher-update (offline/aviso): {err.strip()}")
                return
            try:
                info = json.loads(out)
            except Exception:
                return
            cur_v = str(info.get("currentLauncherVersion") or DEFAULT_LAUNCHER_PORT_VERSION)
            lat_v = str(info.get("latestLauncherVersion") or cur_v)
            lat_b = str(info.get("latestBranch") or "")
            if info.get("updateAvailable"):
                self.lbl_launcher_upd.setText(
                    f"Launcher Linux: v{cur_v} · Nova versão oficial disponível: v{lat_v} ({lat_b})"
                )

        self._run_bg(self._updater_cmd(*args), done)

    def _on_update_launcher_linux(self) -> None:
        self.lbl_upd_progress.setText("Consultando repositório oficial do launcher...")
        self.lbl_upd_progress.setVisible(True)
        self.upd_progress.setRange(0, 0)
        self.upd_progress.setVisible(True)
        self.btn_upd_launcher.setEnabled(False)
        self.btn_upd_now.setEnabled(False)
        self.btn_banner_update.setEnabled(False)
        self.btn_install_tag.setEnabled(False)

        args = [
            "update-launcher",
            "--root",
            str(self.paths["root"]),
            "--base",
            str(self.paths["base"]),
            "--lang",
            self._lang(),
            "--progress",
        ]
        if self._notify_enabled():
            args.append("--notify")

        def on_progress_line(line: str) -> None:
            self._log_console(line)
            if line.strip():
                self.lbl_upd_progress.setText(line.strip())
            m = re.search(r"\((\d+)%", line)
            if m:
                pct = max(0, min(100, int(m.group(1))))
                self.upd_progress.setRange(0, 100)
                self.upd_progress.setValue(pct)

        def done(rc: int, out: str, err: str) -> None:
            self.upd_progress.setVisible(False)
            self.lbl_upd_progress.setVisible(False)
            self.btn_upd_launcher.setEnabled(True)
            self.btn_upd_now.setEnabled(True)
            self.btn_banner_update.setEnabled(True)
            self.btn_install_tag.setEnabled(True)
            if rc != 0:
                self._log_console(f"update-launcher erro: {err}")
                QMessageBox.warning(self, "Atualizar Launcher Linux", err or "Falha ao atualizar o launcher Linux.")
                return
            try:
                res = json.loads(out)
                self.launcher_sync = load_launcher_sync_meta(self.paths["root"])
                self._load_bootstrap()
                ver = str(res.get("version") or "?")
                branch = str(res.get("branch") or "?")
                commit_short = str(res.get("commit") or "")[:8]
                presets_count = int(res.get("presetsCount") or 0)
                recompiled = "Sim" if res.get("recompiledPlan") else "Não (código-fonte local não presente)"
                self._log_console(
                    f"Launcher Linux sincronizado com {branch} ({commit_short}): "
                    f"{presets_count} presets, sherex-plan recompilado={recompiled}."
                )
                QMessageBox.information(
                    self,
                    "Launcher Linux atualizado",
                    f"Sincronizado com o repositório oficial:\n"
                    f"• Branch: {branch} (v{ver}, commit {commit_short})\n"
                    f"• Presets carregados: {presets_count}\n"
                    f"• sherex-plan recompilado: {recompiled}\n\n"
                    f"{res.get('note') or ''}",
                )
            except Exception as exc:
                QMessageBox.warning(self, "Atualizar Launcher Linux", str(exc))

        self._run_bg(self._updater_cmd(*args), done, on_line=on_progress_line)

    # ------------------------------------------------------------------
    # Actions: Environment & Maintenance
    # ------------------------------------------------------------------

    def _browse_proton(self) -> None:
        d = QFileDialog.getExistingDirectory(self, "Selecionar pasta do GE-Proton", str(Path.home()))
        if d:
            self.cmb_proton.setEditText(d)
            self._save_linux_prefs_from_ui()

    def _save_linux_prefs_from_ui(self) -> None:
        if self._syncing_ui or self.smoke_test:
            return
        proton_data = self.cmb_proton.currentData()
        proton_text = self.cmb_proton.currentText().strip()
        if isinstance(proton_data, str) and proton_data:
            new_proton = proton_data
        elif proton_text.startswith("/"):
            new_proton = proton_text
        else:
            new_proton = ""
        new_fs = bool(self.chk_fullscreen.isChecked())
        new_auto = bool(self.chk_proton_auto.isChecked())
        if (
            new_proton == self.prefs.get("protonPath", "")
            and new_fs == bool(self.prefs.get("fullscreen", True))
            and new_auto == self._proton_auto_update_enabled()
        ):
            return
        self.prefs["protonPath"] = new_proton
        self.prefs["fullscreen"] = new_fs
        self.prefs["protonAutoUpdateLatest"] = new_auto
        self._save_prefs()
        self.lbl_status_pill.setText("Preferências Linux salvas")
        self._log_console("linux-prefs.json salvo.")
        self._maybe_auto_sync_heroic("preferências Linux")

    def _resolve_game_dir(self, raw: str) -> tuple[Path, Path | None]:
        """Normaliza pasta/exe para (game_dir, game_scarlett_master.exe ou None)."""
        p = Path(raw.strip()).expanduser()
        if p.is_file() and p.name.lower() == "game_scarlett_master.exe":
            return p.parent, p
        if (p / "game_scarlett_master.exe").is_file():
            return p, p / "game_scarlett_master.exe"
        if (p / "game" / "game_scarlett_master.exe").is_file():
            return p / "game", p / "game" / "game_scarlett_master.exe"
        return p, None

    def _update_game_dir_status(self) -> None:
        raw = self.txt_game_dir.text().strip()
        if not raw:
            self.lbl_game_status.setText("Pasta do jogo não definida.")
            self.lbl_game_status.setStyleSheet("color: #e6a23c;")
            return
        gdir, exe = self._resolve_game_dir(raw)
        if exe is not None:
            self.lbl_game_status.setText(f"Executável encontrado: {exe}")
            self.lbl_game_status.setStyleSheet("color: #8fd19e;")
        else:
            self.lbl_game_status.setText(f"Aviso: game_scarlett_master.exe não encontrado em {gdir}")
            self.lbl_game_status.setStyleSheet("color: #e06c75;")

    def _on_game_dir_text_changed(self) -> None:
        self._update_game_dir_status()
        self._schedule_save(self._tmr_save_game_dir, 400)

    def _browse_game_dir(self) -> None:
        cur = self.txt_game_dir.text().strip() or str(self.paths["root"].parent)
        chosen = QFileDialog.getExistingDirectory(
            self,
            "Selecionar pasta do jogo (com game_scarlett_master.exe)",
            cur,
        )
        if not chosen:
            return
        gdir, exe = self._resolve_game_dir(chosen)
        if exe is None:
            QMessageBox.warning(
                self,
                "Local do jogo inválido",
                f"Não foi encontrado game_scarlett_master.exe em:\n{gdir}",
            )
            return
        self.txt_game_dir.setText(chosen)
        self._auto_save_game_dir_from_play()

    def _auto_save_game_dir_from_play(self) -> None:
        if self._syncing_ui or self.smoke_test:
            return
        raw = self.txt_game_dir.text().strip()
        if not raw:
            return
        gdir, exe = self._resolve_game_dir(raw)
        if exe is None:
            return
        gdir_str = str(gdir.resolve())
        exe_str = str(exe.resolve())
        cur_saved = str(self.bootstrap.get("config", {}).get("paths", {}).get("gameDir", ""))
        if gdir_str == cur_saved:
            return
        try:
            res = self._run_plan_sync([
                "config",
                "--config",
                str(self.paths["cfg"]),
                "--set",
                f"paths.gameDir={gdir_str}",
            ])
            (self.paths["root"] / "jogo.txt").write_text(f"{exe_str}\n", encoding="utf-8")
            self.bootstrap["config"] = res.get("config", self.bootstrap.get("config", {}))
            prev = self._syncing_ui
            self._syncing_ui = True
            try:
                if "gameDir" in self.path_widgets:
                    self.path_widgets["gameDir"].setText(gdir_str)
            finally:
                self._syncing_ui = prev
            self._refresh_diagnostics()
            self._refresh_storage_ui()
            self.lbl_status_pill.setText("Local do jogo salvo")
            self._log_console(f"Local do jogo salvo automaticamente: {gdir_str} (jogo.txt atualizado).")
            self._maybe_auto_sync_heroic("local do jogo")
        except Exception as exc:
            self.lbl_status_pill.setText("Erro ao salvar local do jogo")
            self._log_console(f"Erro ao salvar local do jogo: {exc}")

    def _browse_path(self, key: str, is_file: bool) -> None:
        cur = self.path_widgets[key].text().strip() or str(self.paths["root"])
        if is_file:
            chosen, _ = QFileDialog.getOpenFileName(self, f"Selecionar {key}", cur)
        else:
            chosen = QFileDialog.getExistingDirectory(self, f"Selecionar {key}", cur)
        if chosen:
            self.path_widgets[key].setText(chosen)
            self._save_paths(silent=True)

    def _save_paths(self, silent: bool = True) -> None:
        if self._syncing_ui or self.smoke_test:
            return
        cfg = json.loads(json.dumps(self.bootstrap.get("config", {})))
        paths_cfg = cfg.setdefault("paths", {})
        new_paths = {key: edit.text().strip() for key, edit in self.path_widgets.items()}
        if all(paths_cfg.get(k, "") == v for k, v in new_paths.items()):
            return
        paths_cfg.update(new_paths)
        launch = cfg.setdefault("launch", {})
        for win_field in self.bootstrap.get("windowsOnlyLaunchFields", ["antiLag", "exclusiveFullscreen"]):
            launch[win_field] = False
        try:
            res = self._run_plan_sync(
                ["config", "--config", str(self.paths["cfg"]), "--input", "-"],
                stdin_text=json.dumps(cfg),
            )
            raw_game = paths_cfg.get("gameDir", "")
            if raw_game:
                _, exe = self._resolve_game_dir(raw_game)
                if exe is not None:
                    (self.paths["root"] / "jogo.txt").write_text(f"{exe.resolve()}\n", encoding="utf-8")
            self.bootstrap["config"] = res.get("config", cfg)
            prev = self._syncing_ui
            self._syncing_ui = True
            try:
                self.txt_game_dir.setText(str(paths_cfg.get("gameDir", "")))
            finally:
                self._syncing_ui = prev
            self._update_game_dir_status()
            self._refresh_diagnostics()
            self.lbl_status_pill.setText("Caminhos salvos")
            self._log_console("Caminhos salvos automaticamente em launcher-config.json.")
            self._maybe_auto_sync_heroic("caminhos")
        except Exception as exc:
            self.lbl_status_pill.setText("Caminho inválido")
            self._log_console(f"Aviso ao salvar caminhos: {exc}")
            if not silent:
                QMessageBox.critical(self, "Erro nos caminhos", str(exc))

    def _refresh_diagnostics(self) -> None:
        lines: list[str] = []
        for tool in ("umu-run", "vulkaninfo", "notify-send", "jq", "zenity", "cabextract"):
            found = shutil.which(tool)
            lines.append(f"{tool:14s}: {found or 'AUSENTE'}")
        lines.append(f"{'sherex-plan':14s}: {self.paths['plan_bin']}")
        lines.append(f"{'sherex-linux':14s}: {self.paths['wrapper']} ({'ok' if self.paths['wrapper'].is_file() else 'AUSENTE'})")

        compiler = self.paths["root"] / "d3dcompiler_47.dll"
        if compiler.is_file():
            digest = sha256_file(compiler)
            ok = digest == COMPILER_SHA
            lines.append(f"{'d3dcompiler':14s}: {'SHA-256 OK' if ok else 'HASH INVÁLIDO'} ({digest[:16]}...)")
        else:
            lines.append(f"{'d3dcompiler':14s}: FALTANDO (use --setup)")

        try:
            cpuinfo = Path("/proc/cpuinfo").read_text(encoding="utf-8", errors="ignore")
            avx2 = "avx2" in cpuinfo.split()
        except Exception:
            avx2 = False
        lines.append(f"{'CPU AVX2':14s}: {'sim' if avx2 else 'não detectado (exigido pelo motor)'}")

        protons = detect_protons()
        lines.append(f"{'Protons':14s}: {len(protons)} encontrado(s)")
        for lbl, _ in protons[:3]:
            lines.append(f"  - {lbl}")

        self.lbl_diag.setPlainText("\n".join(lines))

    def _run_setup(self) -> None:
        self._log_console("Sherex UI: executando sherex-linux.sh --setup ...")
        self._run_bg(
            [str(self.paths["wrapper"]), "--setup"],
            lambda rc, out, err: (
                self._log_console(out + err),
                self._refresh_diagnostics(),
                QMessageBox.information(self, "Setup", "Setup concluído." if rc == 0 else f"Setup falhou (código {rc})."),
            ),
            on_line=self._log_console,
        )

    def _on_clean_cache(self) -> None:
        try:
            dry = self._run_plan_sync([
                "clean-cache",
                "--config",
                str(self.paths["cfg"]),
                "--root",
                str(self.paths["root"]),
                "--cache-dir",
                str(self._cache_dir()),
                "--data-dir",
                str(self._data_dir()),
                "--game-dir",
                str(self._game_dir()),
                "--no-effects",
            ])
            est = format_bytes(int(dry.get("freedBytes", 0)))
            reply = QMessageBox.question(
                self,
                "Limpar cache de shaders",
                f"Limpar cache em:\n{dry.get('cacheDir')}\n\n"
                f"Tamanho atual: {est}\nSaves e settings.ini serão preservados.",
            )
            if reply != QMessageBox.StandardButton.Yes:
                return
            res = self._run_plan_sync([
                "clean-cache",
                "--config",
                str(self.paths["cfg"]),
                "--root",
                str(self.paths["root"]),
                "--cache-dir",
                str(self._cache_dir()),
                "--data-dir",
                str(self._data_dir()),
                "--game-dir",
                str(self._game_dir()),
            ])
            freed = format_bytes(int(res.get("freedBytes", 0)))
            self._log_console(f"Cache limpo ({freed} liberados) em {res.get('cacheDir')}.")
            QMessageBox.information(self, "Cache limpo", f"Espaço liberado: {freed}.")
        except Exception as exc:
            QMessageBox.critical(self, "Erro ao limpar cache", str(exc))

    def _desktop_entry_path(self) -> Path:
        return Path.home() / ".local/share/applications/sherex-amd.desktop"

    def _update_desktop_button_text(self) -> None:
        if self._desktop_entry_path().is_file():
            self.btn_desktop.setText("Remover atalho do menu (.desktop)")
        else:
            self.btn_desktop.setText("Criar atalho no menu (.desktop)")

    def _toggle_desktop_entry(self) -> None:
        p = self._desktop_entry_path()
        if p.is_file():
            p.unlink(missing_ok=True)
            self._log_console(f"Atalho removido: {p}")
        else:
            p.parent.mkdir(parents=True, exist_ok=True)
            sh_launcher = self.paths["root"] / "sherex-launcher-linux.sh"
            exec_cmd = (
                f"\"{sh_launcher}\""
                if sh_launcher.is_file()
                else f"python3 \"{Path(__file__).resolve()}\""
            )
            content = (
                "[Desktop Entry]\n"
                "Type=Application\n"
                "Name=Port Sherex Linux\n"
                "Comment=Launcher Linux independente do Sherex AMD\n"
                f"Exec={exec_cmd}\n"
                f"Path={self.paths['root']}\n"
                "Icon=applications-games\n"
                "Terminal=false\n"
                "Categories=Game;\n"
            )
            p.write_text(content, encoding="utf-8")
            self._log_console(f"Atalho criado: {p}")
        self._update_desktop_button_text()

    def _open_path(self, target: Path) -> None:
        target.mkdir(parents=True, exist_ok=True)
        subprocess.Popen(["xdg-open", str(target)])

    def _open_saves_dir(self) -> None:
        self._open_path(self._data_dir() / "7952987A")

    def _open_logs_dir(self) -> None:
        self._open_path(self.paths["base"] / "logs")

    def _open_latest_log(self) -> None:
        if self._last_log_file and self._last_log_file.is_file():
            subprocess.Popen(["xdg-open", str(self._last_log_file)])
        else:
            self._open_logs_dir()

    # ------------------------------------------------------------------
    # Console & Log tailing
    # ------------------------------------------------------------------

    def _setup_log_timer(self) -> None:
        self.log_timer = QTimer(self)
        self.log_timer.timeout.connect(self._poll_latest_log)
        self.log_timer.start(800)
        self.shader_elapsed_timer = QTimer(self)
        self.shader_elapsed_timer.timeout.connect(self._refresh_shader_ui)

    def _poll_latest_log(self) -> None:
        latest: Path | None = None
        if self._active_run_log is not None and self._active_run_log.is_file():
            latest = self._active_run_log
        else:
            log_dir = self.paths["base"] / "logs"
            if not log_dir.is_dir():
                return
            files = sorted(glob.glob(str(log_dir / "sherex-*.log")), key=os.path.getmtime)
            if not files:
                return
            latest = Path(files[-1])
        if self._last_log_file != latest:
            self._last_log_file = latest
            self._last_log_pos = 0
            if self._active_run_log != latest:
                try:
                    size = latest.stat().st_size
                    if size > 32768:
                        self._last_log_pos = size - 32768
                except OSError:
                    pass
        try:
            with latest.open("r", encoding="utf-8", errors="replace") as fh:
                fh.seek(self._last_log_pos)
                chunk = fh.read()
                self._last_log_pos = fh.tell()
            if chunk:
                for line in chunk.splitlines():
                    self._log_console(line)
                    if self.running_mode == "shaders" and self._active_run_log == latest:
                        self._ingest_shader_line(line)
        except OSError:
            pass

    def _log_console(self, text: str) -> None:
        for line in text.splitlines():
            self.console_lines.append(line)
            if len(self.console_lines) > 4000:
                self.console_lines = self.console_lines[-3000:]
            filt = self.txt_log_filter.text().strip().lower()
            if not filt or filt in line.lower():
                self.txt_console.appendPlainText(line)
        if self.chk_autoscroll.isChecked():
            self.txt_console.moveCursor(QTextCursor.MoveOperation.End)

    def _apply_log_filter(self) -> None:
        filt = self.txt_log_filter.text().strip().lower()
        filtered = [l for l in self.console_lines if not filt or filt in l.lower()]
        self.txt_console.setPlainText("\n".join(filtered))
        if self.chk_autoscroll.isChecked():
            self.txt_console.moveCursor(QTextCursor.MoveOperation.End)

    def _copy_console(self) -> None:
        QApplication.clipboard().setText(self.txt_console.toPlainText())

    def _clear_console(self) -> None:
        self.console_lines.clear()
        self.txt_console.clear()


def run_smoke_test(win: SherexLauncherWindow) -> int:
    # Smoke determinístico em português (o padrão novo é Automático/do PC).
    win._set_language("pt")
    assert win.tabs.count() == 5, f"esperado 5 abas, obtido {win.tabs.count()}"
    assert "antiLag" not in win.launch_widgets, "antiLag deve ficar oculto no Linux"
    assert "exclusiveFullscreen" not in win.launch_widgets, "exclusiveFullscreen deve ficar oculto no Linux"
    collected = win._collect_launch_config()
    assert collected["launch"]["antiLag"] is False, "antiLag deve ser false"
    assert collected["launch"]["exclusiveFullscreen"] is False, "exclusiveFullscreen deve ser false"
    assert len(win.setting_widgets) > 10, "aba Gráficos não populada"
    assert len(win.binding_action_order) >= 30, "editor de bindings.ini não populado"
    inst_ver = str(win.bootstrap.get("installedVersion") or "")
    assert re.match(r"^\d+\.\d+", inst_ver), f"versão instalada inválida: {inst_ver!r}"
    assert win.cmb_quick_upscaler.count() >= 4, "Gráficos rápidos (upscaler) não populado"
    assert len(win.bootstrap.get("runtimes", [])) >= 5, "lista de runtimes não populada"
    save_buttons = [
        btn.text() for btn in win.findChildren(QPushButton) if "salvar" in btn.text().lower()
    ]
    assert not save_buttons, f"botões de salvar ainda presentes: {save_buttons}"
    for t in (
        win._tmr_save_launch,
        win._tmr_save_bindings,
        win._tmr_save_linux_prefs,
        win._tmr_save_game_dir,
    ):
        assert not t.isActive(), "timer de auto-save não deve estar ativo após inicialização"
    assert hasattr(win, "shaders_required_banner") and hasattr(win, "btn_prepare_required")
    orig_req = bool(win.prefs.get("shadersRequired", False))
    orig_req_ver = str(win.prefs.get("shadersRequiredVersion", ""))
    try:
        win._set_shaders_required(True, "2.5.28", save=False)
        assert not win.shaders_required_banner.isHidden(), "banner obrigatório de shaders deveria aparecer"
        assert not win.btn_play.isEnabled(), "botão Jogar deve ficar bloqueado quando shaders são obrigatórios"
        assert win.btn_prepare.objectName() == "AccentButton", "botão Preparar Shaders deve receber destaque"
        win._set_shaders_required(False, "", save=False)
        assert win.shaders_required_banner.isHidden(), "banner obrigatório de shaders deveria ocultar após conclusão"
        assert win.btn_play.isEnabled(), "botão Jogar deve ser liberado após conclusão"
        assert win.btn_play.text() == "Jogar", "texto do botão Jogar deve voltar ao normal"
    finally:
        win._set_shaders_required(orig_req, orig_req_ver, save=False)
    assert win.bootstrap.get("settings", {}).get("frame_generator") == "xess", "frame_generator padrão esperado: xess"
    assert win.bootstrap.get("settings", {}).get("frame_generation") == "2x", "frame_generation padrão esperada: 2x"
    assert "upscaler_mode" in win.setting_widgets and bool(win.bootstrap.get("settings", {}).get("upscaler_mode", "default")), "upscaler_mode deve existir na UI"
    assert hasattr(win, "btn_apply_recommended_fg") and "xess" in win.btn_apply_recommended_fg.text().lower()
    assert hasattr(win, "cmb_play_storage") and "storageType" in win.launch_widgets
    assert win.cmb_play_storage.currentData() == "ssd", "storageType padrão esperado: ssd"
    assert hasattr(win, "btn_classic_pc_bind") and "classic pc" in win.btn_classic_pc_bind.text().lower()
    assert win.bootstrap.get("config", {}).get("launch", {}).get("keyboardMouse") is True, "keyboardMouse padrão esperado: true"
    b_data = win.bootstrap.get("bindings", {}).get("bindings", {})
    b_keys = b_data.get("keys", {})
    assert b_keys.get("A") == ["Space", "Enter"], f"A esperado ['Space', 'Enter'], obtido {b_keys.get('A')}"
    assert b_keys.get("LS") == ["Shift"], f"LS esperado ['Shift'], obtido {b_keys.get('LS')}"
    assert b_keys.get("B") == ["Ctrl", "Backspace"], f"B esperado ['Ctrl', 'Backspace'], obtido {b_keys.get('B')}"
    assert b_keys.get("LT") == ["Mouse2"], f"LT esperado ['Mouse2'], obtido {b_keys.get('LT')}"
    assert b_data.get("invertY") is False, f"invertY esperado False, obtido {b_data.get('invertY')}"
    orig_cmb_idx = win.cmb_quick_console.currentIndex()
    ev_cmb = QWheelEvent(
        QPointF(10, 10),
        win.cmb_quick_console.mapToGlobal(QPointF(10, 10)),
        QPointF(0, 0).toPoint(),
        QPointF(0, -120).toPoint(),
        Qt.MouseButton.NoButton,
        Qt.KeyboardModifier.NoModifier,
        Qt.ScrollPhase.NoScrollPhase,
        False,
    )
    QApplication.sendEvent(win.cmb_quick_console, ev_cmb)
    assert not ev_cmb.isAccepted(), "wheel em QComboBox deveria ser ignorado"
    assert win.cmb_quick_console.currentIndex() == orig_cmb_idx, "wheel mudou QComboBox"

    orig_spn_val = win.spn_bind_sens.value()
    ev_spn = QWheelEvent(
        QPointF(10, 10),
        win.spn_bind_sens.mapToGlobal(QPointF(10, 10)),
        QPointF(0, 0).toPoint(),
        QPointF(0, -120).toPoint(),
        Qt.MouseButton.NoButton,
        Qt.KeyboardModifier.NoModifier,
        Qt.ScrollPhase.NoScrollPhase,
        False,
    )
    QApplication.sendEvent(win.spn_bind_sens, ev_spn)
    assert not ev_spn.isAccepted(), "wheel em QDoubleSpinBox deveria ser ignorado"
    assert win.spn_bind_sens.value() == orig_spn_val, "wheel mudou QDoubleSpinBox"

    h_args = win._heroic_plan_args(notify=False)
    assert "--platform" in h_args and h_args[h_args.index("--platform") + 1] == "linux", f"h_args inválido: {h_args}"
    assert "--executable" in h_args and h_args[h_args.index("--executable") + 1] == str(win.paths["wrapper"]), f"executável inválido: {h_args}"
    existing_heroic = detect_heroic_entry(win.paths["root"], win._heroic_title())
    if existing_heroic is not None:
        expected_app = str(existing_heroic[1].get("app_name") or "").strip()
        if expected_app:
            assert "--app-name" in h_args and h_args[h_args.index("--app-name") + 1] == expected_app, f"--app-name esperado {expected_app} em {h_args}"
    if (win.paths["root"] / "heroic-cover.jpg").is_file():
        assert "--cover" in h_args, f"--cover ausente em {h_args}"

    assert not hasattr(win, "btn_safe_water") and hasattr(win, "lbl_waterfix_hint")
    assert all(btn.isCheckable() for btn in win.preset_buttons.values()), "botões de preset devem ser checkables"
    win._refresh_preset_ui(explicit_tier="alto")
    assert win.preset_buttons["alto"].isChecked(), "preset alto deveria ficar selecionado"
    assert not win.preset_buttons["medio"].isChecked(), "preset medio não deveria ficar selecionado"
    win._refresh_preset_ui()

    if win.launch_widgets["vramSaver"][1].isChecked():
        assert not win.launch_widgets["waterFix"][1].isEnabled(), "waterFix deve ficar desabilitado com vramSaver ligado"
        assert not win.lbl_waterfix_hint.isHidden(), "lbl_waterfix_hint deve aparecer com vramSaver ligado"
    else:
        assert win.launch_widgets["waterFix"][1].isEnabled(), "waterFix deve ficar habilitado com vramSaver desligado"
        assert win.lbl_waterfix_hint.isHidden(), "lbl_waterfix_hint deve ficar oculto com vramSaver desligado"

    # --- Perfil gráfico: botão Padrão Sherex / Personalizado (paridade Windows) ---
    # Instalação nova (base temporária, sem prefs antigas) começa no padrão.
    assert not win._profile_is_custom(), "instalação nova deveria começar no Padrão Sherex"
    assert win.btn_sherex_standard.isChecked(), "botão Padrão Sherex deveria estar ativo"
    assert not win.btn_sherex_custom.isChecked(), "botão Personalizado não deveria estar ativo"
    assert "Padrão Sherex" in win.btn_sherex_standard.text()
    assert "1920" in win.btn_sherex_standard.text() and "RT baixo" in win.btn_sherex_standard.text()
    assert win.preset_box.isHidden(), "presets devem ficar ocultos no Padrão Sherex"
    for lbl_w, fld_w in win.quick_custom_rows:
        assert lbl_w.isHidden() and fld_w.isHidden(), "resolução/upscaler/FG ocultos no padrão"
    assert win.lbl_profile_note.text() == PROFILE_STANDARD_NOTE
    assert not hasattr(win, "cmb_sherex_profile"), "combo antigo de perfil deve ter saído"

    # Alternar para Personalizado libera presets e linhas controladas e persiste.
    assert win._set_sherex_custom(True, reason="smoke") is True
    assert win._profile_is_custom() and win.btn_sherex_custom.isChecked()
    assert not win.preset_box.isHidden(), "presets devem aparecer no Personalizado"
    for lbl_w, fld_w in win.quick_custom_rows:
        assert not lbl_w.isHidden() and not fld_w.isHidden(), "linhas liberadas no Personalizado"
    assert win.lbl_profile_note.text() == PROFILE_CUSTOM_NOTE
    assert win.lbl_preset_now.text() == PROFILE_CUSTOM_NOTE
    cfg_on_disk = json.loads(Path(win.paths["cfg"]).read_text(encoding="utf-8"))
    assert cfg_on_disk["launch"]["sherexCustom"] is True, "sherexCustom=true deve ir ao config"
    assert win.prefs.get("sherexProfile") == "custom"
    assert win._set_sherex_custom(True, reason="smoke") is False, "repetir o mesmo perfil é no-op"

    # Voltar ao padrão oculta de novo e persiste false.
    assert win._set_sherex_custom(False, reason="smoke") is True
    assert not win._profile_is_custom() and win.btn_sherex_standard.isChecked()
    assert win.preset_box.isHidden()
    cfg_on_disk = json.loads(Path(win.paths["cfg"]).read_text(encoding="utf-8"))
    assert cfg_on_disk["launch"]["sherexCustom"] is False
    assert win.prefs.get("sherexProfile") == "standard"

    # Ajuste NÃO controlado pelo perfil não troca o perfil.
    assert win._ensure_custom_profile_for_keys(["texture_detail", "frame_rate", "rtOff"]) is False
    assert not win._profile_is_custom(), "texture/frame_rate/rtOff não trocam o perfil"

    # Mudar setting controlado (upscaler_mode) troca para Personalizado.
    cur_mode = str(win.bootstrap.get("settings", {}).get("upscaler_mode", "quality"))
    other_mode = "balanced" if cur_mode != "balanced" else "quality"
    win._save_setting_changes({"upscaler_mode": other_mode}, "smoke upscaler_mode", rebuild_form=False)
    assert win._profile_is_custom(), "mudar upscaler_mode fora do padrão vira Personalizado"
    assert not win.preset_box.isHidden()
    win._set_sherex_custom(False, reason="smoke")

    # Aplicar preset troca para Personalizado.
    win._apply_preset("medio")
    assert win._profile_is_custom(), "aplicar preset vira Personalizado"
    win._set_sherex_custom(False, reason="smoke")

    # Mudar resolução rápida troca para Personalizado (se houver outra opção).
    if win.cmb_quick_res.count() > 1:
        cur_res_idx = win.cmb_quick_res.currentIndex()
        win.cmb_quick_res.setCurrentIndex(1 if cur_res_idx == 0 else 0)
        assert win._profile_is_custom(), "mudar resolução fora do padrão vira Personalizado"
        win._set_sherex_custom(False, reason="smoke")

    # Ultrawide (launch) via save de launch config troca para Personalizado.
    if "ultrawide" in win.launch_widgets:
        _, uw_chk = win.launch_widgets["ultrawide"]
        prev_smoke = win.smoke_test
        prev_autosync = win.prefs.get("autoSyncHeroic", True)
        try:
            win.prefs["autoSyncHeroic"] = False
            uw_chk.setChecked(not uw_chk.isChecked())
            win.smoke_test = False
            win._save_launch_config()
        finally:
            win.smoke_test = prev_smoke
            win.prefs["autoSyncHeroic"] = prev_autosync
        assert win._profile_is_custom(), "mudar ultrawide fora do padrão vira Personalizado"
        win._set_sherex_custom(False, reason="smoke")

    # Migração legada: prefs antigas "custom" sem marcador viram Personalizado
    # no config; depois de migrado, o config é a fonte única.
    win.prefs["sherexProfile"] = "custom"
    win.prefs["sherexProfileMigrated"] = False
    win._prefs_file_existed = True
    win._prefs_had_profile_key = True
    win._migrate_sherex_profile()
    assert win._profile_is_custom(), "prefs legadas custom devem migrar para Personalizado"
    assert win.prefs.get("sherexProfileMigrated") is True
    win._set_sherex_custom(False, reason="smoke")
    assert not win._profile_is_custom(), "estado final do smoke: Padrão Sherex"

    # --- GE-Proton recomendado / sempre a última versão (sem rede) ---
    assert hasattr(win, "btn_install_proton"), "botão Instalar GE-Proton recomendado ausente"
    assert "recomendado" in win.btn_install_proton.text().lower()
    assert hasattr(win, "chk_proton_auto"), "checkbox de auto-instalação do Proton ausente"
    assert "última versão" in win.chk_proton_auto.text()
    assert hasattr(win, "lbl_proton_status")
    assert "Selecionado:" in win.lbl_proton_status.text()
    # Padrão desligada numa instalação nova.
    assert win.prefs.get("protonAutoUpdateLatest") is False
    assert not win.chk_proton_auto.isChecked()
    # Persistência da opção (sem disparar download no smoke).
    prev_smoke = win.smoke_test
    try:
        # setChecked ainda em smoke (handler nao baixa); persistencia direta.
        win.chk_proton_auto.setChecked(True)
        win.smoke_test = False
        win._set_proton_auto_update(True, install=False)
        prefs_on_disk = json.loads(Path(win.paths["prefs"]).read_text(encoding="utf-8"))
        assert prefs_on_disk.get("protonAutoUpdateLatest") is True, "checkbox deve persistir em linux-prefs.json"
        assert win._proton_auto_update_enabled()
        win.chk_proton_auto.blockSignals(True)
        win.chk_proton_auto.setChecked(False)
        win.chk_proton_auto.blockSignals(False)
        win._set_proton_auto_update(False, install=False)
        prefs_on_disk = json.loads(Path(win.paths["prefs"]).read_text(encoding="utf-8"))
        assert prefs_on_disk.get("protonAutoUpdateLatest") is False
    finally:
        win.smoke_test = prev_smoke
    assert not win._proton_install_running, "smoke não deve baixar Proton"

    # Lógica de seleção de asset/versão do updater, com dados falsos.
    import importlib.util as _ilu

    _spec = _ilu.spec_from_file_location("sherex_updater_smoke", win.paths["updater"])
    assert _spec is not None and _spec.loader is not None, "updater não encontrado p/ smoke"
    _upd = _ilu.module_from_spec(_spec)
    _spec.loader.exec_module(_upd)
    _rel = {"assets": [
        {"name": "GE-Proton11-19-aarch64.tar.gz"},
        {"name": "GE-Proton11-19-aarch64.sha512sum"},
        {"name": "GE-Proton11-19-x86_64.tar.gz"},
        {"name": "GE-Proton11-19-x86_64.sha512sum"},
    ]}
    _tar, _sha = _upd.select_ge_proton_assets(_rel, "x86_64")
    assert _tar["name"].endswith("-x86_64.tar.gz"), "x86_64 nunca deve pegar aarch64"
    assert _sha["name"].endswith("-x86_64.sha512sum")
    _tar, _sha = _upd.select_ge_proton_assets(_rel, "aarch64")
    assert _tar["name"].endswith("-aarch64.tar.gz")
    _old = {"assets": [{"name": "GE-Proton9-27.tar.gz"}, {"name": "GE-Proton9-27.sha512sum"}]}
    _tar, _sha = _upd.select_ge_proton_assets(_old, "x86_64")
    assert _tar["name"] == "GE-Proton9-27.tar.gz", "formato antigo sem sufixo deve ser aceito"
    assert _upd.ge_proton_meets_minimum("GE-Proton11-16")
    assert _upd.ge_proton_meets_minimum("GE-Proton11-19")
    assert not _upd.ge_proton_meets_minimum("GE-Proton11-15")
    _digest = "b" * 128
    assert _upd.parse_sha512sum_text(
        f"{_digest}  GE-Proton11-19-x86_64.tar.gz\n", "GE-Proton11-19-x86_64.tar.gz"
    ) == _digest
    try:
        _upd.select_ge_proton_assets(
            {"assets": [{"name": "GE-Proton11-19-x86_64.tar.gz"}]}, "x86_64"
        )
        raise AssertionError("sem .sha512sum deveria recusar")
    except RuntimeError:
        pass
    # Limpeza dos anteriores: só GE-Proton mais antigo/duplicado da pasta de
    # destino; versão mais nova, LegacyRuntime e pasta sem `proton` ficam.
    with tempfile.TemporaryDirectory(prefix="sherex-proton-cleanup-") as _td:
        _compat = Path(_td)
        for _name in (
            "GE-Proton11-17",
            "GE-Proton11-18",
            "GE-Proton11-19",
            "GE-Proton11-19-x86_64",
            "GE-Proton11-20",
            "LegacyRuntime",
        ):
            (_compat / _name).mkdir()
            (_compat / _name / "proton").write_text("#!/bin/sh\n", encoding="utf-8")
        (_compat / "GE-Proton11-10").mkdir()  # sem proton/vdf: não mexe
        _removed, _errors = _upd.remove_older_ge_proton_versions(
            _compat, "GE-Proton11-19"
        )
        assert _errors == [], _errors
        assert _removed == [
            "GE-Proton11-17",
            "GE-Proton11-18",
            "GE-Proton11-19-x86_64",
        ], _removed
        assert (_compat / "GE-Proton11-19" / "proton").is_file()
        assert (_compat / "GE-Proton11-20" / "proton").is_file()
        assert (_compat / "LegacyRuntime" / "proton").is_file()
        assert (_compat / "GE-Proton11-10").is_dir()


    # --- Botão de idioma (igual ao Windows: auto/pt/en, UI + F10) ---
    assert hasattr(win, "btn_language"), "botão de idioma ausente no header"
    assert win._lang_pref() == "pt" and win._lang() == "pt"
    assert "Idioma" in win.btn_language.text()
    assert win.tabs.tabText(0) == "Jogar"
    assert win.btn_play.text() == "Jogar"
    # Alterna para inglês: UI traduz na hora, combo sincroniza, persiste.
    win._set_language("en")
    assert win._lang() == "en"
    assert "Language" in win.btn_language.text()
    assert win.tabs.tabText(0) == "Play", win.tabs.tabText(0)
    assert win.tabs.tabText(1) == "Graphics", win.tabs.tabText(1)
    assert win.btn_play.text() == "Play", win.btn_play.text()
    assert win.btn_prepare.text() == "Prepare Shaders", win.btn_prepare.text()
    assert "Sherex Standard" in win.btn_sherex_standard.text()
    assert "Install recommended GE-Proton" in win.btn_install_proton.text()
    assert win.btn_refresh_proton.text() == "Detect", win.btn_refresh_proton.text()
    assert win.btn_check_upd.text() == "Check", win.btn_check_upd.text()
    assert win.btn_refresh_runtimes.text() == "Re-check", win.btn_refresh_runtimes.text()
    assert win.cmb_menu_lang.currentData() == "en", "combo F10 deve sincronizar"
    prefs_on_disk = json.loads(Path(win.paths["prefs"]).read_text(encoding="utf-8"))
    assert prefs_on_disk.get("lang") == "en", "idioma deve persistir em linux-prefs.json"
    # Volta para português pelo combo (sincroniza o botão).
    _idx_pt = win.cmb_menu_lang.findData("pt")
    win.cmb_menu_lang.setCurrentIndex(_idx_pt)
    assert win._lang_pref() == "pt" and win._lang() == "pt"
    assert win.tabs.tabText(0) == "Jogar"
    assert win.btn_play.text() == "Jogar"
    assert "Idioma" in win.btn_language.text()
    # Retraduzir não pode corromper os botões (ex.: "Detect" dentro de
    # "Detectar" acrescentava um "ar" a cada passagem em português).
    assert win.btn_refresh_proton.text() == "Detectar", win.btn_refresh_proton.text()
    assert win.btn_check_upd.text() == "Verificar", win.btn_check_upd.text()
    assert win.btn_refresh_runtimes.text() == "Reverificar", win.btn_refresh_runtimes.text()
    for _ in range(3):
        assert translate_text("Detectar", "pt") == "Detectar"
        assert translate_text("Detect", "en") == "Detect"
        assert translate_text("Verificar", "pt") == "Verificar"
        assert translate_text("Check", "en") == "Check"
        assert translate_text("Reverificar", "pt") == "Reverificar"
        assert translate_text("Re-check", "en") == "Re-check"
    # Automático segue o locale do PC (pt-* -> pt, resto -> en).
    _old_lang_env = {k: os.environ.get(k) for k in ("LANGUAGE", "LC_ALL", "LC_MESSAGES", "LANG")}
    try:
        for _k in _old_lang_env:
            os.environ.pop(_k, None)
        os.environ["LANG"] = "pt_BR.UTF-8"
        assert resolve_lang("auto") == "pt"
        os.environ["LANG"] = "en_US.UTF-8"
        assert resolve_lang("auto") == "en"
        win._set_language("auto")
        assert win._lang_pref() == "auto" and win._lang() == "en"
        assert win.cmb_menu_lang.currentData() == "auto"
        prefs_on_disk = json.loads(Path(win.paths["prefs"]).read_text(encoding="utf-8"))
        assert prefs_on_disk.get("lang") == "auto"
    finally:
        for _k, _v in _old_lang_env.items():
            if _v is None:
                os.environ.pop(_k, None)
            else:
                os.environ[_k] = _v
    win._set_language("pt")

    print(
        json.dumps(
            {
                "smokeTest": "ok",
                "languageButton": True,
                "languageTogglePtEnPt": True,
                "languageAutoLocale": True,
                "languagePersistedAndComboSynced": True,
                "sherexStandardButton": True,
                "profileTogglePersisted": True,
                "profileAutoSwitchOnControlledSetting": True,
                "profileAutoSwitchOnPreset": True,
                "profileLegacyMigration": True,
                "protonInstallRecommendedButton": True,
                "protonAutoUpdateLatestPersisted": True,
                "protonAssetSelection": True,
                "tabs": win.tabs.count(),
                "settingsWidgets": len(win.setting_widgets),
                "bindingActions": len(win.binding_action_order),
                "antiLagHiddenAndFalse": True,
                "exclusiveFullscreenHiddenAndFalse": True,
                "quickGraphicsReady": True,
                "xessFgDefault": True,
                "storageTypeOption": True,
                "classicPcDefault": True,
                "wheelScrollBlockedOnControls": True,
                "heroicDirectLinuxShortcut": True,
                "heroicDedupFixed": True,
                "presetSelectionFixed": True,
                "runtimesCount": len(win.bootstrap.get("runtimes", [])),
                "saveButtonsRemaining": len(save_buttons),
                "instantAutoSave": True,
                "mandatoryShadersOnUpdate": True,
                "installedVersion": win.bootstrap.get("installedVersion"),
                "hardwareGpu": win.bootstrap.get("hardware", {}).get("gpu"),
            },
            indent=2,
        )
    )
    return 0


def main() -> int:
    ap = argparse.ArgumentParser(description="Sherex AMD — Launcher Linux")
    ap.add_argument("--smoke-test", action="store_true", help="valida UI/bootstrap sem abrir loop interativo")
    args = ap.parse_args()

    app = QApplication(sys.argv)
    app.setApplicationName("Sherex AMD")
    if args.smoke_test:
        with tempfile.TemporaryDirectory(prefix="sherex-smoke-") as tmp:
            tmp_dir = Path(tmp)
            (tmp_dir / "root").mkdir()
            (tmp_dir / "game").mkdir()
            # Smoke test hermético: nunca lê nem grava na base/raiz reais do usuário.
            os.environ["SHEREX_ROOT"] = str(tmp_dir / "root")
            os.environ["SHEREX_BASE"] = str(tmp_dir / "base")
            os.environ["SHEREX_CONFIG"] = str(tmp_dir / "base" / "launcher-config.json")
            os.environ["SHEREX_LINUX_PREFS"] = str(tmp_dir / "base" / "linux-prefs.json")
            os.environ["LARP_GAME_DIR"] = str(tmp_dir / "game")
            win = SherexLauncherWindow(smoke_test=True)
            return run_smoke_test(win)
    win = SherexLauncherWindow(smoke_test=False)
    win.show()
    return app.exec()


if __name__ == "__main__":
    sys.exit(main())
