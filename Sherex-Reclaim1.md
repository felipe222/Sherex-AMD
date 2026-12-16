# Sherex AMD 2.5.28 • VODKA 0.7.6 • Reclaim 1

Build experimental do motor para comparar com o executável das 01h44. ID sherex-2.5.28-v076-reclaim1. Sem instalação automática. O ZIP contém apenas a atualização do motor, o patch acumulado sobre 0f331e0875b1fec4acfb663a098a4d4bd7bc0fdc, este relatório e o analisador local.

## Evidência anterior à revisão

Logs de 16/12/2026 na RX 6600. Cada sequência agrupa amostras consecutivas do FPS base com mais de 2.000 draws por quadro em quatro partes, com a sobra na última. Há variação de cena e o filtro pode excluir gameplay. Os valores de VRAM são do último resumo de cada sessão.

| Sessão local | Amostras | Medianas de FPS | Uso / orçamento em MiB | Resumos acima do DXGI |
|---|---:|---|---|---|
| 01h48 | 90 | 23,2 → 23,9 → 23,6 → 27,3 | 6481 / 6217 | 25 de 28 |
| 02h04 | 300 | 24,9 → 17,2 → 13,9 → 5,7 | 7277 / 6255 | 61 de 84 |
| 02h46 | 49 | 26,4 → 25,4 → 21,1 → 13,1 | 7043 / 6203 | 9 de 45 |

Nas duas últimas, as 900 leituras da última janela atingiram o orçamento. XeSS ainda apresentava 11,4 e 26,5 imagens/s com 5,7 e 13,2 apresentações de base/s. A sessão longa chegou a 133,4 ms de GPU em 173,6 ms por quadro. Na última, 18,9 ms de GPU em 73,4 ms por quadro pedem também investigar esperas de fila, residência e apresentação. Sobreposição dos tempos impede atribuir a diferença a uma causa única.

O cache de mips sem uso terminou em zero nas três sessões. Na última, 1018 de 1152 MiB dos heaps de streaming estavam ocupados, com 920 MiB de geometria e 916 MiB de cópias. Os 487 MiB livres no conjunto dos heaps incluem blocos parciais. As 476 recusas de realocação na última sessão e 4517 na anterior são cumulativas. O motor já moveu 1194 e 5548 MiB, respectivamente. Aumentar indiscriminadamente as cópias ou alocar outro heap acima do orçamento pode piorar os picos. Os dados não comprovam vazamento.

## Alterações

- smoother.rs e host.rs. Pressão acima do orçamento leva ao nível máximo em duas amostras a partir de repouso. Offlimit após quatro consecutivas partindo de zero. Descida gradual. O indicador mede intensidade do controle, sem escala artificial. A varredura de heaps vazios continua em até quatro vezes a frequência básica, com idade mínima padrão de um segundo no nível máximo.
- shadow.rs. Cópias ociosas de memória do título podem sair após 2 s no nível 3 ou 1 s no nível 4. Permanecem as verificações de idade em quadros, propriedade, referências, aliases e descarte seguro. Esse módulo trata cópias de buffers, não as sombras da iluminação.
- pager.rs. No perfil AMD de 2800 MiB com VRAM e orçamento entre 4 e 8 GiB, a meta inicial por categorias passa a usar no máximo 37,5% do orçamento efetivo, alinhada a 64 KiB. Exemplo com 6500 MiB, meta de 2437,5 MiB. Conferir “Sherex Smoother preset” no log. Mantido o pool nativo de 3977 MiB para cargas obrigatórias. Esse ajuste ocorre na inicialização e não limita toda a VRAM.
- mips.rs. Em nível 4 acima do orçamento, a primeira avaliação do cache no quadro fixa o teto em zero também para as devoluções posteriores daquele quadro. Mantidos os descartes dos itens sem uso e o fluxo de compactação existente. O custo possível é recarregar texturas ao retornar rapidamente à mesma área. Observar flicker, tempo até recuperar detalhe e volume de cópias.
- Mantidos os ajustes anteriores do HUD, filtro, saída 1080p e integração do motor. Sem alteração de saves, settings.ini, launcher ou shaders instalados.

## Validação e pendências

Simulação da função de transição aprovada com 360 ciclos de 120 amostras, incluindo sobrecarga e alívio. Não mede FPS nem memória física.

Para validar, usar uma cópia da instalação 2.5.28 com VODKA 0.7.6 e substituir apenas vodka.exe com o jogo fechado. Para reverter, voltar ao executável anterior. Comparar a mesma rota e save com cache quente, resolução, RT e FG iguais. Repetir a cada 15 minutos por pelo menos duas horas, incluindo carro em alta velocidade, giro de câmera, mapa, hospital e cutscene. Registrar FPS base, tempos de quadro, uso e orçamento DXGI, moved_mb, no_room e recuperação da qualidade. Rodar python analisar.py para os três logs mais recentes ou passar caminhos como argumentos. A opção LARP_SMOOTHER=0 desliga os ajustes do Smoother para diagnóstico.

Meta ainda sem validação física de manter 20–27 FPS base sem degradação longa nem excesso sustentado. Reprovar se houver piora de detalhe, recargas repetidas, quedas persistentes ou crescimento de memória na mesma rota. Investigar separadamente os artefatos de sombra, RT e o crash na oficina. Sem confirmação de correção desses sintomas nesta revisão.

## Verificações finais

Na sessão das 02h04, as últimas 71 amostras filtradas ficaram abaixo de 10 FPS entre 02h40min06 e 02h46min37, horário local. Offlimit já havia sido registrado às 02h05min33. O analisador imprime horas UTC.

Release otimizada com ThinLTO compilada. A primeira execução dos testes encontrou uma expectativa de distância ao alvo expressa em bytes. Corrigida apenas a entrada do teste para deixar 400 MiB de folga. Nova execução com opt-level=0 para larp-gpu em perfil release, 1183 passaram, 39 ignorados, zero falhas. O teste D3D12 indirect::tests::amd_hardware_clamp_readback passou separadamente. Esse teste exercita leitura da GPU. A sessão de jogo de longa duração continua pendente.

SHA-256 do vodka.exe da revisão

0F06B3AAC65412DD8E593623B9DD557BE3C8C9AD5F2BC96E9FA693A3049CD4F5

## Perfil local 1080p com RT baixo

O log anterior registrou a saída de 1920×1080 e FSR de 1280×720. O valor 3840×2160 era do plano de interface original. O RT estava ligado, com qualidade não especificada no INI. Após a compilação foi aplicado o perfil local com backup, preservando FSR Quality, XeSS 2x e as demais chaves. O motor mantém RT ligado, com BVH e sombras solares e locais no baixo, sombras RT distantes e de movimento desligadas. As cinco opções de RT pertencem à seção experimental do motor. Verificar aplicação e qualidade no próximo log e em gameplay.

O arquivo perfil-1080p-rt-low.ini é um trecho para mesclar nas seções existentes. Não substitua o arquivo inteiro. O perfil é por usuário e não força o ajuste em outras máquinas.
