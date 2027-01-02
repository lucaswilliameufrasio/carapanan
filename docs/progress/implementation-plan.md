# Tarefa: concluir a implementação do plano do Carapanã

- **ID:** implementation-plan.
- **Responsável:** agente que retomar esta tarefa neste checkout; operador para validação manual
  do Mac. ID de sessão do agente não foi persistido neste arquivo.
- **Atualizado:** 2026-12-30, revisão 29.
- **Estado:** parcial; não está concluído nem inteiramente bloqueado.
- **Checkout de referência:** `feat/delivery-2-local-ipc`, base de código `9cb6fdd`;
  árvore limpa na retomada. CI `40297447356` foi registrado como aprovado para esta base.

## Objetivo e limites

Implementar o [plano de desenvolvimento](../development-plan.md), começando pelos gates restantes
do Delivery 4 e depois pelas entregas seguintes. Fechar uma fatia não conclui o delivery nem o
roadmap. Não há percentual de conclusão validado.

- Rust **1.100.1**, em `mise.toml` e em `rust-toolchain.toml`, desde o upgrade pedido em 2026-12-08. As medições anteriores neste arquivo continuam em 1.99.1.
- `ToolCallRequested` continua inerte. Não ativar tools, inferência/contexto reais ou autonomia
  implicitamente como consequência desta tarefa; conferir autorização separada para cada etapa.
- Sem merge/deploy. As autorizações anteriores de commit/push foram usadas no lote PD-55–61;
  não presumir autorização automática para publicar tarefas novas.
- Mac M3/16 GB será validado manualmente pelo operador; não acessar o Mac por SSH.
- Diagnóstico/testes sintéticos no Tirion foram autorizados, sem instalação, sudo ou mudanças
  persistentes. Campanhas Linux somente em unidade transitória exclusiva, delegada e limitada.
- O arquivo guarda contexto histórico de escopo, não concede novas permissões.

## Checklist e progresso

### Implementado e verificado na base

- [x] Fundação de daemon, SQLite, sessões, filas e CLI/TUI; Web/PWA permanece um protótipo isolado.
- [x] Primitives internas de filesystem, busca, parsing, edição/diff e artifacts.
- [x] Launcher interno Linux com imagens/snapshots mínimos, aprovações exatas, supervisor,
      cancelamento e cgroup com contenção real de memória/PIDs.
- [x] PD-55/56: reamostragem de memória durante execução e cotas por workspace físico.
- [x] PD-57/58/60: recovery de preparos incompletos/não exportados ou com término dos consumidores
      comprovado; leases antigas, incertas ou com consumidores possivelmente vivos ficam cobradas.
- [x] PD-59: espera explícita, persistente e limitada, justa entre workspaces elegíveis e FIFO interno;
      ticket não autoriza execução e reinício não inicia trabalho.
- [x] PD-61: baseline sintético de admissão no Ryzen/Tirion e helper que usa o pin Rust do repositório.
- [x] Correção de cleanup do probe macOS publicada; build/testes do CI Linux/macOS verdes.

### Ainda necessário para a etapa atual

- [ ] Proteger/classificar conteúdo, ambiente e outputs antes de UI/log/artifact/provider; impedir
      exposição de segredos. Denylist de nomes e sandbox não substituem esse gate.
- [ ] Autenticar a origem dos approvals e seleções no fluxo real CLI/TUI/IPC, não apenas tipar tokens.
- [ ] Integrar ferramentas à jornada real com esses gates, incluindo Git/worktrees operacionais e
      edição/execução preservando alterações anteriores. Ainda não existe agente de coding fim a fim.
- [ ] Resolver recovery de crash durante execução quando não há prova persistida de término;
      não liberar por PID/TTL nem tratar morte do controlador como prova de cleanup.
- [x] Medição local no Mac M3/16 GB da admissão e dos workloads disponíveis de daemon/sessões/fila. Defaults finais continuam pendentes por falta de runtime de agente, tools e provider. Resultado/limites em [relatório de calibração](../benchmarks/macos-resource-calibration-2026-10-26.md); dados integrais em [probe](../benchmarks/admission-control-plane-2026-10-26-mac.json) e [workloads](../benchmarks/macos-session-workload-2026-10-26.json).
- [ ] Medir workloads completos do harness para defaults finais de RAM, disco e concorrência;
      o baseline de admissão sozinho não permite essa calibração.
- [x] Smoke remoto sintético do ChatGPT confirmado pelo operador em `9cb6fdd`.
- [ ] Conectar o adapter à jornada de sessões; o smoke não prova integração de contexto ou tools.

### Depois da etapa atual

- [ ] Fechar Deliveries 5–9: Context Engine, Auto/Policy completo, skills, validation/completion e MCP,
      incluindo as jornadas de primeiro dogfooding definidas no plano.
- [ ] Fechar Deliveries 10–15: multi-device, Web/PWA real, expansão de providers, subagents, hardening
      e distribuição/release. Não confundir provas de componentes com conclusão dessas jornadas.

## Decisões e referências

- [Decisões de produto, incluindo PD-53–61](../product-decisions.md).
- [Threat model e lacunas de enforcement](../threat-model.md).
- [Baseline de admissão e instruções do Mac](../benchmarks/admission-resource-probe.md).
- [Resultado do baseline Rust 1.99.1](../benchmarks/admission-control-plane-2026-10-25.json).
- [ADRs](../adr/) e [ciclo de vida deste registro](../adr/ADR-011-task-progress-lifecycle.md).

O baseline mediu aproximadamente 5,2 MiB de VmHWM do **probe SQLite de admissão**, não RSS total
do harness. Não escolher defaults finais nem ranquear capacidade dos hosts com esses números.

## Evidências e validação

- **Em andamento — commit e push autorizados pelo operador:** preparar lote local da branch atual,
  revisar arquivos novos e ignorar configuração `.env` e bancos SQLite locais. Não implica conclusão
  do plano, merge nem deploy. Verificação integral e publicação ainda pendentes.

- **Em andamento — aviso na remoção por metadados:** restaurar aviso visível de conteúdo oculto
  no modal e bloquear confirmação se não houver espaço para ele. Modal dedica linha fixa ao aviso
  `Content hidden?`; confirmação agora requer área interna mínima 14×4 e mantém ID rolável e rodapé.
  Regressão de renderização falhou antes e passou depois. A primeira execução após a mudança falhou
  numa asserção que esperava duas linhas de ID simultâneas; teste ajustado para navegar entre elas.
  Sandbox offline Rust 1.99.1: CLI 102 testes (dois legados ignorados), daemon/CLI 48/48, PTY 18/18,
  clippy CLI aprovado. Teste PTY específico do aviso não foi adicionado; sem alterar dados armazenados,
  autenticação ou política de execução. Gate integral, macOS e plano geral permanecem pendentes.

- **Em andamento — timeline no PTY:** verificar paginação de metadados sem attachment ou payload
  em terminal real com SQLite isolado. Cenário navega ida e volta por 22 eventos com fila superior
  ao frame, verifica ausência do payload sintético na saída e preservação de 21 itens no SQLite.
  Sandbox offline Rust 1.99.1: CLI 102 aprovados (dois legados ignorados), daemon/CLI 48/48,
  PTY 18/18 e clippy CLI aprovados. Primeiras tentativas falharam por fixture acima do limite de
  mensagem, asserções de redraw parcial e sincronização de saída; corrigidas. O teste não monitora
  attachments intermediários e não prova ausência geral de vazamento. `make verify` integral,
  macOS e plano geral permanecem pendentes; sem modificar filas reais ou habilitar tools.

- **Em andamento — PTY Unicode multipágina:** repetir resize com ID sintético contendo caracteres
  largos repetidos e grafema combinado, verificando navegação e preservação da fila. O PTY observa
  grafema combinado na primeira parte, mudança para segunda e marcador final na terceira; reduz o
  terminal, tenta confirmação, confere ID integral preservado no SQLite e retorna à navegação.
  Primeira tentativa falhou porque o terminal transmite somente a célula alterada do contador;
  asserção ajustada ao redraw incremental. Três execuções focadas seguidas passaram; execução ampla
  offline Rust 1.99.1: CLI 102 aprovados (dois ignorados), daemon/CLI 48/48, PTY 17/17, clippy CLI
  aprovado. Não reconstrói visualmente todos os grafemas nem comprova estabilidade estatística ou
  inspeção humana; gate integral/macOS e plano geral pendentes, sem acesso a filas reais.

- **Em andamento — Unicode e sincronização PTY:** investigar redraw após resize e verificar agrupamentos
  Unicode nas fronteiras das páginas. Regressão revelou separação de acento combinante; paginação usa
  `unicode-segmentation` 1.13.3 (já transitiva, agora dependência direta) para preservar grafemas.
  Teste de ID repetido e combinado atravessando páginas falhou antes e passou depois; verifica
  concatenação e ausência de acento isolado, não reconstrução visual completa. Teste PTY tinha corrida:
  redimensionava antes de confirmar processamento de `y`; agora aguarda cancelamento e confere SQLite
  antes de ampliar novamente. Sandbox offline Rust 1.99.1: CLI 102 aprovados (dois ignorados),
  daemon/CLI 48/48, PTY 17/17 e clippy CLI aprovados. Uma execução anterior falhou por remoção da
  fixture após resize prematuro; sincronização alterada e uma execução passou, sem prova de ausência
  de intermitência. Falta reconstrução visual em PTY de repetições e grafemas combinados, gate integral
  e macOS. IDs armazenados e autorizações não foram alterados.

- **Em andamento — reconstrução visual do ID largo:** percorrer células renderizadas antes e depois
  de redimensionar terminal de teste, comparando com ID sintético original; não presume inspeção humana.
  Teste reconstrói, em ordem, 60 caracteres CJK distintos a partir das células do `TestBackend`,
  navegando em 24×8, 30×9 e novamente 24×8; passou com ID e sequência originais preservados.
  Cobre uma única página e caracteres distintos, não repetições, combinações Unicode, paginação nem
  reconstrução de tela em PTY real. Sandbox offline Rust 1.99.1: CLI 101 aprovados (dois legados
  ignorados), daemon/CLI 48/48; PTY passou 17/17 numa execução, mas duas outras falharam 16/17:
  captura de restauração e redraw após resize, respectivamente. Clippy passou em execução separada
  após corrigir warning no teste. Intermitências PTY permanecem abertas; gate integral/macOS e plano
  geral pendentes. Nenhuma fila real foi alterada.

- **Em andamento — redimensionamento real e navegação de IDs largos:** verificar PTY, bloqueio de
  remoção em área insuficiente e recuperação de rolagem após excesso; preservar ID e sequência.
  O loop limita a rolagem à última linha visível antes e depois de cada tecla; teste de estado
  verifica que uma seta para cima funciona imediatamente após 150 descidas. Novo teste PTY reduz
  terminal real para 19×6, tenta confirmação e verifica SQLite isolado com ID largo intacto; amplia
  para 24×8, navega e cancela. Sandbox offline Rust 1.99.1: CLI 100 aprovados (dois ignorados),
  daemon/CLI 48/48, PTY 17/17 e clippy CLI aprovados. Duas execuções anteriores do novo teste falharam
  em asserções da fixture após o cenário (tamanho não restaurado e ID esperado incorreto), corrigidas.
  Não reconstrói a totalidade do ID na tela, nem prova inspeção humana: visibilidade integral segue
  pendente. Gate integral/macOS e plano geral pendentes; sem operações em filas reais.

- **Em andamento — impedir confirmação de remoção em tela insuficiente:** conferir tamanho atual
  imediatamente antes da tecla, testar redimensionamento e navegação, preservando ID e sequência.
  O loop real consulta o terminal antes de cada tecla e recusa `y` quando a área interna do modal
  é menor que 14×3; cancelamento continua disponível. Teste de estado simula redução de largura e
  altura e navegação entre partes, preservando ID e sequência. Sandbox offline Rust 1.99.1: CLI 100
  testes (dois legados ignorados), daemon/CLI 48/48, PTY 16/16 e clippy CLI aprovados. Teste não
  redimensionava um PTY real nem reconstruía todos os caracteres largos exibidos; cobertura posterior
  de PTY e rolagem está acima, mas visibilidade integral segue pendente. A checagem não prova inspeção humana
  nem autentica o peer. Gate integral e validação macOS permanecem pendentes.

- **Em andamento — visibilidade do ID em terminal pequeno:** separar área rolável do ID das
  instruções de confirmação e testar caracteres largos, redimensionamento e limites. Modal mantém
  rodapé separado e permite rolar a parte atual com setas verticais; ID original é preservado. Teste
  sintético 24×8 verifica início/fim de ID com caracteres largos e rodapé, além do teste existente
  de paginação. Sandbox offline Rust 1.99.1: CLI 99 aprovados, dois ignorados; daemon/CLI 48/48;
  PTY 16/16; clippy CLI aprovado. Primeiro teste falhou porque fim do ID quebrou entre linhas;
  asserção ajustada, repetição passou. Redimensionamento, reconstrução de todos os caracteres e
  terminais menores não foram verificados nesta fatia; a proteção posterior para área inferior a 14×3
  está descrita acima. Scroll excedente pode exigir várias teclas para retornar. Manter
  tarefa aberta; make verify integral e macOS pendentes. Não houve alteração de filas reais.

- **Em andamento — inspeção do ID na confirmação de remoção:** permitir revisar identificadores
  longos em partes sem limitar a fila ou revelar conteúdo oculto; manter confirmação explícita e
  verificação de sequência. Modal pagina representação sanitizada em blocos de 120 caracteres com
  setas, preservando ID original na solicitação. Teste sintético vermelho passou após implementação;
  sandbox offline Rust 1.99.1: CLI 98 aprovados e dois legados ignorados, daemon/CLI 48/48, PTY
  16/16 e clippy CLI aprovados. Primeira execução PTY falhou 2/16 por ausência de texto esperado
  no modal; texto restaurado e suíte repetida passou. Terminais pequenos e caracteres largos não foram
  especificamente verificados: uma parte pode não caber na área visível; não presumir inspeção completa.
  Nenhuma fila real modificada; gates gerais, make verify integral e macOS permanecem pendentes.

- **Em andamento — resposta perdida na remoção por metadados:** testar commit real com daemon e
  SQLite isolados, descartar a confirmação e verificar bloqueio, ausência de retry e reconciliação
  explícita. Teste usa item sintético acima de 1 MiB, abre a visão real de metadados, confirma a
  remoção e descarta a resposta já confirmada pelo daemon; verifica um único evento, bloqueio de
  nova solicitação e reinspeção da fila vazia. Sandbox offline Rust 1.99.1: CLI 97 testes (dois
  legados ignorados), integração daemon/CLI 48/48, PTY 16/16 e clippy CLI `--all-targets -D warnings`
  aprovados. Teste de estado da TUI, não PTY específico; sem teste vermelho funcional prévio.
  Peer continua não autenticado; gate integral/macOS e plano geral pendentes. Nenhuma fila real ou
  tool foi acionada.

- **Em andamento — remoção paginada por metadados:** permitir remover item cujo conteúdo não pode
  ser exibido somente após confirmação explícita, por ID e sequência, mantendo bloqueio em conflito
  ou resultado incerto. `d` abre confirmação que avisa que o conteúdo pode estar oculto; o daemon
  valida versão e a página fica desatualizada após qualquer resposta. Teste com daemon/SQLite reais
  cobriu cancelamento, conflito concorrente e remoção de item com conteúdo protegido; outro cobriu
  item acima de 1 MiB e preservação dos demais. O teste de confirmação falhou antes da implementação
  e passou depois. Sandbox offline Rust 1.99.1: CLI 96 testes (dois legados ignorados), integração
  daemon/CLI 48/48, PTY 16/16 e clippy CLI `--all-targets -D warnings` aprovados. Não há PTY
  específico; o teste posterior de resposta perdida é descrito acima. Peer não é autenticado. Gate
  integral/macOS e plano geral pendentes; sem tocar filas reais ou ativar tools.

- **Em andamento — estabilidade do rascunho CLI:** detectar mudanças ou substituição do arquivo
  durante a leitura antes de solicitar edição da fila; preservar arquivo e dados aceitos. A leitura
  compara identidade, permissões, proprietário, tamanho e timestamps do descritor e do caminho;
  ao detectar mudança, retorna erro sem solicitar IPC ou modificar o arquivo. Testes sintéticos
  injetam alteração e substituição durante a leitura e verificam preservação do novo conteúdo.
  Sandbox offline Rust 1.99.1: CLI 96 testes (dois legados ignorados), daemon/CLI 48/48 e clippy CLI
  `--all-targets -D warnings` aprovados. Primeira compilação falhou por inferência de lifetime,
  corrigida; sem teste vermelho funcional prévio e sem teste de corrida em processo real. Metadados
  não autenticam peer, não detectam toda alteração nem garantem ausência de mudanças posteriores.
  Gate integral/macOS e plano geral pendentes; tools reais inertes e sem publicação.

- **Em andamento — nomes tradicionais de identidade SSH:** verificar e recusar leitura/fingerprint
  de `id_dsa` e `id_ecdsa` fora de `.ssh`, sem alterar arquivos existentes. O teste de fingerprint
  falhou antes e passou depois; testes também cobrem leitura dos nomes protegidos e leitura de arquivo
  público sintético `id_ecdsa.pub`. Sandbox offline Rust 1.99.1: storage 203 testes e dois doctests
  (quatro medições ignoradas), daemon 94 testes e nove doctests (um ignorado), integração daemon/CLI
  48/48 e clippy dos três crates `--all-targets -D warnings` aprovados. Nomes não classificam conteúdo;
  outras identidades e segredos permanecem possíveis. Gate integral/macOS e plano geral pendentes,
  sem tools reais ou alterações em credenciais existentes.

- **Em andamento — conteúdo protegido em metadados de conta:** impedir exposição de marcadores PEM
  conhecidos em saídas de contas e resumo de login, sem acessar credenciais reais ou alterar contas.
  A listagem textual/JSON recusa metadados protegidos antes de qualquer saída; após login o resumo
  preserva a confirmação, oculta client ID protegido e omite e-mail protegido. Teste sintético do
  resumo falhou antes e passou depois; outro testa validação de múltiplas contas e campos. Sandbox
  offline Rust 1.99.1: CLI 95 testes (dois legados ignorados), daemon/CLI 48/48 e clippy CLI
  `--all-targets -D warnings` aprovados. Testes não executam login real nem acessam credenciais;
  denylist não classifica segredos em geral. Gate integral/macOS e plano geral pendentes.

- **Em andamento — saída textual de contas:** escapar controles e caracteres bidi no identificador
  exibido pela listagem de contas, sem ler credenciais reais nem alterar dados/JSON. O texto usa
  `terminal_field`; teste com identificador sintético falhou antes e passou depois para ESC, bidi e
  newline. Sandbox offline Rust 1.99.1: CLI 93 testes (dois legados ignorados), integração daemon/CLI
  48/48 e clippy CLI `--all-targets -D warnings` aprovados. Proteção de terminal não redige segredos
  nem classifica conteúdo; não houve teste de conta real, inferência ou autenticação remota. Gate
  integral/macOS e plano geral permanecem pendentes.

- **Em andamento — contrato de motivo de pausa:** recusar no cliente respostas impossíveis de
  sequência ou motivo, sem emitir JSON parcial nem autenticar o peer. CLI recusa sequência não
  positiva ou `success` como motivo; TUI os apresenta como indisponíveis. Teste com peer sintético
  falhou antes e passou depois. Sandbox offline Rust 1.99.1: CLI 92 testes (dois legados ignorados),
  daemon/CLI 48/48, PTY 16/16 e clippy CLI `--all-targets -D warnings` aprovados. Execução anterior
  PTY falhou na captura intermitente da restauração do terminal; repetição passou, sem provar que a
  intermitência foi resolvida. Peer de mesmo UID segue não autenticado; não altera estado persistido,
  não ativa tools reais nem conclui os gates, o `make verify` integral ou validação macOS.

- **Em andamento — consulta de orçamento com saída de falha opt-in:** permitir que automações
  distingam limite declarado excedido ou não verificado sem tratar contagem declarada como prova ou
  autorização. `--require-fit` retorna erro para excesso, estimativa ou contagem ausente; o modo
  padrão permanece inalterado. Teste do binário falhou antes e passou depois; sandbox offline Rust
  1.99.1: core 69 testes e quatro doctests, CLI 92 testes (dois legados ignorados), integração de
  orçamento 2/2 e clippy core/CLI `--all-targets -D warnings` aprovados. O teste vermelho original
  comprovou ausência da opção, não erro de cálculo. Nenhuma contagem é autenticada; não é gate de
  envio, tokenizador ou autorização. Gate integral/macOS e plano geral pendentes; tools inertes.

- **Em andamento — falha de refresh após retomada confirmada:** bloquear novas ações se a lista ou
  snapshot não puderem ser atualizados, sem retry automático ou mudança na quarentena. A TUI marca a
  sessão para refresh antes de atualizar e só lê o snapshot se a lista tiver sido atualizada. Teste
  com peer sintético falhou antes e passou depois quando a leitura da lista falha. Sandbox offline
  Rust 1.99.1: CLI 92 testes (dois legados ignorados), daemon/CLI 47/47, PTY 16/16 e clippy CLI
  `--all-targets -D warnings` aprovados. Falha do snapshot após lista bem-sucedida não foi testada
  especificamente; refresh não autentica peer nem prova inspeção humana. Gate integral/macOS e plano
  geral pendentes; tools e inferência reais inertes, sem publicação.

- **Em andamento — falha de refresh após reconhecimento de recovery:** não ocultar falha de snapshot
  com revisão subsequente; bloquear nova ação até atualização explícita. A TUI marca a sessão para
  refresh antes da atualização e só revisa arquivos se o snapshot for obtido; se falhar, mantém
  bloqueio e mensagem de inspeção. Teste de peer sintético falhou antes e passou depois. Sandbox
  offline Rust 1.99.1: CLI 91 testes (dois legados ignorados), daemon/CLI 47/47, PTY 16/16 e clippy
  CLI `--all-targets -D warnings` aprovados. Teste não simula commit real nem prova inspeção humana;
  sem alteração de permissões, autenticação ou quarentena. Gate integral/macOS e plano pendentes.

- **Em andamento — revisão de workspace após refresh:** impedir que a TUI reutilize uma revisão de
  arquivos anterior a um snapshot atualizado, incluindo reconciliação após resposta perdida.
  `refresh_detail` invalida a revisão anterior após obter snapshot válido; uma nova revisão continua
  explícita. Teste de perda de resposta após commit com daemon/SQLite reais falhou antes e passou
  depois para reconhecimento e retomada. Sandbox offline Rust 1.99.1: CLI 90 testes (dois ignorados),
  daemon/CLI 47/47, PTY 16/16 e clippy CLI `--all-targets -D warnings` aprovados. Não há PTY específico
  para esse recovery; peer de mesmo UID não é autenticado. Gate integral/macOS e plano geral pendentes;
  sem alterar arquivos do workspace ou ativar tools.

- **Em andamento — recovery após resposta perdida por commit:** usar daemon/SQLite reais e proxy
  local que descarta resposta confirmada, verificar bloqueio de repetição e reconciliação explícita.
  Teste cobre reconhecimento de caminho e retomada: proxy lê a confirmação real após commit e a
  descarta; verifica um único evento persistido, bloqueio sem segunda requisição, trabalho ativo e
  fila preservados e refresh explícito. Sandbox offline Rust 1.99.1: CLI 90 testes (dois legados
  ignorados), daemon/CLI 47/47, PTY 16/16 e clippy CLI `--all-targets -D warnings` aprovados.
  As duas primeiras compilações do teste falharam por acesso a campo privado e inferência ambígua;
  uma execução falhou por expectativa incorreta do flag após retomada; corrigidas. Teste de estado
  TUI, não PTY específico; refresh não autentica peer nem prova inspeção humana. Sem tools reais ou
  mudança na quarentena de execução; gate integral, macOS e plano geral permanecem pendentes.

- **Em andamento — reconciliação de recovery incerto na TUI:** bloquear nova confirmação ou
  retomada após resposta ambígua até atualizar e inspecionar a sessão, sem repetir efeitos nem
  alterar quarentena de processos. Ações de reconhecimento e retomada agora registram a sequência
  observada em caso de resposta incompatível ou falha IPC e recusam nova ação até refresh da sessão;
  não há retry automático. Teste com peer sintético falhou antes e passou depois, cobrindo ambas as
  ações e bloqueio das duas novas tentativas. Sandbox offline Rust 1.99.1: CLI 89 testes aprovados
  (dois legados ignorados), integração daemon/CLI 47/47, PTY 16/16 e clippy CLI
  `--all-targets -D warnings` aprovado. Posteriormente foi adicionado o teste de perda após commit
  real descrito acima; refresh
  não autentica peer de mesmo UID nem prova inspeção humana. Gate integral/macOS e plano geral
  pendentes; tools reais inertes, sem publicação.

- **Em andamento — consulta local de orçamento de contexto:** expor a aritmética existente sem
  daemon, tokenização, leitura de contexto ou envio a provider. Valores são declarações do operador;
  estimativas permanecem não verificadas e resultado não autoriza envio. `context-budget` avalia
  janela, reserva e limite superior, estimativa ou contagem desconhecida; teste do binário com
  ambiente vazio cobre limites, entradas inválidas e opções conflitantes. Sandbox offline Rust 1.99.1:
  CLI 89 aprovados (dois legados ignorados), integração da consulta 1/1 e clippy core/CLI
  `--all-targets -D warnings` aprovado. Testes unitários do core não foram executados neste comando
  filtrado por binário; sem teste vermelho prévio. Não é tokenizador, gate operacional ou autorização;
  gate integral/macOS e plano geral pendentes, tools e inferência reais inertes.

- **Em andamento — paridade do detector incremental:** verificar invariância frente à fragmentação,
  sobreposição e sufixos incompletos contra o detector por buffer. É evidência para uma defesa parcial,
  não classificação geral. Testes cobrem os seis marcadores conhecidos com prefixos sobrepostos,
  múltiplos tamanhos de fragmento, quase-correspondências e prefixos incompletos no fim do fluxo.
  Sandbox offline Rust 1.99.1: storage 203 testes e dois doctests (quatro medições ignoradas), daemon
  94 testes e nove doctests (um ignorado), clippy dos dois crates `--all-targets -D warnings` aprovado.
  Não altera comportamento nem cobre segredos desconhecidos. `make verify` integral, macOS e plano
  geral seguem pendentes; tools reais inertes e sem publicação.

- **Em andamento — unificar verificação incremental PEM:** eliminar divergência entre storage e
  captura de saída preservando os limites por fluxo, a recusa de prefixos incompletos e o caráter
  parcial da denylist. A captura agora usa o mesmo detector incremental do storage, mantendo estado
  separado por stdout e stderr; os testes existentes cobrem fragmentação, descarte da cauda, prefixos
  incompletos e relatórios recebidos. Sandbox offline Rust 1.99.1: daemon 94 testes e nove doctests
  (um ignorado), storage 201 testes e dois doctests (quatro medições ignoradas), `captured_process`
  13/13; clippy dos três crates `--all-targets -D warnings` aprovado. Refatoração sem teste vermelho
  novo; não prova classificação geral. Gate integral/macOS e plano geral pendentes; tools inertes.

- **Em andamento — DSA em captura de processos:** a captura usa matcher independente da regra de
  storage. Verificar rejeição em relatórios e captura fragmentada sem habilitar tools reais; manter
  a proteção parcial e os dados existentes. Matcher de captura agora inclui DSA; teste de relatório
  serializado em stdout e stderr falhou antes e passou depois. O teste de captura fragmentada percorre
  todos os pontos de divisão, inclusive após expulsão do marcador da cauda de stdout. Sandbox offline
  Rust 1.99.1: daemon 94 testes e nove doctests (um ignorado), storage 201 testes e dois doctests
  (quatro medições ignoradas), `captured_process` 13/13 e clippy dos três crates `--all-targets
-D warnings` aprovado. Denylist segue parcial; não prova classificação geral ou execução segura.
  Gate integral/macOS e plano geral pendentes; tools e inferência reais inertes, sem publicação.

- **Em andamento — defesa parcial de conteúdo DSA:** incluir cabeçalho PEM tradicional DSA na
  regra compartilhada e testar rejeição de artifact com leitura fragmentada. Regressão falhou antes
  da mudança e passou depois; o teste verifica também ausência de artifact e liberação de reserva.
  Sandbox offline Rust 1.99.1: storage 201 testes e dois doctests (quatro testes de medição ignorados),
  daemon 94 testes e nove doctests (um ignorado), CLI 89 testes (dois legados ignorados) e integração
  daemon/CLI 47/47; clippy dos três crates com `--all-targets -D warnings` aprovado. DSA foi testado
  especificamente no artifact fragmentado, não em cada consumidor; dados já aceitos não são alterados,
  mas consultas protegidas podem recusar conteúdo legado. Denylist não classifica segredos em geral;
  gate completo, `make verify` integral e macOS permanecem pendentes, sem tools ou publicação.

- **Em andamento — referência manual de maintainability:** ampliar catálogo e matcher explícito
  conforme seção 85 do plano, sem carregar contexto nem executar comandos. Implementados listagem,
  `skills show maintainability` e sugestão por tópicos exatos, inclusive combinação com testing sem
  duplicatas. Sandbox offline Rust 1.99.1: CLI 89 testes aprovados (dois legados ignorados), referências
  3/3 e clippy CLI `--all-targets -D warnings` aprovado. Sem teste vermelho prévio; `make verify`
  integral e macOS não executados nesta fatia. Não substitui gates de conteúdo e approvals, nem conclui
  o Delivery 7; tools e inferência permanecem inertes. Próximo: gates independentes e jornadas reais.

- **Em andamento — matcher manual de skills:** associar tópicos explícitos à referência de testes
  já disponível, com limite de entrada e resultado vazio claro. Não ler arquivos do projeto,
  inferir intenções, carregar contexto, executar checks ou conceder autorização. `skills match` aceita
  até 32 tópicos de até 64 bytes; nomes exatos de testes e verificações do plano sugerem `testing`,
  sem duplicatas. Outros tópicos produzem resultado vazio sem ecoar entrada. Teste do binário em
  ambiente vazio cobre tópicos reconhecidos, duplicados, não reconhecidos e limites. Sandbox offline
  Rust 1.99.1: CLI 89 aprovados (dois legados ignorados), integração CLI 47/47, referências/matcher
  2/2, PTY 16/16 e clippy CLI `--all-targets -D warnings` aprovado. Sem teste vermelho prévio;
  matcher automático, outras skills, gate integral/macOS e Delivery 7 completo permanecem pendentes.
  Tools reais inertes, sem publicação.

- **Em andamento — referência local de testes (Delivery 7):** tornar consultável pela CLI a orientação
  de testes já descrita no plano, sem daemon, leitura de skills externas, execução de comandos ou
  carregamento em contexto. Não confundir referência manual com matcher, skill obrigatória integrada
  ou conclusão do Delivery 7. `skills list` e `skills show testing` fornecem referência estática;
  nomes desconhecidos falham sem ecoar entrada. Teste do binário com ambiente vazio comprova consulta
  sem daemon. Sandbox offline Rust 1.99.1: CLI 89 aprovados (dois legados ignorados), integração
  CLI 47/47, referência 1/1, PTY 16/16 e clippy CLI `--all-targets -D warnings` aprovado. Primeira
  execução PTY teve falha de captura da restauração do terminal; repetição passou. Sem teste vermelho
  prévio. Matcher, skills de usuário/projeto, integração de contexto, execução de checks e Delivery 7
  completo permanecem pendentes; gate integral/macOS e plano geral pendentes. Sem tools ou publicação.

- **Em andamento — filtro local da linha do tempo TUI:** escolher tipo conhecido sem transmitir
  payload ou modificar o cursor global; páginas sem correspondência devem continuar navegáveis.
  `f`/`F` percorrem os tipos conhecidos e `a` remove o filtro; a escolha permanece ao avançar,
  voltar ou reiniciar. A filtragem ocorre somente após validação da página, preservando cursor e
  `has_more` globais. Teste TUI com daemon/SQLite reais cobre seleção, página sem correspondências,
  retorno e limpeza. Sandbox offline Rust 1.99.1: CLI 89 aprovados (dois legados ignorados),
  integração CLI 47/47, PTY 16/16 e clippy CLI `--all-targets -D warnings` aprovado. Sem teste
  vermelho prévio ou PTY específico do filtro. Metadados podem ser sensíveis; gate integral/macOS e
  plano geral pendentes. Tools reais inertes, sem publicação.

- **Em andamento — contador de rolagem da linha do tempo:** sincronizar limite interno com a altura
  renderizada para que subir responda imediatamente após excesso ou redimensionamento. O limite da
  última renderização agora limita o contador ao navegar; teste falhou antes da correção e passou
  após 100 teclas, uma subida imediata e redimensionamento. Sandbox offline Rust 1.99.1: CLI 89
  aprovados (dois ignorados), integração CLI 47/47, PTY 16/16 e clippy CLI `--all-targets -D warnings`
  aprovado. Não há PTY específico da linha do tempo; gate integral/macOS e plano geral pendentes.

- **Em andamento — filtrar tipos na linha do tempo CLI:** permitir inspeção local por tipo de evento
  sem alterar o cursor global nem transmitir payload adicional. `--event-type` valida nomes conhecidos
  e filtra apenas a página já validada; o cursor e `has_more` continuam referentes a todos os eventos,
  inclusive se a página filtrada ficar vazia. Teste binário/daemon/SQLite reais cobre resultado vazio
  com continuação, resultado textual correspondente e tipo desconhecido. Sandbox offline Rust 1.99.1:
  CLI 89 aprovados (dois legados ignorados), integração CLI 47/47, PTY 16/16 e clippy CLI
  `--all-targets -D warnings` aprovado. Sem teste vermelho prévio. Metadados podem ser sensíveis;
  gate integral/macOS e plano geral pendentes; tools reais inertes, sem publicação.

- **Em andamento — rolagem da linha do tempo TUI:** impedir que navegação além do fim esconda todos
  os eventos; preservar paginação, dados e gates. Teste de renderização com terminal estreito e 100
  teclas para baixo falhou antes da correção e passou após limitar o deslocamento renderizado pela
  altura visual, seguindo o padrão da visão de fila. Sandbox offline Rust 1.99.1: CLI 89 aprovados
  (dois legados ignorados), integração CLI 47/47, PTY 16/16 e clippy CLI `--all-targets -D warnings`
  aprovado. Sem PTY específico da linha do tempo; o deslocamento interno ainda pode exceder o limite
  visual, exigindo várias teclas para subir após excesso de rolagem. Gate integral/macOS e plano geral
  pendentes; tools reais inertes, sem publicação.

- **Em andamento — linha do tempo textual na CLI:** disponibilizar apresentação humana opt-in da
  página de metadados sem attachment; manter JSON padrão, validação e limites existentes. Não
  transmitir conteúdo adicional. `queue-timeline SESSION --text` exibe sequência, horário, tipo e
  próximo cursor, após a mesma validação do JSON. Teste com daemon/SQLite reais cobre fila acima do
  frame, página com continuação, página terminal e ausência de conteúdo. Sandbox offline Rust 1.99.1:
  CLI 88 aprovados (dois legados ignorados), integração CLI 47/47 e clippy CLI `--all-targets -D warnings`
  aprovado. Sem teste vermelho prévio; metadados podem ser sensíveis, e a leitura no daemon ainda
  carrega payloads. Gate integral, macOS e plano geral pendentes; tools inertes, sem publicação.

- **Em andamento — navegação reversa da linha do tempo TUI:** permitir voltar uma página sem
  attachment e sem alterar dados. `p` usa os cursores realmente percorridos, sem presumir páginas
  completas; `r` limpa o histórico e volta ao início. Teste TUI com daemon/SQLite reais percorre 21
  eventos, retorna à primeira página, verifica limite inicial e reinicia após avançar. Sandbox offline
  Rust 1.99.1: CLI 88 aprovados (dois legados ignorados), integração CLI 47/47, PTY 16/16 e clippy
  CLI `--all-targets -D warnings` aprovado. Sem teste vermelho prévio ou PTY específico dessa visão;
  falha de leitura preserva a página anterior e o usuário pode tentar explicitamente. A lista de
  cursores é volátil e cresce com a navegação, não limita dados armazenados. Gate integral, macOS e
  plano geral pendentes; tools reais inertes e sem publicação.

- **Em andamento — linha do tempo sem attachment na TUI:** expor tipos e cursores da consulta
  validada a partir da lista de sessões, sem payloads ou mutações. Tecla `e` abre visão de metadados;
  `n` avança, `r` reinicia e Esc retorna. CLI e TUI compartilham validação de ordem, tipo e cursor.
  Teste de estado TUI com daemon/SQLite reais navega 21 eventos de fila acima do frame, verifica
  ausência de conteúdo na tela e saída sem attachment. Sandbox offline Rust 1.99.1: CLI 88 testes
  aprovados (dois legados ignorados), integração CLI 47/47, PTY 16/16 e clippy CLI aprovado. Duas
  execuções anteriores tiveram falhas de redraw nos testes PTY; uma alteração intermediária da lista
  causou nove falhas, corrigida antes da execução final. Sem teste vermelho funcional nem PTY específico
  da linha do tempo. Metadados podem ser sensíveis; daemon lê payloads, peer não é autenticado e
  ausência de fallback para daemon antigo é intencional. Gate integral/macOS e plano geral pendentes;
  tools reais inertes, sem publicação.

- **Em andamento — linha do tempo de metadados sem attachment:** permitir consulta IPC/CLI opt-in
  de tipos e sequências de eventos sem transmitir payloads, inclusive quando o snapshot supera o
  frame IPC. `queue-timeline SESSION [--after N]` retorna até 16 tipos, sequências e horários, sem
  IDs, texto, seleção ou attachment. Reutiliza a leitura de eventos com validação de sequência e tipo;
  o cliente valida ordem, limite, cursor e tipos conhecidos antes de emitir saída. Teste com daemon e
  SQLite reais percorre 21 eventos de fila com mensagens de 8 KiB, verifica ausência de payload e
  contagem zero de attachments; peer sintético cobre respostas inconsistentes. Sandbox offline
  Rust 1.99.1: daemon 94 testes e 9 doctests (um ignorado), protocolo 19, CLI 87 (dois ignorados),
  integração CLI 47/47; clippy dos três crates `--all-targets -D warnings` passou. Primeira compilação
  falhou por braço IPC ausente, corrigido; sem teste vermelho funcional. É visão de tipos, não histórico
  completo por mensagem; tipos e horários podem ser sensíveis, eventos não são autenticados, leitura
  carrega payloads no daemon e não prova replay integral. Daemon antigo não reconhece a operação;
  sem fallback. Gate integral/macOS e plano geral pendentes; tools reais inertes e sem publicação.

- **Em andamento — inspeção textual de identidades:** adicionar saída humana opt-in para página
  de IDs, com controles de terminal escapados e sem alterar JSON padrão ou transportar conteúdo
  adicional. `queue-identities --text` funciona nos modos legado e `--ipc-page`; exibe sequência,
  índice, IDs escapados e próximo cursor quando houver. Teste com daemon/SQLite reais cobre ambos os
  caminhos; teste unitário cobre escapes de controles e bidi e fila vazia. Sandbox offline Rust
  1.99.1: CLI 87 testes aprovados (dois legados ignorados), integração CLI 45/45; clippy CLI
  `--all-targets -D warnings` passou. Sem teste vermelho prévio. IDs ainda podem ser sensíveis,
  escapá-los não os redige; gate de conteúdo, gate integral e macOS permanecem pendentes; tools inertes.

- **Em andamento — destino intermediário por metadados em PTY:** exercitar seleção, confirmação e
  persistência com item legado acima do orçamento; sem ativar tools ou alterar o limite persistido.
  Teste de terminal real seleciona destino intermediário entre três itens e verifica no SQLite
  isolado ordem, texto completo e seleção. Sandbox offline Rust 1.99.1: PTY 16/16 e clippy do teste
  PTY passaram. Uma execução anterior teve falha no teste intermitente de rolagem de rascunho; o novo
  cenário passou nela e na repetição. Não adiciona funcionalidade nova; perda de resposta nessa
  jornada, gate integral, macOS e plano geral permanecem pendentes. Tools reais inertes.

- **Em andamento — jornada PTY de item por metadados:** verificar em terminal real a navegação e
  movimentação confirmada de item legado acima de 1 MiB, preservando texto e ordem. Teste em PTY
  real abre visão de metadados, confirma movimento ao fim e consulta o SQLite isolado do daemon para
  verificar ordem, texto completo e seleção. Duas primeiras execuções falharam por expectativas da
  fixture e leitura do banco original em vez da cópia do daemon; corrigidas. Sandbox offline Rust
  1.99.1: PTY 15/15 e clippy do teste PTY passaram. Não adiciona funcionalidade nova nem verifica
  perda de resposta nessa jornada. Gate integral/macOS e plano geral continuam pendentes; sem tools
  reais ou mudança de limites persistentes.

- **Em andamento — redação de diagnósticos de perfis:** impedir exposição acidental de campos
  arbitrários de `Profile` via `Debug`, sem mudar persistência ou serialização. `Debug` redige todos
  os campos; teste verifica ausência dos valores sintéticos e round-trip JSON. Sandbox offline Rust
  1.99.1: daemon 94 testes e 9 doctests (um ignorado), protocolo 19 testes, CLI 86 (dois ignorados),
  integração CLI 45/45; clippy dos três crates `--all-targets -D warnings` passou. Sem teste vermelho
  prévio. JSON continua contendo os campos e não deve ser considerado seguro para logs; outros
  caminhos de exposição e gate de conteúdo continuam pendentes. Gate integral/macOS não reexecutados;
  tools reais inertes, sem publicação.

- **Em andamento — redação de diagnósticos da seleção:** impedir exposição dos campos arbitrários
  de `Selection` via `Debug`, preservando serialização e sem declarar o gate de conteúdo completo.
  `Debug` agora redige todos os campos; teste verifica ausência dos valores sintéticos e round-trip
  JSON sem alterações. Sandbox offline Rust 1.99.1: daemon 94 testes e 9 doctests (um ignorado),
  protocolo 18 testes, CLI 86 (dois ignorados) e integração CLI 45/45; clippy dos três crates com
  `--all-targets -D warnings` passou. Sem teste vermelho prévio. A serialização continua contendo a
  seleção e não é segura para logging por isso; outros caminhos de exposição e classificação geral
  continuam pendentes. Gate integral/macOS não reexecutados; ferramentas reais inertes.

- **Em andamento — diagnóstico de `image_launcher`:** investigar `UnsafeSource` no namespace sem
  privilégios e diferenciar limitações do ambiente de defeitos no produto, sem alterar permissões.
  Na execução anterior, seis testes falharam, incluindo `UnsafeSource`. Sonda read-only no mesmo tipo
  de namespace mostrou `/`, `/usr`, `/usr/bin` e o executável de shell com UID 65534; a função
  `trusted` em `crates/carapana-sandbox/src/runtime_manifest.rs` exige UID 0 para cada ancestral e
  arquivo, portanto rejeita já `/`. Isso explica as falhas diretas de abertura de runtime, mas não
  prova isoladamente a causa de todas as seis falhas nem substitui executar o gate num ambiente
  compatível. Nenhuma permissão ou política foi alterada. Gate integral e validação macOS pendentes.

- **Em andamento — orientação para erros da página IPC:** CLI informa reinício após conflito,
  preservação de dados para ID excessivo e ausência de fallback automático em resposta incompatível
  ou erro IPC. Peer sintético verifica mensagens e ausência de stdout. Sandbox offline Rust 1.99.1:
  CLI 86 aprovados (dois legados ignorados), integração daemon/CLI 45/45, clippy da CLI com
  `--all-targets -D warnings` aprovado. Sem teste vermelho prévio; gate integral não reexecutado.

- **Em andamento — verificação do cliente de página IPC:** corrigir os três avisos Clippy de TUI e
  acrescentar testes de conflito e compatibilidade, mantendo o caminho legado padrão. Os três avisos
  `collapsible_if` foram corrigidos sem mudar as condições; peer sintético cobre conflito,
  `IdentityTooLarge` e resposta de formato antigo, sem saída parcial. Sandbox offline Rust 1.99.1:
  daemon 94 testes e 9 doctests (um ignorado), protocolo 17, CLI 86 (dois ignorados), integração CLI
  45/45 e PTY 14/14; clippy `-p carapana-daemon -p carapana-protocol -p carapanan-cli --all-targets
-- -D warnings` passou. Compatibilidade com binário legado independente não foi testada; suítes
  legadas continuam ignoradas. O gate integral anterior falhou em seis testes `image_launcher` no
  namespace; não foi reexecutado nesta fatia. macOS e plano geral pendentes, sem tools ou publicação.

- **Em andamento — cliente defensivo da página IPC:** integrar via opção explícita na CLI, mantendo
  por padrão o caminho anterior para daemons que não suportam a operação; recusar páginas inválidas
  e não tentar fallback automático após erro ambíguo. Implementado `queue-identities --ipc-page` e
  cliente que valida versão, índice, limite, overflow, IDs vazios ou duplicados e progresso de página;
  o caminho anterior permanece padrão. Sandbox offline Rust 1.99.1: daemon 94 testes e 9 doctests
  aprovados (um ignorado), protocolo 17, CLI 86 (dois ignorados) e integração daemon/CLI 44/44.
  Testes cobrem frame excessivo, peer incompatível, paginação real e recusa sem saída parcial. Primeira
  compilação falhou por importação ausente no teste, corrigida. Suíte ampla falhou em seis testes
  `image_launcher` no namespace sem privilégios (`UnsafeSource` e asserções relacionadas); clippy
  abrangente falhou em três avisos `collapsible_if` existentes em `tui.rs`. Gate integral e macOS
  pendentes. Sem publicação ou tools reais; próximo: corrigir avisos, testar explicitamente conflitos,
  limites e compatibilidade legada, e executar gate aplicável.

- **Em andamento — página IPC de identidades:** operação opt-in sobre uma sessão verificada;
  limitar bytes JSON da página, encurtar página sem pular IDs e sinalizar ID individual excessivo.
  Implementado `QueueIdentitiesPage`: até 64 IDs e orçamento de 60 KiB para strings JSON, deixando
  margem para envelope no frame de 64 KiB. Quando o próximo ID não cabe, página termina antes dele
  com `has_more`; se o primeiro excede o orçamento, retorna `IdentityTooLarge`, sem truncar ou apagar.
  Teste daemon/IPC/SQLite reais cobre IDs legados de 32/70 KiB, expansão de escapes JSON, tamanho
  serializado, ausência de texto/seleção, cursores inválidos e conflito após enqueue concorrente.
  Sandbox offline Rust 1.99.1: daemon 93 e nove adicionais aprovados (um diagnóstico ignorado),
  protocolo 17, storage 201 e dois doctests (quatro benchmarks ignorados); clippy dos três crates
  `--all-targets -D warnings` passou. Sem teste vermelho prévio. A página ainda não está integrada à
  CLI; o orçamento de 60 KiB é por resposta, não limite persistente, e IDs individuais maiores podem
  ser consultados por outros meios se couberem neles. Storage ainda carrega snapshot/replay completos;
  IDs podem ser sensíveis e peer mesmo UID não é autenticado. Gate integral/macOS e plano geral
  pendentes; sem publicação ou tools reais. Próximo: cliente defensivo e integração CLI com fallback
  compatível e testes de peers inconsistentes.

- **Em andamento — página de identidades em uma versão:** adicionar leitura limitada de IDs no
  storage com uma única sessão verificada e sequência esperada, preservando fila e conteúdo.
  `SessionRegistry::queue_identities_at` implementado para até 64 IDs por chamada; índice terminal,
  limites, ausência de sequência para continuação e conflito são validados. Teste SQLite com duas
  conexões percorre nove itens em ordem, verifica texto e seleção intactos e recusa continuação após
  enqueue concorrente. Sandbox offline Rust 1.99.1: storage 201 testes e dois doctests aprovados;
  quatro benchmarks ignorados. Sem teste vermelho prévio. Limite é de itens retornados, não de bytes
  serializados nem da fila; o snapshot e replay completos ainda são carregados. IPC/CLI continuam
  usando o caminho anterior; custo não medido, gate integral e macOS pendentes. Próximo: definir e
  testar enquadramento IPC limitado por bytes antes de integrar a página à CLI; tools reais inertes.

- **Em andamento — destino arbitrário a partir de metadados:** permitir escolher destino paginado
  para item cujo conteúdo não está disponível, com sequência e confirmação explícitas; invalidar
  seleção em conflito, sem habilitar edição/remoção. `t` abre seleção de destino por identidade;
  teste com daemon/SQLite reais move item com conteúdo recusado para posição intermediária, preserva
  texto e ordem dos demais, e confirma que mudança concorrente durante seleção marca a página
  desatualizada sem mover. Sandbox offline Rust 1.99.1: CLI 86 aprovados, dois legados ignorados;
  PTY 14/14. Sem teste vermelho prévio, nem PTY específico ou resposta perdida nesta jornada. IDs
  podem ser sensíveis; peer de mesmo UID não é autenticado. Gate integral/macOS e plano geral
  pendentes; sem publicação ou tools reais.

- **Em andamento — mover ao fim item exibido por metadados:** exigir confirmação explícita e
  sequência da página, invalidar após qualquer resultado e preservar conteúdo oculto. Não habilitar
  edição ou remoção por essa visão. `o` solicita mover ao fim, com aviso para conferir o ID; o teste
  daemon/SQLite reais cobre item legado >1 MiB e item com conteúdo recusado, cancelamento, conflito,
  confirmação e preservação dos campos. Sandbox offline Rust 1.99.1: CLI 86 aprovados e dois legados
  ignorados; PTY 14/14. Uma execução anterior teve falha PTY de desenho incremental em fluxo de
  rascunho não relacionado; repetição e execução final passaram. Sem teste vermelho prévio nem PTY
  específico de movimento por metadados ou resposta perdida. ID exibido não revela conteúdo e pode ser
  sensível; peer mesmo UID não autenticado, gate integral/macOS e plano geral pendentes; tools inertes.

- **Em andamento — navegação por item com conteúdo recusado:** preservar o filtro existente e
  disponibilizar somente identidade versionada para navegar até a próxima página; não exibir nem
  alterar conteúdo bloqueado. A TUI usa `QueueHeadIdentity` ou `QueueItemIdentity` conforme a versão
  disponível, verifica índice, sequência e piso pendente e exibe apenas metadados; conflito preserva
  a página anterior marcada desatualizada. Teste daemon/SQLite reais usa marcador sintético de PEM em
  evento e snapshot, verifica ausência na tela, navegação e alteração concorrente. Sandbox offline
  Rust 1.99.1: CLI 86 aprovados e dois legados ignorados; PTY 14/14. Sem teste vermelho prévio nem
  PTY específico para esse caso. O filtro PEM é parcial, IDs ainda podem ser sensíveis e o peer de
  mesmo UID não é autenticado; gate integral/macOS e plano geral pendentes. Tools reais inertes.

- **Em andamento — página de identidades pela CLI:** listar lote limitado de IDs sem conteúdo, com
  uma sequência para todas as leituras e sem saída parcial em conflito. `queue-identities` aceita
  limite explícito entre 1 e 64; retorna sequência, índice, IDs e próximo índice apenas se houver
  mais. Binário/daemon/SQLite reais percorreram nove itens em páginas, incluindo fila vazia;
  peer sintético confirmou que conflito após o primeiro ID não imprime página parcial. Sandbox
  offline Rust 1.99.1: integração CLI 43/43; binário CLI 85 aprovados e dois legados ignorados.
  Sem teste vermelho prévio; servidor faz replay integral em cada requisição, número de chamadas
  por página é limitado mas custo total não foi medido. Peer mesmo UID não é autenticado, IDs podem
  ser sensíveis, gate integral/macOS e plano geral pendentes; nenhuma limitação retroativa de fila,
  publicação ou ativação de tools.

- **Em andamento — identidade inicial de fila vazia:** retornar estado terminal com sequência pela
  operação opt-in de identidade inicial, sem ler conteúdo nem modificar a fila; manter erro para
  cursor inválido nas continuações. IPC retorna `Empty` somente para `QueueHeadIdentity`; CLI emite
  índice zero, sequência e `has_more: false`, omitindo ID. Teste com daemon/SQLite reais cobre fila
  vazia e recusa da operação versionada sem item; peer sintético verifica rejeição de `Empty` em
  continuação incompatível. Sandbox offline Rust 1.99.1: daemon 92 e nove adicionais (um ignorado),
  protocolo 17, integração CLI 42/42 e CLI 85 (dois legados ignorados). Sem teste vermelho prévio;
  daemon antigo não suporta operação opt-in, peer mesmo UID não autenticado. Gate integral/macOS e
  plano geral pendentes; tools inertes e sem publicação.

- **Em andamento — identidade inicial sem conteúdo:** adicionar consulta IPC opt-in para o primeiro
  ID/versão sem enviar fragmento de texto; CLI usa essa consulta apenas para inicialização, mantendo
  continuação versionada existente. `QueueHeadIdentity` implementado; teste do binário com daemon e
  SQLite reais usa primeiro item legado >1 MiB, enquanto peer sintético confirma requisição de
  identidade sem fragmento. Sandbox offline Rust 1.99.1: daemon 92 e nove testes adicionais (um
  ignorado), protocolo 17, integração CLI 42/42 e CLI 85 (dois legados ignorados). Sem teste vermelho
  prévio. Daemon ainda carrega snapshot e replay completos; daemon antigo pode não suportar a operação
  e a CLI falha sem fallback. Fila vazia agora retorna versão pela fatia acima; identidade acima do frame continua recusada,
  autenticação de peer de mesmo UID e gate geral de conteúdo seguem pendentes. Gate integral/macOS e
  plano geral pendentes; tools inertes e sem publicação.

- **Em andamento — iniciar consulta de identidade pela CLI:** permitir índice zero sem sequência
  prévia, obtendo e verificando versão por fragmento limitado antes da identidade; continuações
  exigem sequência. `queue-identity SESSION --index 0` agora inicializa sem sequência; teste com
  binário/daemon/SQLite reais usa primeiro item legado >1 MiB e verifica ID, ausência de conteúdo,
  preservação e recusa de índice posterior sem sequência. Peer sintético cobre conflito entre as
  duas requisições na implementação anterior; inicialização foi posteriormente substituída por
  consulta única sem fragmento na fatia acima. Sandbox offline Rust 1.99.1: integração CLI 42/42;
  binário CLI 85 aprovados e dois legados ignorados. Sem teste vermelho prévio. Fila vazia
  agora retorna versão pela operação opt-in; peer de mesmo UID não é autenticado. Gate integral/macOS e plano geral pendentes;
  tools inertes, sem publicação.

- **Em andamento — navegação TUI por item individual excessivo:** manter item armazenado e exibir
  somente identidade e versão, permitindo navegar sem montar conteúdo maior que 1 MiB; erros ou
  versões incompatíveis devem falhar fechados. Implementada visão de metadados somente leitura;
  sequência, índice e continuação são verificados entre fragmento inicial e consulta de identidade.
  Teste daemon/SQLite reais navega sobre item legado >1 MiB e comprova preservação de conteúdo,
  versão concorrente torna página desatualizada e bloqueia avanço. Sandbox offline Rust 1.99.1:
  CLI 85 aprovados e dois legados ignorados; PTY 14/14. Sem teste vermelho prévio, peer sintético
  específico ou PTY de item excessivo; a consulta ainda recebe um fragmento limitado e o daemon
  carrega/reexecuta snapshot e replay completos. IDs acima do frame continuam inacessíveis, peer
  mesmo UID não autenticado; gate integral, macOS e plano geral pendentes. Tools inertes.

- **Em andamento — identidade paginada na CLI:** expor consulta IPC já existente com índice e
  sequência obrigatórios, sem texto ou seleção; validar resposta e cobrir conflito. Implementado
  `queue-identity SESSION --index N --expected-sequence S`; teste com binário/daemon/SQLite reais
  verifica identidade, ausência de texto/seleção e conflito; peer sintético cobre sequência, índice
  e ID incompatíveis. Sandbox offline Rust 1.99.1: integração CLI 40/40; binário CLI 85 aprovados,
  dois legados ignorados. Sem teste vermelho prévio; o daemon ainda carrega snapshot e replay inteiros
  e peer de mesmo UID não é autenticado. Gate integral, macOS e plano geral pendentes; sem alteração
  de dados persistidos, publicação ou ativação de tools.

- **Em andamento — cursor terminal versionado na CLI:** aceitar inspeção no índice imediatamente
  após o último item quando vinculada à sequência, sem confundir cursor inválido com fim de fila.
  `queue-item` retorna página terminal sem `item` e com índice/versão validados; continua recusando
  índice posterior ao fim, continuação sem sequência e versão alterada. Teste binário/daemon/SQLite
  reais cobre os três erros e fila de nove itens preservada. Sandbox offline Rust 1.99.1: integração
  CLI 39/39; binário CLI 85 aprovados e dois legados ignorados. Sem teste vermelho prévio; leituras
  distintas não autenticam peer de mesmo UID. Gate integral, macOS e plano geral pendentes; tools reais
  inertes e sem publicação.

- **Em andamento — inspeção de fila vazia pela CLI:** retornar sequência e página terminal sem item
  ao inspecionar índice zero vazio, validando resposta IPC e versão esperada. `queue-item` retorna
  JSON com `event_sequence`, `index` e `has_more`, omitindo `item` quando vazia. Teste com binário,
  daemon e SQLite reais verifica sequência, ausência de item, conflito e dados intactos; peer sintético
  verifica rejeição de página vazia com `has_more` inconsistente. Sandbox offline Rust 1.99.1:
  integração CLI 39/39; binário CLI 85 aprovados, dois legados ignorados. Sem teste vermelho prévio;
  as duas leituras IPC não autenticam peer nem garantem frescor contra peer hostil. Gate integral,
  macOS e plano geral pendentes; sem tools reais, publicação ou mudança no conteúdo persistido.

- **Em andamento — isolamento de reconciliação entre sessões paginadas:** uma operação incerta em
  uma sessão não deve bloquear outra sessão após leitura válida; preservar o piso da sessão original
  e rejeitar leitura antiga ao retornar. Leitura válida de item ou fila vazia agora libera a sessão
  exibida sem remover pisos de outras sessões. Teste com daemon/SQLite reais cobre três sessões,
  confirmação disponível na sessão independente e recusa de versão antiga na sessão pendente.
  Sandbox offline Rust 1.99.1: CLI 85 aprovados, dois legados ignorados; PTY 14/14. Sem teste
  vermelho prévio nem PTY específico de troca de sessões. Gate integral e macOS pendentes; peer de
  mesmo UID continua não autenticado. Próximo: validar jornadas completas e gates restantes sem
  iniciar tools ou inferência real.

- **Em andamento — remoção paginada com resposta perdida após commit:** verificar último item com
  daemon e SQLite reais, resultado incerto e reconciliação sem repetição. Proxy local descartou
  resposta após confirmação do daemon; SQLite confirmou remoção e incremento único, página anterior
  permaneceu desatualizada, nova ação ficou bloqueada e inspeção reconciliou fila vazia sem evento
  adicional. Sandbox offline Rust 1.99.1: CLI 84 aprovados e dois legados ignorados; PTY 14/14.
  Sem teste vermelho prévio ou PTY específico de perda; plano geral, gate integral e macOS pendentes.

- **Em andamento — edição paginada com resposta perdida após commit:** testar com daemon e SQLite
  reais, preservando rascunho e seleção e exigindo inspeção antes de qualquer decisão. Teste de
  estado TUI com proxy local descarta resposta após confirmação do daemon; SQLite comprova edição e
  incremento único, rascunho/seleção permanecem no recovery, e reinspeção não produz novo evento.
  Sandbox offline Rust 1.99.1: CLI 83 aprovados, dois legados ignorados; PTY 14/14. Sem teste
  vermelho prévio nem PTY específico de perda; plano geral, gate integral e macOS pendentes. Próximo:
  validar perda após remoção persistida ou avançar outra fatia independente; sem tools ou publicação.

- **Em andamento — perda após commit de movimento:** proxy IPC de teste deve encaminhar uma única
  mutação ao daemon real e descartar sua resposta, verificando SQLite e reinspeção sem retry.
  Teste implementado: proxy local encaminha pedido, confirma resposta de sucesso do daemon e a
  descarta; SQLite comprova incremento único e ordem persistida, TUI mantém página anterior e estado
  incerto, bloqueia nova ação e reinspeciona pelo daemon real sem outro evento ou mudança de ordem.
  Sandbox offline Rust 1.99.1: `cargo test -p carapanan-cli --bin carapanan --locked --offline`
  82 aprovados e dois legados ignorados; `cargo test -p carapanan-cli --test tui_process --locked
--offline` 14/14. Sem teste vermelho prévio. É teste do estado TUI, não PTY de perda; igualdade de
  sequência não autentica peer hostil. Gate integral/macOS e plano geral pendentes; tools inertes.

- **Em andamento — respostas incompatíveis e perdidas na seleção paginada:** testar peer IPC
  sintético e validar preservação da página, bloqueio de mutações e ausência de retry automático;
  distinguir perda de leitura de resultado incerto de mutação. Testes com peer Unix sintético
  verificam sequência ou índice errados, ID vazio, identidade excessiva, conflito e conexão perdida;
  página e conteúdo permanecem intactos, mas desatualizados, impedindo seleção até inspeção. Outro
  teste perde resposta depois de receber pedido de movimento: resultado fica incerto, piso é mantido
  e nova seleção é bloqueada, sem retry automático. Esse peer não executa a mutação: não prova o caso
  de commit real seguido de perda de resposta nem recuperação após inspeção. Sandbox offline Rust
  1.99.1: CLI 81 testes aprovados e dois legados ignorados, PTY 14/14. Sem teste vermelho prévio;
  gate integral e macOS pendentes. Próximo: exercitar perda após commit com daemon e SQLite reais.

- **Em andamento — destino paginado por identidade:** nova consulta IPC opt-in versionada sem texto
  nem seleção para escolher destino mesmo quando item excede orçamento de montagem; validar peer,
  tamanho do frame e conflito, sem alterar dados aceitos. Implementado `QueueItemIdentity`; a TUI
  valida sequência, índice e ID, e recusa respostas incompatíveis. Teste daemon/SQLite e TUI move
  antes de item legado sintético acima de 1 MiB, comparando texto e seleção; testes IPC cobrem
  identidade sem conteúdo, cursor inválido, conflito e fallback para ID acima do frame. Sandbox
  offline Rust 1.99.1: daemon 92 testes e nove adicionais (um diagnóstico ignorado), protocolo 17,
  CLI 79 (dois legados ignorados), PTY 14/14. Primeira compilação falhou por dependência de teste
  ausente, substituída pela fixture Python; sem teste vermelho funcional. Storage ainda carrega e
  verifica snapshot/replay completos; ID maior que frame não é navegável. Peer de mesmo UID não é
  autenticado; testes PTY não incluem item excessivo ou conflito. Gate integral/macOS e plano geral
  pendentes; sem publicação ou tools reais. Próximo: testes de peer incompatível e resposta perdida.

- **Em andamento — destino arbitrário na reordenação paginada:** escolher item de destino por
  navegação vinculada à mesma sequência, com confirmação explícita e falha fechada em conflito.
  Tecla `t` escolhe origem atual e navega por destinos com `n`/`p`; Enter revisa movimento antes do
  destino ou ao fim e `y` confirma. Teste daemon/SQLite reais com nove itens de 8 KiB verifica ordem,
  texto e seleção e conflitos durante seleção e após confirmação aberta; PTY com três itens cobre
  movimento para posição intermediária. Sandbox offline Rust 1.99.1: CLI 79 aprovados, dois legados
  ignorados; PTY 14/14. Uma primeira execução PTY falhou por asserção de redraw incremental e foi
  corrigida; sem teste vermelho prévio. Destinos individuais acima de 1 MiB JSON não são navegáveis
  pela TUI, mas permanecem armazenados. Resposta perdida e conflito em PTY, gate integral/macOS e
  plano geral pendentes; sem tools.

- **Em andamento — recuperação de rascunho após mudança de posição:** navegar por páginas de uma
  mesma versão durante inspeção, sem substituir texto/seleção; reiniciar se houver nova alteração,
  permitindo reaplicar somente ao mesmo ID após confirmação explícita. `r` reinicia no índice zero;
  `n`/`p` navegam com sequência esperada e impedem retorno à edição quando a página está desatualizada.
  Teste com daemon/SQLite reais move o item durante edição, verifica recusa de outro ID, nova alteração
  entre páginas, preservação de rascunho/seleção e envio explícito após localizar o original. PTY real
  cobre conflito, movimento e navegação até o item. Sandbox offline Rust 1.99.1: CLI 78 aprovados e
  dois legados ignorados; PTY 13/13. Duas execuções PTY falharam por asserções de redraw incremental,
  corrigidas; sem teste vermelho anterior. Busca é manual; item removido não é reenfileirado por este
  modo e rascunho permanece volátil. Resposta perdida, gate integral e macOS pendentes; tools inertes.

- **Em andamento — reordenação paginada TUI:** permitir mover item exibido ao fim mediante
  confirmação e sequência esperada; após qualquer resposta exigir nova inspeção. Tecla `o` abre
  confirmação somente se houver item posterior; teste com daemon/SQLite reais em fila de nove
  mensagens verifica cancelamento, ordem/texto/seleção após mover, bloqueio, refresh e conflito
  concorrente; PTY com dois itens verifica confirmação e ordem persistida. Sandbox offline Rust
  1.99.1: CLI 77 testes aprovados e dois legados ignorados; PTY 12/12. Sem execução vermelha prévia;
  resposta perdida e conflito em PTY não foram testados. O modo paginado só move para o fim por
  operação; escolha de destino arbitrário implementada na fatia acima. Resultado incerto não gera retry.
  Recuperação de rascunho após mudança de índice, gate integral/macOS e plano geral pendentes;
  sem tools.

- **Em andamento — edição paginada TUI:** abrir editor a partir do item versionado, conservar
  rascunho diante de conflito/resposta incerta e reconciliar página antes de nova decisão. `i` abre
  editor; envio usa sequência inspecionada, confirma sucesso somente com incremento exato e invalida
  página. Teste com daemon/SQLite reais em fila de nove itens verifica conflito por enqueue, rascunho
  e seleção intactos, inspeção e envio explícito posterior; PTY com um item verifica edição e commit.
  Sandbox offline Rust 1.99.1: CLI 76 aprovados, dois legados ignorados; PTY 11/11. Uma execução
  inicial PTY falhou em teste de fila vazia por redraw incremental, asserção corrigida; sem teste
  vermelho prévio. Resposta perdida paginada não foi testada; navegação para item em outro índice e
  conflito em PTY verificados na fatia acima. Requeue de
  rascunho está desabilitado nesse modo. Reordenação, gate integral/macOS e proteção de conteúdo e
  autenticação continuam pendentes; tools inertes.

- **Em andamento — reconciliação da fila vazia:** obter versão por página opt-in, validar ausência
  de item e versão mínima antes de liberar bloqueio após remoção. Implementado estado vazio na TUI;
  teste com daemon/SQLite reais remove último item e confirma versão e desbloqueio; peer IPC sintético
  com sequência antiga mantém bloqueio; PTY real confirma remoção e visão vazia. A primeira execução
  PTY falhou por asserção sobre texto incremental reaproveitado pelo terminal; ajustada. Sandbox
  offline Rust 1.99.1: CLI 75 testes aprovados e dois legados ignorados; PTY 10/10. Sem teste vermelho
  prévio. Igualdade de sequência não autentica frescor do peer; leitura fragmentada e página vazia
  são requisições distintas, falhando fechadas se retornarem estados incompatíveis. Edição paginada,
  recovery de rascunhos, reordenação, gate integral e macOS continuam pendentes; tools inertes.

- **Em andamento — mutações na fila paginada TUI:** primeira fatia: remover o item exibido mediante
  confirmação e sequência esperada, invalidando a página após resultado e exigindo reconciliação.
  Teste com daemon/SQLite reais e nove mensagens de 8 KiB verifica cancelamento, remoção confirmada,
  bloqueio até reinício e conflito após enqueue concorrente; PTY com uma mensagem cobre abertura e
  cancelamento da confirmação. Sandbox offline Rust 1.99.1: binário CLI 73 aprovados, dois legados
  ignorados; PTY 9/9. Sem teste vermelho prévio, nem PTY de commit ou conflito. A página marcada
  desatualizada não autoriza nova mutação, e versão mínima confirmada é verificada ao reiniciar.
  Fila vazia reconciliada na fatia acima; edição/reordenação de fila
  grande e preservação de rascunhos nessa jornada continuam pendentes. Gate integral/macOS pendentes;
  sem tools. Próxima ação: tratar fila vazia e integrar edição paginada com recovery de rascunho.

- **Em andamento — inspeção paginada na TUI:** visão read-only a partir da lista, sem substituir
  rascunhos abertos; manter página antiga visivelmente desatualizada em conflito e exigir reinício.
  Tecla `p` na lista abre item por item; `n`/`p` navegam, `r` reinicia, `Esc` retorna. Teste com
  daemon/SQLite reais lê fila de nove mensagens, verifica conflito e reinício e mantém rascunho
  de edição ativo ao receber tecla `p`; teste PTY real cobre entrada/saída da visão com uma mensagem.
  Sandbox offline Rust 1.99.1: binário CLI 72 testes, dois legados ignorados; PTY 9/9. Duas primeiras
  execuções PTY falharam por asserção em saída incremental do terminal, ajustada para sinais renderizados.
  Sem teste PTY de conflito/fila grande ou rascunho aberto durante conflito; não houve teste vermelho
  prévio. A visão é read-only, limite por item 1 MiB JSON; itens maiores continuam no storage e podem
  ser inspecionados pela CLI com orçamento explícito. Edição/mutação de fila grande, gate integral e
  macOS permanecem pendentes; tools inertes.

- **Em andamento — cliente de fragmentos:** montar item apenas após validar sequência, índice,
  deslocamento, comprimento total e limite explícito; rejeitar conteúdo PEM reconstituído e
  novamente após decodificar/canonicalizar. `read_queue_item` implementado com orçamento por chamada;
  CLI `queue-item` expõe item com índice/versão e `--max-bytes` obrigatório. Teste de montagem
  exercita oito respostas inconsistentes; teste daemon/SQLite real monta item acima do frame e
  verifica orçamento; teste com binário CLI e daemon reais lê fila com nove itens e detecta
  conflito após enqueue. Sem teste vermelho prévio. Sandbox offline Rust 1.99.1: daemon 91 testes e
  nove adicionais (um ignorado), integração CLI 37/37, binário CLI 71 e dois legados ignorados.
  Não há integração TUI, nem teste de rascunhos nesta jornada; saída CLI contém dados sensíveis.
  Orçamento limita bytes JSON montados, não todo o RSS/tempo do daemon; servidor repete replay e
  serialização. Peer não é autenticado e a checagem PEM é parcial. Próximo: integrar TUI com
  estados paginados e preservação de rascunho; gate integral/macOS pendentes; tools inertes.

- **Em andamento — fragmentos versionados de itens de fila:** adicionar IPC opt-in para bytes do
  JSON canônico do item, com sequência, índice, deslocamento e limite por fragmento; rejeitar
  conteúdo PEM antes de fragmentar. `QueueItemFragment` implementado com 4096 bytes por resposta,
  erro de cursor e conflito; teste IPC/daemon/SQLite reais reconstitui item legado com escapes que
  excedem o frame, compara todos os campos, verifica conflito após enqueue e recusa marcador PEM
  antes de fragmentar. Sem teste vermelho prévio. Sandbox offline Rust 1.99.1: daemon 90 testes e
  nove adicionais (um diagnóstico ignorado), protocol 17, storage 200 e dois doctests (quatro
  benchmarks ignorados). Reconstituição validada no teste, não há cliente de produção ainda; a
  leitura reserializa item e replay completo a cada fragmento, com custo e memória não medidos.
  A checagem PEM é parcial e não autentica peer ou classifica segredos. Cliente, CLI/TUI, limites
  de montagem defensivos, testes de rascunho, gate integral e macOS pendentes; sem tools reais.

- **Em andamento — IPC opt-in de página de fila:** operação independente de attachment, com
  sequência esperada e erros explícitos de conflito, cursor e item maior que frame. Preservar
  os contratos antigos. Implementado `QueueItemPage`: teste de daemon/IPC/SQLite reais lê nove
  mensagens de 8 KiB em ordem sem attachment e verifica conflito após enqueue por outra conexão;
  outro teste altera snapshot e evento legados sintéticos e verifica `ItemTooLarge` devido a escapes
  JSON, sem alterar texto persistido. Não houve execução vermelha prévia. Sandbox offline Rust
  1.99.1: daemon 90 testes e nove adicionais (diagnóstico ignorado); protocol 17 testes; storage
  200 testes e dois doctests (quatro benchmarks ignorados); integração CLI 36/36. Clippy daemon e
  protocol `--all-targets -D warnings` passou. CLI/TUI, validação de respostas por cliente,
  acesso por fragmentos a item individual excessivo, gate integral e macOS permanecem pendentes;
  não houve publicação nem ativação de tools. Próxima ação: integrar cliente/CLI/TUI sem misturar
  versões e preservar rascunhos; tratar itens grandes sem perda antes de declarar jornada concluída.

- **Em andamento — paginação versionada de fila:** primeira fatia no storage: leitura de uma
  mensagem por índice, vinculada à sequência da sessão e recusando continuação após alteração.
  `SessionRegistry::queue_item_at` implementado: usa leitura transacional com replay, primeira página
  sem versão apenas no índice zero, continuações condicionadas à sequência. Teste SQLite com duas
  conexões preserva ordem, texto e seleção de nove mensagens de 8 KiB e recusa continuação após novo
  enqueue; cobre fila vazia e cursores inválidos. Sandbox offline Rust 1.99.1: `cargo test -p
carapana-storage --locked --offline` 200 testes e dois doctests aprovados, quatro benchmarks
  ignorados. Sem teste vermelho prévio. Lê snapshot e replay completos internamente; não limita
  bytes de item legado. IPC, limites efetivos de frame, CLI/TUI, concorrência de demais mutações,
  gate integral e macOS pendentes. Checkout `feat/delivery-2-local-ipc`, base `9cb6fdd`, com
  alterações locais preexistentes; tools inertes. Próximo: contrato IPC opt-in com tratamento
  explícito de item individual acima do frame e teste daemon/SQLite antes de integrar CLI/TUI.

- **Em andamento — filas maiores que frame IPC:** investigar se enfileiramentos válidos podem fazer
  o snapshot de attachment exceder 64 KiB. Confirmado com daemon/SQLite reais e dados sintéticos:
  nove mensagens de 8 KiB são aceitas e persistidas, mas attachment falha. Teste de caracterização
  opt-in `diagnose_accepted_queue_larger_than_attachment_frame` passou; suíte daemon 88 testes e nove
  adicionais, um diagnóstico ignorado. Sandbox offline Rust 1.99.1, debug symbols desativados. Dados
  existentes não foram alterados; não impor limite novo nem descartar trabalho para contornar. Falta
  acesso paginado/versionado à fila e integração CLI/TUI, com proteção contra mudanças entre páginas;
  teste caracteriza falha atual, não verifica solução. Gate integral/macOS pendentes, tools inertes.

- **Em andamento — validação de enfileiramento no storage:** aplicar às novas mensagens os limites
  e campos obrigatórios já exigidos para edição e pelo daemon; não alterar replay de dados legados.
  Regressão SQLite falhou antes e passou depois para texto vazio/excessivo e quatro campos de seleção
  vazios/excessivos, verificando sessão/eventos intactos e limite exato aceito; teste adicional mantém
  replay de evento legado com texto vazio. Sandbox offline Rust 1.99.1, debug symbols desativados:
  storage 198 testes e dois doctests (quatro benchmarks ignorados), daemon 88 e nove adicionais,
  integração CLI 36/36, PTY 8/8. Nova validação muda contrato para chamadores diretos do storage;
  não classifica segredos e não valida todos os possíveis dados legados. Gate integral/macOS pendentes;
  sem tools ou provider real.

- **Em andamento — diagnóstico do custo de listagem:** isolar componentes do replay em benchmark
  sintético antes de propor otimização; manter verificação integral e dados locais. Diagnóstico de
  501 eventos separou fetch/decode/aplicação; busca linear de IDs identificada como custo redundante
  frente ao conjunto histórico. `apply_event` agora valida unicidade histórica centralmente e evita
  busca na fila apenas durante replay; aplicação direta mantém sua verificação. Teste SQLite rejeita
  reuso enquanto enfileirado e após remoção, início ou conclusão em ambos replays. Sandbox offline Rust
  1.99.1: storage 196 testes e dois doctests, quatro medições ignoradas na suíte; daemon 88 e nove
  adicionais, integração CLI 36/36, PTY 8/8; clippy storage -D warnings passou. Comparação release
  sintética mediana 2838→2685 µs (5,4%) para 10 sessões/100 mensagens; host compartilhado, recursos
  e cauda não medidos. Método/limites em [relatório](../benchmarks/session-list-replay-2026-11-06.md).
  Não é prova de capacidade ou de autenticação; gate integral/macOS pendentes, sem tools reais.

- **Em andamento — custo e IPC da listagem com replay:** medir listagens sintéticas limitadas em
  release, com warmup e repetições; testar daemon/SQLite reais com snapshot corrompido. IPC real
  retorna StorageUnavailable para listagem e atenção, mas permite attachment individual da sessão
  íntegra; suíte daemon 88 testes e nove adicionais, storage 195 e dois doctests passaram (três
  benchmarks ignorados na suíte). Comparação pareada em release de 10 sessões/100 mensagens: caminho
  anterior reconstruído por snapshot 946–1931 µs; replay 2815–5144 µs, aproximadamente 3x por rodada.
  Resultados e limites em [relatório](../benchmarks/session-list-replay-2026-11-06.md). Não é teste de
  carga ou CI, nem comparação com binário histórico; host compartilhado, sem medição de recursos.
  Gate integral/macOS pendentes; nenhum teste em produção ou tool real.

- **Em andamento — listagem de sessões consistente:** validar cada snapshot contra replay na mesma
  transação da listagem, evitando estados de atenção incorretos. Regressão SQLite falhou antes e
  passou depois; listagem geral e de ativas falham integralmente diante de snapshot adulterado,
  sem remover sessão válida. Sandbox offline Rust 1.99.1, debug symbols desativados: storage 195
  testes e dois doctests (benchmark ignorado), daemon 87 e nove adicionais, integração CLI 36/36 e
  PTY 8/8. Replay de todos os históricos ocorre sob transação de leitura em cada listagem, inclusive
  atenção: custo e impacto sob carga não medidos, com possível degradação de latência. Teste IPC e
  medição sintética limitada registrados acima; histórico não é autenticado, tools permanecem inertes.

- **Em andamento — inspeção de sessão consistente:** verificar snapshot contra replay em leitura
  transacional antes de expor detalhes; regressão SQLite falhou antes e passou depois para trabalho
  ativo e fila adulterados. Um teste existente esperava ler snapshot adulterado e foi ajustado para
  exigir erro e conferir estado SQLite; primeira suíte falhou nessa expectativa, corrigida. Sandbox
  offline Rust 1.99.1, debug symbols desativados: storage 194 testes e dois doctests (benchmark
  ignorado), daemon 87 e nove adicionais, integração CLI 36/36 e PTY 8/8. Listagem tratada acima;
  não há teste IPC dedicado à corrupção nessa inspeção. Replay em cada leitura individual
  adiciona custo não medido; não autentica histórico nem executa tools. Gate integral/macOS pendentes.

- **Em andamento — esgotamento de sequência SQLite:** rejeitar com erro tipado o avanço além de
  i64::MAX, sem panic nem evento parcial nas duas rotas de gravação. Regressão sintética com sessão
  em memória e transação SQLite falhou antes por overflow e passou depois, verificando sessão e eventos
  inalterados; não cria histórico real com i64::MAX eventos. Sandbox offline Rust 1.99.1, debug symbols
  desativados: storage 193 testes e dois doctests (benchmark ignorado), daemon 87 e nove adicionais,
  integração CLI 36/36. Contadores de leitura de histórico permanecem fora desta fatia; gate integral
  e macOS pendentes. Tools inertes.

- **Em andamento — revisão de workspace com snapshot consistente:** recusar snapshot divergente do
  replay em revisão e validação de arquivos, em transação de leitura; testes SQLite e filesystem
  sintéticos falharam antes na revisão e passaram depois para ambas, preservando arquivo. A transação
  encerra antes da inspeção filesystem: não garante snapshot SQLite atual no fim nem atomicidade com
  arquivos. Sandbox offline Rust 1.99.1, debug symbols desativados: storage 192 testes e dois doctests
  (benchmark ignorado), daemon 87 e nove adicionais, integração CLI 36/36 e PTY 8/8. Replay adicional
  não medido; não autentica revisão nem autoriza retomada ou tools. Gate integral/macOS pendentes.

- **Em andamento — replay antes de observação de workspace:** rejeitar divergência do snapshot
  antes de observar arquivo ou registrar evento, para métodos com e sem hash. Regressão SQLite e
  filesystem sintéticos falhou antes e passou depois, cobrindo arquivo presente/ausente, preservação
  de snapshot, evento e arquivo. Sandbox offline Rust 1.99.1, debug symbols desativados: storage 191
  testes e dois doctests (benchmark ignorado), daemon 87 e nove adicionais, integração CLI 36/36.
  Revisão dos pontos de escrita em `session_store.rs`: criação não tem histórico anterior; rebuild
  grava replay; demais mutações existentes agora comparam snapshot/replay. Isso não audita outros
  módulos nem autentica dados; custo adicional não medido, gate integral/macOS pendentes; sem tools.

- **Em andamento — replay antes de recovery automático:** impedir que recuperação após interrupção
  grave snapshot divergente do histórico, preservando trabalho ativo e fila. Regressão SQLite
  falhou antes e passou depois para alterações no trabalho ativo ou na fila; verifica que snapshot,
  eventos e estado ativo da sessão afetada não mudam. Sandbox offline Rust 1.99.1, debug symbols
  desativados: storage 190 testes e dois doctests (benchmark ignorado), daemon 87 e nove adicionais,
  integração CLI 36/36. Cada sessão é processada em transação própria: erro posterior não reverte
  recuperações anteriores. Replay adicional não medido; não autentica histórico, não comprova término
  de consumidores nem habilita tools. Gate integral/macOS pendentes.

- **Em andamento — replay antes de transições de recovery:** validar snapshot completo antes de
  reconhecer caminho ou retomar, sem sobrescrever trabalho divergente. Regressão SQLite falhou antes
  na retomada e passou depois para ambas as operações com fila alterada, verificando snapshot e eventos
  inalterados. Sandbox offline Rust 1.99.1, debug symbols desativados: storage 189 testes e dois
  doctests (benchmark ignorado), daemon 87 e nove adicionais, integração CLI 36/36, PTY 8/8. Custo
  adicional do replay não medido; não autentica histórico, approvals ou humano e não ativa tools.
  Gate integral/macOS pendentes.

- **Em andamento — replay antes de hibernação/wake:** verificar divergência integral entre snapshot
  e histórico antes da transição, preservando fila. Regressão SQLite falhou antes na hibernação e
  passou depois para ambas as operações com texto, seleção e fila omitida; verificou snapshot e
  eventos inalterados. Sandbox offline Rust 1.99.1, debug symbols desativados: storage 188 testes e
  dois doctests (benchmark ignorado), daemon 87 e nove adicionais, integração CLI 36/36, PTY 8/8.
  O custo do replay adicional não foi medido; não autentica histórico. Gate integral/macOS pendentes;
  tools inertes.

- **Em andamento — replay antes de pausar/concluir:** rejeitar snapshot divergente do histórico antes
  de transições de trabalho ativo, preservando fila e dados ativos. Regressão SQLite falhou antes na
  pausa e passou depois para pausa, conclusão bem-sucedida e validação incompleta com trabalho ativo
  ou fila alterados; confirmou ausência de nova gravação. Sandbox offline Rust 1.99.1, debug symbols
  desativados: storage 187 testes e dois doctests (benchmark ignorado), daemon 87 e nove adicionais,
  integração CLI 36/36. Replay integral nessas transições adiciona custo ainda não medido e não
  autentica o histórico; gate integral/macOS pendentes, sem tools.

- **Em andamento — replay integral antes de enfileirar:** rejeitar divergência entre snapshot e
  histórico da sessão, inclusive mensagem ativa, antes de gravar novo trabalho. Regressão SQLite
  falhou antes e passou depois para texto, seleção e omissão da mensagem ativa, verificando snapshot
  e contagem de eventos inalterados. Sandbox offline Rust 1.99.1, debug symbols desativados: storage
  186 testes e dois doctests (benchmark ignorado), daemon 87 e nove adicionais, integração CLI 36/36.
  Replay e escrita compartilham transação IMMEDIATE; igualdade não autentica dados e replay integral
  já é custo existente, ainda sem medição específica desta comparação. Gate integral/macOS pendentes;
  nenhuma execução ou tool foi iniciada.

- **Em andamento — confirmação de fila na CLI:** validar avanço exato de sequência em edição,
  remoção e reordenação; resposta incompatível deve preservar rascunho e indicar incerteza, sem
  retry. Regressão IPC sintética falhou antes na edição e passou depois nos três comandos para
  sequência igual, dois passos adiante e i64::MAX; confirma ausência de sucesso/retry e rascunho
  intacto. Sandbox offline Rust 1.99.1, debug symbols desativados: integração CLI 36/36, binário
  CLI 71 aprovados e dois legados ignorados. Teste não autentica peer nem simula commit para esse
  caso; gate integral/macOS pendentes, sem tools.

- **Em andamento — sequência inválida em confirmação de fila TUI:** sucesso de edição, remoção ou
  reordenação deve avançar exatamente uma sequência esperada; respostas divergentes são incertas,
  retêm bloqueio e rascunho quando aplicável. Regressão IPC sintética falhou antes na edição e passou
  depois nos três tipos para sequência igual ou dois passos adiante, sem refresh/reenvio. Sandbox
  offline Rust 1.99.1, debug symbols desativados: CLI 71 aprovados e dois legados ignorados; PTY geral
  8/8. Não autentica o peer nem cobre esse caso em PTY; gate integral/macOS pendentes; sem tools.

- **Em andamento — sequência confirmada de mutação de fila:** usar sequência do evento confirmado
  como limite mínimo de refresh para edição, remoção e reordenação. Regressão IPC sintética falhou
  antes na edição e passou depois nos três casos, mantendo bloqueio diante de snapshot pré-commit.
  Sandbox offline Rust 1.99.1, debug symbols desativados: CLI 70 aprovados, dois legados ignorados;
  PTY geral 8/8. A sequência recebida não é autenticada; validação contra a esperada consta acima;
  não protege reinício ou mutações sem sequência na resposta. Gate integral/macOS pendentes; sem tools.

- **Em andamento — reconciliação de fila entre sessões:** manter pendências e sequência mínima por
  sessão após mutação incerta; impedir que abrir outra sessão libere a pendência anterior. Regressão
  falhou antes e passou depois: erro de transporte, navegação com daemon/SQLite reais, snapshot antigo
  por peer sintético recusado e reabertura com snapshot correto que libera somente a sessão. Sandbox
  offline Rust 1.99.1, debug symbols desativados: CLI 69 aprovados, dois legados ignorados, PTY geral
  8/8. Não testa commit seguido de perda com navegação em PTY; mapa é volátil, igualdade não prova
  frescor e peer não é autenticado. Gate integral/macOS pendentes; sem tools.

- **Em andamento — refresh regressivo de fila na TUI:** impedir que snapshot com sequência menor
  libere bloqueio de mutação incerta da sessão aberta. Regressão IPC sintética falhou antes e passou
  depois; uma compilação inicial falhou por nome não importado, corrigido. Sandbox offline Rust
  1.99.1, debug symbols desativados: CLI 68 aprovados, dois legados ignorados; PTY geral 8/8.
  Navegação tratada na fatia acima; não autentica peer e sequência igual não prova frescor.
  Gate integral/macOS pendentes; tools inertes.

- **Em andamento — erros tipados de remoção/reordenação na TUI:** preservar bloqueio até refresh e
  sinalizar incerteza após possível commit. Ambas as regressões falharam antes e passaram depois com
  SQLite real e peer IPC sintético, verificando estado persistido, ausência de reenvio, bloqueio e
  refresh com daemon real. Sandbox offline Rust 1.99.1, debug symbols desativados: CLI 67 aprovados,
  dois legados ignorados; PTY geral 8/8. Sem PTY específico nem prova de erro real após commit; gate
  integral/macOS pendentes, tools inertes.

- **Em andamento — erro tipado na edição TUI:** tratar resposta de erro após possível commit como
  incerta, preservando rascunho e reconciliação. Regressão falhou antes e passou depois com peer IPC
  sintético que grava no SQLite e retorna StorageUnavailable; preserva texto/seleção, evita reenvio e
  exige inspeção. Sandbox offline Rust 1.99.1, debug symbols desativados: CLI 65 aprovados e dois
  legados ignorados; PTY geral 8/8. Sem PTY específico nem prova de erro real após commit. Erros
  tipados de remoção/reordenação TUI foram tratados na fatia acima.
  Gate integral/macOS pendentes; tools inertes.

- **Em andamento — erro tipado no reenvio de rascunho TUI:** tratar como resultado incerto após
  possível commit, preservando rascunho e exigindo inspeção; sem retry automático. Regressão falhou
  antes e passou depois para peer IPC sintético que grava no SQLite e responde StorageUnavailable;
  confirma preservação de texto/seleção, ausência de retry e inspeção do snapshot com daemon real.
  Sandbox offline Rust 1.99.1, debug symbols desativados: CLI 65 aprovados, dois legados ignorados,
  PTY geral 8/8. Não há PTY específico para erro tipado nem prova de erro real após commit; gate
  integral/macOS pendentes, sem tools nem approvals.

- **Em andamento — erro tipado em edição CLI:** após commit da edição e erro IPC, informar que o
  resultado pode ser incerto, preservar rascunho e não repetir automaticamente. Regressão falhou
  antes e passou depois com peer IPC sintético que grava SQLite real e retorna StorageUnavailable;
  verifica rascunho intacto, sem eco, sem reenvio, sequência e edição persistida. Sandbox offline
  Rust 1.99.1, debug symbols desativados: integração CLI 35/35, binário CLI 65 aprovados e dois
  legados ignorados. Não comprova que o daemon real emite erro após commit. Gate integral e macOS
  pendentes; sem tools nem approvals.

- **Em andamento — erros tipados em remoção/reordenação CLI:** testar commit SQLite seguido de erro
  IPC e informar incerteza sem retry. CLI preserva código e orienta inspeção; regressão com peer IPC
  sintético grava remoção/reordenação em SQLite real e retorna `StorageUnavailable`, falhou antes e
  passou depois, verificando ausência de retry e estado persistido. Sandbox offline Rust 1.99.1,
  debug symbols desativados: integração CLI 34/34; binário CLI 65 aprovados e dois legados ignorados.
  Não cobre erro tipado de edição nem prova que o daemon real produz esse erro depois do commit.
  Gate integral/macOS pendentes; não altera approvals nem inicia trabalho.

- **Em andamento — corrupção de cauda pelo IPC:** exercitar os cinco feeds através do daemon e
  SQLite reais após remoção sintética do evento final, verificando falha fechada e preservação do
  snapshot. Todos retornaram `StorageUnavailable` e o registro do snapshot permaneceu idêntico.
  Primeira execução falhou na asserção que tentava carregar o snapshot pela API normal: essa leitura
  também recusa histórico inconsistente; corrigida para comparação direta da linha SQLite. Sandbox
  offline com Rust 1.99.1 e debug symbols desativados: daemon 87 testes e 9 adicionais, storage 185
  testes e 2 doctests passaram; benchmark ignorado. Teste é somente de integração, não uma nova
  implementação nem validação do histórico anterior ao cursor. Gate integral/macOS pendentes; tools inertes.

- **Em andamento — integridade da cauda do feed persistido:** verificar que página final não omite
  eventos indicados pelo snapshot e que não retorna eventos além dele. Regressão SQLite cobre cauda
  removida, página vazia após cursor e evento além do snapshot; storage 185 testes e dois doctests
  passaram (benchmark ignorado), daemon 86 testes e nove adicionais passaram em sandbox offline,
  Rust 1.99.1, símbolos de debug desativados. Sem execução vermelha prévia. Não verifica histórico
  anterior ao cursor nem autentica o peer; gate integral/macOS pendentes; tools inertes.

- **Em andamento — saída opaca de artefato verificado:** substituir o `Vec` retornado por wrapper
  sem `Debug`/serialização, com acesso explícito aos bytes; integridade não é classificação nem
  autorização de divulgação. `VerifiedArtifactBytes` fornece `as_bytes`; alteração incompatível de
  tipo da API recém-adicionada, sem outros chamadores no checkout. Storage 184 testes e dois doctests
  (incluindo falha de compilação do `Debug`) passaram, benchmark ignorado; daemon 86 e 9 adicionais;
  Clippy storage `-D warnings` passou no sandbox offline sem capacidades, debug symbols desativados.
  Sem teste vermelho anterior. Acesso explícito pode divulgar conteúdo, buffer não é apagado de forma
  segura e API segue fora da jornada real. Gate integral/macOS pendentes; tools inertes.

- **Em andamento — leitura verificada de artefato em buffer limitado:** oferecer API explícita que
  não entregue bytes parciais ao chamador antes de a verificação existente de `copy_to` concluir;
  implementada como `ArtifactStore::read_verified`, com limite obrigatório e alocação falível. Teste
  SQLite/filesystem cobre sucesso no limite, limite menor/zero, expiração e blob adulterado; storage
  182 testes e um adicional passaram, benchmark ignorado; daemon 86 e 9 adicionais passaram. Sandbox
  offline sem capacidades, Rust 1.99.1, debug symbols desativados. Sem teste vermelho anterior nem
  teste dedicado de mutação concorrente nesta API; `copy_to` subjacente tem regressão própria. Buffer
  não é apagado com garantia, limite refere-se ao payload, não RSS/I/O, e a primeira passagem ainda
  pode ler o artefato inteiro antes de recusar limite. Retorno não é classificado nem autorizado para
  divulgação; API ainda não está integrada à jornada. Gate integral/macOS pendentes; tools inertes.
  Retomada: `read_verified` agora recusa tamanho registrado acima do limite antes de abrir o blob;
  teste com blob ausente verifica a precedência. Regressão sincronizada usa thread que altera próximo
  bloco durante a segunda passagem, em blob sintético, e verifica erro de integridade sem retorno de
  buffer. Hook thread-local existe apenas em testes. Storage 184 testes e um adicional passaram,
  benchmark ignorado; daemon 86 e 9 adicionais passaram em sandbox offline sem capacidades, Rust
  1.99.1 e debug symbols desativados; Clippy de storage com `-D warnings` passou. Sem teste vermelho
  prévio; limite é payload, não RSS nem garantia
  de apagar memória. Conteúdo não é classificado, API ainda não integrada; gate integral/macOS pendentes.

- **Em andamento — diagnóstico do armazenamento de artefatos:** ocultar detalhes arbitrários de
  erros SQLite/I/O em `Display`, `Debug` e `source`, preservando variante, avisos de commit incerto e
  diagnósticos já redigidos de migração. Regressão falhou antes e passou depois; storage 181 testes e
  um adicional, benchmark ignorado; daemon 86 e 9 adicionais; integração CLI 34/34. Sandbox offline
  sem capacidades, Rust 1.99.1, debug symbols desativados. Extração explícita das variantes ainda expõe
  o erro bruto; não classifica conteúdo. Gate integral/macOS pendentes; tools inertes.

- **Em andamento — diagnóstico SQLite de sessão:** evitar propagação de texto arbitrário de
  `rusqlite::Error` por `Display`, `Debug` ou `source` de `SessionStoreError`; manter variante
  programática. Regressão sintética falhou antes e passou depois; storage 180 testes e um adicional
  passaram, benchmark ignorado; daemon 86 e 9 adicionais passaram; integração CLI 34/34. Sandbox
  offline sem capacidades, Rust 1.99.1 e debug symbols desativados. Extração explícita da variante
  ainda permite acesso ao erro bruto; não classifica outros dados. Gate integral/macOS pendentes;
  tools inertes.

- **Em andamento — diagnósticos de sessões persistidas:** redigir IDs arbitrários no `Debug` de
  snapshot/evento e associação de pausa, mantendo serialização e replay. Regressão SQLite sintética
  falhou antes e passou depois; confirma IDs operacionais e round-trip de serialização. Suíte storage
  179 testes e um adicional passaram, um benchmark ignorado; daemon 86 testes e 9 adicionais passaram.
  Sandbox offline sem capacidades, Rust 1.99.1, debug symbols desativados. Dados permanecem acessíveis
  via campos/serialização; isso não classifica conteúdo. Gate integral/macOS pendentes; tools inertes.

- **Em andamento — identificadores no Debug de processo:** impedir eco de ID de sessão arbitrário
  em `OwnedProcessInfo`, preservando valores e atributos operacionais. Regressão sintética falhou
  antes e passou depois; daemon 86 testes e 9 adicionais, integração CLI 34/34, CLI 65 aprovados e
  dois legados ignorados no sandbox offline sem capacidades, Rust 1.99.1, debug symbols desativados.
  Acesso direto aos campos permanece possível; essa proteção não classifica dados nem autoriza
  execução. Gate integral/macOS pendentes; tools inertes.

- **Em andamento — diagnóstico de erro de processo:** redigir texto arbitrário de `io::Error` em
  `Display`, `Debug` e cadeia `source` de `ProcessError`, inclusive quando aninhado em erro de
  execução. Variante preservada para tratamento programático; regressão sintética falhou antes e
  passou depois. Suíte daemon 85 testes e 9 adicionais, integração CLI 34/34, CLI 65 aprovados e
  dois legados ignorados; sandbox offline sem capacidades, Rust 1.99.1, debug symbols desativados.
  Quem extrair explicitamente `ProcessError::Io` ainda acessa o erro bruto; não classifica conteúdo,
  não conclui gate. Gate integral/macOS pendentes; processos de usuário e tools não executados.

- **Em andamento — resumo de múltiplas contas:** ao listar contas, comparar identificadores com
  tokens conhecidos de todas as contas carregadas sem disponibilizar tokens à CLI. Testar apenas
  credenciais sintéticas; helper integrado a `chatgpt accounts` textual e JSON, sem modificar dados
  internos. Testes sintéticos cobrem tokens de acesso, refresh e ID entre contas; suíte openai 71/71,
  CLI 65 aprovados e dois legados ignorados no sandbox offline sem capacidades e debug symbols
  desativados. Sem teste vermelho prévio ou CLI end-to-end dedicado; comparações crescem com produto
  de contas por tokens e não foram medidas sob carga. Uma conta isolada em sign-in só conhece seus
  próprios tokens. Não cobre outros segredos ou valores transformados/divididos; pode ocultar
  coincidências benignas. Gate integral e macOS pendentes; tools e provider real inertes.
  Retomada: teste end-to-end Linux da CLI textual e JSON com duas contas sintéticas em armazenamento
  privado passou; nenhuma saída contém o token cruzado e os arquivos permanecem idênticos. Suíte de
  integração CLI 34/34 e openai 71/71 em sandbox offline sem capacidades, debug symbols desativados.
  Teste da CLI cobre token de acesso; refresh e ID cruzados têm cobertura na unidade do helper. Não
  mede desempenho, não cobre macOS nem classifica outros segredos; sem tools ou provider real.

- **Em andamento — tokens conhecidos no resumo explícito de conta:** evitar exibir tokens de acesso,
  refresh ou ID quando coincidirem literalmente com identificadores do resumo; manter dados internos
  intactos. Identificadores afetados ficam vazios e email é omitido; segredo vazio é ignorado. Regressão
  falhou antes e passou depois, inclusive para token curto sem placeholder. Uma compilação intermediária
  falhou por API instável `str::as_str`, corrigida. Suíte `carapana-openai` 70/70; CLI 65 aprovados e
  dois legados ignorados, sandbox offline sem capacidades e debug symbols desativados. Verificação é
  literal por campo e apenas dos tokens da própria conta; não cobre outros segredos, token transformado,
  divisão entre campos ou credenciais de outra conta. Coincidências benignas podem ocultar metadados;
  gate integral/macOS pendentes, sem credenciais reais ou tools.

- **Em andamento — snapshot anterior na reconciliação TUI:** manter sequência mínima por sessão
  após resultado incerto de hibernação/wake e recusar snapshot mais antigo ao reconciliar, inclusive
  após navegar entre sessões. Igualdade continua permitida pois o pedido pode não ter sido gravado.
  Teste IPC sintético verifica recusa com sequência inferior; suíte CLI 64 aprovados e dois legados
  ignorados; PTY geral 8/8 no sandbox offline sem capacidades e debug symbols desativados. Uma
  execução intermediária apresentou import não usado, corrigido antes da execução final. Não houve
  teste vermelho prévio nem teste específico de navegação/PTy; não autentica o peer nem prova frescor
  de snapshot de sequência igual. Gate integral/macOS pendentes; tools inertes.
  Retomada: regressão de navegação entre sessões e retorno a snapshot antigo passou com daemon/SQLite
  reais e peer sintético; bloqueio permanece. Não é teste PTY nem autenticação do peer.
- **Em andamento — erros tipados em hibernação/wake:** não presumir ausência de commit após erro
  do daemon; manter código fechado, orientar inspeção e aplicar bloqueio de reconciliação na TUI.
  Implementado CLI/TUI; testes IPC sintéticos cobrem `StorageUnavailable` em ambas operações,
  preservando código e impedindo reenvio na TUI. Sem regressão vermelha prévia nem commit simulado
  seguido de erro tipado. Sandbox offline sem capacidades: CLI 65 aprovados, dois legados ignorados;
  integração CLI 33/33, PTY geral 8/8. Gate integral/macOS pendentes; sem tools.

- **Em andamento — validação de páginas IPC de eventos:** rejeitar páginas com sequências fora de
  ordem, cursor incompatível ou `has_more` sem avanço em todos os feeds; preservar compatibilidade
  das páginas válidas e não interpretar isso como autenticação do peer. A primeira versão exigia
  continuidade e falhou no teste CLI de recovery: feeds legados filtram eventos e avançam cursor.
  Ajustada para ordem estritamente crescente dentro do intervalo e cursor progressivo, aceitando
  lacunas/páginas filtradas. Testes sintéticos cobrem os cinco feeds e cursores inválidos; daemon
  84 testes e 9 adicionais, integração CLI 33/33 e CLI 63 aprovados (dois legados ignorados), em
  sandbox offline sem capacidades e debug symbols desativados. Sem regressão vermelha prévia para
  o comportamento final; não autentica peer nem prova completude. Gate integral/macOS pendentes.

- **Em andamento — correlação de attachment IPC:** recusar snapshot de sessão diferente da pedida
  na fronteira compartilhada, incluindo consumidores fora da TUI; não autentica peer nem muda o
  protocolo. Regressão com peer sintético falhou antes e passou depois; teste TUI existente confirma
  que snapshot divergente não libera bloqueio. Sandbox offline sem capacidades, Rust 1.99.1, debug
  symbols desativados: daemon 82 testes e 9 adicionais passaram; CLI 63 passaram, dois legados
  ignorados; PTY 8/8. Gate integral e macOS pendentes; tools inertes.

- **Em andamento — reconciliação TUI de hibernação/wake:** bloquear nova mutação da mesma sessão
  após resposta incerta até obter snapshot atualizado; não considerar refresh de outra sessão como
  reconciliação. Implementado com conjunto por sessão e correlação do snapshot no attach; teste IPC
  verifica bloqueio sem segundo envio para respostas divergentes ou perdidas. Suíte CLI 61 aprovados,
  dois legados ignorados; PTY geral 7/7 em sandbox offline sem capacidades e debug symbols desativados.
  Primeira compilação falhou por inserção em ramo incorreto, corrigida; sem teste vermelho prévio.
  Liberação após refresh, snapshot divergente, PTY específico e commit seguido de perda ainda não
  têm regressão dedicada; bloqueio é volátil e não autentica peer. Gate integral e macOS pendentes.
  Retomada: regressão cobre falha de conexão, snapshot divergente com attach/detach sintético e
  refresh correto com daemon/SQLite reais. Somente a sessão correspondente é liberada; hibernação
  posterior é confirmada no SQLite, preservando bloqueio de outra sessão. Suíte CLI 62 aprovados,
  dois legados ignorados; PTY geral 7/7, sandbox offline sem capacidades e debug symbols desativados.
  PTY específico e commit seguido de resposta perdida continuam sem regressão; sem tools.
  Retomada: teste com daemon/SQLite reais e proxy IPC descarta a confirmação após commit de hibernação
  e wake. Verifica estado persistido, bloqueio sem segundo envio ou novo evento e reconciliação via
  refresh. Suíte CLI passou 63 testes, dois legados ignorados; PTY geral 7/7 no sandbox offline sem
  capacidades, Rust 1.99.1 e debug symbols desativados. PTY específico, gate integral e macOS pendentes;
  bloqueio volátil não autentica o peer; tools inertes.
  Retomada: PTY específico passou para confirmação perdida após hibernação com daemon/SQLite reais:
  bloqueio impede segundo envio, refresh mostra hibernação persistida, fila e terminal preservados.
  Suíte PTY 8/8 no sandbox offline sem capacidades, Rust 1.99.1 e debug symbols desativados. Wake
  após perda está coberto pelo teste direto anterior, não por este PTY; gate integral e macOS pendentes.

- **Em andamento — hibernação e wake na TUI:** após resposta incompatível ou perda de transporte,
  alertar que a mutação pode ter ocorrido e orientar atualização antes de repetir; preservar a
  correlação de sessão já existente. Regressão falhou antes e passou depois para peer IPC sintético;
  cobre respostas de outra sessão e perdas, sem retry automático. Suíte CLI passou 61 testes, dois
  legados ignorados; PTY geral 7/7 sem cenário específico. Sandbox offline sem capacidades, Rust
  1.99.1, debug symbols desativados. Não testa commit seguido de perda nem obriga refresh antes de nova
  tentativa. Gate integral e macOS pendentes; sem tools.

- **Em andamento — hibernação e wake na CLI:** correlacionar confirmações com a sessão solicitada e
  indicar resultado incerto após falhas de transporte ou respostas incompatíveis, sem retry. Teste
  com peer IPC sintético cobre resposta para outra sessão e resposta perdida para ambas as operações;
  suíte `daemon_process` passou 33/33 em sandbox offline sem capacidades, Rust 1.99.1, símbolos de
  debug desativados. Não foi executada regressão antes da correção; teste não simula commit SQLite
  seguido de perda. Não autentica o peer nem ativa tools; gate integral e macOS continuam pendentes.

- `97d39c7`: implementação do lote PD-55–61.
- `b70d8f9`: correção do runner de medição após `EPERM` em macOS; CI `40175166034` verde nos três jobs.
- `41201f2`: registro durável da validação; CI `40175516818` verde em Web/Linux e Rust/Ubuntu/macOS.
- Gate integral local com Rust 1.99.1: 27 Vitest, 66 E2E, oito testes Python, 130 testes de storage e
  demais suites Rust/doctests/Clippy/builds. Três campanhas reais: 9 backend cgroup, 6 captured cgroup
  e 27 image launcher por campanha. Essas são evidências da base, não novos testes desta alteração.
- Solicitação documental concluída localmente: política em `AGENTS.md`, índice de progresso,
  snapshot e ADR-011 criados; README e plano referenciam o ciclo de vida.
- `pnpm format:check` (via mise) passou, incluindo Biome e Prettier; `git diff --check` passou.
  Conferidos 37 destinos de links locais nos seis documentos; todos existem. Essa conferência
  verifica arquivos/diretórios de destino, não valida automaticamente fragmentos de títulos.
- `make verify` não foi repetido nesta solicitação exclusivamente documental. Os testes de runtime
  acima são evidências históricas da base `41201f2`, não uma nova execução. Sem commit/push deste lote.
- Tentativa de validação Mac em `a9152ab`: host de referência confirmado; build offline do probe
  falhou na resolução local de `rusqlite` antes da compilação. Nenhuma medição executada. O checkout
  também não fornece workload end-to-end representativo para macOS; os testes de cgroup/launcher
  mencionados são específicos de Linux. Não inferir defaults de recursos desses resultados.
- Em seguida, com autorização do operador para baixar crates, probe e CLI release foram construídos.
  Campanha Mac local executou o probe de admissão e workloads de daemon/IPC/fila, documentados em
  `docs/benchmarks/macos-resource-calibration-2026-10-26.md`. São evidências do controle local de
  sessões/fila, não do runtime completo nem de capacidade máxima; defaults finais seguem pendentes.
  A primitive macOS agora preserva o `com.apple.provenance` automático e mantém recusados outros
  xattrs; o handshake do guardian tem limite bounded de 15 s. Foram adicionados Darwin goldens após
  revisão visual e timeout de 60 s para o caso de responsividade. `make verify` completo passou no
  Mac em 26/10, com 66 E2E, 27 Vitest, 11 Python, testes Rust/doctests, Clippy, fmt e build.

## Próxima fatia proposta — primeira tarefa real ponta a ponta (não iniciada)

**Estado:** proposta, não iniciada. Não autoriza execução, provider real, tool real, commit nem
push. É a primeira das três jornadas de PD-02, não o gate inteiro. O teste de aceite do gate 2 já
está no repositório, ignorado por padrão; executá-lo mostra o vermelho esperado.

### Objetivo

Provar uma única jornada completa numa sessão local — corrigir um bug e validar com teste —
usando o daemon, a autenticação ChatGPT já existente e as primitivas já implementadas, sob o
preset Perguntar. A automação usa servidor HTTP falso; a inferência real é execução manual do
operador, como no smoke de `9cb6fdd`.

### Cenário de aceite

Fixture: repositório pequeno com um teste que falha por um bug de uma linha. Sem rede além do
provider, sem worktree e sem segundo repositório.

1. A CLI abre a fixture, cria ou retoma a sessão em Perguntar e mostra `Próxima mensagem` com
   provider, modelo e variante.
2. A pessoa pede para corrigir o teste que falha.
3. O agente lê o teste e o arquivo relevante pelo leitor seguro. Nenhum arquivo de nome sensível
   e nenhum conteúdo classificado chega ao provider, à UI, ao log ou a artifact.
4. O agente propõe uma edição atômica exata e o comando de validação exato. Nada é aplicado ainda.
5. Negar mantém o workspace byte a byte e não inicia processo. Aprovar aplica somente a proposta
   e roda somente o comando aprovado, sob supervisor, com timeout e cancelamento.
6. O teste passa. A sessão registra eventos, diff e resultado, e a conclusão não afirma mais do
   que foi verificado.
7. Matar o daemon durante a edição e durante o comando. Ao reiniciar, a sessão recupera em pausa,
   não repete efeito incerto, não deixa edição parcial e invalida aprovações pendentes.
8. Outra conexão IPC não consome a aprovação emitida pela primeira, estendendo PD-64 ao fluxo
   real.

### Critérios de aceite

- [ ] AC-1: um teste E2E headless cobre os passos 1–6 a partir de checkout limpo e falha se
      qualquer mutação ocorrer sem aprovação.
- [ ] AC-2: hash do workspace antes/depois prova que negar não altera nada e que aprovar aplica
      exatamente a proposta.
- [ ] AC-3: marcador sintético de segredo em arquivo comum e em `.env` não aparece em UI, log,
      artifact, evento SQLite nem payload do provider; a recusa é fechada.
- [ ] AC-4: dois pontos de SIGKILL (edição e comando) recuperam em pausa, sem replay e sem
      estado parcial.
- [ ] AC-5: aprovação emitida por uma conexão não é consumida por outra; o segundo tentante
      recebe `already_resolved`.
- [ ] AC-6: comando fora da proposta, ou com alvo diferente, é recusado sem executar.
- [ ] AC-7: `make verify` integral verde e execução manual no Mac pelo operador, com evidência
      datada e SHA.
- [ ] AC-8: nenhum default muda para Yolo; a fatia roda em Perguntar, com aprovação para toda
      ação com efeito.

### Fora de escopo

- Fechar Deliveries 3–4 ou o gate de PD-02; faltam as outras duas jornadas.
- Auto/Policy, subagents, MCP, skills, context engine/compaction, multi-provider e troca de
  modelo em execução.
- Worktrees, multi-repo, Web/PWA real e companion mobile (PD-65).
- Shell genérico, terminal interativo, deploy, merge, push, automações e execução em background.
- Retry automático de inferência, comando ou edição.
- Qualquer credencial de terceiro fora de PD-62.

### Dependências e ordem

O diagnóstico estático de 8/dez/2026, sem build nem teste, mediu a distância de cada gate. A
ordem abaixo substitui "conteúdo → approval → tools → recovery":

1. **Conteúdo/segredos — curto.** As primitivas já existem e são testadas: marcadores PEM com
   scanner de stream, denylist de path, redaction de `Debug`, scan de request/response IPC e de
   output de processo. Falta um classificador de formas conhecidas (API key, token, senha, valor
   de environment) e uma fronteira única "desconhecido = não seguro" aplicada em
   `decide_queued_turn` e nos demais sinks. Não depende do loop do agente.
2. **Origem do approval — curto/médio.** A capacidade por conexão existe, mas
   `with_local_control` minta, abre, aprova e executa na mesma chamada; o próprio código diz que
   isso não prova clique. Falta o passo real do operador entre abrir e aprovar, e o teste "sem
   clique, sem efeito". O teste de aceite está em `crates/carapana-daemon/src/ipc.rs` como
   `gate_2_mutation_without_operator_click_must_not_run`, ignorado por padrão e **vermelho hoje**:
   `cargo test -p carapana-daemon gate_2_mutation_without_operator_click -- --ignored`.
   Remover o `#[ignore]` faz parte de fechar o gate, não de apagar o teste.
3. **Recovery de execução — médio.** Recovery de sessão e cleanup do guardian já existem; falta a
   prova persistida de término (tentativa, boot id/identidade de cgroup) e o estado de recovery
   correspondente. Desenhar o schema/journal **antes** do caminho de comando; a prova entra junto
   com o comando, não depois.
4. **Tools na jornada real — longo.** É o maior bloco: catálogo/schema para o provider,
   dispatcher, formatação de resultado, multi-turn, cancelamento e approval por tool. Começar
   read-only, depois uma edição, depois um comando.

A fatia começa quando os gates 1 e 2 tiverem teste próprio. Qualquer gate sem prova bloqueia a
fatia inteira, não só a parte correspondente.

Dois verdes falsos: teste verde no gate 1 não prova classificador; teste verde no gate 2 não prova
clique. O gate 2 tem um teste vermelho de propósito; `make verify` continua verde enquanto ele
estiver ignorado.

### Evidência a registrar

Comando, SHA, fixture, hashes antes/depois, saída dos testes de crash, resultado do `make verify`
e o que não foi provado (por exemplo, inspeção humana, macOS, conta diferente de provider). Não
publicar sem autorização.

## Bloqueios e próxima ação

- **Retomada 2026-11-05:** investigar primeiro as fronteiras existentes de conteúdo/segredos e
  outputs; escolher uma fatia implementável que falhe fechada, sem ativar tools ou expor valores.
  Testes e gate da alteração ainda pendentes; não presumir que o plano amplo esteja concluído.
- **Fatia implementada e verificada localmente:** removida reflexão do `Content-Type` remoto em
  logs e códigos de erro do adapter ChatGPT; regressão falhou antes da correção e 35 testes do crate
  passaram após a correção. Isso não constitui classificador geral nem autoriza conectar tools.
- Primeira execução `make verify`: Web e 66 E2E passaram; parou no `cargo fmt --check` por
  formatação do novo teste. `cargo fmt --all` aplicado; repetição de `make verify` passou: 27 Vitest,
  66 E2E, 11 testes Python e suites Rust, Clippy e builds. Sem campanha cgroup adicional nem
  execução remota de provider. Alterações locais ainda sem commit/push.
- **Nova fatia verificada localmente:** impedir que `Debug` dos contratos do provider exponha mensagens,
  respostas, argumentos de tools ou campos textuais remotos; preservar valores nas APIs existentes.
  Teste unitário com marcador sintético passou, seguido de `make verify`: 27 Vitest, 66 E2E,
  11 testes Python, suites Rust/doctests, Clippy e builds. Outros sinks continuam sem proteção geral.
- **Fatia verificada localmente:** evitar exposição acidental por `Debug` em busca/listagem e diff
  internos de workspace; dados continuam acessíveis explicitamente e não serão considerados seguros
  para UI, logs manuais, artifacts ou provider. Teste com marcador sintético e 43 testes do crate,
  mais 3 doctests, passaram. `make verify` integral passou após a alteração: 27 Vitest, 66 E2E,
  11 testes Python, suites Rust/doctests, Clippy e builds. Não houve commit/push nem provider real.
- **Fatia verificada localmente:** requests IPC e mensagens enfileiradas possuíam `Debug` que expunha
  texto e paths; ocultar esses campos na formatação sem mudar contratos JSON. Captura de processo
  já não implementa `Debug`; não enfraquecer essa proteção. Passaram 14 testes de contrato e um
  teste de arquitetura do protocolo; `make verify` integral passou com 27 Vitest, 66 E2E, 11 testes
  Python e suites Rust/doctests, Clippy e builds. Não houve chamada a provider real nem commit/push.
- **Fatia verificada localmente:** fechar bypass da proteção de nomes `.pem`/`.key` em componentes de
  diretório: antes só a extensão do último componente era verificada. Regressão falhou antes da
  correção; leitura real, observação com hash e snapshot recusam descendentes em teste sintético.
  Observação somente de metadados tem contrato distinto e não foi alterada. `make verify` integral
  passou: 27 Vitest, 66 E2E, 11 testes Python, suites Rust/doctests, Clippy e builds. Nenhuma garantia
  de classificação de conteúdo é implícita; alterações locais sem commit/push.
- **Fatia verificada localmente:** recusar na fronteira SQLite novas mensagens cujo texto contenha um marcador
  PEM de chave privada conhecido, antes de gravar evento/snapshot. Trata-se de defesa parcial e
  conservadora, não detector geral; texto não detectado continua não confiável. Teste com fixtures
  sintéticas passou: banco reaberto sem evento/mensagem e daemon retorna erro fechado sem eco;
  `make verify` completo passou: 27 Vitest, 66 E2E, 11 Python, suites Rust/doctests, Clippy e builds.
  Não varre dados anteriores nem campos além do texto da nova mensagem; alterações sem commit/push.
- **Nova fatia verificada localmente:** testar e corrigir contorno dessa recusa pelos demais campos textuais
  da mesma mensagem persistida (ID, origem e seleção). Não altera sessões antigas nem outros fluxos;
  falha fechada para marcadores conhecidos não prova ausência de outros segredos. A regressão falhou
  antes da correção e os dois testes SQLite passaram depois; `make verify` completo passou com 27
  Vitest, 66 E2E, 11 Python, suites Rust/doctests, Clippy e builds. Alterações seguem sem commit/push.
- **Fatia verificada localmente:** impedir retorno de arquivos de nome comum que contenham marcadores PEM
  conhecidos nas primitivas de leitura e snapshot; teste real com cinco marcadores, conteúdo binário
  e controle permitido passou. `make verify` integral passou: 27 Vitest, 66 E2E, 11 Python, suites
  Rust/doctests, Clippy e builds. Alterações seguem locais, sem commit/push.
  É recusa parcial, não classificador geral nem autorização para enviar conteúdo a sinks.
- **Fatia verificada localmente:** verificar staging reservado real com arquivo permitido seguido de arquivo
  contendo marcador PEM: o caminho de preparo usa a leitura protegida; confirmar erro fechado,
  liberação da reserva sem alterar fonte. Dois testes passaram, incluindo staging modificado após
  preparo; o cleanup é exercitado pela liberação da reserva, não por inspeção de memória do host.
  `make verify` integral passou: 27 Vitest, 66 E2E, 11 Python, suites Rust/doctests, Clippy e builds.
- **Fatia verificada localmente:** detectar marcadores PEM conhecidos em cada fluxo de saída capturado,
  inclusive entre chunks e fora do tail, e impedir que o guardian envie qualquer tail detectado;
  não alterar limpeza/reap do processo. Testes passaram com processo real, todos os pontos de divisão,
  tail evictado, fluxos independentes e budget recusado. A detecção parcial não torna outros outputs
  seguros. `make verify` integral passou: 27 Vitest, 66 E2E, 11 Python, suites Rust/doctests, Clippy
  e builds. Sem campanha cgroup específica para essa revisão e sem commit/push.
- **Fatia verificada localmente:** prova integrada do supervisor/guardian real com conteúdo sintético
  protegido e teste de término do grupo próprio. Corrigida também a liberação de prefixos de
  marcador interrompidos no limite de captura: prefixos a partir de `-----BEGIN ` são recusados,
  com possibilidade de falso positivo. Passaram 12 testes de buffer e 11 de supervisor/guardian;
  nenhum recurso externo ou tool real usado. `make verify` integral passou: 27 Vitest, 66 E2E,
  11 Python, suites Rust/doctests, Clippy e builds; alterações locais sem commit/push.
- **Fatia verificada localmente:** impedir publicação de artifacts novos ao detectar marcadores PEM conhecidos
  durante ingestão bounded, inclusive entre chunks; manter transação de reserva e cleanup existentes.
  Teste real de SQLite/filesystem com leitura byte a byte passou para cinco marcadores e prefixo
  incompleto, verificando remoção e reserva zerada; controle benigno foi gravado e lido. Chunks
  anteriores podem chegar ao blob privado pendente, e falha de cleanup não prova remoção. Regra
  parcial não assegura que outro conteúdo seja seguro nem limpa artifacts anteriores. Primeira
  tentativa de `make verify` parou antes dos E2E por porta dev 43174 ocupada; repetição em portas
  livres passou: 27 Vitest, 66 E2E, 11 Python, suites Rust/doctests, Clippy e builds. Sem commit/push.
- **Fatia verificada localmente:** impedir `copy_to` de artifacts legados com marcadores conhecidos antes de
  escrever no destino; teste passou com blob e catálogo sintéticos pré-existentes e marcador entre
  blocos, destino vazio e artifact preservado. A segunda leitura também verifica marcadores; sinks
  com efeitos não transacionais não são seguros contra concorrência externa. `make verify` integral
  passou: 27 Vitest, 66 E2E, 11 Python, suites Rust/doctests, Clippy e builds. Sem commit/push.
- **Fatia verificada localmente:** tornar aprovação expirada irrecuperável mesmo se o relógio fornecido pelo
  controlador regredir; duas regressões falharam antes e passaram após a mudança; 11 testes de
  aprovação passaram. Não autentica UI, habilita execução ou garante atomicidade com efeitos
  concorrentes. `make verify` integral passou: 27 Vitest, 66 E2E, 11 Python, suites Rust/doctests,
  Clippy e builds; identidade, escopo, revogação e prazo permanecem necessários. Sem commit/push.
- **Fatia verificada localmente:** detectar regressão do relógio monotônico antes do vencimento, compartilhando
  o maior instante aceito entre request e token; falhar fechado e exigir nova aprovação. Não autentica
  a origem do operador nem serializa efeitos. Duas regressões falharam antes e 13 testes de aprovação
  passaram depois; chamadas concorrentes fora de ordem podem ser recusadas. `make verify` integral
  passou: 27 Vitest, 66 E2E, 11 Python, suites Rust/doctests, Clippy e builds. Sem commit/push.
- **Fatia verificada no Linux:** exigir identidade de usuário do peer Unix na entrada do servidor e antes
  de o cliente enviar qualquer request, no Linux/macOS; falhar fechado se indisponível ou diferente.
  Mesmo UID não autentica operador nem distingue outro processo do usuário. Features `socket`/`user`
  do nix já existente habilitadas; lockfile atualizado offline. Linux: 13 testes IPC passaram,
  incluindo par Unix real com mesmo UID e decisão de erro/UID sintético diferente. Peer de outro UID
  e API macOS não foram executados localmente. `make verify` integral Linux passou: 27 Vitest,
  66 E2E, 11 Python, suites Rust/doctests, Clippy e builds. Sem commit/push; CI macOS pendente.
- **Fatia verificada localmente:** recusar frames JSON inválidos sem manter texto não confiável em erros IPC
  e do protocolo interno do guardian. Duas regressões falharam antes e passaram após converter erros
  do parser em categorias fechadas; `Debug`, `Display` e `source()` foram verificados. `make verify`
  integral passou: 27 Vitest, 66 E2E, 11 Python, suites Rust/doctests, Clippy e builds. Validação de
  outros sinks e CI macOS continuam pendentes; alterações sem commit/push.
- **Fatia verificada localmente:** evitar que erro de JSON de eventos persistidos reflita conteúdo malformado
  em `Debug`, `Display` ou cadeia de causas; regressão falhou antes e passou após a correção em
  SQLite isolado, preservando o registro. Outros erros e dados não são automaticamente sanitizados.
  `make verify` integral passou: 27 Vitest, 66 E2E, 11 Python, suites Rust/doctests, Clippy e builds.
  CI macOS não executado para as alterações locais; sem commit/push.
- **Fatia verificada localmente:** exigir `response.status=completed` no evento de conclusão do adapter;
  evento nomeado como conclusão não basta. Usar servidor HTTP local sintético, sem inferência remota;
  não alterar streaming, nem habilitar tools/contexto. Regressão falhou antes e os 36 testes do
  adapter passaram depois. Deltas anteriores continuam provisórios; `make verify` integral passou:
  27 Vitest, 66 E2E, 11 Python, suites Rust/doctests, Clippy e builds. Sem nova chamada remota,
  sem validação macOS desta revisão e sem commit/push.
- **Fatia verificada localmente:** recusar marcadores PEM conhecidos nos campos enviados à Responses API antes
  de iniciar HTTP; teste de cinco marcadores nos três papéis e modelo passou com listener local sem
  conexão. É bloqueio parcial, não prova que outro conteúdo esteja livre de segredos; marcadores
  entre campos não são cobertos. Consentimento e integração permanecem independentes. `make verify`
  integral passou: 27 Vitest, 66 E2E, 11 Python, suites Rust/doctests, Clippy e builds. Sem nova
  chamada remota, validação macOS ou commit/push.
- **Fatia verificada localmente:** neutralizar controles Unicode bidirecionais na saída remota do smoke CLI e
  recusar nomes de modelos remotos que os contenham; sem alterar texto normal ou executar inferência.
  Duas regressões falharam antes e passaram após a correção. `make verify` integral passou: 27 Vitest,
  66 E2E, 11 Python, suites Rust/doctests, Clippy e builds. Isso não é gate de segredos nem garante
  proteção de outras saídas. Sem chamada remota, validação macOS ou commit/push.
- **Fatia verificada localmente:** smoke CLI não deve imprimir deltas remotos arbitrários antes da conclusão;
  coletar bounded, aceitar apenas a frase sintética esperada e emitir erro fechado sem eco caso
  diferente, erro de stream ou tool call. Teste local passou para saída esperada em chunks e erros
  divergente, oversized, cancelado e tool call, sem eco. `make verify` integral passou: 27 Vitest,
  66 E2E, 11 Python, suites Rust/doctests, Clippy e builds. Não altera streaming do adapter nem
  autoriza contexto real; sem chamada remota, validação macOS ou commit/push.
- **Fatia verificada localmente:** reter em memória o prefixo ambíguo de marcador PEM na gravação de
  artifacts, evitando gravá-lo em chunks anteriores à detecção; testar fonte fragmentada, prefixos
  incompletos e round-trip benigno. A regressão falhou antes; 22 testes de artifacts passaram após.
  Regra parcial, sem alegar que outros segredos não sejam gravados. `make verify` integral passou:
  27 Vitest, 66 E2E, 11 Python, suites Rust/doctests, Clippy e builds. Sem validação macOS ou push.
- **Fatia verificada localmente:** reter prefixos ambíguos durante a segunda leitura de `copy_to`; testar
  mutação sintética entre blocos, round-trip e falhas. Regressão falhou antes e os 23 testes de
  artifacts passaram depois. `make verify` passou no Linux: 27 Vitest, 66 E2E, 11 Python, suites
  Rust, Clippy e builds; `git diff --check` passou. Destino continua necessariamente privado e
  transacional. Sem validação macOS nem publicação; plano permanece parcial.
- **Fatia verificada localmente:** recusar eventos completos de tool do provider com marcadores PEM conhecidos
  em ID, nome ou argumentos antes de entregá-los ao consumidor; regressão HTTP falhou antes da
  correção e três testes direcionados passaram depois. Tools continuam inertes; não é classificação
  abrangente de outputs. `make verify` passou no Linux: 27 Vitest, 66 E2E, 11 Python, suites Rust,
  Clippy e builds. Sem validação macOS, chamadas remotas ou publicação.
- **Fatia verificada localmente:** proteger deltas de texto do provider contra marcadores PEM conhecidos
  divididos entre eventos, retendo prefixos ambíguos de forma limitada; manter streaming do texto
  já liberado e rejeitar prefixo incompleto relevante ao concluir. Testes e gate pendentes. Não é
  classificador geral; conteúdo anterior pode ter sido entregue antes de erro. Regressão HTTP falhou
  antes da correção; 42 testes do adapter passaram, seguidos de teste específico de prefixo no fim
  e antes de tool. `make verify` passou no Linux: 27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy
  e builds. Sem chamada remota, validação macOS ou publicação.
- **Fatia verificada localmente:** recusar substituições de workspace contendo marcadores PEM conhecidos
  antes da criação do arquivo temporário, sem mudar a fonte; regressão falhou antes e dez testes
  de escrita passaram após a correção. `make verify` passou no Linux: 27 Vitest, 66 E2E, 11 Python,
  suites Rust, Clippy e builds. Sem validação macOS nem publicação.
  Defesa parcial com falsos positivos; não autoriza conectar tools nem identifica outros segredos.
- **Fatia verificada localmente:** recusar previews de diff quando qualquer entrada contiver marcador PEM
  conhecido, inclusive pela API de texto direta; regressão falhou antes, 45 testes de tools e três
  doctests passaram após. Teste de snapshot preserva fonte. Regra parcial com falsos positivos;
  não torna outros previews seguros. `make verify` passou no Linux: 27 Vitest, 66 E2E, 11 Python,
  suites Rust, Clippy e builds. Sem validação macOS nem publicação.
- **Fatia verificada localmente:** sinalizar busca de workspace como incompleta quando arquivo for recusado
  pelo gate parcial de conteúdo; regressão com busca e arquivos reais falhou antes e passou depois,
  preservando resultado benigno sem expor arquivo recusado. Não habilitar tools nem interpretar
  ausência de marcador como conteúdo seguro. `make verify` passou no Linux: 27 Vitest, 66 E2E,
  11 Python, suites Rust, Clippy e builds. Sem validação macOS nem publicação.
- **Fatia verificada localmente:** limitar o tempo absoluto de recebimento de frame IPC para conexões ociosas
  sem attach e frames parciais, preservando attachments sem frame em curso. Quinze testes IPC passaram,
  incluindo socket real com frame parcial e prazo simulado, além de attach ocioso. Não limita escrita
  bloqueada ou todos os cenários de saturação, nem garante justiça ou autenticação humana. `make verify`
  passou no Linux: 27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e builds. Sem validação macOS ou publicação.
- **Fatia verificada localmente:** limitar aceitações e leituras por iteração do loop IPC para impedir que
  um fluxo contínuo monopolize o loop antes de processar clientes e shutdown. Dezessete testes IPC
  passaram, com sockets reais para limites de aceitação e leitura. `make verify` passou no Linux:
  27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e builds. Sem teste de carga, validação macOS
  ou publicação; limites não garantem latência, equidade ou resistência contra mesmo UID.
- **Fatia verificada localmente:** limitar prazo absoluto para resposta IPC pendente sem renovar o prazo em
  escritas parciais; preservar attach ocioso e desvinculação no encerramento. Dezoito testes IPC
  passaram, incluindo socket real e prazo simulado com saída vencida e envio bem-sucedido. Não houve
  saturação real do buffer. `make verify` passou no Linux: 27 Vitest, 66 E2E, 11 Python, suites Rust,
  Clippy e builds. Não garante fairness nem impede que attachments ociosos ocupem todas as vagas;
  sem validação macOS ou publicação.
- **Fatia verificada localmente:** verificar o deadline de escrita com buffer de socket realmente saturado,
  sessão anexada e cleanup de attach; teste sintético bounded passou com `WouldBlock` real e prazo
  simulado, sem carga sobre serviço externo. `make verify` passou no Linux: 27 Vitest, 66 E2E,
  11 Python, suites Rust, Clippy e builds. Não é teste temporal ponta a ponta; sem macOS ou publicação.
- **Fatia verificada localmente:** impedir controles de terminal e bidi em campos não confiáveis da saída
  textual CLI de sessões/recovery e nos erros exibidos em stderr, preservando JSON para scripts.
  Regressão com sessão e daemon reais falhou antes e passou depois; `make verify` passou no Linux:
  27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e builds. TUI e demais destinos continuam
  independentes, e escapes não classificam segredos. Sem validação macOS ou publicação.
- **Fatia verificada localmente:** neutralizar controles em títulos, linhas e diálogos renderizados pela TUI,
  sem alterar valores internos usados em IPC ou o protocolo. Teste TestBackend e preservação de
  estilo/valores passou; primeira execução falhou por expectativa incorreta de estilo no teste,
  corrigida. `make verify` passou no Linux: 27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e
  builds. Não é proteção geral de segredos ou auditoria visual completa; sem macOS ou publicação.
- **Fatia verificada localmente:** ocultar linhas e títulos da TUI com marcadores PEM conhecidos em sessões
  legadas, sem modificar histórico ou payload IPC. Regressão de renderização falhou antes e dez
  testes TUI passaram após a mudança; preservação de dados internos, conteúdo benigno e marcador
  entre spans foram exercitados. Regra parcial com falsos positivos, não garante ausência de outros
  segredos; não detecta marcadores entre linhas nem protege outros sinks. `make verify` passou no
  Linux: 27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e builds. Sem macOS ou publicação.
- **Fatia verificada localmente:** recusar antes da escrita de resposta IPC frames que contenham marcadores
  PEM conhecidos, inclusive dados legados; fechar conexão e liberar attach sem modificar histórico.
  Regressão com sessão/socket reais falhou antes e 21 testes IPC passaram após; mensagem legada
  sintética recusada antes de bytes. Sem novo schema/protocolo ou alegação de detecção geral; efeitos
  anteriores à resposta podem ter ocorrido e exigem reconciliação antes de retry. `make verify` passou
  no Linux: 27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e builds; sem macOS ou publicação.
- **Fatia verificada localmente:** recusar requests IPC com marcadores conhecidos após decodificação JSON e
  antes de despachar efeitos, inclusive escapes Unicode; regressão falhou antes (sessão foi
  hibernada), e 22 testes IPC passaram depois com status e eventos preservados. Defesa parcial
  não identifica todos os segredos, nem modifica dados legados ou protege chamadas diretas internas.
  `make verify` passou no Linux: 27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e builds.
  Sem validação macOS ou publicação.
- **Fatia verificada localmente:** impedir reativação de `AuthorizationGrant` após expiração observada ou
  regressão do relógio, mantendo mismatch sem consumir e grant de uso único; duas regressões falharam
  antes da correção e sete testes de trust passaram depois. Não autentica operador nem conecta tools.
  `make verify` passou no Linux: 27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e builds. Sem
  validação macOS ou publicação.
- **Fatia verificada localmente:** recusar antes da transação a criação de sessão por storage direto quando
  o path do workspace contiver marcador PEM conhecido; regressão falhou antes e passou depois com
  SQLite/diretórios reais, sem sessão/evento e com controle benigno. Dados legados, outros campos e
  segredos não detectados não são cobertos. `make verify` passou no Linux: 27 Vitest, 66 E2E,
  11 Python, suites Rust, Clippy e builds. Sem validação macOS ou publicação.
- **Fatia verificada localmente:** impedir que a observação persistida de arquivo, com ou sem hash, grave
  path contendo marcador PEM conhecido; regressão falhou antes e passou depois, com eventos e
  snapshot preservados após reabrir SQLite, nome não UTF-8 no Linux e controle benigno. Não altera
  observação de metadados isolada nem dados legados. `make verify` passou no Linux: 27 Vitest,
  66 E2E, 11 Python, suites Rust, Clippy e builds. Sem validação macOS ou publicação.
- **Fatia verificada localmente:** recusar IDs de novas sessões com marcadores PEM conhecidos antes da
  transação, preservando leitura e recuperação de registros legados. Regressão falhou antes e passou
  depois; 22 testes IPC passaram com fixture SQLite sintética anterior ao gate. `rusqlite` já usado
  pelo workspace foi adicionado como dependência de teste e lockfile atualizado offline. `make verify`
  passou no Linux: 27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e builds. Sem macOS ou publicação.
- **Fatia verificada localmente:** recusar snapshots cujos atributos estendidos tenham marcadores PEM
  conhecidos em nome ou valor, evitando copiá-los em substituições; regressão falhou antes e 12
  testes passaram depois, incluindo xattr real Linux e arquivo/atributo preservados. `Debug` do
  atributo foi redigido. Bytes são lidos em memória antes da recusa; sem garantia de zeroização ou
  classificação geral. `make verify` passou no Linux: 27 Vitest, 66 E2E, 11 Python, suites Rust,
  Clippy e builds. macOS não testado; sem publicação.
- **Fatia verificada localmente:** aplicar a barreira parcial de marcadores no cliente IPC antes da conexão
  e antes de entregar respostas ao consumidor, inclusive peer local não confiável. Regressão de
  request falhou antes; 24 testes IPC passaram após, com peer real de mesmo UID e escape JSON.
  Não identifica todos os segredos, não autentica peer do mesmo UID e não apaga dados; bytes da
  resposta chegam à memória antes da recusa. Efeitos remotos podem ser incertos. `make verify`
  passou no Linux: 27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e builds; sem macOS/publicação.
- **Fatia verificada localmente:** impedir observação/hash de conteúdo com marcadores PEM conhecidos,
  inclusive entre blocos, antes de retornar ou persistir digest. Regressão falhou antes e passou
  após a correção com SQLite, arquivo real e observação somente de metadados; revisões existentes
  mapeiam conteúdo detectado a inseguro. Não altera dados legados nem classifica outros segredos.
  `make verify` passou no Linux: 27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e builds.
  Sem validação macOS ou publicação.
- **Fatia verificada localmente:** recusar marcadores PEM conhecidos em executable, cwd ou argv antes de
  transmitir ao guardian e novamente no host antes de spawn; verificar ambos os limites com dados
  sintéticos. Regressão falhou antes e passou depois; 12 testes de captura passaram, incluindo
  supervisor sem efeito e output sintético construído dentro do processo. Não detecta conteúdo
  codificado/construído, não protege stdin, não é sandbox nem aprovação. `make verify` passou no
  Linux: 27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e builds. Tools inertes; sem macOS/publicação.
- **Fatia verificada localmente:** recusar IDs de sessão com marcadores PEM conhecidos antes de lançar
  processo nos caminhos com e sem cgroup. Regressão com supervisor real falhou antes e 13 testes de
  captura passaram depois, sem efeito/processo para o caso recusado; validação é compartilhada com
  cgroup, sem campanha adicional. Não autentica operador nem cobre outros segredos. `make verify`
  passou no Linux: 27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e builds; sem macOS/publicação.
- **Fatia verificada localmente:** proteger componentes de path com marcadores PEM conhecidos em listagem,
  leitura e snapshot, inclusive diretórios e bytes não UTF-8; regressão de listagem falhou antes e
  testes direcionados passaram depois, sem alterar origens. Erros de path ainda podem conter o nome;
  a lista nominal é incompleta e pode causar falsos positivos. `make verify` passou no Linux:
  27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e builds; sem validação macOS/publicação.
- **Fatia verificada localmente:** redigir paths e mensagens IO não confiáveis em `Debug`, `Display` e
  `source()` dos erros de workspace, inclusive erros aninhados e escrita. Regressão falhou antes;
  149 testes de storage e um doctest passaram depois, incluindo erro real com arquivo preservado.
  Variantes e campos estruturados mantêm dados para chamadores explícitos; erro IO perde mensagem
  detalhada e só informa `ErrorKind`. Outros erros/sinks não são cobertos. `make verify` passou no
  Linux: 27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e builds; `git diff --check` passou.
  Sem validação macOS ou publicação.
- **Fatia verificada localmente:** redigir paths e mensagens não confiáveis nos erros de banco de usuário e
  IPC, incluindo encadeamento de migração/SQLite; regressões falharam antes e testes de banco e 25 IPC
  passaram após. Verificados `Debug`, `Display`, fontes e paths reais recusados; campos estruturados
  permanecem sensíveis e detalhes SQLite não aparecem no wrapper. Outros tipos fora do escopo; gate
  integral falhou inicialmente no teste de daemon para schema futuro devido à alteração da mensagem;
  texto compatível restaurado. Segunda execução detectou formatação, corrigida; `make verify` final
  passou no Linux (27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e builds), incluindo regressões
  e teste de schema futuro. `git diff --check` passou. Sem validação macOS ou publicação.
- **Fatia verificada localmente:** redigir diagnósticos de `MigrationError` usado diretamente, incluindo
  causa SQLite, preservando acesso estruturado e versão de schema; regressão sintética falhou antes
  e passou depois. O campo estruturado permanece sensível. `make verify` passou no Linux: 27 Vitest,
  66 E2E, 11 Python, suites Rust, Clippy e builds; `git diff --check` passou. Sem macOS/publicação.
- **Fatia verificada localmente:** verificar argumentos JSON de eventos de tool do provider após decodificação
  interna, incluindo nomes de campos; regressão falhou antes e testes unitário e HTTP local passaram
  depois. Teste HTTP teve erro inicial de lifetime na fixture, corrigido. Não habilita tools nem é
  classificação geral; JSON inválido ou novamente codificado em string não é coberto. `make verify`
  passou no Linux: 27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e builds; `git diff --check`
  passou. Sem validação macOS ou publicação.
- **Fatia verificada localmente:** rejeitar argumentos de tool que não sejam JSON válido antes de emitir o
  evento do provider, sem impor schema de ferramenta ou ativar execução; regressão falhou antes,
  47 testes do adapter passaram depois, incluindo servidor HTTP local. `make verify` passou no Linux:
  27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e builds; `git diff --check` passou. Sem macOS
  ou publicação; JSON válido não substitui schema, classificação abrangente ou autorização humana.
- **Investigação de autenticação, 2026-11-05:** `DaemonRequest` não possui aprovação de execução;
  `ProposalApproval::approve_by_operator` registra a decisão mas não autentica sua origem. PD-34
  exige evento direto do operador e declara expressamente que UID igual não prova tal evento.
  Ainda não há decisão sobre mecanismo de autenticação humana ou resistência a processos hostis
  do mesmo UID em Linux/macOS. Não adicionar endpoint de aprovação nem tratar um socket/TTY ou
  token transmitido pelo mesmo UID como prova humana sem definir a fronteira. **Bloqueio de
  produto:** operador escolher a garantia e método de autenticação; implementação, verificação
  adversarial e integração continuam pendentes. Inspeção somente de código/documentação, sem testes
  novos ou alteração de runtime; outras tarefas independentes não estão automaticamente bloqueadas.
- **Fatia independente verificada localmente:** rejeitar chaves duplicadas em argumentos JSON de tool,
  inclusive após escapes, para evitar interpretações divergentes e ocultação na checagem de conteúdo.
  Regressão falhou antes; 48 testes do adapter e teste HTTP adicional passaram. Não habilita tools
  nem substitui schema ou autenticação. `make verify` passou no Linux: 27 Vitest, 66 E2E, 11 Python,
  suites Rust, Clippy e builds; `git diff --check` passou. Sem validação macOS ou publicação.
- **Fatia independente verificada localmente — Delivery 8 / PD-11:** primitive isolada para contar tentativas
  equivalentes sem progresso, exigir diagnóstico na primeira barreira e pausar na segunda. Não detecta
  equivalência/progresso nem controla fila, provider ou tools; cabe ao futuro integrador validar
  evidência e persistência. Dois testes unitários passaram para limiares e pausas; não implementa
  retomada, persistência ou controle de fila. Sem autorização implícita. `make verify` passou no
  Linux: 27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e builds; `git diff --check` passou.
  Sem validação macOS ou publicação; Delivery 8 permanece incompleto.
- **Fatia verificada localmente — PD-04/05:** corrigir coordenador mock de sessão para que falha, aprovação
  pendente e validação incompleta pausem o item ativo e não liberem a próxima mensagem. Não integra
  daemon persistente ou execução; regressão falhou antes e seis testes de sessão passaram após.
  Retomada do mock não autentica operador ou comprova validação. `make verify` passou no Linux:
  27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e builds; `git diff --check` passou. Sem
  validação macOS ou publicação; o gate operacional permanece pendente.
- **Fatia verificada localmente — persistência PD-04/05:** impedir `complete_active_message` de liberar o
  trabalho ativo com resultado diferente de sucesso, sem alterar eventos legados. Como o evento
  `Paused` atual não preserva motivo, recusar a transição não equivale a implementar pausa com
  motivo; o chamador deve tratar o erro e a integração segue bloqueada. Regressão falhou antes e
  passou após, com SQLite reaberto e eventos verificados. `make verify` passou no Linux: 27 Vitest,
  66 E2E, 11 Python, suites Rust, Clippy e builds; `git diff --check` passou. Sem validação macOS
  ou publicação; persistência do motivo e integração permanecem pendentes.
- **Fatia verificada localmente — pausa persistente PD-04/05:** adicionar evento distinto e motivo tipado no
  snapshot para resultados não bem-sucedidos, preservando replay legado; avançar versão do catálogo
  para impedir escrita por binários antigos. 153 testes storage e um doctest passaram, incluindo
  migração v12, reabertura e reconstrução. IPC ainda mapeia o novo evento para `Paused` sem motivo;
  UI/retomada e integração operacional continuam pendentes. Sem ativar tools ou afirmar autenticação;
  `make verify` passou no Linux: 27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e builds;
  `git diff --check` passou. Sem validação macOS ou publicação; schema v13 não foi testado com
  binário antigo real, apenas segue o gate existente de versão de schema.
- **Fatia verificada localmente — motivo da pausa no IPC/UI:** preservar respostas v3 existentes e adicionar
  consulta read-only opt-in para motivo, com fallback explícito se daemon antigo não suportar a
  consulta. Teste de contrato confirma evento v3 inalterado, teste com SQLite/IPC/TUI reais mostra
  motivo e teste unitário cobre falha e sequência divergente. Fallback não foi testado com binário
  antigo real. Integração não reativa trabalho. `make verify` passou no Linux: 27 Vitest, 66 E2E,
  11 Python, suites Rust, Clippy e builds; `git diff --check` passou. Sem macOS ou publicação.
- **Fatia verificada localmente — motivo da pausa na CLI:** exibir consulta read-only em `show` textual,
  comparando sequência com snapshot e sinalizando indisponibilidade; manter JSON existente inalterado.
  Sem retomar sessão ou executar tools; teste com SQLite/IPC reais confirmou motivo, formato JSON
  e sessão preservada. `make verify` passou no Linux: 27 Vitest, 66 E2E, 11 Python, suites Rust,
  Clippy e builds; `git diff --check` passou. Daemon antigo real e macOS não foram testados; sem
  publicação.
- **Fatia verificada localmente — integridade do snapshot de pausa:** detectar motivo inconsistente com
  status/mensagem ativa ou motivo `success` e reconstruir a partir dos eventos, sem alterar histórico.
  Regressão falhou antes e passou após com SQLite real; replay na leitura não reescreve snapshot.
  Não detecta motivo removido nem prova integridade contra alteração coordenada. `make verify` passou
  no Linux: 27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e builds; `git diff --check` passou.
  Sem validação macOS ou publicação.
- **Fatia verificada localmente — motivo ausente em snapshot:** comparar motivo e trabalho ativo com a última
  transição relevante registrada, inclusive após enfileiramentos posteriores; divergência exige replay.
  Regressão falhou antes; 155 testes storage e teste ampliado passaram depois. Não autentica catálogo
  nem elimina adulteração coordenada; consulta adicional sem benchmark. `make verify` passou no Linux:
  27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e builds; `git diff --check` passou. Sem macOS
  ou publicação.
- **Fatia verificada localmente — identidade do trabalho pausado:** comparar mensagem ativa do snapshot
  com início e mensagem enfileirada registrados antes da pausa; inconsistência exige replay.
  Regressão falhou antes e 156 testes storage passaram depois para ID, texto e seleção. Sem autenticar
  catálogo ou provar integridade de eventos coordenadamente adulterados; consultas adicionais sem
  benchmark. `make verify` passou no Linux: 27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e
  builds; `git diff --check` passou. Sem validação macOS ou publicação.
- **Fatia verificada localmente — atenção por pausa:** adicionar consulta opt-in de atenção que inclui falha,
  validação incompleta e aprovação pendente, preservando a resposta v3 antiga de recovery. Daemon e
  25 testes CLI passaram; TUI usa fallback sinalizado e CLI exige `attention --extended` (erro se
  indisponível). Não aprova, retoma ou executa trabalho; daemon antigo real não testado. `make verify`
  passou no Linux: 27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e builds; `git diff --check`
  passou. Sem validação macOS ou publicação.
- **Fatia verificada localmente — integridade antes do início:** verificar que o próximo item no snapshot
  corresponde ao evento de enfileiramento e ainda não foi iniciado; recusar divergência sem efeito.
  Escopo parcial: não prova completude/ordem de toda a fila ou integridade contra eventos adulterados.
  Regressão falhou antes e 157 testes storage passaram depois, inclusive payload idêntico já iniciado.
  Consultas adicionais sem benchmark. `make verify` passou no Linux: 27 Vitest, 66 E2E, 11 Python,
  suites Rust, Clippy e builds; `git diff --check` passou. Sem validação macOS ou publicação.
- **Fatia verificada localmente — compatibilidade de atenção v3:** exercitar fallback da TUI e recusa explícita
  de `attention --extended` com peer Unix sintético que implementa apenas requests legados. Não é
  teste de binário antigo real; sem tools ou alterações persistentes. Teste com socket real passou;
  `make verify` passou no Linux: 27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e builds;
  `git diff --check` passou. Sem validação macOS ou publicação.
- **Fatia verificada localmente — ordem FIFO persistida:** comparar cabeça (inclusive fila vazia) com primeiro
  enfileiramento ainda não iniciado no histórico; abortar divergência atomicamente. Índices locais e
  versão de schema protegerão compatibilidade. Não autentica o catálogo nem implementa edição/remoção
  futura da fila; regressão falhou antes e 160 testes storage passaram depois, incluindo migração
  v13, ordem e início concorrente. Catálogo v14; índices/consulta sem benchmark, binário antigo real
  e macOS não testados. `make verify` passou no Linux: 27 Vitest, 66 E2E, 11 Python, suites Rust,
  Clippy e builds; `git diff --check` passou. Sem publicação.
- **Fatia verificada localmente — diagnósticos de metadados:** ocultar paths e fingerprints em `Debug` de
  metadados/listagens/relatórios de workspace e acknowledgments de recovery, sem alterar campos
  estruturados ou serialização. Regressão falhou antes e 162 testes storage passaram depois; testes
  cobrem arquivos reais, digest e round-trip. Outros sinks seguem independentes. `make verify` passou
  no Linux: 27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e builds; `git diff --check` passou.
  Sem validação macOS ou publicação.
- **Fatia verificada localmente — continuidade do histórico antes do início:** recusar avanço quando houver
  lacuna em sequências de eventos, mesmo se o snapshot e a cabeça restante aparentarem consistência.
  Regressão falhou antes e 163 testes storage passaram depois. A checagem não autentica conteúdo
  de eventos e acrescenta contagem sem benchmark. Primeiro `make verify` falhou em teste web com
  `Target crashed` (65/66 E2E), e repetição falhou com quatro crashes, antes da etapa Rust. `/tmp`
  estava em 100%; `make verify-rust` passou independentemente. Com TMPDIR em `target/`, web passou
  (66 E2E), mas dez testes Rust falharam por caminho longo de socket Unix (`InvalidInput`). Próxima
  tentativa com TMPDIR curto no filesystem local passou web mas falhou no teste de comprimento de
  socket macOS. `make verify` integral passou com TMPDIR `/run/user/1000`: 27 Vitest, 66 E2E,
  11 Python, suites Rust, Clippy e builds; `git diff --check` passou. Diretórios temporários criados
  em `target/carapana-verify-tmp` e `~/.cv.XJ876J` retêm caches de teste: `rmdir` recusou removê-los
  por não estarem vazios, sem exclusão recursiva. Sem conexão de tools, validação macOS ou publicação.
- **Fatia verificada localmente — Delivery 8 completion gate:** avaliador isolado e conservador das seis
  categorias do plano, com resultado pass/incomplete/failed e invalidação explícita das observações.
  O chamador confiável deve fornecer e verificar evidências; não executa checks, persiste dados,
  autentica decisões, controla fila ou habilita tools. Dois testes passaram; não há mecanismo de
  exceção nem invalidação automática. `make verify` passou no Linux usando TMPDIR `/run/user/1000`:
  27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e builds; `git diff --check` passou. Sem
  validação macOS ou publicação; Delivery 8 permanece incompleto.
- **Fatia verificada localmente — evidência por revisão:** impedir que observações de uma revisão anterior
  sejam registradas após avanço de revisão no completion gate isolado. Contrato inexistente causou
  erro de compilação no teste inicial; quatro testes passaram após implementação, incluindo limite
  `u64::MAX`. Não ordena resultados da mesma revisão; chamador ainda precisa detectar mudanças e
  verificar proveniência. `make verify` passou no Linux com TMPDIR `/run/user/1000`: 27 Vitest,
  66 E2E, 11 Python, suites Rust, Clippy e builds; `git diff --check` passou. Sem validação macOS
  ou publicação; o gate operacional permanece pendente.
- **Fatia verificada localmente — ordenação de observações:** associar cada tentativa a gate, revisão e geração
  da categoria; um resultado antigo ou de outro gate não pode sobrescrever tentativa mais recente.
  Teste inicial não compilou pela ausência da API; seis testes passaram após implementação. Token
  não clonável é consumido; esgotamento falha fechado. Não autentica resultados nem executa checks.
  `make verify` passou no Linux: 27 Vitest, 66 E2E, 11 Python, suites Rust/doctests, Clippy e builds;
  `git diff --check` passou. Sem validação macOS ou publicação; gate operacional permanece pendente.
- **Fatia verificada localmente — completion no coordenador mock:** vincular um gate novo a cada mensagem ativa;
  sucesso só conclui com todas as categorias aprovadas pelo chamador, falha/incompleto pausam a fila.
  Regressão falhou antes e oito testes de sessão passaram depois, incluindo recusa de token de outra
  mensagem. Sem autenticação, descoberta ou execução de checks, persistência, daemon ou tools.
  `make verify` passou no Linux: 27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e builds;
  `git diff --check` passou. Sem validação macOS ou publicação; Delivery 8 permanece incompleto.
- **Fatia verificada localmente — evidências após pausa no mock:** invalidar observações e tentativas ao pausar;
  retomada não deve reutilizar sucesso pré-pausa. Regressão falhou antes e nove testes de sessão
  passaram depois para três motivos. Sem autenticação ou execução real, daemon e histórico
  persistente não são alterados. `make verify` passou no Linux: 27 Vitest, 66 E2E, 11 Python,
  suites Rust, Clippy e builds; `git diff --check` passou. Sem validação macOS ou publicação.
- **Fatia verificada localmente — compatibilidade com daemon v3 real:** compilar offline a revisão publicada
  `9cb6fdd` em worktree isolado persistente e testar consulta opt-in com dados sintéticos locais;
  compilação offline e dois testes opt-in passaram no Linux, com daemon real e HOME/banco sintéticos;
  worktree `~/git-worktrees/carapana/legacy-v3-9cb6fdd` mantido para reproduzir, não compartilhado
  com checkout ativo. Binário antigo recusou catálogo v14, sem criar socket ou alterar sessão.
  Não equivale a validação macOS ou autorização de tools. `make verify` passou no Linux: 27 Vitest,
  66 E2E, 11 Python, suites Rust, Clippy e builds; os dois testes opt-in foram ignorados no gate
  padrão e passaram separadamente. `git diff --check` passou. Sem publicação.
- **Fatia verificada localmente — consulta de pausa para máquinas:** `pause-reason <session-id>` retorna
  JSON IPC com sequência e motivo opcional, sem alterar `show --json` ou retomar sessão. Teste SQLite/IPC
  verifica motivo, sequência, sessão preservada e erro sem saída para sessão inexistente. `make verify`
  passou no Linux com Rust 1.99.1: 27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e builds;
  `git diff --check` passou. Novo comando não foi testado contra daemon antigo real ou no macOS;
  não houve commit/publicação. Executor bash; shell de login fish; Docker não utilizado.
- **Verificado no Linux — compatibilidade da consulta de pausa:** `pause-reason` contra daemon v3
  real `9cb6fdd`, com banco sintético, retornou erro sem saída; daemon continuou atendendo consultas
  legadas. Teste opt-in passou separadamente e é ignorado no gate padrão. `make verify` passou:
  27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e builds; `git diff --check` passou. Não cobre
  outras versões ou macOS. Sem tools, commit ou publicação.
- **Verificado no Linux — confiabilidade da atenção na TUI:** distinguir dados atuais, recovery parcial,
  indisponíveis e desatualizados após falha de atualização; preservar lista anterior sem alegar que
  não há atenção. Regressão falhou antes; teste com daemon/SQLite reais verificou desconexão,
  preservação e reconexão. `make verify` passou: 27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy
  e builds; `git diff --check` passou. Sem retomada, tools, validação macOS ou publicação.
- **Verificado no Linux — completion no limite de tentativas:** esgotamento invalida a tentativa
  máxima ainda em voo e mantém a categoria incompleta até nova revisão. Regressão falhou antes e
  sete testes de completion passaram; `make verify` passou (27 Vitest, 66 E2E, 11 Python, suites
  Rust, Clippy e builds); `git diff --check` passou. Primitive mock isolada, sem autenticação,
  daemon, tools, validação macOS ou publicação.
- **Verificado no Linux — identidade da seleção na TUI:** preservar sessão selecionada ao atualizar lista
  reordenada por atividade, para evitar navegar para outra sessão silenciosamente. Testar com daemon
  e SQLite reais; regressão falhou antes e passou depois, incluindo abertura de detalhes. Se a sessão
  sumir, permanece fallback por posição. `make verify` passou: 27 Vitest, 66 E2E, 11 Python, suites
  Rust, Clippy e builds; `git diff --check` passou. Sem alteração de autorização, tools, início de
  trabalho, validação macOS ou publicação.
- **Verificado no Linux — sessão selecionada ausente:** impedir fallback silencioso para outra sessão
  após refresh; exigir nova seleção pelas setas. Teste com daemon/SQLite reais simula ausência na lista,
  confirma que Enter não abre outra sessão e que seleção explícita funciona. `make verify` passou:
  27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e builds; `git diff --check` passou. Sem operação
  real de exclusão de sessão, tools, validação macOS ou publicação.
- **Verificado no Linux — inspeção de pausa vinculada a snapshot:** opção CLI para exigir sequência esperada
  em `pause-reason`, falhando sem JSON se divergir. Não bloqueia mudanças posteriores nem autoriza
  execução. Testes com binário/daemon/SQLite reais cobrem correspondência e mudança de estado, com
  erro sem saída; teste adicional cobre motivo persistido. `make verify` passou: 27 Vitest, 66 E2E,
  11 Python, suites Rust, Clippy e builds; `git diff --check` passou. Sem validação macOS ou publicação.
- **Verificado no Linux — ambiguidade em eventos SSE do provider:** rejeitar chaves JSON duplicadas no
  envelope de eventos antes de interpretar texto ou status; testar HTTP local, sem conectar provider
  ao runtime ou executar tools. Regressão falhou antes, 50 testes do adapter passaram depois;
  `make verify` passou (27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e builds), assim como
  `git diff --check`. Não é classificação geral de conteúdo; sem macOS ou publicação.
- **Verificado no Linux — ambiguidade do catálogo de modelos:** recusar JSON com chaves duplicadas
  nas respostas de sucesso antes de selecionar modelos. Regressão HTTP local falhou antes; 51 testes
  do adapter passaram depois. `make verify` passou (27 Vitest, 66 E2E, 11 Python, suites Rust,
  Clippy e builds); `git diff --check` passou. Não habilita inferência ou tools, não autentica provider
  nem garante capacidades reais; tratamento de erros HTTP é separado. Sem macOS ou publicação.
- **Verificado no Linux — preservação da fila ao enfileirar (PD-04):** comparar fila do snapshot com replay
  na mesma transação antes de gravar nova mensagem; divergência falha sem alterar histórico ou snapshot.
  Regressão falhou antes; testes SQLite passaram para corrupção sintética, reabertura e enfileiramentos
  concorrentes. `make verify` passou: 27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e builds;
  `git diff --check` passou. Replay integral a cada envio não foi medido sob carga e cresce com o
  histórico. Não implementa edição/reordenação persistente, autenticação do catálogo ou execução;
  sem validação macOS ou publicação.
- **Verificado no Linux — custo do replay da fila:** criar microbenchmark opt-in, limitado e reproduzível,
  em SQLite sintético, medindo envios em históricos crescentes. Não mede capacidade do daemon nem
  determina defaults; probe com 3 tamanhos, 3 bancos por tamanho e 5 envios medidos criado; execução
  release passou em Linux/tmpfs (medianas 98, 467 e 2.290 µs para 0, 100 e 500 itens); detalhes e
  limites em `docs/benchmarks/queue-replay-2026-11-05.md`. Mede envio completo e não isola replay.
  Primeiro `make verify` falhou na formatação do relatório; corrigido. Repetição passou (27 Vitest,
  66 E2E, 11 Python, suites Rust, Clippy e builds); probe ignorado no gate e executado separadamente;
  `git diff --check` passou. Sem tools, validação macOS ou publicação.
- **Verificado no Linux — pré-requisito FIFO para remoção (PD-04):** substituir consulta que pressupõe
  fila apenas aditiva por comparação da fila completa com replay antes do início. Uma remoção real
  exige evento persistente versionado e contrato IPC compatível; não introduzir evento desconhecido
  em clientes v3 nesta fatia. Regressão falhou antes; 166 testes storage passaram, incluindo
  corrupção no restante da fila e início concorrente. `make verify` passou: 27 Vitest, 66 E2E,
  11 Python, suites Rust, Clippy e builds; `git diff --check` passou. Replay integral para início
  não foi medido sob carga e pode aumentar latência; sem autenticação do catálogo, tools, início
  automático de trabalho, validação macOS ou publicação. Remoção persistente continua pendente.
- **Verificado no Linux — remoção persistente PD-04:** implementar remoção por ID e sequência esperada,
  transação SQLite, evento/replay e migração; projetar contrato IPC opt-in sem apresentar evento
  desconhecido ou histórico enganoso a clientes v3. Implementados catálogo v15, evento, CAS,
  `queue-remove` e feed opt-in; feed legado falha com `StorageUnavailable` ao cruzar remoção.
  Passaram 169 testes storage, teste IPC com reconexão, teste CLI em processo e dois testes opt-in
  contra daemon `9cb6fdd` (recusa v15); fixture de migração v14 sintética. Corrida remoção/início
  passou três repetições. `make verify` passou: 27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy
  e builds; `git diff --check` passou. Não há compatibilidade transparente do feed legado, nem
  autenticação humana de mesmo UID; TUI ainda não oferece remoção. Sem tools, macOS ou publicação.
- **Verificado no Linux — reordenação de storage PD-04:** transição por IDs e sequência esperada,
  replay e catálogo v16; feeds v3 e opt-in atual não conhecem o evento e devem falhar fechado.
  Esta fatia não expõe operação IPC/CLI; contrato opt-in novo ainda necessário. Testar SQLite,
  172 testes de storage passaram, incluindo concorrência e migração sintética; teste IPC confirma
  falha fechada em ambos os feeds e snapshot reanexado. `make verify` passou: 27 Vitest, 66 E2E,
  11 Python, suites Rust, Clippy e builds; `git diff --check` passou. Sem validação macOS ou publicação.
  Ferramentas seguem inertes; reordenação operacional IPC/CLI permanece pendente.
- **Verificado no Linux — reordenação IPC/CLI:** adicionar comando de movimento com CAS e feed opt-in v2
  que represente remoções e movimentos sem modificar feeds anteriores. Testar eventos, paginação,
  reconexão e CLI real passaram em Linux; sequência obsoleta falha sem saída e feeds anteriores
  continuam falhando fechado em movimento; testes cobrem sem alteração e alvo ausente. `make verify`
  passou: 27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e builds; `git diff --check` passou.
  TUI ainda não oferece reordenação e socket não autentica presença humana; sem tools, macOS ou
  publicação. Edição persistente segue pendente.
- **Verificado no Linux — edição de storage PD-04:** operação para texto/seleção de mensagem
  ainda na fila, com CAS, validação, replay e schema v17; identidade/origem preservadas. APIs recebem
  edição emprestada para que chamador mantenha texto em caso de conflito. Feeds existentes falham
  fechado em evento novo; IPC/CLI de edição e UX de recuperação permanecem pendentes. 175 testes de
  storage passaram, incluindo replay, corrida e migração sintética; IPC real confirmou falha fechada
  nos três feeds. Primeiro `make verify` passou web/Python/Clippy, mas log em `/tmp` ficou truncado
  durante Rust com filesystem cheio. Repetição integral com log em `/run/user/1000` passou: 27 Vitest,
  66 E2E, 11 Python, suites Rust, Clippy e builds; `git diff --check` passou. Snapshot de pausa de item
  editado usa fallback de replay. Sem validação macOS ou publicação; edição operacional permanece pendente.
- **Verificado no Linux — edição IPC/CLI PD-04:** comando opt-in com CAS e feed próprio de edição; CLI lê
  JSON de arquivo explícito, sem alterar ou imprimir rascunho, mantendo-o disponível após conflito.
  Arquivo regular privado, sem symlink e leitura limitada; parser tipado recusa duplicatas. Testes
  IPC e CLI em processo passaram, incluindo edição tardia e preservação do arquivo; feed novo cobre
  edição, remoção e movimento e paginação. `make verify` passou: 27 Vitest, 66 E2E, 11 Python,
  suites Rust, Clippy e builds; `git diff --check` passou. Falha de transporte tem resultado incerto;
  operação não inicia tools e não autentica presença humana. Sem validação macOS ou publicação;
  TUI e intervenção operacional permanecem pendentes. `libc` e `serde` já presentes no lock foram
  adicionados como dependências diretas via Cargo para abertura segura e parsing tipado.
- **Verificado no Linux — histórico de fila na TUI:** consumir feed opt-in de edições/movimentos/remoções,
  sem mostrar conteúdo editado; fallback legado claramente identificado, sem trocar de feed no meio
  da paginação. Testes com daemon/SQLite reais e daemon antigo `9cb6fdd` passaram; 16 testes TUI
  regulares incluem paginação. `make verify` passou: 27 Vitest, 66 E2E, 11 Python, suites Rust,
  Clippy e builds; teste legado é opt-in e passou separadamente; `git diff --check` passou. Não
  habilita tools, não adiciona controles de edição e não foi validado em macOS ou publicado.
- **Verificado no Linux — remoção de fila na TUI:** seletor e confirmação explícita vinculados a ID e
  sequência do snapshot, CAS no daemon; conflitos e resultado de transporte incerto exigem nova
  inspeção, sem retry automático. Teste com daemon/SQLite reais passou para cancelamento, conflito,
  atualização e remoção preservando mensagem ativa. `make verify` passou: 27 Vitest, 66 E2E,
  11 Python, suites Rust, Clippy e builds; `git diff --check` passou. A primeira compilação apontou
  match incompleto, corrigido antes do gate. Transporte incerto não foi simulado em teste; sem tools,
  validação macOS ou publicação. Executor bash; shell de login fish; Docker não usado.
- **Verificado no Linux — resposta perdida na remoção da TUI:** simular commit SQLite seguido de perda da
  resposta IPC; verificar ausência de retry automático, bloqueio até refresh e estado recuperado.
  Teste sintético passou usando cliente IPC real, servidor simulado, SQLite e reconexão ao daemon
  real; sem iniciar trabalho ou tools. `make verify` passou: 27 Vitest, 66 E2E, 11 Python, suites
  Rust, Clippy e builds; `git diff --check` passou. Não cobre todas as falhas de transporte, macOS
  ou publicação. Executor bash; shell de login fish; Docker não utilizado.
- **Verificado no Linux — minimizar conteúdo no histórico da TUI:** evitar renderização automática de texto
  e seleção em eventos de enfileiramento, tanto no feed atual quanto no legado. `QueuedMessage::Debug`
  já ocultava esses campos; exibição explícita por ID remove dependência dessa implementação e melhora
  identificação. Teste IPC/SQLite com marcadores sintéticos e conversão do feed legado passaram;
  `make verify` passou (27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e builds), assim como
  `git diff --check`. Detalhes da sessão e payloads IPC continuam separados e podem conter texto;
  sem validação macOS ou publicação. Executor bash; login fish; Docker não utilizado.
- **Verificado no Linux — motivo de pausa após refresh na TUI:** verificar e corrigir preservação de motivo
  antigo ao substituir snapshot por atualização manual ou após operação. Comparar sequência e falhar
  como desatualizado/indisponível. Regressão IPC/SQLite falhou antes e passou após correção; teste de
  desconexão incluído. `make verify` passou: 27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e
  builds; `git diff --check` passou. Sem execução, tools, validação macOS ou publicação; executor
  bash, login fish, Docker não utilizado.
- **Verificado no Linux — reordenação da fila na TUI:** seleção da mensagem e destino com confirmação,
  sequência esperada e atualização obrigatória após conflito ou resultado incerto. Preservar trabalho
  ativo, não iniciar tools. Teste IPC/SQLite passou para cancelamento, movimento e conflito; resultado
  incerto ainda não foi simulado para movimento. `make verify` passou: 27 Vitest, 66 E2E, 11 Python,
  suites Rust, Clippy e builds; `git diff --check` passou. Primeira compilação detectou braço de match
  no local incorreto, corrigido antes do gate. Sem validação macOS ou publicação; executor bash,
  login fish, Docker não utilizado.
- **Verificado no Linux — invalidar motivo de pausa em conflito de fila:** verificar se conflitos ou perda de
  resposta de remoção/movimento deixam o motivo anterior com aparência de atual; exigir refresh e
  sinalizar desatualização. Regressão com remoção falhou antes; testes de conflito em remoção e
  movimento e resposta perdida na remoção passaram após correção. `make verify` passou: 27 Vitest,
  66 E2E, 11 Python, suites Rust, Clippy e builds; `git diff --check` passou. Perda de resposta no
  movimento não foi simulada; sem tools, validação macOS ou publicação. Executor bash, login fish.
- **Verificado no Linux — resposta perdida na reordenação da TUI:** testar commit SQLite seguido de perda da
  resposta IPC, bloqueio de mutações e recuperação por refresh sem retry; fixture sintética limitada,
  sem iniciar trabalho ou tools. Teste com cliente IPC real, servidor simulado e SQLite passou;
  reconexão ao daemon real confirmou ordem e sequência. `make verify` passou: 27 Vitest, 66 E2E,
  11 Python, suites Rust, Clippy e builds; `git diff --check` passou. Não cobre todas as falhas de
  transporte, macOS ou publicação; executor bash, login fish, Docker não utilizado.
- **Verificado no Linux — identidade de evento SSE:** testar divergência entre `event` explícito e `type`
  no JSON do provider; recusar ambiguidade sem conectar inferência ou tools. Preservar compatibilidade
  com evento genérico e payload sem tipo; regressão HTTP local falhou antes e 53 testes do adapter
  passaram depois. `make verify` passou (27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e builds),
  bem como `git diff --check`. Compatibilidade com provider real não foi medida; sem tools, macOS ou
  publicação. Executor bash, login fish, Docker não utilizado.
- **Verificado no Linux — filtro de conteúdo no catálogo do provider:** impedir que nome ou ID de modelo
  listado contenha os cinco marcadores PEM já recusados nas demais fronteiras. Teste HTTP sintético
  falhou antes; após correção passaram 54 testes do adapter, com escape JSON e os cinco marcadores.
  `make verify` passou: 27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e builds; `git diff --check`
  passou. Não classifica segredos em geral nem conecta provider, contexto ou tools. Sem validação
  macOS ou publicação; executor bash, login fish, Docker não utilizado.
- **Verificado no Linux — tipo JSON inválido em SSE:** diferenciar `type` ausente de `type` presente não
  textual; recusar payload malformado antes de interpretar evento ou texto, mantendo suporte ao tipo
  ausente. Regressão HTTP local falhou antes; 55 testes do adapter passaram depois, incluindo fallback
  válido sem `type`. `make verify` passou (27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e builds),
  assim como `git diff --check`. Provider e tools não conectados ao runtime; compatibilidade remota,
  macOS e publicação não verificadas. Executor bash, login fish, Docker não utilizado.
- **Verificado no Linux — minimizar dados no histórico em memória da TUI:** converter eventos enfileirados
  dos feeds completo e legado para ID, sem manter texto ou seleção na lista de histórico. Testar ambos
  os caminhos e IPC real; regressão falhou antes e 22 testes TUI passaram depois, além do teste opt-in
  de fallback com daemon antigo. Primeira compilação após alteração revelou empréstimo inválido em
  teste, corrigido. Snapshots e payloads IPC seguem contendo dados; não há garantia de limpeza segura
  da memória liberada. `make verify` passou (27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e
  builds); `git diff --check` passou. Sem tools, validação macOS ou publicação; executor bash, login
  fish, Docker não utilizado.
- **Verificado no Linux — orçamento de contexto isolado (Delivery 5):** implementar checagem aritmética
  fail-closed do input integral informado pelo chamador, com reserva de saída explícita; estimativa
  não comprovada não autoriza declarar que cabe. Sem tokenizer, provider, arquivos, compactação ou
  execução. Três testes unitários passaram para limites, overflow e contagem não verificada;
  `make verify` passou (27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e builds) e `git diff
--check` passou. A exatidão/limite superior é declarada pelo chamador, não autenticada; não
  conclui Context Engine nem autoriza envio de contexto. Sem macOS ou publicação; executor bash,
  login fish; Docker não utilizado.
- **Verificado no Linux — histórico da fila na CLI:** consulta opt-in paginada usando feed de edições;
  retornar somente IDs, tipos e cursores, sem texto/seleção, e preservar contrato `show` legado.
  Teste CLI/daemon/SQLite reais passou com paginação e metadados de edição, movimentos e remoção;
  teste opt-in contra daemon `9cb6fdd` confirmou erro sem JSON. Primeiro `make verify` falhou na
  formatação do registro; após correção passou com 27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy
  e builds; `git diff --check` passou. Não executa trabalho ou tools; histórico filtrado não substitui
  auditoria completa. Sem macOS ou publicação; executor bash, login fish, Docker não utilizado.
- **Verificado no Linux — resultados no histórico de fila (PD-04):** incluir conclusão e pausa sem inferir
  associação não representada no IPC. O IPC atual representa falha/validação incompleta como pausa
  sem ID ou motivo; expectativa inicial de obter esse motivo pelo feed falhou e foi corrigida para
  preservar a limitação. Teste CLI/daemon/SQLite passou para conclusão, pausa e paginação; `make verify`
  passou (27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e builds) e `git diff --check` passou.
  `pause-reason` é separada e mostra apenas o motivo atual. Sem tools, macOS ou publicação; executor
  bash, login fish, Docker não utilizado.
- **Verificado no Linux — feed IPC opt-in de pausas por resultado:** derivar ID ativo no instante da pausa
  por replay transacional do prefixo histórico, não pelo snapshot atual nem pelo último evento sem
  validação. Preservar feeds existentes, cursores e ausência de motivo em pausas comuns; testar
  paginação, recovery, corrupção e associação histórica. Testes de protocolo, SQLite e daemon real
  passaram; teste opt-in contra daemon antigo confirmou rejeição do pedido. `make verify` passou
  (27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e builds); `git diff --check` passou. Custo de
  replay cresce com histórico; não medido sob carga. Sem execução, tools, macOS ou publicação; CLI/TUI
  ainda usam feeds anteriores. Executor bash, login fish, Docker não utilizado.
- **Verificado no Linux — pausas históricas na CLI:** `queue-history` oferece opção explícita para o feed novo,
  preservando saída padrão, sem fallback silencioso ou exposição de texto/seleção. Validar associação
  por cursor, pausas comuns, daemon antigo e paginação passaram em testes Linux. `make verify` passou
  (27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e builds), assim como `git diff --check`. Custo
  de replay do prefixo não medido sob carga; TUI ainda usa feed anterior. Sem tools, macOS ou publicação;
  executor bash, login fish, Docker não utilizado.
- **Verificado no Linux — pausas históricas na TUI:** priorizar feed opt-in de pausas e sinalizar fallback
  para histórico de edição ou legado; manter feed estável entre páginas, sem renderizar texto. Testar
  associação histórica e paginação com IPC/SQLite reais; 24 testes TUI passaram. Fallback intermediário
  testado com função simulada e fallback legado com daemon antigo real. Primeira compilação falhou por
  import ausente no teste, corrigido. Primeiro `make verify` parou no Clippy por empréstimo desnecessário
  no teste; corrigido. Repetição de `make verify` passou (27 Vitest, 66 E2E, 11 Python, suites Rust,
  Clippy e builds); `git diff --check` passou. Custo de replay não medido sob carga; sem tools, macOS
  ou publicação. Executor bash, login fish, Docker não utilizado.
- **Verificado no Linux — resultado incerto na CLI de fila:** orientar inspeção antes de retry em falha de
  transporte ou resposta incompatível de `queue-remove`/`queue-move`; testar commit SQLite seguido de
  resposta perdida ou incompatível via binário real e servidor IPC sintético. Regressão falhou antes;
  quatro cenários passaram após correção, sem retry automático ou saída de sucesso. `make verify` passou
  (27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e builds); `git diff --check` passou. Não cobre
  todas as falhas de transporte; sem execução, tools, macOS ou publicação. Executor bash, login fish,
  Docker não utilizado.
- **Em andamento — edição de fila na TUI:** seletor, edição de texto com seleção original preservada,
  confirmação CAS e retenção do rascunho em memória após conflito/resposta incerta. Exigir refresh
  antes de nova tentativa e confirmação explícita para reenfileirar; cancelamento deve ser explícito.
  Esta fatia não oferece edição da seleção e não promete sobrevivência do rascunho a crash/saída;
  testes e gate pendentes, sem tools ou execução de trabalho.
  Retomada: adicionados tratamento de teclas e renderização preliminares; `cargo check -p
carapanan-cli --locked` passou no Linux com dois avisos de código não utilizado porque a entrada
  permanece desabilitada. A funcionalidade permanece **sem atalho de entrada**:
  recuperação ainda não apresenta snapshot para inspeção e falta testar sucesso, conflito, corrida,
  refresh falho, commit com resposta perdida/incompatível e reenfileiramento. Não está pronta para
  uso; não foi executado `make verify` após essas mudanças. Próxima ação: implementar inspeção real
  no recovery, testes IPC/SQLite e somente então habilitar a entrada e rodar o gate completo.
  Novo avanço: refresh abre inspeção rolável do snapshot antes das opções de reedição ou
  reenfileiramento. `cargo test -p carapanan-cli edit_conflict_retains_draft_until_snapshot_inspection
--locked` passou com daemon/SQLite reais: conflito preservado, inspeção, edição CAS e seleção
  original. A entrada continua desabilitada; respostas perdidas/incompatíveis e reenfileiramento
  ainda não foram testados; `make verify` não executado nesta revisão.
  Teste adicional `lost_edit_response_retains_draft_and_allows_explicit_requeue_after_inspection`
  passou: servidor IPC simulado grava edição em SQLite e perde resposta; sem retry, rascunho retido,
  refresh no daemon real e reenfileiramento confirmado preservam seleção e trabalho ativo. Ainda
  faltam resposta incompatível e perda de resposta do próprio reenfileiramento; atalho desabilitado.
  `uncertain_requeue_retains_draft_and_never_retries` passou para commit seguido de resposta perdida
  ou incompatível, usando IPC simulado e SQLite, com inspeção posterior via daemon real; mantém texto,
  seleção e mensagem ativa sem retry. A entrada continua desabilitada: falta verificar resposta
  incompatível da edição, falha do refresh e corrida com início, e executar `make verify`.
  Testes direcionados passaram para resposta incompatível após commit da edição e para corrida com
  início seguida de falha de refresh: mensagem ativa e rascunho preservados, sem reenfileiramento
  antes de refresh. O gate integral continua pendente; entrada ainda desabilitada.
  Gate anterior à habilitação passou após formatar este registro e marcar temporariamente código
  inacessível para o Clippy; a marcação foi removida e o atalho `i` habilitado. Gate após habilitação
  passou após corrigir regressão de truncamento do rodapé no primeiro teste: 27 Vitest, 66 E2E,
  11 Python, suites Rust, Clippy e builds. Retenção somente em memória; seleção original não é
  editável. Sem validação macOS ou publicação.
- **Verificado no Linux — avisos visíveis na edição da TUI:** rascunhos longos podem ocultar confirmação,
  aviso de duplicação e erro no popup limitado. Priorizar orientações/erros antes do texto; testar
  renderização real em terminal simulado. Regressão 80×24 falhou antes e passou depois; não resolve
  navegação em textos longos ou terminais menores. `make verify` passou: 27 Vitest, 66 E2E, 11 Python,
  suites Rust, Clippy e builds; `git diff --check` passou. Sem alterar persistência ou habilitar tools;
  sem validação macOS ou publicação.
- **Verificado no Linux — descoberta de comandos da TUI:** testar se o rodapé em 80 colunas anuncia tanto
  edição quanto resume; evitar truncamento sem remover ações. Regressão com daemon e renderização
  simulada em 80×24 falhou antes e passou com rodapé de duas linhas. `make verify` passou (27 Vitest,
  66 E2E, 11 Python, suites Rust, Clippy e builds); `git diff --check` passou. Sem alterações de estado
  ou tools, validação macOS ou publicação. Terminais menores ainda podem truncar.
- **Verificado no Linux — diagnóstico do compositor da TUI:** evitar que `Debug` de diálogos e rascunhos
  inclua texto ou seleção digitados. Regressão com marcadores sintéticos falhou antes e passou após
  ocultar campos em `Debug` de diálogos e `QueueDraft`. `make verify` passou (27 Vitest, 66 E2E,
  11 Python, suites Rust, Clippy e builds); `git diff --check` passou. Não implica exposição anterior
  comprovada, classificação geral de segredos ou proteção das demais saídas; sem macOS ou publicação.
- **Verificado no Linux — prefixo PEM incompleto em saída capturada:** verificar na fronteira real de coleta
  de pipes, com subprocesso sintético limitado, que stdout ou stderr terminando em prefixo conhecido
  não produz relatório com qualquer dos fluxos. Não é classificação geral de segredos; sem habilitar
  tools no produto. Teste direcionado passou em ambos os fluxos; `make verify` passou (27 Vitest,
  66 E2E, 11 Python, suites Rust, Clippy e builds), assim como `git diff --check`. Sem validação macOS
  ou publicação.
- **Verificado no Linux — privacidade no diagnóstico de conta:** ocultar identificadores e e-mail no `Debug`
  de `AccountSummary`, preservando campos e saída explícita da CLI. Regressão com dados sintéticos
  falhou antes e passou depois; gate pendente. Não implica exposição real comprovada nem classificação
  geral de segredos. Primeiro `make verify` passou web e Python, mas Clippy rejeitou posição do módulo
  de teste; reposicionado, repetição de `make verify` passou (27 Vitest, 66 E2E, 11 Python, suites
  Rust, Clippy e builds), assim como `git diff --check`. Sem validação macOS ou publicação.
- **Verificado no Linux — validação defensiva da saída do guardian:** recusar, também no receptor do
  relatório capturado, marcadores PEM conhecidos ou prefixos incompletos relevantes nos tails
  recebidos. Regressão em relatório serializado falhou antes e passou depois; testes de coleta com
  subprocessos sintéticos também passaram. Não autentica o guardian nem classifica outros segredos;
  bytes já passaram pelo pipe privado. `make verify` passou (27 Vitest, 66 E2E, 11 Python, suites
  Rust, Clippy e builds); `git diff --check` passou. Sem conectar tools, validação macOS ou publicação.
- **Verificado no Linux — marcador PEM dividido entre mensagens ao provider:** rejeitar marcador conhecido
  reconstruído pela concatenação lógica de mensagens antes da conexão HTTP. Teste com servidor local
  e dados sintéticos; pode recusar conteúdo benigno dividido entre mensagens e não classifica outros
  segredos. Regressão abriu conexão e expirou antes; passou após correção para todos os pontos de
  divisão dos cinco marcadores. `make verify` passou (27 Vitest, 66 E2E, 11 Python, suites Rust,
  Clippy e builds); `git diff --check` passou. Provider segue desconectado da jornada de sessões;
  sem validação macOS ou publicação.
- **Verificado no Linux — navegação do rascunho longo na TUI:** permitir percorrer visualmente o texto em
  popup limitado mantendo confirmação e avisos fixos; não alterar texto, seleção ou persistência.
  Teste de teclado e renderização 80×24 passou, mantendo texto e aviso de duplicação; proteção PEM
  segue aplicada à prévia completa. `make verify` passou (27 Vitest, 66 E2E, 11 Python, suites Rust,
  Clippy e builds); `git diff --check` passou. Edição ainda ocorre no final do texto; sem tools,
  validação macOS ou publicação.
- **Verificado no Linux — cursor no rascunho da TUI:** permitir edição no meio do texto por posição Unicode,
  preservando CAS, seleção e retenção em erro. Testes de teclado/renderização com escalares multibyte
  e de gravação após conflito com daemon/SQLite passaram. Caracteres combinantes são tratados por
  escalares, não grafemas; prévia não acompanha automaticamente o cursor. `make verify` passou
  (27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e builds); `git diff --check` passou. Sem tools,
  validação macOS ou publicação.
- **Verificado no Linux — marcador PEM na ordem efetiva do provider:** verificar se a separação de mensagens
  de sistema e entrada deixa passar marcador dividido entre mensagens do mesmo grupo mas intercaladas
  por outro grupo. Regressão HTTP local abriu conexão antes; após correção teste passou para ambos os
  grupos e todas as divisões dos cinco marcadores, sem conectar. `make verify` passou (27 Vitest,
  66 E2E, 11 Python, suites Rust, Clippy e builds); `git diff --check` passou. Pode haver falsos
  positivos; não classifica outros segredos nem conecta contexto real ou tools. Cursor visual e
  validação macOS pendentes; sem publicação.
- **Verificado no Linux — prefixo PEM incompleto ao enviar ao provider:** recusar prefixo relevante dos
  cinco marcadores quando permanece no fim da concatenação das mensagens, antes de abrir conexão;
  teste local de todas as posições relevantes falhou antes e passou após correção; marcador de chave
  pública segue aceito. Pode recusar texto legítimo; não é classificação geral nem protege prefixos
  em outras posições. `make verify` passou (27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e
  builds); `git diff --check` passou. Sem tools, contexto real, validação macOS ou publicação.
- **Verificado no Linux — controles bidirecionais em `show --json`:** escapar esses caracteres na saída JSON
  sem alterar o valor decodificado; regressão com CLI/daemon/SQLite reais falhou antes e passou depois.
  Teste cobre controles conhecidos e sequência literal escapada. Não redige dados, não cobre outros
  comandos JSON nem classifica segredos. `make verify` passou (27 Vitest, 66 E2E, 11 Python, suites
  Rust, Clippy e builds); `git diff --check` passou. Sem tools, validação macOS ou publicação.
- **Verificado no Linux — controles bidirecionais nos demais JSON da CLI:** aplicar o mesmo escape sem mudar
  valores decodificados a `queue-history`, sessões, atenção, revisão, pausa e contas. Verificar histórico
  com CLI/daemon/SQLite reais e helper, sem alegar redação de segredos. Regressão do histórico falhou
  antes e passou para os dois feeds; helper foi testado em JSON compacto e indentado. `make verify`
  passou (27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e builds); `git diff --check` passou.
  Sem tools, validação macOS ou publicação.
- **Verificado no Linux — inspeção textual da fila na CLI:** exibir IDs e ordem de mensagens enfileiradas e
  ID ativo em `show`, sem texto/seleção e com escape de controles; manter `show --json`. Testar CLI,
  daemon e SQLite reais, incluindo controle direcional sintético: teste falhou antes e passou depois.
  `make verify` passou (27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e builds); `git diff --check`
  passou. Sem tools, macOS ou publicação. IDs escapados são representação visual, não necessariamente
  argumentos copiáveis literalmente; JSON preserva valores decodificados.
- **Verificado no Linux — seleção no editor de fila da TUI:** editar perfil, modo, autonomia, provider,
  modelo e variante como parte do mesmo rascunho do texto; confirmar antes de gravar e preservar
  ambos em conflito/resposta incerta. `Ctrl+S` abre etapas pré-preenchidas; confirmação exibe os
  campos como metadados não autorizativos. 33 testes TUI passaram, incluindo validação, conflito e
  resposta perdida/incompatível com seleção alterada; seleção de entrada e preview foram habilitados
  após testes direcionados. `make verify` passou (27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy
  e builds); `git diff --check` passou. Sem execução, tools, validação macOS ou publicação; retenção
  só em memória. Após ampliar o teste de resposta incerta no reenfileiramento para uma seleção
  alterada, o gate integral e `git diff --check` passaram novamente.
- **Verificado no Linux — seleção da fila em terminal real:** ampliar teste PTY existente para `Ctrl+S`,
  edição/confirmação e leitura posterior da sessão persistida com daemon real. Primeiro teste falhou
  ao supor renderização integral em vez de atualizações incrementais; sincronização corrigida. Os dois
  testes PTY passaram duas repetições no Linux, preservando texto, fila e restauração do terminal;
  `make verify` passou (27 Vitest, 66 E2E, 11 Python, suites Rust, Clippy e builds); `git diff --check`
  passou. Após acrescentar verificação explícita de ausência de mensagem ativa, ambos passaram novamente.
  Sem iniciar trabalho ou tools; teste ainda pendente no macOS e sem publicação.
- **Verificado no Linux — acompanhamento visual do cursor:** calcular rolagem usando a quebra real do
  Ratatui, retomando acompanhamento ao editar e permitindo navegação manual por páginas. Regressão
  de rascunho longo falhou antes; 36 testes TUI passaram, incluindo Unicode, redimensionamento,
  scroll manual e prévia PEM protegida. Habilita feature instável `unstable-rendered-line-info` do
  Ratatui já fixado, sem nova crate. `make verify` passou (27 Vitest, 66 E2E, 11 Python, suites Rust,
  Clippy, PTY e builds); `git diff --check` passou. Terminais sem área de prévia não podem mostrar
  cursor; sem tools, validação macOS ou publicação.
- **Verificado no Linux — validação isolada de proposta de compactação (Delivery 5):** exigir exatamente uma
  decisão por item inventariado e manter intactos itens de L0/L1 e marcados essenciais. Sem compactar,
  ler contexto, autorizar ações ou provar semântica do resumo/inventário. Dois testes unitários passaram
  para preservação, duplicidade, omissão e IDs desconhecidos; `make verify` passou (27 Vitest,
  66 E2E, 11 Python, suites Rust, Clippy e builds) e `git diff --check` passou. Sem validação macOS,
  publicação, tools ou integração à jornada.
- **Verificado no Linux — camadas obrigatórias na proposta de compactação:** recusar inventário sem L0 ou L1
  em vez de aceitar vazio ou parcial; isso não verifica conteúdo nem completude das camadas. Regressão
  falhou antes; três testes da primitive passaram após correção. `make verify` passou (27 Vitest,
  66 E2E, 11 Python, suites Rust, Clippy e builds); `git diff --check` passou. Sem ler contexto real,
  compactar ou habilitar tools, validação macOS ou publicação.
- **Em andamento — orientação de consentimento sem interpolação em shell:** `client_id` aceita ASCII
  gráfico e pode conter metacaracteres; remover seu valor do comando sugerido e usar placeholder,
  preservando exibição separada. Verificar com dados sintéticos, sem executar o comando ou acessar
  contas reais. Teste unitário passou em bubblewrap sem rede, com checkout/toolchain/registry só de
  leitura, ambiente mínimo e limites; não executa comando sugerido. Gate completo pendente: namespace
  isolado não permite ativar loopback (`ip link set lo up` retornou operação não permitida), necessário
  ao E2E; não remover isolamento. `make verify-rust` no sandbox passou formatação, testes Python e
  Clippy, mas `cargo test --workspace --locked` parou por falta de espaço no tmpfs de 3 GiB; testes
  restantes e build não foram concluídos. O gate completo não foi executado nesta revisão. Nenhuma
  exploração real foi comprovada. Próxima ação: avaliar armazenamento limitado alternativo sem acesso
  a dados pessoais e sem rede externa; documentar o placeholder e repetir verificações viáveis.
  Retomada em 2026-11-06: HEAD `9cb6fdd`, checkout com alterações locais preservadas; teste direcionado
  repetido no mesmo isolamento passou (1 teste), `git diff --check` passou e orientação documentada no
  plano. Executor bash, login fish; Docker rootless detectado, não utilizado. Gate integral continua
  pendente; o teste direcionado não comprova a exploração nem substitui integração e testes completos.
  Compilação complementar passou em sandbox sem rede: `cargo test --workspace --locked --offline
--no-run`, com `CARGO_PROFILE_TEST_DEBUG=0` e `CARGO_PROFILE_DEV_DEBUG=0`, tmpfs de 3 GiB,
  toolchain 1.99.1 e checkout/registry somente leitura. Não executou testes e não equivale ao perfil
  padrão nem ao gate completo; o loopback continua indisponível. Próxima ação: viabilizar execução dos
  testes locais de rede sem acesso externo e repetir o gate documentado; manter a tarefa parcial.
  Investigação atual: verificar mecanismos locais de namespace e loopback sem instalar software,
  alterar privilégios ou permitir rede externa; validar qualquer alternativa antes de executar testes.
  `unshare --user --map-root-user --net` permitiu ativar apenas `lo` no namespace efêmero; dentro de
  Bubblewrap, TCP local funcionou e conexão a endereço externo de documentação falhou com errno 101
  (sem rota), sem outras interfaces ou rotas. `make verify-rust` nessa rede, com símbolos de
  depuração desativados, passou formatação, testes Python e Clippy, mas a suíte `carapana-sandbox`
  falhou: 49 passaram e 13 falharam, incluindo `UnsafeSource` e expectativas sobre `/var/tmp` e
  probe Bubblewrap. As causas individuais ainda não foram estabelecidas; demais testes e build não
  terminaram. Não é gate padrão nem completo. Próxima ação: investigar as premissas dos testes de
  sandbox nesse namespace sem relaxar isolamento ou validação de origem.
  Diagnóstico por metadados reproduziu duas incompatibilidades: `/`, `/usr`, `/usr/bin` e
  `/usr/bin/true` aparecem com UID 65534 no namespace aninhado, enquanto `runtime_manifest::trusted`
  exige UID 0 em todos os componentes; os testes `system_spec` usam `/usr/bin/true`. Além disso,
  o tmpfs montado em `/var` não contém `/var/tmp`, exigido pelo teste de cgroup. Isso explica esses
  caminhos de falha, mas não comprova individualmente todas as 13 falhas. Um probe Bubblewrap mínimo
  aninhado iniciou com sucesso; a falha do probe do produto continua sem causa confirmada. Não mudar
  propriedade ou enfraquecer a validação para simular confiança. Próxima ação: investigar um ambiente
  isolado com propriedade genuinamente verificável e `/var/tmp` efêmero, e diagnosticar o probe real.
  Reteste direcionado com `/var/tmp` criado somente no tmpfs isolado passou: teste de cgroup 1/1;
  isso não resolve nem valida os testes de origem ou o probe. Nenhum código de segurança foi alterado.
  Probe real reproduzido com `CARAPANA_REQUIRE_BUBBLEWRAP=1`: falhou explicitamente com
  `Err(UnsafeBackend)`. No namespace, `/usr/bin/bwrap` e `/usr/bin/true` aparecem com UID 65534;
  `validate_backend` exige UID 0 antes de executar o probe. `/var/tmp` efêmero aparece com UID 0.
  Isso confirma a rejeição no início do probe, não o funcionamento posterior de seu enforcement.
  Mapear o root do host ou copiar binários para fazê-los parecer confiáveis não é uma alternativa
  equivalente autorizada; segue pendente encontrar ambiente isolado com propriedade verificável.
  Investigação do mapeamento: `uid_map` do namespace sem privilégio contém apenas `0 1000 1`,
  portanto o UID 0 do host não está mapeado; `/usr/bin/true` aparece como 65534. Não se tentou
  acrescentar mapeamento privilegiado. `cargo test -p carapana-openai --locked --offline` passou
  no sandbox com loopback local e símbolos de depuração desativados: 59 testes, nenhum falhou.
  Essa verificação independente não substitui testes de runtime nem o gate do repositório.
  `cargo test -p carapanan-cli --bin carapanan --locked --offline` passou no mesmo isolamento com
  símbolos de depuração desativados: 51 passaram, dois testes de daemon legado foram ignorados por
  exigirem binário v3 independente. Sem ativar tools; não equivale ao gate integral nem à validação
  macOS. Próxima ação: continuar entrega independente sem depender do gate de autenticação humana;
  investigar ambiente que preserve propriedade genuína dos executáveis para a suíte de sandbox.
  Integração `daemon_process` no namespace com loopback isolado: primeira execução 25 passaram e
  uma falhou porque arquivo com modo 000 apareceu como `changed`, não `unreadable`. Probe confirmou
  que o processo tinha capacidades efetivas e conseguia ler fixture modo 000. Com `--cap-drop ALL`,
  o probe confirmou que não conseguia ler e a suíte repetida passou 26/26. Debug symbols desativados;
  não valida propriedade dos executáveis nem substitui o gate integral. Nenhuma implementação nova
  desta rodada; continuar com entrega independente e investigação de propriedade genuína.
  Retomada seguinte: examinados novamente gates pendentes e fronteira de saída do login; nenhuma nova
  alteração funcional foi considerada validada nesta revisão. O namespace sem privilégios não mapeia
  UID 0 do host, e fabricar propriedade root em cópia de executáveis não exercitaria a mesma fronteira
  de confiança. Falta ambiente isolado que preserve propriedade real; não contornar os checks. Próxima
  ação do agente: identificar entrega funcional independente com teste de ponta a ponta e executar as
  verificações possíveis; decisão de confiança da sessão para approvals segue com produto/operador.
- **Em andamento — limite de rolagem na revisão da fila:** impedir que `PgDn` avance além da última
  página da prévia e oculte todo o conteúdo; preservar texto, seleção e confirmação. Regressão em
  terminal simulado falhou antes e passou após limitar pela quebra real do Ratatui. No sandbox sem
  rede externa e sem capacidades, suíte do binário CLI passou 52 testes, com dois ignorados por
  falta do daemon legado montado; símbolos de depuração desativados. Gate `make verify` e macOS
  pendentes; não ativa tools nem altera persistência. Próxima ação: testar em PTY e completar gate.
  Teste PTY com daemon real passou: rascunho longo, avanço além da última página, redimensionamento,
  descarte explícito, texto persistido sem mudança e restauração do terminal. A primeira tentativa
  falhou por busca de frase inteira em renderização incremental; sincronização ajustada, suíte PTY
  passou 3/3 em sandbox sem rede externa e capacidades, com debug symbols desativados. `make verify`
  e macOS seguem pendentes; não comprova integração de tools ou o gate geral de conteúdo.
- **Em andamento — feedback para rascunho vazio na TUI:** explicar por que um texto vazio não pode
  avançar à confirmação, mantendo seleção e rascunho; limpar o aviso quando a edição se tornar válida.
  Regressão falhou antes e passou após a alteração. Suíte do binário CLI no sandbox sem rede externa
  e sem capacidades passou 53 testes; dois testes de daemon legado foram ignorados por falta do
  binário montado. Símbolos de depuração desativados; PTY, `make verify` integral e macOS pendentes.
  Sem iniciar trabalho ou conectar tools; não altera o gate geral de conteúdo.
  PTY com daemon real passou: aviso visível após esvaziar, revisão após inserir texto, descarte,
  fila original preservada e terminal restaurado; suíte PTY 4/4 no sandbox isolado. Gate integral
  e macOS continuam pendentes. Próxima ação: continuar entrega funcional independente autorizada.
- **Verificação parcial — persistência:** `cargo test -p carapana-storage --lib --locked --offline`
  passou 178 testes no sandbox com loopback isolado, capacidades removidas e debug symbols desativados.
  Não executou testes de integração storage, não integra contexto, tools ou approvals e não substitui
  o gate integral. Nenhuma entrega funcional nova nesta etapa. Escolha da fronteira de confiança
  humana continua com o operador; buscar próxima jornada independente sem inventar decisões.
- **Em andamento — correlação de eventos de fila na CLI textual:** `show --events-after` deve exibir
  o ID escapado dos eventos de enfileiramento sem mostrar texto ou seleção. Testar CLI/daemon/SQLite
  reais, incluindo controles direcionais. Regressão falhou antes; primeira compilação da correção
  falhou por referência não qualificada ao tipo, corrigida; suíte de integração passou 26/26 em
  sandbox offline com capacidades removidas e debug symbols desativados. `rustfmt --check` dos
  arquivos alterados passou. Gate integral e macOS pendentes; não altera JSON, histórico ou execução.
  `pnpm --config.verify-deps-before-run=false format:check` passou no sandbox offline após formatar
  somente este registro: Biome verificou 36 arquivos e Prettier aprovou os arquivos correspondentes.
  A primeira tentativa usou Corepack e falhou sem rede; a segunda identificou este registro fora do
  formato e tentou verificar dependências no checkout somente de leitura. Não houve instalação.
  Esta etapa não equivale ao `make verify` completo nem autoriza tools.
- **Em andamento — estado de revalidação no `show` textual:** expor o sinal persistido de recuperação
  separadamente da incerteza de trabalho ativo; testar sessão recuperada e pausada comum via CLI,
  daemon e SQLite reais, sem mudar estado ou iniciar trabalho. Regressão falhou antes; a suíte de
  integração passou 26/26 em sandbox offline com capacidades removidas e debug symbols desativados.
  `rustfmt --check` dos arquivos alterados passou; gate completo e macOS continuam pendentes.
- **Bloqueio de produto — origem das aprovações:** o plano exige autenticar decisões humanas antes de
  conectar tools, mas a escolha entre confiar na sessão local e resistir a processos hostis do mesmo
  UID não foi aprovada. Responsável: operador/produto. Próxima ação: obter a decisão de ameaça antes de
  implementar ou alegar autenticação; nenhum filtro PEM resolve esse bloqueio. As verificações e
  entregas independentes seguem possíveis, sem inferir autorização para ativar tools.
- **Em andamento — histórico de fila textual na CLI:** adicionar `queue-history --text` para ler uma
  página de metadados sem texto/seleção, com IDs escapados e cursor explícito. JSON continua padrão;
  regressão falhou antes da opção existir. Ambos os feeds, página vazia, cursor entre páginas,
  movimentos, outcomes, IDs direcionais e estado persistido foram testados com CLI/daemon/SQLite;
  suíte passou 26/26 no sandbox offline com capacidades removidas e símbolos de debug desativados.
  Não ativa tools; `make verify` integral e validação macOS permanecem pendentes.
- **Em andamento — filtrar histórico por mensagem:** permitir consulta por ID exato na página já
  retornada, em JSON ou texto e nos dois feeds. Cursor e `has_more` devem refletir a página original,
  inclusive sem correspondências; pausas sem ID não entram no filtro. Teste CLI/daemon/SQLite falhou
  antes da opção e passou depois; suíte de integração passou 26/26 em sandbox offline, sem capacidades
  e com símbolos de debug desativados. Filtra pelo ID principal, não por referência de destino de
  movimento; não altera persistência. Sem execução ou tools. Gate integral e macOS pendentes.
- **Em andamento — instante no histórico textual:** exibir `occurred_at_ms` de cada evento, já presente
  no contrato JSON, sem mudar paginação ou expor texto/seleção. Verificar CLI/daemon/SQLite reais;
  regressão falhou antes e passou depois; suíte de integração passou 26/26 no sandbox offline sem
  capacidades, com símbolos de debug desativados. `rustfmt --check` inicialmente apontou formatação
  deste trecho, corrigida sem mudança funcional; `git diff --check` passou. Sem iniciar trabalho, tools
  ou provider; `make verify` integral e macOS pendentes.
- **Em andamento — destino de movimento no histórico textual:** mostrar explicitamente `destination=end`
  quando o evento representa movimento ao fim; não alterar JSON nem inferir destino em outros tipos.
  Regressão falhou antes e passou depois; movimentos antes de um ID e para o fim passaram na suíte
  CLI/daemon/SQLite (26/26) em sandbox offline sem capacidades, com debug symbols desativados.
  `rustfmt --check` passou; gate integral e macOS pendentes. Sem iniciar tools.
- **Em andamento — cancelar apenas seleção no editor de fila:** `Ctrl+X` durante edição da seleção
  deve restaurar a seleção existente ao abrir essa etapa, preservar texto/cursor e voltar ao editor;
  não descartar o rascunho nem gravar no daemon. Regressão falhou antes e passou depois; teste cobre
  erro de campo, Debug redigido e restauração da seleção previamente editada após conflito com daemon
  e SQLite. Suíte CLI passou 54 testes, dois de daemon legado ignorados; PTY com daemon real passou
  5/5, persistindo texto com seleção restaurada e terminal restaurado. Sandbox offline sem capacidades,
  símbolos de debug desativados. Ao testar, foram corrigidos dois inicializadores de `QueueHistory`
  que não compilavam após as opções anteriores; testes legados continuam não executados. Sem tools;
  `make verify` integral e macOS continuam pendentes.
- **Em andamento — resultado incerto de `queue`:** não relatar sucesso para resposta incompatível ou
  de outra sessão; orientar inspeção antes de repetir em falha de transporte, sem retry automático.
  CLI implementada: suíte `daemon_process` passou 28/28 em sandbox offline sem capacidades e com
  debug symbols desativados, incluindo commit seguido de resposta perdida, incompatível, sessão errada,
  ID vazio ou erro e cenário com trabalho ativo. A primeira execução da suíte falhou numa expectativa
  antiga de sessão pausada; corrigida antes da execução final. Gate integral e macOS pendentes.
  **Lacuna anterior na TUI:** `submit_queue_message` retornava a `Confirm` após falha ou resposta
  incompatível, permitindo reenvio sem inspeção; também afirmava que a sessão permanecia pausada e
  aceitava ID vazio. A evidência da CLI, por si só, não comprova a TUI.
  Retomada: TUI implementada com recuperação que retém o rascunho, exige refresh e exibe o snapshot
  antes de confirmação explícita com aviso de duplicação; sucesso não afirma que a sessão está pausada.
  Teste com SQLite real e IPC sintético cobre commit seguido de resposta perdida, incompatível, sessão
  errada, ID vazio e erro: envio adicional bloqueado antes da inspeção e rascunho preservado. A suíte
  do binário CLI passou 55 testes, com dois legados ignorados, no sandbox offline sem capacidades e com
  debug symbols desativados. Teste PTY com daemon e SQLite reais usa proxy IPC local para descartar a
  primeira resposta depois do commit: `y` não reenvia antes do refresh, snapshot mostra duas mensagens,
  confirmação explícita alerta sobre duplicação e o reenvio preserva texto e seleção. Terminal restaurado;
  suíte PTY passou 6/6 duas vezes no sandbox offline sem capacidades, debug symbols desativados.
  As primeiras tentativas do novo teste falharam por sincronização com renderização incremental e
  limpeza do socket do proxy; harness ajustado. macOS e `make verify` integral continuam pendentes;
  teste não comprova idempotência nem autoriza iniciar tools.
- **Em andamento — descarte explícito após envio incerto:** evitar aprisionar a TUI quando o daemon
  está indisponível. `Esc` deve oferecer descarte confirmado, preservando o rascunho caso o operador
  cancele; não deve permitir reenvio sem inspeção nem afirmar que a primeira operação falhou.
  Implementado; testes unitários cobrem confirmação de descarte e cancelamento preservando o rascunho,
  e teste PTY cancela o descarte antes de inspecionar e confirmar reenvio. Suíte CLI passou 56 testes,
  dois legados ignorados; PTY passou 6/6 no sandbox offline sem capacidades e com debug symbols
  desativados. Duas tentativas PTY anteriores falharam por expectativas de texto do rodapé e da
  renderização incremental; sincronização corrigida. Gate integral e macOS pendentes; sem tools.
- **Em andamento — criação de sessão CLI com resultado incerto:** orientar inspeção antes de repetir
  quando uma resposta pode ter sido perdida após a gravação; rejeitar confirmação sem ID, sem expor
  o caminho do workspace ou fazer retry. Regressão falhou antes da correção e passou depois; teste
  do cliente real com IPC sintético e SQLite cobre commit seguido de resposta perdida, incompatível,
  ID vazio ou erro, e ausência de retry. Suíte `daemon_process` passou 29/29 no sandbox offline sem
  capacidades com debug symbols desativados. Não inicia provider ou tools. A TUI é uma fronteira
  separada e não está coberta por esta fatia; `make verify` integral e macOS pendentes.
- **Em andamento — criação TUI com resposta incerta:** preservar o caminho em memória, bloquear
  novo envio até atualizar e inspecionar a lista de sessões e exigir confirmação com aviso de
  duplicação. Teste com IPC sintético e SQLite cobre commit seguido de resposta perdida, incompatível,
  ID vazio ou erro, sem retry antes da inspeção; falha de refresh conserva o caminho e mantém bloqueio.
  Primeira compilação detectou `match` não exaustivo de renderização; corrigido. Suíte CLI passou
  57 testes, dois legados ignorados; PTY existente passou 6/6, mas não cobre esta nova jornada. Sandbox
  offline sem capacidades, debug symbols desativados. Teste PTY com daemon/SQLite reais e proxy IPC
  descarta a resposta de criação após commit: não há retry antes da atualização/inspeção; confirmação
  explícita envia o mesmo caminho e cria outra sessão pausada. Suíte PTY passou 7/7; primeira tentativa
  do novo teste falhou por renderização incremental do título e sincronização foi ajustada. `make verify`
  e macOS pendentes; sem iniciar tools nem expor caminho no erro. A lista de sessões não prova
  correspondência do workspace; confirmação de retry pode criar duplicatas.
- **Em andamento — preservação do rascunho de nova mensagem:** `Esc` ou `n` na confirmação deve
  pedir confirmação antes de descartar texto, campo em edição e seleção; recusar o descarte restaura
  exatamente a etapa anterior, sem IPC ou início de trabalho. Teste unitário cobre campo parcial,
  seleção, confirmação/cancelamento e Debug redigido; suíte CLI passou 58 testes, dois legados
  ignorados. PTY com daemon real cancelou o descarte de texto parcial e verificou texto e seleção
  posteriormente gravados; suíte PTY passou 7/7. Sandbox offline sem capacidades, debug symbols
  desativados. Não foi feita regressão vermelha antes da implementação; gate integral e macOS pendentes.
- **Em andamento — erros de resposta IPC inesperada na TUI:** remover eco `Debug` de respostas
  inesperadas em listagem, atenção, revisão de workspace e duas operações de recovery. Para operações
  de recovery, erro orienta inspeção antes de repetir por possível resultado incerto. Regressão falhou
  antes e passou depois; teste com peer IPC sintético cobre os cinco fluxos e renderização simulada.
  Ao ampliar o teste, uma tentativa falhou porque a fixture era uma resposta válida para confirmação
  de caminho; corrigida para resposta incompatível. Suíte CLI passou 59 testes, dois legados ignorados;
  PTY geral passou 7/7, sem cenário específico de peer malicioso. Sandbox offline sem capacidades e
  símbolos de debug desativados. Não classifica segredos em respostas válidas nem conclui o gate de
  conteúdo; `make verify` integral e macOS pendentes, tools continuam inertes.
- **Em andamento — erros IPC inesperados na CLI:** evitar eco de campos de respostas incompatíveis
  em `sessions`, `attention` e `review-workspace`; verificar com peer sintético e cliente real que
  stderr/stdout não contêm dados privados sintéticos. Regressão falhou antes da alteração; a primeira
  execução da suíte após a mudança falhou em dois testes por ocultar códigos fechados de erro do
  daemon. Códigos preservados separadamente, sem formatar respostas inesperadas; suíte de integração
  passou 30/30 e unidade CLI 59 passaram, dois legados ignorados. Sandbox offline sem capacidades,
  debug symbols desativados. Respostas válidas e gate geral fora desta fatia; macOS e gate integral
  pendentes, tools inertes.
- **Em andamento — recovery CLI sem eco e com resultado incerto:** tratar respostas incompatíveis na
  revisão prévia, acknowledgment e resume sem interpolar dados; após mutação, avisar para inspecionar
  antes de repetir em falha de transporte ou resposta incompatível. Preservar códigos fechados de
  erro e não iniciar tools. Regressão de eco falhou antes da correção; peer IPC sintético verificou
  respostas incompatíveis, perda de resposta após envio e ausência de retry, mas não simulou commit
  SQLite nesse teste. Suíte CLI/daemon passou 31/31; unidade CLI 59 passaram e dois legados ignorados.
  Sandbox offline sem capacidades, debug symbols desativados. Gate integral e macOS pendentes.
- **Em andamento — correlacionar confirmações de recovery na CLI:** recusar como incerta uma resposta
  de acknowledgment para outro caminho ou resume para outra sessão, sem ecoar IDs/caminhos alheios
  nem repetir; validar caminho conforme semântica de `Path`. Regressão falhou antes; peer IPC sintético
  passou para ambos os alvos divergentes sem retry. Suíte CLI/daemon passou 32/32 e unidade CLI 59
  passaram, dois legados ignorados, no sandbox offline sem capacidades e com debug symbols desativados.
  Isso não autentica o peer; TUI, gate integral e macOS permanecem pendentes.
- **Em andamento — correlacionar confirmações de recovery na TUI:** recusar como incerta resposta
  para outro caminho/sessão, sem eco ou retry automático; validar falhas de transporte e preservar
  revisão em resposta divergente. Regressão falhou antes; peer IPC sintético cobriu caminhos e sessão
  divergentes e perda de resposta em ambos os fluxos, verificando aviso e revisão preservada. Suíte
  CLI passou 60 testes, dois legados ignorados; PTY geral passou 7/7, sem cenário específico dessa
  falha. Sandbox offline sem capacidades, debug symbols desativados. O teste não simula commit SQLite;
  correlação não autentica o peer. Gate integral e macOS pendentes; sem tools.
- **Em andamento — token conhecido no catálogo do provider:** recusar retorno do token de acesso
  ativo em slug/nome de modelo ou nos metadados de erro extraídos pela consulta de catálogo; testar
  HTTP local sintético inclusive escapes JSON. Regressão falhou antes da alteração e passou depois;
  suíte `carapana-openai` passou 60/60 no sandbox offline com loopback isolado, capacidades removidas,
  Rust 1.99.1 e debug symbols desativados. A resposta recusada retorna erro local sem metadados do
  peer. Não conecta provider real ou tools, pode rejeitar coincidências literais, e não protege outros
  segredos, transformações/fragmentos do token, streaming ou o gate geral. Gate integral e macOS pendentes.
- **Em andamento — token conhecido no texto SSE:** evitar emissão literal do token de acesso em
  deltas, inclusive dividido entre eventos, mantendo sufixo ambíguo bounded; recusar prefixo incompleto
  ao concluir. Regressão HTTP sintética falhou antes e passou depois, inclusive com escape JSON;
  testes cobrem todos os pontos de divisão no matcher, prefixos sobrepostos, UTF-8, liberação após
  divergência, término incompleto e coexistência com testes PEM. Suíte `carapana-openai` passou
  64/64 no sandbox offline com loopback isolado, sem capacidades e debug symbols desativados. Recusar
  até prefixo de um byte ao concluir pode bloquear saídas benignas; retenção/token são limitados a
  16.384 bytes. Não cobre tool calls, metadados de erro, outros segredos ou token transformado;
  texto anteriormente emitido não pode ser recolhido. Gate integral e macOS pendentes; sem tools.
- **Em andamento — token conhecido em erros de streaming:** recusar metadados HTTP e SSE que
  reproduzam literalmente o token de acesso ativo, sem retorná-los; testar cabeçalho, código e
  parâmetro com servidor local sintético, inclusive escapes JSON. Regressão falhou antes e passou
  depois; suíte `carapana-openai` passou 65/65, incluindo preservação de metadados benignos, no
  sandbox offline com loopback isolado, capacidades removidas e debug symbols desativados. Cobre
  comparação literal dentro de cada campo extraído; não cobre token dividido entre campos, tool calls,
  transformações ou outros segredos. Pode recusar coincidências benignas. Não ativa tools ou provider
  real; gate integral e macOS permanecem pendentes.
- **Em andamento — token conhecido em tool calls SSE:** bloquear emissão de eventos contendo o token
  ativo em ID, nome ou argumentos JSON, inclusive chaves/valores decodificados; testar servidor HTTP
  sintético sem executar tools. Regressão falhou antes e passou depois; teste cobre `call_id`, `id`,
  nome, argumentos, chaves/valores com escape e estrutura aninhada. Suíte `carapana-openai` passou
  66/66 duas vezes no sandbox offline com loopback isolado, sem capacidades e debug symbols
  desativados. Comparação literal por campo e uma decodificação de JSON dos argumentos: não cobre token
  dividido entre campos, transformado, JSON adicional codificado dentro de strings nem outros segredos;
  pode bloquear coincidências benignas. Eventos sem match continuam não confiáveis e não autorizam
  execução. Gate integral e macOS pendentes; nenhuma tool ou provider real foi ativado.
- **Em andamento — token conhecido em entrada do provider:** recusar antes de conectar se o token
  ativo aparecer literalmente no modelo ou nas mensagens, inclusive dividido entre mensagens e nos
  grupos reordenados de system/input. Regressão inicial expirou porque tentou conectar em vez de
  recusar; teste posterior verificou `SensitiveInput` e ausência de conexão TCP para todos os pontos
  de divisão nas ordens testadas. Suíte `carapana-openai` passou 67/67 no sandbox offline com loopback
  isolado, capacidades removidas e debug symbols desativados. Não cobre outros segredos, token
  transformado ou fragmentos separados fora dessas ordens; prefixo incompleto isolado é aceito e a
  concatenação conservadora pode recusar coincidências benignas. Gate geral, integral e macOS
  pendentes; nenhum provider real ou tool foi ativado.
- **Em andamento — Debug de catálogos de provider:** verificar e redigir identificadores e nomes
  arbitrários, inclusive chaves do mapa, sem alterar valores de seleção. Implementado nos descritores,
  seleção resolvida, catálogo e modelo ChatGPT; testes sintéticos verificam redação e valores intactos.
  `carapana-core`: 69 testes unitários e quatro adicionais passaram; `carapana-openai`: 68 passaram.
  Sandbox offline, loopback isolado, sem capacidades, Rust 1.99.1 e debug symbols desativados. Não
  houve execução vermelha anterior; Debug não protege acesso direto, serialização ou outros segredos.
  Gate integral e macOS pendentes; provider real e tools inertes.
- **Verificação parcial — lint web no checkout atual:** `pnpm --config.verify-deps-before-run=false
lint` passou em sandbox offline e somente leitura: Biome verificou 36 arquivos e ESLint concluiu
  sem avisos. Sem instalação; não equivale ao gate completo nem ativa tools. Nenhuma fatia funcional
  nova nesta etapa; próxima ação é encontrar jornada independente verificável sem presumir a decisão
  de autenticação, mantendo o gate de conteúdo fechado.
- **Operador/produto:** para calibrar o harness completo, definir workloads end-to-end que exercitem
  runtime, tools, provider e limites reais de recursos quando essas jornadas estiverem conectadas.
  A campanha Mac atual cobre somente sessões/fila; o macOS do CI não substitui workloads do produto.
- **Agente:** próxima fatia de implementação é proteção de conteúdo/outputs e origem autenticada
  dos approvals, antes de conectar a primeira jornada operacional CLI/TUI.
- **Entrega documental:** política/ADR e documentos validados localmente e publicados em
  `2bd07f6` (`docs(progress): track task lifecycle and roadmap status`) na branch
  `feat/delivery-2-local-ipc`. Push para `origin` confirmou avanço `41201f2..2bd07f6`; árvore limpa.
  Sem merge/deploy. O CI deste commit documental ainda não foi consultado.
- **Fatia em andamento — PD-64, 2026-12-03:** pedido de aprovação guarda a autoridade local que
  o abriu; outra emissão não aprova nem nega e não consome o pedido. Não liga UI, IPC, provider
  nem executor. O termo novo do Antigravity foi registrado em PD-62: harness oficial não modificado
  pode ser subagent/ACP/headless; token OAuth e proxy cru de modelo continuam fora. Isso não muda
  a ordem do dogfooding. PD-63 registra que esse chamado, se existir, é posterior e só nessa forma.
- **Verificado no processo — autoridade no caminho local, 2026-12-03:** a CLI e a TUI emitem
  `LocalOperatorDesk` no processo e só enviam mutação de fila, sessão ou recovery enquanto o pedido
  de aprovação dessa mesa ainda está vivo. Cada conexão IPC aceita emite outra autoridade e aplica
  a mutação dentro da mesma janela. Um frame `approve_proposal` não decodifica. Outra emissão não
  decide o pedido aberto e não o consome. Escopo vazio segue para o erro já existente do daemon.
  O marcador de conteúdo também recusa bloco de chave privada PGP e não trata bloco público PGP
  como segredo. Evidência local, `TMPDIR=/var/tmp`, Rust do repositório: `a_foreign_desk_cannot_decide_a_local_control_request`,
  `substantial_incomplete_prefix_is_not_declared_safe_at_boundary`,
  `approval_is_not_a_daemon_request_and_a_connection_desk_is_not_transferable` e
  `tui_desk_is_not_approved_by_a_foreign_mint` passaram. Isso não prova clique, não impede peer do
  mesmo UID, não classifica segredo em geral, não cobre `runtime.handle` chamado direto e não liga
  provider nem tools. Os itens de checklist de conteúdo e de origem autenticada continuam abertos.
- **Verificado no core — decisão de turno remoto, 2026-12-03:** `prepare_remote_turn` só monta
  o pedido depois de consentimento do provider nesta sessão, dispensa desse provider ou desligamento
  global das perguntas. Um marcador informado pelo chamador recusa mesmo nesses casos. A função não
  lê o texto: flag falsa não torna o conteúdo seguro. `finish_streamed_turn` acumula texto, conta
  tool call sem executar e, em cota, pausa. Yolo só recebe retomada automática quando o provider
  informa a espera; sem horário, a escolha fica com o operador. Autenticação inválida não vira cota.
  Seis testes de `provider_turn` passaram com `TMPDIR=/var/tmp`. O daemon chama essa decisão só
  depois do marcador e do consentimento, e descarta o pedido. A TUI não chama. Nenhum pedido saiu
  da máquina.
- **Verificado no daemon — decisão antes do envio, 2026-12-03:** a CLI
  `confirm-provider-share` e `revoke-provider-share` gravam a permissão só na memória do daemon,
  sob a autoridade local da conexão. `assess-queued-turn` consulta essa permissão e o marcador
  já gravado na fila. Sem catálogo resolvido, a resposta é `provider_unavailable` e nenhum pedido
  é montado. Com catálogo de teste, `decide_queued_turn` monta o pedido e o descarta. A resposta
  não contém o texto. Reiniciar o daemon pelo mesmo banco pede a permissão de novo. Enfileirar
  um bloco de chave privada PGP continua recusado. Nada foi
  enviado a um provider. Teste `queued_turn_requires_share_consent_and_drops_a_resolved_request`
  passou com `TMPDIR=/var/tmp`.
- **Verificado na TUI — confirmação de compartilhamento, 2026-12-03:** na sessão
  aberta, `s` abre um cartão com o provider da mensagem ativa ou da primeira da fila e espera `y`.
  `S` esquece essa permissão, também depois de `y`. Cancelar com `n` não grava nada. O cartão e o
  aviso não mostram o texto da mensagem. Sem catálogo, o assessor responde `provider_unavailable`
  depois do `y` e volta a `needs_confirmation` depois de revogar. Nada foi enviado. Teste
  `tui_provider_share_waits_for_confirmation_and_sends_nothing` passou com `TMPDIR=/var/tmp`.
- **Verificado no daemon — catálogo ChatGPT para avaliação, 2026-12-03:**
  `chatgpt install-catalog` busca a lista oficial de modelos e grava só os identificadores no
  daemon. A capacidade de tool call fica desligada. `assess-queued-turn` resolve essa lista,
  monta o pedido e o descarta. A resposta não contém o texto. Sem lista, o provider continua
  indisponível. Reiniciar o daemon esquece a lista. Teste
  `installed_chatgpt_catalog_resolves_a_turn_and_discards_it` passou com `TMPDIR=/var/tmp`.
  A busca de modelos não foi repetida nesta sessão; o teste usa uma lista local.
- **Verificado na TUI — resultado da avaliação, 2026-12-03:** depois de `y`,
  a TUI consulta a avaliação e mostra a mesma frase da CLI. Sem catálogo: provider indisponível.
  Depois de revogar: o provider ainda não está permitido. As duas frases dizem que nada foi
  enviado e não incluem o texto da mensagem. O teste
  `tui_provider_share_waits_for_confirmation_and_sends_nothing` passou com `TMPDIR=/var/tmp`.
- **Verificado no harness PTY — corrida de leitura, 2026-12-03:** o script
  parava de ler o terminal quando o código de saída e a restauração da tela ficavam prontos no
  mesmo intervalo, e dezoito sessões paralelas estouravam a espera de 5 s. Agora ele drena o
  terminal antes da asserção, espera 12 s e limita a quatro sessões simultâneas. As asserções
  não foram enfraquecidas. Três execuções seguidas de `tui_process` passaram 18/18 com
  `TMPDIR=/var/tmp`. `make verify-rust` passou nesta árvore, com `TMPDIR=/var/tmp` e os
  descritores herdados 3–255 fechados antes do `make`. `verify-web` não rodou. O CI remoto não
  foi consultado.
- **Verificado no daemon — avaliação recusa marcador fora do texto, 2026-12-05:**
  `assess-queued-turn` agora recusa o turno quando o marcador está no id, na origem, na seleção,
  no id da sessão ou no caminho do workspace, não só no texto. Isso cobre uma linha antiga que
  a fila nova já não aceitaria. O teste
  `stored_marker_outside_the_message_text_blocks_a_ready_turn` passou com `TMPDIR=/var/tmp`:
  a origem foi alterada direto no banco para um bloco OpenSSH e a resposta foi
  `sensitive_marker`, sem o texto e sem o marcador. `make verify-rust` passou de novo nesta
  árvore, com `TMPDIR=/var/tmp`. `verify-web` não rodou. Ausência de marcador continua sem
  tornar o conteúdo seguro. Nada foi enviado.
- **Verificado no processo capturado — ambiente do pai não chega no filho, 2026-12-06:**
  o processo filho já nasce com `env_clear` e a saída com marcador de chave já é recusada antes
  de virar resultado. O teste `should_not_pass_the_parent_environment_to_a_captured_process`
  prova que nenhuma variável do pai chega no filho. O único valor observado é
  `LC_CTYPE=C.UTF-8`, gravado pelo próprio CPython depois de um ambiente vazio. Isso não
  classifica segredo no conteúdo da saída e não cria API para enviar ambiente.
  `make verify-rust` passou nesta árvore, com `TMPDIR=/var/tmp` e os descritores herdados 3–255
  fechados antes do `make`. `verify-web` não rodou. O CI remoto não foi consultado. Nada foi
  enviado.
- **Verificado no daemon — mutação direta sem a mesa da conexão, 2026-12-06:**
  `runtime.handle` recusa criar sessão, enfileirar, editar a fila, hibernar, acordar, confirmar
  partilha, instalar catálogo e retomar recovery quando a mesa da conexão não está ativa. A
  resposta é `unauthenticated_origin` e a sessão não muda. O teste
  `direct_handle_does_not_mutate_without_the_connection_desk` passou. A mesma criação, dentro da
  mesa, ainda cria a sessão. Isso não prova clique. Um peer do mesmo UID continua com a própria
  mesa. Saída sem marcador continua sem classificação. `make verify-rust` chegou ao `cargo test`
  com `TMPDIR=/var/tmp` e os descritores 3–255 fechados; os testes do daemon passaram e a suíte
  PTY falhou uma vez em `should_block_removal_after_real_terminal_resize`, com o texto já no
  buffer. O teste isolado passou. Uma segunda execução completa falhou noutro teste PTY,
  `should_keep_last_draft_line_visible_after_scrolling_past_end`. O harness não trata texto já
  desenhado como resposta de uma tecla nova. Só o caractere que já veio no mesmo chunk da tela
  de remoção dispensa uma segunda espera, e o scroll espera o prompt de salvar — ausente no
  diálogo de descarte — depois que o redraw do resize aquieta. `make verify-rust` passou nesta
  árvore, com `TMPDIR=/var/tmp` e os descritores herdados 3–255 fechados antes do `make`:
  fmt, clippy, testes e build. A suíte PTY ficou 18/18 e o teste do descritor do guardião
  passou. `verify-web` não rodou. O CI remoto não foi consultado. Nada foi enviado.
- **Verificado no Mac Mini — gate Rust, 2026-12-07:** host Mac Mini, macOS 27.2.1
  arm64, Rust `1.99.1` via `rustup run`. Checkout novo em
  `~/projects/harness-by-eufrasio-carapanan`, branch `feat/delivery-2-local-ipc`, base
  `ff5516c3d0e3002761861b4441fb139a862a801a`. O SHA publicado sozinho não compilou: o teste
  `process_io_diagnostics_do_not_expose_nested_content` usa `execution_approval`, que só existe
  em Linux. Com três correções locais ainda sem commit, `make verify-rust` saiu 0. `TMPDIR` ficou
  em `~/Library/Caches/carapanan-verify` e os descritores 3–255 foram fechados antes do `make`.
  fmt, os 11 testes de script, clippy, testes e build passaram. A suíte PTY ficou 18/18. O teste
  do descritor do guardião passou. Ignorados de propósito: o diagnóstico de frame IPC, medições
  de release e duas fixtures de grupo de processo. Testes de cgroup e Bubblewrap não entram
  neste binário porque estão limitados a Linux. `verify-web` não rodou. O CI remoto não foi
  consultado. Nada foi enviado. As correções, nos dois checkouts: a asserção aninhada de
  `execution_approval` fica em `target_os = "linux"`; o teste de lote de leitura alterna
  escrita e `poll` porque o buffer do socket do macOS não cabe um frame de 64 KiB; o teste de
  ambiente compara o filho com um Python de ambiente vazio, porque o `/usr/bin/python3` da Apple
  cria variáveis de locale e SDK depois do `exec`. Os valores não entram na mensagem de falha.
  No Linux, esse teste de ambiente e os dois testes do daemon passaram de novo; o `make
verify-rust` completo não foi reexecutado depois dessas três correções.
- **Upgrade da stack, 2026-12-08:** `git pull --rebase` em `feat/delivery-2-local-ipc` e em
  `main` não trouxe commit novo. `origin/main` segue `24e1c9c`; o HEAD publicado da feature
  segue `ff5516c`. A árvore local sobe Node para 26.14.0, pnpm para 12.26.0 e Rust para
  1.100.1, os três em `mise.toml`. O helper Cargo lê o mesmo Rust em `rust-toolchain.toml`. `make verify-web` saiu 0: format, lint, check, 27 Vitest, build e 66
  E2E. `make verify-rust` saiu 0 na mesma árvore, com `TMPDIR=/var/tmp` e os descritores 3–255
  fechados: fmt, unittest dos scripts, clippy, testes e build. A suíte PTY ficou 18/18. O CI
  remoto não foi consultado. Nada foi enviado. TypeScript permanece 6.0.3 porque os peers de
  typescript-eslint e svelte-check não aceitam a linha 7. Pacotes com menos de 24 h no registry
  do pnpm ficaram na versão anterior: `@lucide/svelte` 1.88.0, `@sveltejs/kit` 3.5.0,
  typescript-eslint 8.74.0, eslint-plugin-better-tailwindcss 4.11.0 e Vite 8.4.1. O link da
  marca passou a usar `resolve('/')` do SvelteKit. Oito snapshots desktop mudaram só no glifo
  do ícone de dispositivos. As três correções do Mac e o direcionamento da próxima fatia
  entraram no commit `a2e0ffd`. O checkout do Mac Mini não recebeu este upgrade.
- **Classificador parcial, 2026-12-09:** formas conhecidas são marcador PEM, atribuição cujo
  nome termina em `API_KEY`, `TOKEN`, `PASSWORD` ou `SECRET`, e `Bearer` seguido de pelo menos
  20 bytes de credencial. `ContentRelease` não tem variante segura: restrito e não classificado
  retornam `may_leave_the_machine == false`. `decide_queued_turn` não monta pedido e responde
  `unclassified` quando o catálogo resolve. Enfileirar `API_KEY=synthetic-value` é recusado e o
  valor não aparece no erro. Os pontos que já recusavam PEM, inclusive a cauda capturada, usam
  a mesma recusa. O scanner de forma conhecida gruda entre pedaços do mesmo stream e continua
  valendo depois que a cauda expulsa os bytes; pedaços de streams diferentes não se juntam, e
  byte rejeitado pelo orçamento não entra. O prefixo PEM incompleto continua no scanner antigo.
  A UI local ainda mostra o texto não classificado da própria fila. Isso não prova um
  classificador geral. `make verify-rust` foi executado duas vezes com `TMPDIR=/var/tmp` e os
  descritores 3–255 fechados. Nas duas, o único teste vermelho foi
  `should_block_removal_after_real_terminal_resize`, com a suíte PTY em 12 s. A mesma suíte,
  sozinha, ficou 18/18 em 2,83 s. O harness não foi afrouxado. O teste do clique segue ignorado
  e vermelho de propósito. Esta fatia entra no commit do classificador e continua parcial.
- **Passo de operador separado da conexão, 2026-12-10, sem commit:** `with_local_control` abre
  o pedido e não executa o efeito. O efeito roda só com `OperatorGrant`, gravado por
  `confirm_operator` e consumido uma vez. Um frame de mutação sozinho na conexão responde o
  código de recusa e não altera a sessão. O cliente oficial manda `RecordOperatorStep` e a
  mutação na mesma conexão; isso não é clique. Outra conexão não usa o grant. Um peer do mesmo
  UID ainda grava o próprio passo e executa a própria mutação. O teste
  `gate_2_mutation_without_operator_click_must_not_run` deixou de ser ignorado e cobre só a
  ausência do passo, não um clique humano. Com `TMPDIR=/var/tmp`, passaram o teste do gate, o
  teste da conexão, `a_foreign_desk_cannot_decide_a_local_control_request`, a suíte `lib` do
  daemon (102; 1 ignorado de propósito) e
  `should_create_a_paused_session_and_queue_stdin_without_starting_or_echoing_work`. Clippy
  `-D warnings` passou nos crates tocados. `make verify-rust` não rodou. Nada foi enviado.
- **Validação da fatia, 2026-12-30:** o `make verify-rust` mostrou que o passo quebrava testes da
  TUI e da CLI cujos servidores falsos usavam o protocolo anterior. Eles agora exigem
  `RecordOperatorStep` antes de cada mutação; leituras não registram passo. A revisão também
  achou um defeito: `ipc::request` aceitava um sucesso de mutação como resposta ao passo, sem ter
  enviado a mutação. Agora só `OperatorStepRecorded` continua, `Error` é devolvido e qualquer
  outra resposta é `InvalidFrame`; o teste
  `mutation_success_in_reply_to_the_operator_step_is_not_accepted` cobre o caso. O gate web não
  foi reexecutado, porque nada em web mudou. O clique humano continua sem prova.
- **Próxima ação:** o clique humano continua sem prova. O peer do mesmo UID continua com a
  própria mesa. Manter a saída sem marcador fora de UI, log, artefato e provider. A ausência de
  marcador não torna a saída segura. Manter tool call como dado. A prova de término da execução
  continua antes do caminho de comando. Manter este arquivo porque o plano amplo continua parcial.
- **Direcionamento 2026-12-08:** a próxima fatia é a "primeira tarefa real ponta a ponta", na
  ordem do diagnóstico: gate 1 (classificador de conteúdo) → gate 2 (clique real; em 2026-12-08 o
  teste `gate_2_mutation_without_operator_click_must_not_run` era vermelho e ignorado; em
  2026-12-10 ele deixou de ser ignorado e ainda não prova clique) → desenho da prova de
  término do gate 4 → loop de tools (gate 3). Nada disso autoriza execução, provider real, tool
  real, commit ou push.

Remover este registro somente quando o escopo acima estiver concluído e o resultado, evidências,
decisões e limitações estiverem preservados nos documentos permanentes; não ao terminar uma fatia.
