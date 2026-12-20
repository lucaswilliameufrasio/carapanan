# Probe local da fila persistente — 2026-11-05

Mede `Database::enqueue_message` completo, incluindo replay e snapshot, não o replay isolado,
o daemon, throughput sob carga, capacidade de produção ou operação concorrente. É uma medição
exploratória sem limiares de desempenho acordados, não um baseline para calibrar defaults.

## Reprodução

Na raiz do checkout, com Rust 1.99.1 e dependências locais disponíveis:

```sh
TMPDIR=/run/user/1000 CARGO_BUILD_JOBS=2 bash scripts/rust-toolchain-command.sh cargo test -p carapana-storage --test queue_replay_probe --release --offline --locked -- --ignored --nocapture
```

O teste usa bancos sintéticos descartáveis no diretório temporário informado: três bancos novos
para cada tamanho inicial (0, 100, 500 mensagens), um envio de aquecimento e cinco envios medidos
por banco. As amostras dentro de cada banco compartilham histórico crescente; não são independentes.
O fixture usa mensagens curtas e não inclui workspace real, provider ou tools.

## Resultado

Linux x86_64, Rust 1.99.1, build release, SQLite local em tmpfs `/run/user/1000`, checkout local
base `9cb6fdd` com alterações não publicadas. Host compartilhado, sem isolamento de CPU; latência
reportada em microssegundos por envio, incluindo escrita e commit. Não há comparação pré-mudança.

| Tamanho inicial | Mediana das 15 amostras | Intervalo observado |
| --------------- | ----------------------: | ------------------: |
| 0               |                   98 µs |           91–120 µs |
| 100             |                  467 µs |          450–486 µs |
| 500             |                2.290 µs |      2.279–2.952 µs |

Os números evidenciam crescimento neste fixture, mas não atribuem todo o custo ao replay: também
incluem serialização do snapshot, buscas e commit. tmpfs não representa fsync em disco; CPU, memória,
cauda sob concorrência, históricos maiores, macOS e workloads reais não foram avaliados. Antes de
escolher limites ou otimizar, comparar implementações com a mesma carga e medir latência e correção.
