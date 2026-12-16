# Sherex AMD 2.5.28 • Reclaim 2 • VODKA 0.7.6

Build de teste sherex-2.5.28-v076-reclaim2. O pacote Win64 inclui os dois executáveis, 182 arquivos de shaders, marcador da base, D3D12, FSR, XeSS e licenças. O pacote de fontes inclui as duas árvores, patches cumulativos e analisar.py. Não inclui saves, configurações particulares ou dados do jogo.

## Distribuição e perfil

Em Jogar → Qualidade gráfica, Padrão Sherex vem ativo tanto em perfil novo quanto em configuração anterior sem a nova chave. Usa saída 1920×1080, escala 1/1, FSR Qualidade (normalmente 1280×720 internos), sombras RT do sol e locais no baixo, BVH baixo, sombras RT distantes e de movimento desligadas. Solicita XeSS FG 2× nos sistemas compatíveis. A leitura de resolução ocorre na inicialização. A opção resolution no INI é ignorada pelo motor. O launcher envia a resolução ao processo. O motor aplica o perfil à cópia de execução e mantém a saída limitada a 1080p nesse modo.

Personalizado recupera preferências do launcher e libera os presets. O launcher persiste launch.sherexCustom e envia SHEREX_PROFILE=custom ao motor. O perfil não substitui o settings.ini pessoal na distribuição. Mudar opções gráficas controladas pelo perfil nas configurações pode selecionar Personalizado. Reiniciar o jogo para aplicar o perfil. O backend antigo opcional vodka-nvidia.exe não foi alterado nem incluído. Este pacote é voltado ao Sherex AMD.

Para GitHub Releases usar o Win64 e SHA256SUMS.txt juntos, com os nomes fornecidos. O código-fonte vai separado. Mantida a versão solicitada 2.5.28. Instalações já na 2.5.28 não recebem aviso de uma versão igual. Para esta revisão recomenda-se extração manual completa em uma pasta nova, pois launchers anteriores também podiam ignorar shader-replace e sherex-076.marker. A revisão corrige essa lista para atualizações futuras. Não houve publicação nem troca da instalação atual.

## Smoother e streaming

- Mantidos os ajustes da Reclaim 1. Primeira avaliação de pressão do quadro limita a zero o cache de mips ociosos no nível 4 acima do orçamento. Cópias sem donos podem sair após 1 s no nível 4 e 2 s no nível 3 com verificações de segurança. O perfil AMD de 2800 MiB em sistemas elegíveis de 4 a 8 GiB usa no máximo 37,5% do orçamento efetivo para a meta inicial por categorias. Cargas obrigatórias continuam admissíveis.
- Em mips.rs, quando o último usuário libera uma textura, a avaliação do mesmo quadro já fixou o limite em zero, a fila de cache está vazia e o Smoother está no máximo, a referência sai diretamente do índice. Evita inserção e remoção imediatas na árvore do cache. Mantidas contabilização e referências em trânsito. O alocador pode reaproveitar o espaço compatível depois da liberação efetiva. Não sobrescrever textura pendente na GPU.
- Em mips/maintenance.rs, durante liberações diretas, o worker adia novas realocações no quadro atual e seguinte, deixando uma oportunidade a cada quatro quadros. A publicação das cópias prontas continua. A compactação permanece disponível para fragmentação. Não há compressão adicional de imagem.
- Riscos a medir incluem mais recargas ao voltar à mesma rua e fragmentação em deslocamento contínuo. Não há comprovação de vazamento, teto rígido de VRAM, FPS garantido ou solução definitiva da queda.

## Evidência anterior à revisão

Logs de 16/12/2026 na RX 6600. Cada sequência agrupa amostras consecutivas do FPS base com mais de 2.000 draws por quadro em quatro partes, com a sobra na última. Há variação de cena e o filtro pode excluir gameplay. Os valores de VRAM são do último resumo de cada sessão.

| Sessão local | Amostras | Medianas de FPS | Uso / orçamento em MiB | Resumos acima do DXGI |
|---|---:|---|---|---|
| 01h48 | 90 | 23,2 → 23,9 → 23,6 → 27,3 | 6481 / 6217 | 25 de 28 |
| 02h04 | 300 | 24,9 → 17,2 → 13,9 → 5,7 | 7277 / 6255 | 61 de 84 |
| 02h46 | 49 | 26,4 → 25,4 → 21,1 → 13,1 | 7043 / 6203 | 9 de 45 |

Nas duas últimas, as 900 leituras da última janela atingiram o orçamento. XeSS ainda apresentava 11,4 e 26,5 imagens/s com 5,7 e 13,2 apresentações de base/s. A sessão longa chegou a 133,4 ms de GPU em 173,6 ms por quadro. Na última, 18,9 ms de GPU em 73,4 ms por quadro pedem também investigar esperas de fila, residência e apresentação. Sobreposição dos tempos impede atribuir a diferença a uma causa única.

O cache de mips sem uso terminou em zero nas três sessões. Na última, 1018 de 1152 MiB dos heaps de streaming estavam ocupados, com 920 MiB de geometria e 916 MiB de cópias. Os 487 MiB livres no conjunto dos heaps incluem blocos parciais. As 476 recusas de realocação na última sessão e 4517 na anterior são cumulativas. O motor já moveu 1194 e 5548 MiB, respectivamente. Aumentar indiscriminadamente as cópias ou alocar outro heap acima do orçamento pode piorar os picos. Os dados não comprovam vazamento.

## Testes desta revisão

- 1184 testes da GPU passaram, 39 ignorados na execução principal. Quatro destes passaram em execuções adicionais, incluindo reaproveitamento de heap, dois casos de recuperação de textura e leitura AMD D3D12.
- 46 testes de configurações do motor passaram, incluindo perfil vazio e migração simulada de 4K e RT Ultra.
- 94 testes do launcher passaram em série, 5 ignorados. Um teste de remoção de licença antiga falhou em uma execução paralela anterior e passou isolado e na repetição em série. O teste adicional real_release_zip_applies passou com o ZIP final em pasta temporária e manteve a configuração de controle.
- Compilação TypeScript/Vite, simulação dos dois botões com gravação simulada, teste Rust de serialização, compilação release dos dois executáveis, leitura integral dos ZIPs e verificação do manifesto. Sem teste visual interativo do launcher nesta revisão.

## Pendente

Comparar rota repetida após aquecer o cache com o mesmo save, clima, RT e FG. Fazer pelo menos duas horas, repetir após 15, 30, 60 e 120 minutos. Incluir giro de câmera, rua rápida, hospital, cutscene, mapa e oficina. Registrar FPS base, tempos de quadro, uso e orçamento DXGI, kept_mb, moved_mb, no_room, uso por pool e recuperação de detalhe. Usar python analisar.py para os três logs locais mais recentes. O filtro de draws não representa uma medição quadro a quadro. Verificar separadamente sombras, flicker, queda para 7 FPS e o crash relatado. Esta revisão ainda precisa dessa validação antes de ser considerada estável.

## SHA-256

- vodka.exe  4b273303dd4264ae51773a876ea2ed1edc7b7579ac6abeedf1095d82964bd91f

- sherex-launcher.exe  dad824e2516a5677900427c1c839a3c63d49c1da490f8a551dfb44963b7425b2

- Sherex-AMD-2.5.28-win64.zip  49a5f9758eb392c211b107cf77369b1ff67b737250fe351e9f58729d4be9f735
