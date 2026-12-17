# Sherex AMD 2.5.28 (base 2.5.28 Reclaim 3 + Light 4 do Moon, com o nosso por cima)

Pacote completo: extraia a pasta inteira (ou atualize pelo launcher). Vem tudo: mods (Kerosene, Lafy Music,
TrueKeys, MFG), runtimes (D3D12, FSR, XeSS, DLSS, Streamline), shaders e configurações padrão.

## Novidades

- **Luzes Sherex** (no launcher, no lugar de "Desativar ray tracing"): luz própria sem RT. O motor monta a
  luz dos interiores, a névoa, o reflexo e a luz rebatida a partir da tela, e guarda uma **memória de luz**
  (150 MB fixos, 4 grades no mundo) para a luz do que já foi visto continuar lá quando sai da tela.
  - F10, aba **Luzes** (depois de Controls): 37 ajustes ao vivo (liga/desliga e valores de cada passo),
    gravados no settings.ini.
  - F9: linhas da memória de luz (tamanho, quanto ela acerta, cubos por quadro, traçado, raios).
- **VRAM**: voltam a valer a reserva da placa para o jogo (`LARP_VRAM_RESERVE_PCT`, 85%), a folga de 512 MB
  entre o limite do jogo e o do Windows (`LARP_CARD_HEADROOM_MB`) e o governador de detalhe
  (`LARP_DETAIL_GOVERNOR`): o launcher já mandava essas chaves, o motor 2.5.28 não as tinha.
  Com o governador ligado, o orçamento de streaming de texturas fica nos 2800 MB em vez de cair para um terço
  da placa (`LARP_SMOOTHER_PRESET=1` volta o corte).
- **Radeon City** (Motatech2009, RX 7600): a prioridade das texturas perto da câmera com a textura um nível
  abaixo (`LARP_RC_NEAR_TEXTURES`) e os perfis "Cidade · Texturas próximas" e "Cidade · Meta 30 FPS".
- **TrueKeys desligado sai da pasta do jogo** ao abrir o launcher e ao salvar, não só ao apertar Jogar (a pasta
  do jogo é a mesma para todos os ports). Para quem já ficou sem controle: ferramenta "Remover TrueKeys".
- **Driver AMD novo**: o OptiScaler (hospedeiro do MFG Unlocker) não carrega mais o compilador da AMD
  (`Fsr4DoNotLoadAmdxc64`): no driver 32.0.21045.35002 o remendo do FSR 4 na RX 6000 derrubava a preparação
  dos shaders.
- **Envio enquanto prepara** fica com o motor (a Light 4 desligava).
- **Streaming nas cenas** (nossa 2.4.28 + "segurar entre cortes" do Radeon City): numa cena com a placa perto do
  limite o orçamento de streaming cai para 35% de uma vez e volta depois dela; fora delas, 10% por passo enquanto a
  placa passa do orçamento do Windows, de volta devagar com folga. A parte das cenas segue o "Segurar a VRAM" do
  launcher; `LARP_STREAM_SHRINK=0` desliga tudo.
- **A distância de desenho de 40% da Light 4** só vale quando o jogador não escolheu outra (passava por cima).
- **Lista do pacote completa** (`sherex-files.txt`): o aviso "Completar instalação" volta a achar o que falta.

## Fora do pacote

Os saves, o storage e a telemetria que o pacote 2.5.28 trazia na pasta `data` (de quem montou), os exes de
backup, os logs e o código solto.
