# Carapanã — threat model e gates de execução

**Data:** 25 de outubro de 2026. **Escopo:** estado atual do Delivery 4.

Este documento distingue primitives verificadas de garantias de um executor ainda não implementado.
Ler junto de [PD-23–33](product-decisions.md) e do [plano](development-plan.md#158-delivery-4--core-coding-tools).
Não constitui aprovação para executar comandos, compartilhar contexto, fazer deploy ou desabilitar sandbox.

`Selection` e `Profile` redigem todos os campos na representação `Debug` para reduzir exposição acidental em
diagnósticos. Sua serialização permanece inalterada e pode conter dados sensíveis; essa defesa não
classifica segredos nem autoriza divulgação ou envio a providers.

A denylist de cabeçalhos PEM inclui o formato tradicional DSA; storage e captura de processos usam
o mesmo matcher incremental, com estado separado para cada fluxo. Testes cobrem artifact fragmentado, captura fragmentada e
relatórios de stdout/stderr. A regra é parcial: não detectar um marcador não significa que o
conteúdo é seguro. Ela não remove conteúdo legado e pode recusar sua exposição.

A listagem textual de contas escapa controles de terminal e bidi do identificador de cliente;
isso evita interpretar esses caracteres no terminal. A listagem textual/JSON recusa marcadores PEM
conhecidos em campos exibidos antes de escrever, e o resumo de login oculta esses campos; essas regras
não classificam nem redigem credenciais ou outros segredos em geral.

A política parcial de nomes do workspace também recusa `id_dsa` e `id_ecdsa`, inclusive fora de
`.ssh`; ela não determina se outros arquivos contêm credenciais e não altera arquivos existentes.

## Atores, ativos e fronteiras

- **Operador local:** escolhe workspace, tarefa e ações; aprova escopo exato. Texto de chat não equivale
  a aprovação nem transforma dados recebidos em política.
- **Repositório e dependências:** podem ser maliciosos, conter symlinks, configs, scripts, nomes e conteúdo
  secretos ou instruções de prompt injection. Confiança no workspace não autoriza cada efeito.
- **Provider/MCP/hooks:** saídas, erros e solicitações são dados não confiáveis. `ToolCallRequested`
  permanece inerte. Configuração do projeto não pode ampliar privilégios nem ativar extensões sozinha.
- **Daemon/CLI e armazenamento:** responsáveis por validação, isolamento de conta, lifecycle e preservação.
  IPC não é uma autorização genérica de execução. IDs de artifacts não são capabilities.
- **Processos externos e concorrência:** outro editor/processo pode modificar paths entre verificações;
  locks advisory coordenam somente participantes cooperativos, não processos hostis do mesmo UID.
- **Host e instalação:** kernel, executáveis de sistema e conta do usuário fazem parte da base de confiança.
  Comprometimento de root/kernel/binários do backend não é resolvido por um probe da aplicação.

Ativos protegidos: credenciais; código e histórico; alterações não salvas/anteriores; decisões de aprovação;
conteúdo e catálogo de artifacts; isolamento de processo/rede; recursos do host; identidade do workspace.

## Jornada mínima antes de execução real

1. Receber intenção como dados e resolver o workspace/tarefa pelo estado confiável da aplicação.
2. Construir uma proposta imutável: executável, argv, cwd, mounts, ambiente, rede, limites e finalidade.
3. Classificar acesso/conteúdo e minimizar arquivos/credenciais disponíveis; rejeitar escopo inseguro.
4. Aplicar política, confirmar concorrência/alterações e obter aprovação vinculada à proposta exata.
5. Revalidar identidade/estado e enforcement no ponto de efeito; falhar fechado se mudarem.
6. Executar sob supervisor com captura limitada, cancelamento e orçamento de tempo/processos.
7. Classificar/redigir output antes de UI/log/artifact/provider. Preservar o trabalho anterior e reportar
   resultados incertos sem retry automático de efeitos.

Somente etapas implementadas e testadas podem ser ligadas. Um probe positivo não implementa essa jornada.

## Matriz de ameaças e evidência atual

| Ameaça                                      | Mitigação existente e evidência                                                                                                                                                                                                                                                      | Lacuna/gate bloqueante                                                                                                                                                                                                |
| ------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Traversal/symlink/substituição do workspace | `carapana-storage::workspace`: acesso relativo a descritores, `NOFOLLOW`, identidade, limites; testes reais de substituição e symlinks                                                                                                                                               | Revalidar no futuro ponto de efeito; não há transação filesystem global                                                                                                                                               |
| Segredos em nomes protegidos                | Leitura/search/snapshot recusam nomes conhecidos, inclusive env e credenciais                                                                                                                                                                                                        | Denylist de nomes não classifica segredos em conteúdo/output; não montar o repo inteiro para comandos                                                                                                                 |
| Config maliciosa ampliando poderes          | `WorkspaceTrust`, grants exatos, precedência de config; propostas internas imutáveis vinculam limites, runtime e snapshots                                                                                                                                                           | Origem autenticada UI/IPC e confiança em extensões ainda não ligadas ao executor                                                                                                                                      |
| Prompt injection de provider/tool/MCP       | `ToolCallRequested` é evento de dados, sem executor; testes de provider                                                                                                                                                                                                              | Não interpretar instruções embutidas como autorização; preservar fronteira ao introduzir executor                                                                                                                     |
| Aprovação reaproveitada ou obsoleta         | Tokens de uso único para proposta exata; expiry/revogação revalidadas; a autoridade local que abriu o pedido é a única que aprova ou nega (PD-64). CLI, TUI e a conexão IPC emitem essa autoridade no processo, e o frame não a transporta. `runtime.handle` direto recusa a mutação | `mint_local` não autentica clique. Outro peer do mesmo UID recebe autoridade própria. Classificação de conteúdo segue parcial: o marcador cobre chave privada PGP, e ausência de marcador não torna o conteúdo seguro |
| Edição sobrescrevendo trabalho              | Snapshot, comparação de bytes/metadata e rename relativo, recusa de metadata não preservável                                                                                                                                                                                         | Não é compare-and-swap contra processos externos; concorrência precisa confirmação própria                                                                                                                            |
| Exfiltração filesystem/rede por comando     | Launcher interno monta somente arquivos selados de runtime e seleção, readonly, ambiente limpo, sem cgroupfs/rede do host                                                                                                                                                            | Conteúdo/segredos e controle de saída para provider ainda bloqueiam comandos gerais/tools reais                                                                                                                       |
| Elevação de privilégios                     | Probe exige backend root-owned sem setuid/gravação ampla, `NoNewPrivs=1` e capabilities zeradas                                                                                                                                                                                      | Verificação completa no processo de execução; seccomp e superfície de syscalls ainda não comprovados                                                                                                                  |
| Sandbox ausente ou parcialmente funcional   | Probe retorna erro sem fallback; macOS é unsupported; gate opt-in exige prova positiva                                                                                                                                                                                               | Não reportar proteção do runtime a partir de tests que aceitam indisponibilidade segura                                                                                                                               |
| Processo órfão/fuga de lifecycle            | Launcher integrado ao guardian/cgroup, kill switch privado, cleanup/reap; testes de perda do controlador e descendente com setsid                                                                                                                                                    | Recovery de leases órfãs ainda conserva cobrança; não inferir término por PID/idade ou matar processos alheios                                                                                                        |
| Output/RAM/disco ilimitados                 | Captura bounded/timeout; quota de artifacts; ledger global e por workspace, sinais host/cgroup antes/durante execução; testes reais                                                                                                                                                  | Sem hard quota global de RSS/disco, calibração final ou scheduler justo; raw tails continuam sem sinks externos                                                                                                       |
| Crash/catálogo e arquivos divergentes       | Estados pending/ready/deleting, quota de órfãos, graça de sete dias, retries de ID limitados; testes reais                                                                                                                                                                           | Não prometer atomicidade DB+filesystem; metadata durável ausente/corrompida é preservada e reportada                                                                                                                  |
| Um catálogo apagando blobs de outro         | Store aceita só `sessions.sqlite3` por diretório privado; teste de recusa antes de I/O                                                                                                                                                                                               | Não compartilhar diretório de blobs entre catálogos independentes nem fazer restore isolado sem revisão                                                                                                               |
| Exposição em diagnósticos/logs              | Probe imprime somente resultado fixo; raw stdout/stderr de falha não sai no CLI; tipos sensíveis evitam Debug onde documentado                                                                                                                                                       | Revisar erros e todos os novos sinks; proteção de conteúdo não é inferida de privacidade do diretório                                                                                                                 |
| Dispositivo pareado roubado/rede remota     | IPC local privado e nenhuma execução remota deste slice                                                                                                                                                                                                                              | Pairing/revogação, políticas globais e transporte remoto pertencem a deliveries futuros                                                                                                                               |
| Supply-chain/update comprometido            | Lockfile, dependências exatas existentes, CI de build/test                                                                                                                                                                                                                           | Assinatura/instalação/rollback e verificação de binários não estão implementados como fluxo de update real                                                                                                            |

## Prova positiva e testes de recusa

```sh
TMPDIR=/var/tmp CARAPANA_REQUIRE_BUBBLEWRAP=1 mise exec -- make verify
cargo run -p carapanan-cli -- sandbox-probe
```

A variável `CARAPANA_REQUIRE_BUBBLEWRAP` faz os testes falharem se não houver enforcement real no Linux.
Sem ela, a suíte verifica também a recusa segura de backend ausente/restrito; verde nesse modo não comprova
enforcement no runner. O probe monta somente seu fixture sintético, usa output de até 4 KiB por pipe e
deadline de cinco segundos. Não usa inferência, contexto real, rede externa, sudo ou reconfiguração do host.

Testes de storage usam SQLite e filesystem reais. Fixtures simulam estados de crash; isso não equivale
a campanha de power-loss, auditoria independente ou prova contra atacantes com acesso de escrita do mesmo UID.

## Condições para manter bloqueado

- Qualquer gate de autorização, segredo, concorrência, sandbox, recursos ou cancelamento sem prova.
- Mudança da proposta após aprovação; erro/indisponibilidade do backend; downgrade silencioso.
- Resultado de escrita/commit incerto sem inspeção; falta de capacidade sem alternativa segura.
- Necessidade de ampliar mounts/rede/credenciais ou escapar do diretório aprovado sem novo consentimento.
- Verificação de peer IPC com mesmo UID não autentica uma decisão humana e não distingue processos
  do mesmo usuário; não autoriza encaminhar ou executar aprovações por si só.

## Próximas fatias de implementação

1. PD-34 implementa o contrato puro de proposta imutável, aprovação exata e revogação. Integrar origem
   autenticada do evento UI/IPC, todos os campos de isolamento/recursos e revalidação no ponto de efeito.
2. PD-36 implementa staging limitado dos arquivos explícitos e verificação de manifest/inventário;
   integrar autenticação da seleção, política de conteúdo/segredos e mount read-only seguro, sem HOME/config implícitos.
   PD-37 acrescenta reserva global compartilhada com artifacts e recovery de staging, sem transformar
   a quota lógica em hard quota do filesystem nem proteger contra escrita hostil fora das APIs do mesmo UID.
   PD-38 valida um manifesto explícito de arquivos de runtime, fixando descritores após checar origem
   root-owned, traversal sem symlinks, orçamento e SHA-256 esperado. Ainda falta vincular esse manifesto
   à aprovação e montar por descritores; não há descoberta de dependências nem confiança automática
   no conteúdo só porque o hash corresponde. Atualizações in-place por root continuam fora da garantia.
3. PD-35 implementa tails e orçamento agregado isolados; integrar leitura bounded antes de alocar chunks,
   timeout/cancelamento e budgets ao supervisor/backend sem renderizar ou persistir output bruto.
   PD-40 implementa leitores Unix nonblocking com chunks limitados/deadline/cancelamento em pipes reais.
   Ainda cabe ao supervisor consumir o motivo de parada, terminar o grupo próprio e recolher processos;
   o leitor não transforma EOF em prova de término nem faz classificação de segredos.
   PD-41 integra essa sequência ao guardian privado existente para captura interna: término do grupo,
   espera do host, timeout/cancelamento/EOF e transporte de tails bounded têm testes reais sintéticos.
   Não há integração com provider/tools; fuga de sessão/grupo e orçamento agregado do workload ainda
   exigem namespaces/cgroup no launcher, sem extrapolar a garantia atual do guardian Unix.
   PD-39 prepara controles de memória/PIDs em cgroup v2 explicitamente delegado. A validação inicial
   sem pai configurado comprovou somente recusa segura, não criação/readback ou contenção de workloads.
   A prova opt-in transitória autorizada em 22/10 passou depois: criação/readback/remoção, bloqueio real
   de forks e OOM kill foram comprovados em fixtures finitos admitidos por gate byte. O launcher geral
   ainda precisa de handshake antes do exec e retenção/recolhimento de seus recursos, sem assumir que
   a memória do interpretador confiável anterior à migração foi contabilizada no grupo.
   PD-43 adiciona admissão única de Child próprio e cgroup.kill por descritor com deadline. Testes reais
   comprovam término após setsid e recusam matar população inesperada sem admissão da lease. O contrato
   de filho bloqueado ainda precisa ser implementado pelo guardian antes de aceitar workloads gerais.
   PD-44 implementa esse gate no guardian antes do exec e confirma membership real; kill switch por
   descritor permite cleanup com perda do controller e setsid, com testes reais. O target não herda o
   controle. Não confundir resource scoping com sandbox: sem mounts mínimos o target ainda poderia
   acessar cgroupfs/host; ligar esses controles ao launcher completo continua necessário.
   PD-45 permite consumir o manifesto em cópias memfd seladas contra alteração de bytes/tamanho,
   evitando montar o objeto original mutável. Hash da cópia é conferido após os seals; isso não é
   classificação de segredos, aprovação nem reserva global de memória. A preparação consome shmem
   fora do cgroup do target e ainda deve ter admissão global e transporte controlado ao guardian.
   PD-46 transporta direitos em datagrama privado com CLOEXEC e revalidação independente de seals,
   tamanho/hash, sem reabrir paths. Truncamento/quantidade incorreta falham com fechamento dos fds.
   A API exige socketpair privado fornecido pelo chamador; não autentica aprovação nem cria listener.
   Mapear/fechar exclusivamente os fds necessários ao Bubblewrap continua etapa separada do launcher.
   PD-47 realiza esse mapeamento no helper privado single-threaded: somente runtime selado por arquivo,
   sem paths de origem ou mounts de diretórios host; canal fecha e stdin vira /dev/null antes do exec.
   Testes verificam cgroupfs/arquivos host ausentes, fds runtime fechados, caps zero, NoNewPrivs e netns
   separado. Helper ainda não está integrado ao guardian, staging reservado ou aprovação; não habilita
   tools nem deve executar entradas não confiáveis sob a alegação de resource scoping já integrado.
   PD-48 integra esse helper ao guardian antes admitido e ao cleanup do cgroup, por socketpair privado
   e direitos recebidos com CLOEXEC. Controle usa leitura não bufferizada para não consumir o byte
   SCM_RIGHTS sem seus descritores. Provas reais confirmam target exec antes de cancelamento e grupo
   esvaziado depois. Workspace permanece vazio; staging reservado, aprovação exata, conteúdo/segredos
   e admissão global da preparação continuam gates independentes antes de wiring de tools.
   PD-49 adiciona somente snapshots reservados e selados a `/workspace`, sem bind de diretório mutable
   ou paths de origem. Hashes/inventário são revalidados antes de selar/enviar; dados são readonly e
   não executáveis. Cópias seladas não mudam após edição da fonte; lease de staging acompanha o launch.
   Transporte em lotes não amplia os limites de runtime/seleção. Aprovação exata, classificação de
   conteúdo/segredos e memória global adicional da preparação ainda não são inferidas dessa reserva.
   PD-50 consome aprovação concreta da proposta imutável completa; verifica identidade/limites/staging
   e revalida token depois do filesystem, antes da admissão/transmissão e durante a captura. Expiração
   e revogação encerram o cgroup; incerteza de cleanup tem precedência sobre erro de autorização.
   Tests reais incluem revogação após target exec'd e rejeição antes de admissão. Continua sem autenticar
   eventos UI, classificar conteúdo/segredos ou prover admissão global de memória/concurrency de preparação.
   PD-51 adiciona somente o ledger persistente compartilhado de capacidade nominal, separado de disco.
   Reservas abandonadas/crash continuam cobradas; idade não prova que consumidores liberaram páginas.
   Liberação explícita da lease é fronteira de contabilização, não prova de cgroup/RSS. Vincular a lease
   antes das alocações e condicionar sua liberação ao lifecycle comprovado continuam necessários.
   PD-52 fornece essa composição interna no objeto admitido: reserva antes de imagens/snapshots,
   payloads fechados antes da liberação, token exato e estado pronto versus cleanup incerto. Estados
   Running/erro de processo/panic não autorizam liberação; Drop pronto usa o lifecycle conhecido,
   não presume fim de consumidores por estar sendo descartado. Recovery de reservas órfãs ainda
   não existe; quarentena sem TTL pode reduzir capacidade até reconciliação segura futura. A conta
   nominal não mede RSS/pressão nem cobre toda metadata/caches do OS ou resultados externos retidos.
   PD-53 complementa a conta nominal com `MemAvailable`/PSI reais do host Linux, usando política
   explícita e leituras bounded que falham fechadas. Reamostra antes das imagens e nas fronteiras
   do efeito aprovado, incluindo transmissão. Não é reserva atômica contra outras aplicações nem
   acompanhamento contínuo: PSI é média histórica. Limites herdados do cgroup do controlador e
   RSS real não são inferidos desses sinais; os limites do cgroup do alvo continuam obrigatórios.
   PD-54 considera também a menor margem entre ancestrais visíveis do controlador e seu maior PSI,
   validando cgroup2, descritores no-follow e membership antes/depois. Raiz virtual com contadores
   é recusada por ocultar ancestrais. Leituras não são snapshot atômico, nem autorização para alterar
   hierarquia ou reiniciar serviços. PD-55 reamostra a mesma política no loop de execução admitida,
   sem reservar o teto do alvo duas vezes; a primeira amostra é imediata e as seguintes espaçadas
   por ao menos 100 ms monotônicos. Violações/erros encerram o escopo antes de retornar; cleanup
   incerto tem precedência e mantém quarentena. Não há garantia contra OOM entre amostras ou limite
   global de RSS, e suspensão/carga pode atrasar o monitor. Recovery de órfãos segue separado.
   PD-56 adiciona tetos explícitos de bytes/leases por identidade física do workspace na mesma
   transação dos limites globais. Sessões no mesmo diretório compartilham conta; entradas antigas
   sem identidade são cobradas em todas as contas, sem liberação retroativa. API sem identidade
   não contorna isolamento configurado. Quarentena conserva a conta. Isso não é escalonamento justo
   nem mínimo garantido para cada workspace; concorrentes ainda podem consumir a capacidade total.
   PD-57 permite reconciliar apenas novos preparos cuja proveniência persistida registra ausência de
   exportação: exige controle privado de identidade exata e lock exclusivo livre. O controlador marca
   exportação duravelmente antes de iniciar guardian; erro ou commit incerto impede o efeito. Leases
   antigas/raw/exportadas continuam cobradas. Substituição/ausência de controles falha fechada. Lock
   livre sozinho não comprova cleanup após exportar; essa recuperação continua bloqueada. A memória
   recuperada não implica remoção de staging/artifacts, cujas quotas e protocolos são independentes.
   PD-58 persiste separadamente a conclusão dos consumidores após cleanup/reap comprovados e antes
   de Ready. Com lock do dono livre, recovery explícito dessa fase pode recuperar imagens retidas
   por um controlador que morreu depois da execução. Nova exportação invalida a confirmação antes
   do efeito; panic/erros de processo não a produzem. Isso não recupera crash durante execução ou
   ausência de prova persistida, nem transforma morte do controlador em prova de término do alvo.
   PD-59 adiciona somente espera explícita de capacidade bounded e persistida, com FIFO por workspace
   e rotação entre elegíveis. Claim e reserva são atômicos e não autorizam execução. Reinício não
   restaura aprovação nem inicia consumidores. Cancelar/expirar espera não libera leases ativas.
   A política opt-in bloqueia admissão imediata como bypass; sem fila configurada conserva o contrato
   anterior. Justiça de turnos não garante latência, capacidade mínima ou progresso se os trabalhos
   ativos não terminarem; tickets não são fila durável de comandos executáveis.
   PD-60 distingue no catálogo novas intenções gerenciadas anteriores ao registro de posse. Uma
   reconciliação IMMEDIATE que vence essa fase impede o registro por FK, antes de qualquer alocação.
   Isso não reclassifica leases antigas/raw. Arquivos de controle sem registro podem sobreviver a
   crash; não são usados como prova nem apagados por suposição. A criação recusa excesso num orçamento
   finito de entradas de controle, sem alegar hard quota de disco ou aumentar limites automaticamente.
4. Execução local explicitamente aprovada e testes adversariais reais; somente depois conectar tools.
5. Git/worktree operacional e aplicação de edições com os mesmos gates, preservação e evidência de validação.
   PD-42 integra aprovação tipada de uma edição ao snapshot/diff e à escrita atômica existente. O efeito
   consome o token sem novos paths/bytes, revalida escopo/revogação e preserva conflitos observados. Ainda
   exige origem autenticada de eventos, tratamento de conteúdo/segredos e UX de revisão; não há tool nova.

Revisar a matriz antes de cada wiring, ampliação de privilégios, backend novo, acesso remoto ou mudança de
retenção/backup. Nenhuma etapa acima autoriza merge/deploy ou envio de contexto real a um provider.
