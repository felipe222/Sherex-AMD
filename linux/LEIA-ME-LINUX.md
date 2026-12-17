# Sherex AMD 2.5.28 no Linux (base VODKA 0.7.6)

Launcher gráfico e wrapper independente para executar o **Sherex AMD** no Linux via `umu-run` + **GE-Proton**, sem depender do Heroic Games Launcher (com integração opcional ao Heroic).

## Arquivos incluídos

- `sherex-launcher-linux.sh` — inicializador da GUI que cria/usa um `venv` isolado (Python 3.12 + `PyQt6` via `uv`) em `~/.local/share/sherex-amd/venv`, com fallback automático para o `python3` + `PyQt6` do sistema quando offline.
- `sherex-launcher-linux.py` — launcher gráfico em PyQt6 (5 abas: **Jogar**, **Gráficos**, **Execução e Controles**, **Ambiente e Manutenção**, **Console**), integrado ao `sherex-plan` e ao `sherex-updater-linux.py`.
- `sherex-linux.sh` — wrapper CLI independente para preparar prefixo, compilar shaders, diagnosticar ambiente e iniciar o motor via `umu-run` / GE-Proton.
- `sherex-updater-linux.py` — atualizador nativo em Python (stdlib) com suporte a pacotes acima de 1 GiB (até 2 GiB), validação `SHA256SUMS.txt`, proteção dos arquivos Linux, sincronização de presets/controles/políticas direto do repositório oficial `lyrio4148-code/Sherex-AMD` e o subcomando `install-proton` (GE-Proton recomendado/último, com verificação SHA-512).
- `sherex-fullscreen.py` — auxiliar EWMH (`_NET_WM_STATE_FULLSCREEN`) para tela cheia real em XWayland/GNOME/KDE sem bordas de painel.
- `sherex-heroic-fullscreen.sh` — wrapper opcional para manter a tela cheia EWMH ao iniciar pelo Heroic Games Launcher.
- `LEIA-ME-LINUX.md` — este guia.

## Layout de instalação

Os scripts funcionam em dois layouts, sem precisar copiar nada:

- **No pacote do jogo** (recomendado): os arquivos `sherex-*.sh`, `sherex-*.py`, `LEIA-ME-LINUX.md` e `tools/sherex-plan/` ficam na raiz do pacote, ao lado de `vodka.exe`, `d3dcompiler_47.dll` e das pastas `fsr/`, `dlss/`, `shader-replace*/`.
- **No repositório** (`<raiz>/linux/`): a raiz do pacote é detectada automaticamente como a pasta pai de `linux/`. Nesse caso, coloque `vodka.exe` e os demais arquivos do pacote na raiz (ou aponte `SHEREX_ROOT` para a pasta do pacote).

Variáveis úteis: `SHEREX_ROOT` (força a raiz do pacote), `SHEREX_BASE` (padrão `~/.local/share/sherex-amd`), `SHEREX_CONFIG`, `SHEREX_LINUX_PREFS` e `SHEREX_PLAN_BIN`.

## Requisitos

- **Proton**: GE-Proton 11-16+ ou Proton Experimental (`umu-run` instalado ou via Steam/Heroic). Não tem GE-Proton? O botão **Instalar GE-Proton recomendado** (aba **Ambiente e Manutenção**) baixa a última versão estável oficial e já deixa selecionada — veja abaixo.
- **Ferramentas de sistema**: `bash`, `coreutils` (`sha256sum`, `install`), `jq`, `git`, `curl`, `python3` (3.10+), `cabextract` (usado por `--setup` para extrair o `d3dcompiler_47.dll` do Windows SDK) e `umu-launcher`.
- **PyQt6**: instalado automaticamente no `venv` do usuário via `uv`, ou use `PyQt6` do sistema com `SHEREX_USE_SYSTEM_PYTHON=1`.
- **Rust/cargo** (apenas se não houver `sherex-plan` pronto): usado para compilar `tools/sherex-plan/` automaticamente na primeira execução.

## Planejador (`sherex-plan`)

O `sherex-plan` é procurado nesta ordem: `SHEREX_PLAN_BIN`, raiz do pacote, pasta `linux/`, `~/.local/share/sherex-amd/bin/sherex-plan`, `tools/sherex-plan/target/release/sherex-plan` e `PATH`.

Se nenhum binário existir e o `cargo` estiver instalado, o inicializador e o wrapper compilam `tools/sherex-plan/` automaticamente (`cargo build --release --locked`) e instalam o binário em `~/.local/share/sherex-amd/bin/sherex-plan`. Para compilar manualmente:

```bash
cargo build --release --locked --manifest-path tools/sherex-plan/Cargo.toml
```

## Como usar

### 1. Pelo launcher gráfico (recomendado)
No pacote:
```bash
./sherex-launcher-linux.sh
```
No repositório:
```bash
./linux/sherex-launcher-linux.sh
```
Na primeira execução, selecione a pasta do jogo (onde está `game_scarlett_master.exe`), escolha o GE-Proton na aba **Ambiente e Manutenção** e clique em **Preparar Shaders** ou **Jogar**.

### 2. Pela linha de comando
No pacote, use `./sherex-linux.sh`; no repositório, use `./linux/sherex-linux.sh`:
```bash
./linux/sherex-linux.sh --set-game "/caminho/para/o/jogo"
./linux/sherex-linux.sh --setup          # prepara prefixo Proton + d3dcompiler_47.dll
./linux/sherex-linux.sh --check          # diagnostica arquivos, Proton, GPU e plano
./linux/sherex-linux.sh --prepare        # prepara shaders (kind=shaders)
./linux/sherex-linux.sh                  # inicia o jogo
./linux/sherex-linux.sh --dry-run        # exibe o plano JSON e variáveis aplicadas
./linux/sherex-linux.sh --check-update   # verifica atualizações no GitHub
./linux/sherex-linux.sh --update         # baixa e instala atualização + limpa cache
./linux/sherex-linux.sh --check-proton   # mostra a última versão do GE-Proton disponível
./linux/sherex-linux.sh --install-proton # instala o GE-Proton recomendado (última estável)
```

## Recursos da versão 2.5.28 no Linux

- **Base VODKA 0.7.6 (`sherex-076.marker`)**: usa `shader-replace/` quando presente, limpa variáveis legadas (`LARP_DSTORAGE_WORKERS`, `LARP_SEND_AS_PREPARED*`, `LARP_FSR_VERSION`, `LARP_RT_FAST_TRACE`, `LARP_SUBRENDER_WORKERS` legado em CPUs de 1–12 threads), aplica `LARP_LAZY_PIPELINES=0`, `LARP_SUN_TILE_PACK=0` e `LARP_DRAW_SCALE=40%` em GPUs de 4–8 GB (quando `draw_scale` não foi customizado).
- **Luzes Sherex (experimental)**: ao ativar `rtOff`, configura `LARP_LIGHTING=own`, `LARP_AMBIENT=1` e `LARP_AMBIENT_LEVEL=2.0`.
- **Botão Padrão Sherex (igual ao launcher Windows)**: na aba **Jogar**, os botões **Padrão Sherex** (1920 × 1080 · RT baixo · FSR Qualidade · XeSS FG 2×, aplicado ao iniciar o jogo) e **Personalizado**. No padrão, resolução, upscaler, frame generation e presets ficam ocultos; mudar qualquer ajuste controlado pelo perfil (upscaler/modo, scaling, frame generation/gerador, RT, resolução, ultrawide, MFG Unlocker) ou aplicar um preset troca automaticamente para **Personalizado**, como no Windows. Luzes Sherex continua livre nos dois perfis. A escolha fica em `launcher-config.json` (`launch.sherexCustom`, mesmo campo do Windows); instalações novas começam no Padrão Sherex e preferências antigas (`linux-prefs.json: sherexProfile`) são migradas sem perder a escolha.
- **Presets Radeon City**: inclui **Cidade · Texturas próximas** e **Cidade · Meta 30 FPS** (visíveis no perfil **Personalizado**).
- **TrueKeys**: quando desativado, restaura automaticamente o loader original na pasta do jogo ao abrir e ao salvar (também disponível manualmente na aba **Ambiente e Manutenção**).
- **Botão de idioma (igual ao launcher Windows)**: no topo da janela, o botão **Idioma** oferece **Automático (do PC)**, **Português** e **English**, como o seletor do menu lateral do Windows. A escolha traduz a interface inteira do launcher na hora (sem reiniciar) e é o mesmo idioma do menu F10/notificações; fica salva em `linux-prefs.json` (`lang`: `auto`/`pt`/`en`). No automático, segue o locale do sistema (`pt-*` → português, qualquer outro → inglês), igual ao Windows seguindo o idioma do PC. O combo **Idioma do menu F10 / notificações** (aba **Execução e Controles**) continua existindo e fica sincronizado com o botão. Instalações novas começam no automático; quem já tinha escolhido pt/en mantém a escolha. Pela linha de comando, `--lang pt|en|auto`.
- **GE-Proton recomendado / sempre a última versão**: na aba **Ambiente e Manutenção**, no campo do Proton, o botão **Instalar GE-Proton recomendado** baixa a última release estável oficial do `GloriousEggroll/proton-ge-custom` (respeitando o mínimo 11-16+), confere o `.sha512sum` oficial, instala em `~/.local/share/Steam/compatibilitytools.d/GE-Proton<versão>` (extração segura e atômica; versão já instalada é reaproveitada e, com a nova garantida, as versões anteriores do GE-Proton são removidas da pasta para não acumular duplicatas — `LegacyRuntime` e outras ferramentas ficam intactos) e já deixa a nova versão selecionada. A caixa **Sempre instalar a última versão disponível** (desligada por padrão, salva em `linux-prefs.json` como `protonAutoUpdateLatest`) faz essa verificação/instalação automaticamente ao ligar a opção, ao abrir o launcher e antes de **Jogar**/**Preparar Shaders** — inclusive pelo wrapper/Heroic. Sem internet ou com o GitHub limitando consultas, ele avisa e segue com o Proton já instalado, sem impedir de jogar. O campo mostra a versão selecionada e a última disponível conhecida. Pela linha de comando: `--check-proton`, `--install-proton` e `--no-proton-update` (pula a auto-instalação uma vez).
- **Atualizador e sincronização pela GUI**: o botão **Atualizar agora** baixa pacotes completos (até 2 GiB) ignorando pontes exclusivas do Windows (`*-launcher`), e o botão **Atualizar Launcher Linux** sincroniza presets/controles/regras com o repositório oficial (recompilando `sherex-plan` caso o código-fonte local esteja disponível).

## Personalização opcional do título no Heroic

Por padrão, o botão **Criar jogo no Heroic Games Launcher** usa o título `"Sherex AMD"`. Para usar outro título localmente sem alterar o código:
- Defina `"heroicTitle"` em `~/.local/share/sherex-amd/linux-prefs.json`, ou
- Exporte `SHEREX_HEROIC_TITLE="..."` antes de abrir o launcher.

## Dados, saves e logs

- Configuração do launcher: `~/.local/share/sherex-amd/launcher-config.json`
- Preferências Linux: `~/.local/share/sherex-amd/linux-prefs.json`
- Saves e `settings.ini`: `~/.local/share/sherex-amd/data/`
- Cache de shaders: `~/.local/share/sherex-amd/cache/`
- Logs de execução: `~/.local/share/sherex-amd/logs/sherex-*.log`

## Teste rápido (smoke test)

O `--smoke-test` usa um diretório temporário isolado (não lê nem altera a base real do usuário):

```bash
cargo build --release --locked --manifest-path tools/sherex-plan/Cargo.toml
QT_QPA_PLATFORM=offscreen SHEREX_PLAN_BIN="$PWD/tools/sherex-plan/target/release/sherex-plan" \
  python3 linux/sherex-launcher-linux.py --smoke-test
```

## Licença

Este port Linux é distribuído sob **GPL-3.0** (veja `linux/LICENSE` e `sherex/LICENSE`). A GUI utiliza **PyQt6** (GPLv3), instalado dinamicamente no ambiente isolado do usuário em tempo de execução.
