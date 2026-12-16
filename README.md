# Sherex AMD 2.5.28 • Reclaim 3

Este pacote de fontes acompanha a atualização experimental do motor. Consulte Sherex-Reclaim3.md para resultados, limitações e plano de teste. O patch acumulado já está incorporado aos fontes.

- motor/ contém o repositório VODKA 0.7.6 com alterações locais do Sherex, inclusive Smoother. O subdiretório motor/launcher é o launcher de origem da base VODKA.
- sherex/launcher/ contém o launcher personalizado Sherex 2.5.28 do checkout local baseado em def59a597c5cb9f8f8c07bfa89e5d72af30a10c2. O módulo de configurações e os shaders AMD correspondentes ficam em sherex/crates e sherex/shaders. O launcher foi recompilado com o novo seletor de perfil.
- Os arquivos LICENSE ficam nos respectivos diretórios. Os fluxos de CI da base estão aninhados em motor/.github, sem ativação automática na raiz.

## Motor no Windows x64

Usar Rust 1.98.1 MSVC, ferramentas de build C++ e dependências indicadas em motor/README.md. Executar no PowerShell a partir da raiz deste pacote.

```powershell
Set-Location motor
$env:VODKA_BUILD_ID='sherex-2.5.28-v076-reclaim3'
$env:CARGO_PROFILE_RELEASE_DEBUG='0'
$env:CARGO_PROFILE_RELEASE_LTO='thin'
cargo build --release --locked -j 4 -p larp --bin vodka
$env:CARGO_PROFILE_RELEASE_LTO='false'
cargo test --locked --release -j 3 -p larp-gpu --lib --config 'profile.release.package.larp-gpu.opt-level=0'
```

Saída em motor/target/release/vodka.exe. Para o launcher, usar pnpm install --frozen-lockfile e pnpm build e depois cargo build --locked --release em sherex/launcher/src-tauri com as dependências do Tauri disponíveis. Manter a estrutura de diretórios. O pacote não traz os dados do jogo, caches, saves, histórico Git ou dependências instaladas.

## Light 4

O launcher desta revisão usa VODKA_BUILD_ID=sherex-2.5.28-v076-light4. Compilar o motor Reclaim 3 com a identificação original. Ver Light4.md.
