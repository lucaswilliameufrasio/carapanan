# Listagem de sessões com replay — 2026-11-06

Medição sintética local, não é teste de carga ou de capacidade. Checkout com alterações locais sobre
`9cb6fdd`; Rust 1.99.1, Linux x86_64, perfil release, SQLite e arquivos em tmpfs no sandbox sem rede
externa/capacidades, uma thread de compilação. Sem isolamento de CPU ou medição de recursos; outras
cargas do host podem interferir. Limites do processo: CPU 120 s, memória virtual 4 GiB, tmpfs 3 GiB.

## Comparação pareada

`cargo test --release -p carapana-storage --lib compare_listing_replay_with_snapshot_only_path --locked --offline -- --ignored --nocapture`
recria o caminho anterior de listagem por snapshot em código de teste, não um binário histórico;
compara-o à implementação atual na mesma base sintética, 10 sessões com 100 mensagens cada. Em três
fixtures independentes, após aquecimento, mede cinco chamadas de cada caminho alternadas na ordem
snapshot/replay. Tempos em microssegundos:

| Rodada | Snapshot sem replay          | Com replay                   |
| ------ | ---------------------------- | ---------------------------- |
| 0      | 961, 952, 957, 956, 951      | 2846, 2832, 2838, 2834, 2837 |
| 1      | 960, 951, 953, 949, 946      | 2841, 2834, 2815, 2822, 2834 |
| 2      | 1931, 1496, 1574, 1508, 1831 | 5144, 4548, 3851, 4821, 4489 |

Nesse cenário limitado, o replay foi aproximadamente três vezes mais lento em cada rodada; a terceira
teve latências mais altas nos dois caminhos. A ordem fixa e o host compartilhado limitam inferências.
Não há latência de IPC, pressão concorrente, percentis confiáveis ou meta de aceitação aqui.

## Escala da implementação atual

`cargo test --release -p carapana-storage --test queue_replay_probe measure_session_listing_with_growing_histories --locked --offline -- --ignored --nocapture`
usou três fixtures e cinco chamadas após aquecimento por cenário. Intervalos observados: uma sessão
sem mensagens 28–40 µs, uma com 100 mensagens 282–303 µs; dez sessões sem mensagens 215–233 µs, dez
com 100 mensagens cada 2786–4922 µs. Esses intervalos não são percentis nem estabelecem defaults.

Os dados não provam desempenho sob carga ou em macOS, nem justificam remover a validação de integridade.

## Diagnóstico e mudança de unicidade

No mesmo sandbox e perfil, `cargo test --release -p carapana-storage --lib
measure_replay_phases_for_queued_messages --locked --offline -- --ignored --nocapture` usou três
fixtures com 501 eventos e cinco amostras aquecidas. A instrumentação separada por evento observou
fetch 157–171 µs, decode mais validação de tipo/sequência e inserção no conjunto 551–562 µs, e
aplicação 329–359 µs. O cronômetro por evento acrescenta overhead; não é perfil completo.

Em microteste separado com 500 IDs únicos, busca linear nos IDs anteriores levou 243–249 µs e
construção de conjunto emprestado 25–31 µs, para cinco amostras em cada fixture. Não são operações
funcionalmente equivalentes isoladamente: o conjunto precisa conter **todos os IDs históricos**, não
apenas os ainda na fila. A implementação agora centraliza em `apply_event` a inserção e verificação
desse conjunto e evita apenas a busca redundante na fila durante replay. A aplicação normal continua
verificando estado corrente. Testes SQLite cobrem reutilização após remoção, início e conclusão nos
dois replays, além da reutilização enquanto enfileirado.

Após a mudança, a mesma comparação pareada da seção anterior (novos fixtures, ordem fixa) obteve:

| Rodada | Snapshot sem replay (µs) | Com replay (µs)              |
| ------ | ------------------------ | ---------------------------- |
| 0      | 994, 976, 961, 966, 958  | 2728, 2694, 2683, 2692, 2685 |
| 1      | 975, 955, 953, 943, 947  | 2686, 2704, 2677, 2681, 2663 |
| 2      | 958, 941, 943, 952, 942  | 2676, 2665, 2693, 2671, 2694 |

As medianas dos 15 valores com replay foram 2838 µs antes e 2685 µs depois, redução observada de
5,4%; uma rodada anterior sofreu interferência visível. Não houve pareamento antes/depois no mesmo
processo, isolamento de CPU, mensuração de alocação/RSS nem validação de p95/p99. O resultado não
comprova ganho em workloads reais; replay integral continua sendo executado.
