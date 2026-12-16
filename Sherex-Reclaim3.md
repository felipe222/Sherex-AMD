# Sherex AMD 2.5.28 • Reclaim 3 • VODKA 0.7.6

Build de teste sherex-2.5.28-v076-reclaim3. O pacote Win64 inclui os dois executáveis, 182 arquivos de shaders, marcador da base, D3D12, FSR, XeSS e licenças. O pacote de fontes inclui as duas árvores, patches cumulativos e analisar.py. Não inclui saves, configurações particulares ou dados do jogo.

## Distribuição e perfil

Em Jogar → Qualidade gráfica, Padrão Sherex vem ativo tanto em perfil novo quanto em configuração anterior sem a nova chave. Usa saída 1920×1080, escala 1/1, FSR Qualidade (normalmente 1280×720 internos), sombras RT do sol e locais no baixo, BVH baixo, sombras RT distantes e de movimento desligadas. Solicita XeSS FG 2× nos sistemas compatíveis. A leitura de resolução ocorre na inicialização. A opção resolution no INI é ignorada pelo motor. O launcher envia a resolução ao processo. O motor aplica o perfil à cópia de execução e mantém a saída limitada a 1080p nesse modo.

Personalizado recupera preferências do launcher e libera os presets. O launcher persiste launch.sherexCustom e envia SHEREX_PROFILE=custom ao motor. O perfil não substitui o settings.ini pessoal na distribuição. Mudar opções gráficas controladas pelo perfil nas configurações pode selecionar Personalizado. Reiniciar o jogo para aplicar o perfil. O backend antigo opcional vodka-nvidia.exe não foi alterado nem incluído. Este pacote é voltado ao Sherex AMD.

Para GitHub Releases usar o Win64 e SHA256SUMS.txt juntos, com os nomes fornecidos. O código-fonte vai separado. Mantida a versão solicitada 2.5.28. Instalações já na 2.5.28 não recebem aviso de uma versão igual. Para esta revisão recomenda-se extração manual completa em uma pasta nova, pois launchers anteriores também podiam ignorar shader-replace e sherex-076.marker. A revisão corrige essa lista para atualizações futuras. Não houve publicação nem troca da instalação atual.

## Smoother e streaming

- Mantidos os ajustes da Reclaim 1. Primeira avaliação de pressão do quadro limita a zero o cache de mips ociosos no nível 4 acima do orçamento. Cópias sem donos podem sair após 1 s no nível 4 e 2 s no nível 3 com verificações de segurança. O perfil AMD de 2800 MiB em sistemas elegíveis de 4 a 8 GiB usa no máximo um terço do orçamento efetivo para a meta inicial por categorias. Cargas obrigatórias continuam admissíveis.
- Em mips.rs, quando o último usuário libera uma textura, a avaliação do mesmo quadro já fixou o limite em zero, a fila de cache está vazia e o Smoother está no máximo, a referência sai diretamente do índice. Evita inserção e remoção imediatas na árvore do cache. Mantidas contabilização e referências em trânsito. O alocador pode reaproveitar o espaço compatível depois da liberação efetiva. Não sobrescrever textura pendente na GPU.
- Em mips/maintenance.rs, durante liberações diretas, o worker adia novas realocações no quadro atual e seguinte, deixando uma oportunidade a cada quatro quadros. A publicação das cópias prontas continua. A compactação permanece disponível para fragmentação. Não há compressão adicional de imagem.
- Riscos a medir incluem mais recargas ao voltar à mesma rua e fragmentação em deslocamento contínuo. Não há comprovação de vazamento, teto rígido de VRAM, FPS garantido ou solução definitiva da queda.


## Reclaim 3 • alteração do motor sobre a Reclaim 2

O log 20261216-034756-jogo.log confirmou a Reclaim 2 com perfil padrão, 1080p, RT baixo e XeSS 2×. Às 03h49min49, o uso chegou a 6726 MiB para 6217 de orçamento, cache ocioso zerado, 900 de 900 leituras no limite ou acima. Às 03h50min02, 12,6 FPS de base. Em 346 eventos de travada entre 03h49 e o fim do log, medianas de 70,1 ms de intervalo, 45,95 ms em Present, 15,55 ms esperando a GPU e 4,8 ms preparando o quadro. A amostra seleciona travadas, não mede a sessão inteira. A espera de apresentação sozinha não prova defeito do XeSS.

- cardmem.rs inclui a swap chain XeFG ativa na regra de reserva de 512 MiB para decidir se cópias opcionais vão para a placa ou memória do PC em orçamentos abaixo de 10 GiB. Essa margem é contábil e não garante a devolução de 512 MiB.
- Sob XeFG nesse intervalo, o controlador começa a reduzir detalhe de texturas distantes a 640 MiB de folga e inclui a faixa intermediária a 384 MiB. Os dois níveis preventivos mantêm o detalhe da faixa próxima. Preservada a resposta de emergência original, que ainda pode reduzir detalhe próximo ao exceder o orçamento.
- No perfil AMD de 2800 MiB elegível, a meta por categorias passa de 37,5% para um terço do orçamento efetivo, alinhada a 64 KiB. Com 6500 MiB, cerca de 2167 MiB em vez de 2437. O pool obrigatório permanece intacto.
- Heaps de buffers gerais na GPU passam de 64 para 32 MiB em adaptadores com memória dedicada conhecida abaixo de 10 GiB e Smoother ativo. Mantidos o limite por recurso, os heaps específicos do RT e overrides manuais. A contrapartida pode ser mais criação de heaps ou tráfego PCIe. Observar o uso de RAM e a velocidade de recuperação das texturas.
- Mantidos launcher Reclaim 2, perfil 1080p, RT baixo, FSR Qualidade, XeSS FG 2×, filtro e Smoother. O indicador offlimit continua mostrando a pressão real.

## Verificação e pendências

1185 testes da GPU passaram e 39 foram ignorados na execução principal. Quatro destes passaram separadamente com heaps de 32 MiB, incluindo recuperação de textura e leitura em hardware AMD. O launcher é o mesmo da Reclaim 2. A compilação e os testes isolados não medem ganho de FPS em jogo.

Na instalação Reclaim 2, fechar o jogo e guardar o vodka.exe atual antes de usar o ZIP somente do motor. Para voltar, restaurar a cópia anterior. A validação pendente inclui repetir o banco do salão, dirigir pela cidade e voltar ao mesmo lugar após 30, 60 e 120 minutos. Comparar FPS base, picos de VRAM, tempo em Present, RAM, flicker e nitidez no mesmo trajeto. A estabilidade longa, o crash na oficina e os artefatos de sombra seguem sem validação. Não houve publicação no GitHub ou instalação local desta revisão.

## Acompanhamento

Meta de mais de 30 FPS base por pelo menos 7200 segundos. Rodar python stress.py > minutos.csv no pacote de fontes após a sessão. Aceita caminho de log como primeiro argumento. Os minutos começam na primeira amostra de mais de 2000 draws por quadro. O filtro pode excluir trechos jogáveis. As colunas de XeSS e memória incluem as leituras disponíveis no minuto, sem esse filtro. A folga mínima vem de janelas de 900 amostras que podem começar no minuto anterior. Uma linha sem medição de VRAM não significa que a pressão acabou. Recuperação indica um minuto com amostras de base acima de 30 e folga registrada após uma janela de pressão. Usar rota controlada para comparar. O script não monitora cada quadro e não mede vazamentos diretamente.

## SHA-256

- vodka.exe 455554c0a805163296a3a317ca9b13a1f2086d575d7a5b93be094e2287f29dbf
- sherex-launcher.exe dad824e2516a5677900427c1c839a3c63d49c1da490f8a551dfb44963b7425b2
- Sherex-AMD-2.5.28-win64.zip 645c84af9cedd73b9d4ea5b86e9bc307e0524c319fec14679e1d30e6b86857e3
