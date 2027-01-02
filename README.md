# Carapanã

Você pede, um time de agentes de código faz no seu computador e guarda as provas. Você acompanha,
conversa e decide pelo navegador, pelo celular ou pelo terminal.

<p>
  <img src="docs/images/decisoes.png" alt="Tela Precisa de você, com uma proposta para aprovar, uma pergunta de um agente e a atividade recente" width="640">
  <img src="docs/images/conversa.png" alt="Conversa no celular em que o agente mostra a mudança e espera a permissão" width="200">
</p>

_Telas do aplicativo com dados fictícios._

## Para que serve

- Escrever um pedido em português e receber cards prontos para aprovar.
- Deixar um agente corrigindo um erro enquanto você faz outra coisa.
- Responder a uma pergunta ou permitir um comando pelo celular.
- Conferir o que mudou, as checagens e as capturas antes de fazer o merge.

## O que resolve

Quem usa agentes de código acaba tomando conta de várias abas: uma parou numa pergunta, outra diz
que terminou sem ter testado. O Carapanã junta tudo em **Precisa de você**, passa cada entrega por
checagens isoladas, revisão de outro modelo e um teste de uso, e só então chama você.

## Por que esse nome

Carapanã é como se chama o pernilongo na Amazônia. Ele é pequeno e insiste até conseguir, como os
agentes, que têm nomes da mesma família: Muriçoca, Mutuca, Maruim.

## Estado atual

Piloto no Linux, com o Claude Code no seu plano. Ainda não há instalador nem versão publicada.
O merge é sempre seu. OpenCode na conversa, leitura de trackers e um agente próprio ainda não existem.

- [Plano de desenvolvimento](docs/development-plan.md)
- [Decisões de produto](docs/product-decisions.md)
- [Progresso das tarefas em andamento](docs/progress/README.md)

## Use no navegador e no celular

```sh
pnpm install && pnpm build
carapanan web serve --assets apps/web/build
```

O comando mostra um link que pareia o navegador. Ele funciona uma vez, por dez minutos.

Para o celular, escute no endereço do Tailscale do computador. Ninguém fora da sua rede chega nele:

```sh
carapanan web serve --assets apps/web/build --listen 100.64.0.10:7979
carapanan web pair --origin http://100.64.0.10:7979
```

- Um aparelho pareado faz o mesmo que você. Veja e revogue em **Dispositivos** ou com
  `carapanan web devices` e `carapanan web revoke ID`.
- Com `tailscale serve`, acrescente `--origin https://seu-computador.ts.net` para usar HTTPS.
- Sem conexão, a tela mantém o que já tinha e não envia nada depois por conta própria.
- **Novo pedido** só aceita projeto que já tem um card, porque copia dele as checagens. As
  configurações do Claude Code ainda se editam no computador.
- Em **Agentes**, crie, edite ou tire alguém do time. O documento de quem sai fica no computador como
  `ID.removed`; para voltar, troque o final por `.md`.
- As conversas abertas fecham com o servidor. Elas ficam salvas e reabrem de onde pararam.

## Converse no terminal

Uma conversa com o Claude Code, no seu plano, ou com o OpenCode, nas suas contas, com fila de mensagens e aprovação de cada ação:

```sh
carapanan chat                       # nesta pasta
carapanan chat --opencode            # com o OpenCode
carapanan chat --agent dona-zuzu     # com um dos seus agentes
carapanan chat --continue            # volta à última conversa desta pasta
carapanan chat --card 12             # com o agente que fez o card 12
```

```text
> O total.py soma errado. Corrija.

  ✓ Read /loja/total.py
  … Edit /loja/total.py
┌ Permitir Edit? ────────────────────────────┐
│    /loja/total.py                          │
│    -     return a - b                      │
│    +     return a + b                      │
│  1. Permitir uma vez                       │
│  2. Negar                                  │
└────────────────────────────────────────────┘
Aguardando você · Perguntar · claude-haiku-5-5 · plano 15% em 5h, 17% na semana
```

- Com o agente ocupado, Enter põe a mensagem na fila. `/agora` interrompe e envia já. Esc para.
- `/card` entrega a conversa à Dona Zuzu, que propõe cards. O projeto precisa já ter um card.
- `/` lista os comandos, os do agente também. `/modelo TEXTO` filtra os modelos. `/ajuda` mostra as teclas.
- Shift+Tab troca entre Planejar, Perguntar e Editar.
- O OpenCode sozinho executa sem perguntar. Aqui ele segue as regras do Carapanã: lê à vontade e
  pergunta o resto. O que você já marcou como "sempre" dentro do OpenCode continua valendo.

## Coordenador

Entrega uma tarefa aprovada a um time de agentes, roda as checagens isoladas e guarda um relatório
com as provas. O merge é seu.

| Agente      | Papel                                                                     | Onde roda                                |
| ----------- | ------------------------------------------------------------------------- | ---------------------------------------- |
| Dona Zuzu   | Product owner. Transforma ideia em cards.                                 | Claude Code, só leitura                  |
| Pernilongo  | Suporte. Junta relatos, acha a causa e rascunha a resposta.               | Claude Code, só leitura                  |
| Pium        | Pesquisa. Diz se a ideia vale a pena antes de alguém construir.           | Claude Code, projeto e web separados     |
| Muriçoca    | Tech lead. Zumbe no ouvido até o card andar: planeja, confere e destrava. | Claude Code, só leitura                  |
| Mutuca      | Executa. Não larga até resolver.                                          | Claude Code, em worktree própria         |
| Maruim      | Revisa. Pequeno, passa por qualquer brecha.                               | Modelo de outra família, sem ferramentas |
| Antenor     | Testa. Antena ligada, usa o programa e guarda provas.                     | Claude Code, em outra sessão             |
| Mosquiteiro | Segurança. Entra quando o card mexe em acesso, dados ou dependências.     | Claude Code, em outra sessão             |
| Vaga-lume   | Design. Entra quando uma tela ou um texto muda.                           | Claude Code, em outra sessão             |
| Mucuim      | Desempenho. Entra quando algo pode ficar lento.                           | Claude Code, em outra sessão             |
| Zumbido     | Comunicação. Conta o que foi entregue, quando você pede.                  | Claude Code, sem ferramentas             |

Maruim e Antenor conferem todo card. Mosquiteiro, Vaga-lume e Mucuim só entram quando a Muriçoca chama, e o relatório
diz quem ficou de fora.

Cada agente é um documento Markdown em uma pasta que `carapanan work agents` mostra. Edite o papel,
apague o arquivo para tirar o agente ou crie outro:

```md
---
name: Grilo
stage: test
when: o card muda um texto que vai para clientes
---

Confira se o texto responde o que o cliente perguntou.
```

Dona Zuzu e Pernilongo só trabalham quando você chama. Eles propõem cards, e nada começa sem o seu ok:

```sh
carapanan work ask dona-zuzu --like 1 "quero saber o que fazer no dia"
carapanan work ask pernilongo --like 1 --file relatos.md
```

`--like` copia o repositório e as checagens de uma tarefa que já existe.

`stage` é `intake`, `research`, `lead`, `build`, `review`, `test` ou `announce`. É preciso ter exatamente um `build` e no máximo um
`lead`; os outros são opcionais, e todos os chamados precisam aprovar. `when` serve
para `review` e `test`: diz à tech lead quando chamar. Sem ele, o agente entra em todo card. `carapanan work agents --restore` traz de
volta os padrões que faltam. Um `review` precisa de `model: PROVEDOR/MODELO`, de família
diferente do Claude. A mudança vale a partir da próxima tarefa. O relatório avisa quando não houve
revisão ou teste.

O Pium responde se uma ideia vale a pena, com as fontes, e não cria card. Uma execução lê o projeto
sem web, outra busca na web sem ver o projeto, e uma terceira, sem ferramentas, junta as duas:

```sh
carapanan work research --repo ~/projetos/loja "salvar o carrinho para depois"
```

As tarefas também podem vir do seu tracker, por MCP com OAuth. Registre um cliente para o Carapanã no
servidor de login do tracker, com o retorno `http://127.0.0.1:19877/callback`, e conecte uma vez no
computador. O segredo é pedido sem aparecer na tela:

```sh
carapanan tracker connect https://tracker.example/mcp --name Tracker --client-id ID
carapanan tracker status
```

Na página, **Novo pedido** passa a oferecer a busca de tarefas. A escolhida vira um card proposto.
Depois da entrega, o card sugere um comentário para a tarefa: você lê, muda e publica. Testado com um
tracker simulado; o real ainda não.

O Zumbido escreve um resumo para o time, um changelog técnico ou as novidades para clientes. Nada é
enviado a ninguém. Os clientes só ouvem sobre o que você marcou como no ar:

```sh
carapanan work news --to team --days 7
carapanan work live 1
carapanan work news --to customers --days 30
```

Precisa de Linux, `git`, `bwrap`, `claude` com login feito em `claude auth login` e `opencode`.

```sh
carapanan work add --repo ~/projetos/loja --key LOJA-12 --title "Corrigir total" \
  --request pedido.md --check "make test"
carapanan work approve 1
carapanan work run --worktrees ~/worktrees --follow
carapanan work list
carapanan work report --days 7
```

- Uma checagem pode deixar vídeos, prints e medições em `$CARAPANA_EVIDENCE`.
- `--setup` prepara a worktree com rede; `--check` roda sem rede. Os dois veem uma home vazia.
- `--pull-request` envia a branch e abre a PR depois da verificação.
- Uma checagem que falha roda mais uma vez no mesmo commit. Se passar, a entrega segue, e o relatório e
  o card dizem que ela é instável.
- Falha volta ao mesmo agente até três vezes. Depois, ou se o login ou a cota acabar, ele para.
- Mudança em configuração de agente ou de CI sempre espera você.
- As aprovações vêm do terminal ou de um aparelho pareado; elas não provam que foi uma pessoa.

## Experimentar

Para desenvolver: Node **26.14.0**, pnpm **12.26.0** e
Rust **1.100.1**, os três em `mise.toml`. O helper Cargo lê o mesmo Rust em
`rust-toolchain.toml` e não muda o default do `rustup`. Isso não define dependências do usuário
final: o produto distribuído deverá funcionar sem instalar Node/Rust.

```sh
pnpm install
make dev
```

`make dev` inicia a web e o protótipo da TUI juntos. Ao sair da TUI, encerra a web. O caminho dos
logs web é exibido antes da TUI abrir. Para iniciar somente uma interface, use
`pnpm dev` ou `cargo run --manifest-path prototypes/terminal/Cargo.toml -- --plain`.

A web precisa de um `carapanan web serve` aberto. `pnpm dev` e `pnpm preview` repassam `/api` para
`http://127.0.0.1:7979`; `CARAPANA_API` troca esse endereço. Abra o link de pareamento trocando a
porta pela do `pnpm dev`. Sem variáveis, dev usa `127.0.0.1:5173` e preview usa `127.0.0.1:4173`.
`HOST` e `PORT` mudam os dois. Porta ocupada é erro, sem troca silenciosa. Para o celular, use o
build servido pelo `carapanan web serve`, não o servidor de desenvolvimento.

O protótipo da TUI anima um mosquito em ASCII na entrada e durante o processamento simulado.
`--no-animation` ou `--plain` mantém a figura imóvel.

### Fluxo da TUI para revisar

A TUI abre **vazia**, em Perguntar, sem tarefa/approval pré-carregados. Mensagens
arbitrárias são recebidas na prévia, sem fingir que um modelo as interpretou.
**`/demo` inicia explicitamente** o exemplo de autenticação, que progride por
leitura → plano → aprovação → ação simulada → validação → resultado.
O composer fica estável na base do terminal e usa toda a largura disponível.
Metadados são discretos; atividade concluída aparece recolhida, com detalhes em Ctrl+O.

Cores têm função, não decoram o texto inteiro: azul identifica interação/foco e
o marcador do usuário; ciano, resposta/atividade em andamento; verde, conclusão;
âmbar, aprovação/pausa; cinza, descrições e metadados. A seleção da paleta usa
fundo azul, com nome e descrição separados visualmente nas demais opções.
Terminais `256color`/truecolor usam cores indexadas estáveis (sem exigir RGB);
os demais usam ANSI básico. `--plain` remove todas as cores, mantendo os
marcadores, textos de estado, negrito e seleção por inversão.

A aprovação usa um seletor vertical numerado, com faixa de foco, contexto neutro
e borda âmbar. ↑/↓ ou 1/2 selecionam; **Enter confirma**. Negar é o padrão.
Tab leva ao composer sem autorizar e remove a faixa de foco da decisão.
Referências visuais: [captura oficial do Claude Code](https://code.claude.com/docs/en/permissions)
e [componente público de aprovação do OpenCode](https://github.com/anomalyco/opencode/blob/dev/packages/tui/src/routes/session/permission.tsx).
A captura do Claude tem lista vertical; o componente do OpenCode tem opções com
fundo destacado. Esta prévia combina esses sinais, sem copiar suas políticas de
permissão nem adicionar aprovação permanente. A branch `dev` do OpenCode é móvel;
não representa uma captura de uma versão instalada específica do V2.

A ajuda (`?` ou `/help`) separa Conversa, Seleção, Fila e Controle em páginas.
←/→, Tab ou 1–4 trocam o assunto; Esc fecha sem alterar o rascunho.
Teclas ficam alinhadas e destacadas em azul, descrições em texto normal,
com notas e navegação no rodapé. Todos os assuntos cabem em 80×24, inclusive
com rascunho multilinha aberto.

- A aprovação aparece **no contexto da ação**, sem precisar descobrir `/approve`.
  `←/→` ou `1/2` escolhe; `Enter` confirma. **Negar** é a opção inicialmente selecionada.
- `Tab` alterna entre a decisão e o composer; enviar dali só enfileira, nunca autoriza.
  Uma aprovação que chega enquanto você escreve não rouba o foco do rascunho.
- Mensagens seguintes aparecem em **Na fila**, com texto e seleção capturada.
  Após conclusão, a próxima começa automaticamente. Approval, negação, interrupção
  e validação incompleta bloqueiam o avanço.
- `Esc` interrompe; o histórico, o rascunho e a fila permanecem. `/resume` retoma
  explicitamente e reapresenta uma aprovação ainda necessária.
- Planejar demonstra apenas leitura/plano, sem alteração ou teste. Perfil/modelo
  escolhidos depois do envio não mudam a execução atual nem a seleção da fila.
- `/scenario` carrega explicitamente fixtures de revisão, preservando histórico,
  rascunho e fila. Não é a experiência inicial.

O roteiro `/demo` usa um exemplo fixo de autenticação: **não interpreta pedidos arbitrários**,
não chama modelo/tools nem toca arquivos. Menus e edição da fila pausam o relógio
do mock para permitir inspeção; isso não representa bloqueio de um runtime real.
Plano, diff e validação acompanham as etapas demonstradas, sem antecipar resultados.

CLI headless não aguarda aprovação e não executa o prompt:

```sh
cargo run --manifest-path prototypes/terminal/Cargo.toml -- scenarios
cargo run --manifest-path prototypes/terminal/Cargo.toml -- run --scenario approval --json
```

Códigos ilustrativos: `0` conclusão, `2` pausa/erro, `3` validação incompleta,
`4` aprovação necessária. `doctor`, `info`, `config` e `sessions` também são mocks.

### CLI/TUI real do daemon (Delivery 2, Unix)

Para consultar a referência local de testes sem daemon ou execução de comandos:

```sh
carapanan skills list
carapanan skills show testing
carapanan skills show maintainability
carapanan skills match --topic integration --topic smoke
```

Ela é uma referência manual, não é carregada automaticamente no contexto do agente e não executa
checks nem concede autorização. O matcher manual reconhece apenas tópicos exatos de teste e
maintainability fornecidos pelo operador; não interpreta tarefas ou lê arquivos. Matcher automático e demais skills do plano
ainda não estão implementados.

O binário `carapanan` é separado do protótipo `carapana-prototype`. Inicie o daemon
explicitamente em um terminal:

```sh
cargo run -p carapanan-cli -- daemon
```

Em outro terminal, use o daemon já iniciado. Os comandos do cliente não iniciam o daemon
automaticamente:

```sh
cargo run -p carapanan-cli -- create --workspace .
cargo run -p carapanan-cli -- queue <session-id> < /caminho/privado/da-entrada.json
cargo run -p carapanan-cli -- hibernate <session-id>
cargo run -p carapanan-cli -- wake <session-id>
cargo run -p carapanan-cli -- sessions --json
cargo run -p carapanan-cli -- attention
cargo run -p carapanan-cli -- show <session-id> --json
cargo run -p carapanan-cli -- show <session-id> --events-after <cursor> --json
cargo run -p carapanan-cli -- review-workspace <session-id> --json
cargo run -p carapanan-cli -- acknowledge-recovery-path <session-id> <path> --confirm
cargo run -p carapanan-cli -- resume-recovered <session-id>
cargo run -p carapanan-cli -- resume-recovered <session-id> --confirm
cargo run -p carapanan-cli -- tui
```

O smoke test do provider ChatGPT está disponível somente na CLI; UI web e TUI ainda não iniciam
autenticação nem inferência. `sign-in` abre o fluxo oficial, `models` lista o catálogo remoto e
`smoke-test` envia somente um prompt sintético fixo, sem contexto de sessão/workspace ou tools:

```sh
cargo run -p carapanan-cli -- chatgpt sign-in
cargo run -p carapanan-cli -- chatgpt accounts
cargo run -p carapanan-cli -- chatgpt models --client-id <ID>
cargo run -p carapanan-cli -- chatgpt smoke-test --client-id <ID> --model <MODELO> --confirm-remote
```

`create` exige que o operador escolha a raiz. A raiz absoluta é enviada somente como input
ao socket Unix privado; não aparece na resposta nem nos logs. Para enfileirar uma mensagem,
`queue <session-id>` lê um objeto JSON de stdin, sem aceitar a mensagem em argv:

```json
{
  "text": "mensagem do operador",
  "selection": {
    "profile": "perfil escolhido",
    "work": "plan",
    "autonomy": "ask",
    "provider": "provider escolhido",
    "model": "modelo escolhido",
    "variant": "variante escolhida"
  }
}
```

Todos os campos da seleção são explícitos; ela é apenas dado persistido, não autorização
nem prova de que o provider está disponível. Sessões novas ficam pausadas, e mensagens
enfileiradas não iniciam processamento. `show --json` revela o texto da fila quando pedido
explicitamente. O texto fica persistido localmente; esta fase não detecta segredos nem o
envia a um provider, então não cole credenciais. O limite por mensagem é 8 KiB para permanecer
dentro do limite de frame IPC mesmo quando caracteres de controle precisam ser escapados no JSON.

`hibernate` só aceita sessão pausada, sem mensagem ativa nem recovery pendente. A ação é
explícita e registra somente o estado; não libera working set/cache/processos. `wake` sempre
volta para `paused`, preservando a fila sem iniciar trabalho.

A TUI inspeciona sessões; no detalhe, `h` hiberna uma sessão pausada ociosa e `w` acorda
uma hibernada para `paused`, sem iniciar a fila nem alterar processos/recursos. No overview,
`c` abre a criação de sessão com o caminho mascarado; no detalhe, `m` abre um composer que
coleta texto e todos os campos de seleção explicitamente. `Ctrl+J` insere nova linha; uma
confirmação enfileira sem iniciar trabalho. Os campos provider/model são somente metadata.
Para recovery, `v` revalida os
paths observados; `[`/`]` seleciona um path; `a` abre confirmação para reconhecer
`changed`, `missing` ou `too_large`; `R` mostra uma revisão fresca e abre a confirmação
final de retomada. `y` confirma e `n`/Esc cancela. `e` consulta eventos, `n` busca a
próxima página limitada, `r` atualiza detalhes, Esc volta e `q` sai. O relatório expõe
somente paths relativos + status; não inclui conteúdo, digest ou metadata bruta. Status
`unsafe`, `unreadable`, `unavailable` ou identidade de raiz alterada bloqueiam retomada.
Retomar preserva o trabalho interrompido, mas não inicia provider ou tools. SIGINT/SIGTERM
encerram o daemon. A interface web/mobile acima permanece um protótipo com fixtures e não
acessa esses dados reais.

A fundação agora inclui uma primitive interna de supervisão Unix: executável absoluto, argv sem
shell, ambiente/stdio isolados, process group próprio e guardian que encerra o grupo por TERM
(800 ms) e KILL; EOF do daemon também inicia cleanup. `KeepRunning` é um detach explícito.
Essa primitive não está conectada à fila, a pedidos IPC, nem a comandos CLI/TUI; ainda não há
execução de provider, tools ou tarefas. Descendentes que se desanexam do process group e falha
forçada do próprio guardian permanecem fora da garantia; detalhes em PD-19.

O protocolo IPC atual é v3; mantenha CLI e daemon na mesma versão.

Logs locais JSON são opcionais e ficam desligados por padrão. Para habilitá-los,
defina `CARAPANA_LOG_DIR=/caminho/privado`; os arquivos rodam diariamente e são
limitados aos sete mais recentes. `RUST_LOG=carapana=debug` ajusta o filtro.
O sink de tracing aceita apenas eventos tipados e campos numéricos; não registra
mensagens, paths, IDs de mensagens/approvals, segredos ou saídas de comandos.

### Teclado

- Web: `Ctrl/⌘ P` abre a paleta (`Ctrl/⌘ K` também), `Alt P` alterna perfil,
  `Ctrl/⌘ Enter` envia. A paleta intercepta o atalho para não abrir impressão.
- TUI: mínimo **80×24**, sem mouse/truecolor obrigatório; `--plain` sem cores.
  Input já focado: digite e envie com `Enter`; `Ctrl+J`, `Shift+Enter` (quando
  encaminhado pelo terminal) ou `\` seguido de `Enter` quebra linha.
  Colagem delimitada pelo terminal preserva quebras de linha e nunca envia sozinha.
  `↑/↓` recupera mensagens enviadas e restaura o rascunho ao voltar ao fim do histórico.
  `Ctrl+P` abre a paleta de opções (`Ctrl+K` e `/` também); `?` abre ajuda.
  `/model`, `/profile` e `/effort` abrem pickers, sem alterar a execução atual.
  Setas ou `Ctrl+P/N` navegam; `Enter` confirma; `Esc` cancela e preserva rascunho.
  No picker de modelo, esquerda/direita escolhe raciocínio explicitamente.
  `/queue` abre a fila: selecione qualquer mensagem; `Enter` edita, `d` remove,
  `-/+` reordena. Ao editar, `Enter` salva e `Esc` cancela, restaurando o rascunho.
  `/config`, `/sessions`, `/mcp`, `/plan`, `/diff` e `/scenario` abrem opções sob demanda.
  Para intervir com um rascunho, `Ctrl+P`, busque `intervene` e confirme.
  `/safe` simula etapa segura; `/approve` reabre uma decisão pendente;
  `/finish` avança manualmente o roteiro, sem contornar aprovações.
  `Ctrl+O` expande/recolhe detalhes mock de tools (ou retorna à conversa);
  `Ctrl+T` alterna plano/conversa; `PageUp/Down` rola; `Ctrl+Q` sai.
  Na conversa, `Esc` ou `Ctrl+C` interrompe a execução simulada sem perder fila,
  rascunho ou alterações; `/resume` retoma explicitamente. Em um popup, essas
  teclas cancelam apenas o popup; na edição da fila, cancelam apenas a edição.
  Quando ocioso, `Ctrl+C` limpa o input; outra pressão em até 2s sai.
  `Cmd+C` continua reservado à cópia pelo terminal, não é alias de interrupção.
  `Alt+P/M/V` são alternativas para modelo/perfil/raciocínio, não requisitos via SSH.
  A paleta mostra os atalhos diretos ao lado das ações. Dentro de um menu,
  `Ctrl+P` significa item anterior, não reabre a paleta.
  No terminal macOS, `Cmd+P` é aceito se o terminal encaminhar Command/Super.
  Terminais que interceptam essa tecla precisam mapeá-la para enviar `Ctrl+P`;
  `Ctrl+P` funciona sem esse mapeamento. Isso não altera atalhos do terminal automaticamente.

A revisão da TUI usa os padrões documentados de [modo interativo do Claude Code](https://code.claude.com/docs/en/interactive-mode)
e [picker de modelo](https://code.claude.com/docs/en/model-config#setting-your-model).
Não copia sua política de aplicação/persistência: a seleção continua válida apenas
para o próximo envio, conforme nossas decisões de produto. Não há integração real.

Comparação local realizada com Claude Code **2.1.289**, em diretório temporário
vazio, safe mode, sem tools/MCP e sem enviar prompts: input, autocomplete `/`,
picker `/model`, esforço ←/→, cancelamento e ajuda `?` foram observados no binário.
Interrupção, histórico, colagem e multilinha foram comparados com a documentação
oficial de modo interativo/configuração do terminal, não com execução real de agente.
Não se copia o default persistente do picker, envio que altera o turno atual,
nem atalhos de shell/rewind que impliquem runtime ou descarte de alterações.
O protótipo continua sem runtime. Mac e SSH remoto ainda exigem revisão própria.
Na reconstrução do fluxo, as telas locais do Claude e do binário Carapanã foram
capturadas em PTY e inspecionadas visualmente, incluindo sessão vazia, aprovação,
fila e resultado. Capturas reconstruídas de células de terminal não equivalem a
screenshot nativo do Mac nem a aprovação humana de UX.

### Diagnóstico sintético de sandbox Linux

```sh
cargo run -p carapanan-cli -- sandbox-probe
# Gate local que exige enforcement real, não somente falha fechada:
CARAPANA_REQUIRE_BUBBLEWRAP=1 cargo test -p carapana-sandbox -p carapanan-cli --locked
```

Requer `/usr/bin/bwrap` não setuid, root-owned e não gravável por grupo/outros,
`/usr/bin/python3` e suporte efetivo a namespaces não privilegiados. Não instala nem
reconfigura o host. O diagnóstico usa somente um workspace temporário sintético
read-only, tmpfs de 1 MiB e listener loopback local para testar o isolamento de rede;
não envia tráfego remoto, monta HOME/repo real, lê credenciais ou acessa o daemon.
Verifica namespaces de usuário/PID/rede, `no_new_privs`, capacidades e proibição de
escrita fora do scratch. Stdout/stderr têm limite de 4 KiB cada e deadline de cinco
segundos. Conteúdo de falhas não é repassado ao terminal.

Falha/indisponibilidade retorna erro, sem elevação nem fallback sem sandbox. macOS
retorna unsupported. Testes comuns aceitam a indisponibilidade segura do backend;
não significam enforcement confirmado nesse runner. O gate opt-in acima exige a
prova positiva. Sucesso comprova somente esse fixture: **não habilita tools/comandos
do usuário**, não substitui gates de segredos/aprovação/confinamento e não demonstra
um executor de produção ou sandbox completo (seccomp, quotas gerais e cancelamento
de comandos arbitrários ainda não estão implementados).

### Gate opt-in de preparação de cgroup v2

O backend em desenvolvimento exige um diretório **de teste**, previamente delegado
ao usuário, em cgroupfs v2. O pai precisa ser um domínio normal e já ter `memory`
e `pids` habilitados no `cgroup.subtree_control`. A aplicação não instala, delega,
eleva privilégios, habilita controladores ou move processos automaticamente.

Após o operador definir `CARAPANA_TEST_CGROUP_PARENT` para esse pai explícito:

```sh
CARAPANA_REQUIRE_CGROUP=1 cargo test -p carapana-sandbox \
  should_prepare_a_real_empty_scope_only_when_a_test_parent_is_explicitly_supplied --locked
```

O teste cria somente um filho vazio de nome gerado, aplica/revalida limites e remove
somente esse filho. Não o execute contra diretórios de outras tarefas. Sem a variável
do pai, o gate obrigatório falha; testes comuns não mutam cgroups e não comprovam
preparação real nem enforcement. Preparar um grupo vazio também não comprova limites
sobre processos: o launcher continua bloqueado até handshake de admissão, testes de
saturação e supervisão/cancelamento. macOS retorna unsupported.

Para executar a prova isolada quando não há pai de teste permanente, o operador pode
optar explicitamente por `TMPDIR=/var/tmp bash scripts/test-delegated-cgroup.sh`.
O fixture exige Linux não-root e systemd de usuário com `DelegateSubgroup`: cria
uma unidade transitória própria com `Delegate=memory pids`, coloca o runner em
subgrupo, confirma a identidade da unidade e habilita controladores somente nela.
Não usa sudo nem modifica outras unidades/configurações persistentes. Ao terminar,
o manager e o trap encerram/coletam somente a unidade de nome único dessa execução.
Isso é ferramenta opt-in de teste, não dependência ou descoberta automática do produto.

Além da criação/readback/remoção, a suíte opt-in agora comprova limites de PIDs e
memória com scripts sintéticos finitos, bloqueados por stdin até admissão no grupo.
O teste exige evento `pids.events:max` e OOM kill no cgroup; o orçamento máximo da
tentativa de alocação sintética é 128 MiB, com cgroup de 32 MiB e swap desativado.
Não há fork ilimitado nem execução de código do workspace. Essa prova não substitui
o handshake/lifecycle de um launcher de produção nem comprova limite de CPU/I/O.

A lease de cgroup agora permite uma admissão de `Child` próprio, sob precondição de
gate confiável antes de exec/fork. Não aceita PID arbitrário nem reaproveita a lease.
Término usa `cgroup.kill` por descritor e espera o grupo esvaziar com prazo limitado,
inclusive para descendentes que fizeram `setsid`. O supervisor continua responsável
por recolher seu filho e manter staging enquanto houver consumidores. Drop só tenta
matar grupos com admissão iniciada por essa lease; nunca adota um grupo alheio.

O harness opt-in roda também os testes Linux de `captured_cgroup`: o guardian espera
admissão antes do exec, confirma membership real e usa um kill switch por descritor
para cleanup mesmo com perda do controller/descendente após `setsid`. Stderr do
guardian é reservado ao controle; o target recebe um pipe separado. Admit sem
migração, reuse e OOM não podem iniciar fallback fora do grupo. Isso não constitui
isolamento de filesystem/rede: o launcher ainda deve esconder cgroupfs e vincular
runtime/mounts/limites à aprovação, antes de executar conteúdo não confiável.

### Revisão do Delivery 0

**Conjunto aprovado pelo responsável pelo produto em 6 de outubro de 2026.**
PR #1 integrada em `main`; Delivery 1 autorizado. O checklist abaixo preserva
o roteiro de revisão, não uma certificação de todos os ambientes remotos.

- [ ] Aprovar hierarquia desktop e entrada mobile por atenção.
- [ ] Revisar temas claro/escuro, densidade, foco, contraste e telas estreitas.
- [ ] Confirmar distinção entre execução atual, próxima mensagem e seleção capturada na fila.
- [ ] Exercitar intervenção segura, invalidação de approval, edição e recuperação da fila.
- [ ] Revisar plano, diff, checkpoint, evidências e validação incompleta.
- [ ] Revisar MCP, skills, providers, dispositivos, recursos e configuração efetiva.
- [ ] Testar teclado/SSH em Mac M3 e `tirion-tailscale`; validação local Linux não os substitui.
- [ ] Aprovar explicitamente antes do Delivery 1.

**Limites desta revisão:** o protótipo web dessa entrega foi substituído pelas telas reais. Os
painéis de gestão do protótipo da TUI são resumos navegáveis.

## Verificação

```sh
pnpm --filter @carapana/web exec playwright install chromium
just verify
```

`make verify` é o gate canônico; `just verify` delega a ele. A CI executa
`make verify-web` no Linux e `make verify-rust` no Linux
e macOS (incluindo PTY). Toolchains vêm de `mise.toml` e `rust-toolchain.toml`;
instalação JS e verificações Rust usam os lockfiles sem resolução nova.

O gate Rust e a campanha delegada usam `scripts/rust-toolchain-command.sh`, que executa
`rustup run` com a versão numérica de `rust-toolchain.toml`, sem instalar toolchains
ou alterar defaults globais. Isso evita que um shim mise ou `RUSTUP_TOOLCHAIN` global
substitua silenciosamente a versão verificada. Toolchain/componentes ausentes falham
explicitamente; instale os requisitos separadamente antes do gate.

Os E2E abrem o build em `127.0.0.1:4173`, com um computador simulado no lugar do servidor. Para rodar
junto de outros projetos, use `CARAPANA_E2E_PREVIEW_PORT=34173`. O servidor de verdade tem os próprios
testes em `crates/carapana-web`, com um Claude Code simulado. O OpenCode simulado fica em
`crates/carapana-coordinator/tests/opencode.rs`.

O workspace Rust usa `Cargo.toml` e `Cargo.lock` na raiz. Além do protótipo,
`carapana-protocol` define envelopes versionados, seleções capturadas, eventos,
erros e resultados headless; `carapana-core` contém o roteiro determinístico
extraído da TUI sob um contrato explicitamente mock-only. Testes verificam a
fronteira `UI → core → protocol`, sem dependência de interface nos dois crates.
Código Rust do workspace proíbe `unsafe` nos crates que herdam seus lints.

A extração da Entrega 1 é gradual: a TUI já consome o roteiro e o resultado
headless compartilhados, preservando textos e JSON legados. Fila, estado de
sessão, approvals e temporização ainda pertencem a `App`. O novo envelope não é transportado por rede nem declara que toda
a engine, configuração, confiança ou autorização foi implementada. Seleções
não concedem permissões; o mock de policy não autoriza ações reais.

O gate inclui format/lint/typecheck/unit/build/e2e web em desktop e celular,
format/clippy/test/build Rust, testes CLI headless e interação do binário em PTY
Unix (requer Python 3 para esse teste). O launcher tem regressão para o contrato
de template do `mktemp` BSD e encerramento da web na saída da TUI. A simulação do
contrato BSD no Linux não substitui execução no macOS. Não há infraestrutura real
para subir no Delivery 0. Títulos dos testes começam com `Should` / `should_`.

Para registrar frames do fluxo real do binário (JSON com células do terminal),
após `cargo build --manifest-path prototypes/terminal/Cargo.toml`:

```sh
CARAPANA_REVIEW_DIR=/tmp/opencode/carapana-review \
  python3 prototypes/terminal/tests/pty_smoke.py \
  "$PWD/target/debug/carapana-prototype"
```

O teste PTY atravessa envio → atividade → decisão inline → resultado → avanço
da fila, além de menus, colagem, resize, interrupção e saída. Não apenas abre telas.

Licença definida para o projeto: **Apache-2.0**. Integração com a assinatura ChatGPT e
demais capacidades dependem de comprovação técnica; não há fallback pago automático.
