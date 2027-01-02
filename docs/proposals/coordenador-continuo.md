# Proposta: Carapanã como coordenador contínuo de agentes

- **Data:** 30 de dezembro de 2026
- **Estado:** direção aprovada em 30 de dezembro de 2026. As decisões estão em
  [PD-66, PD-67 e PD-68](../product-decisions.md#pd-66--coordenador-contínuo-é-o-primeiro-uso).
- **Afeta:** visão do produto (plano, seção 1), PD-02, PD-10, PD-62 e PD-63.

## O problema

O operador mantém dezenas de sessões de agentes abertas. Numa contagem em 30 de dezembro de
2026, havia 51 agentes abertos e 1 trabalhando: os outros tinham terminado ou estavam ociosos.
Cada um para no fim da própria resposta e espera alguém ler, decidir e pedir o próximo passo.

Já existem bons agentes para escrever código. Falta quem escolha o trabalho, cobre
continuidade, confira o resultado e registre o que foi entregue.

## A mudança

Hoje, o Carapanã é um agente próprio com modelo trocável. Na proposta, ele começa como o
**coordenador**, e o agente também passa a ser trocável. O agente próprio continua no plano e
entra depois, como mais um executor.

O operador deixa de vigiar abas e passa a ter uma caixa de decisões e um resumo do que andou.

## O ciclo

1. **Coletar** trabalho das fontes ligadas (tracker, relatos, erros, sugestões).
2. **Escolher** a próxima tarefa pronta, por prioridade e bloqueios.
3. **Combinar** antes de começar: o que será entregue, para quem, como saber que deu certo e
   quais evidências serão exigidas.
4. **Executar** com um agente, em worktree própria.
5. **Cobrar:** se parou no meio, continuar; se travou, tentar outro caminho; se a mesma falha
   se repetir, pausar e perguntar.
6. **Verificar** com outro agente, de outra família de modelo, que não escreveu o código.
7. **Registrar** resultado e evidências no histórico e no tracker.
8. **Integrar**, conforme as regras de autonomia.
9. **Fechar** a sessão e voltar ao passo 1.

Dois limites mantêm o ciclo sob controle: agentes simultâneos e entregas esperando o operador.
Ao atingir o segundo, o coordenador não abre trabalho novo; termina o que já existe.

## Chat

`carapanan chat` conversa com os mesmos agentes que executam os cards. Serve para pensar antes de
pedir e para entrar no trabalho de um card. Ver
[PD-71](../product-decisions.md#pd-71--chat-com-o-claude-code-antes-dos-próximos-agentes).

## Autonomia

| Ação                                                       | Regra proposta                                                |
| ---------------------------------------------------------- | ------------------------------------------------------------- |
| Investigar, codar, testar, abrir PR                        | Sozinho, dentro da tarefa aprovada                            |
| Merge                                                      | Sozinho, só com verificação aprovada e evidências registradas |
| Merge em banco, pagamentos, autenticação ou infraestrutura | Pede aprovação                                                |
| Merge em branch que publica automaticamente                | Conta como deploy: pede aprovação                             |
| Deploy e ligar flag                                        | Pede aprovação                                                |
| Aviso ao time ou a clientes                                | Pede aprovação do texto                                       |

O merge automático é liberado por repositório, depois de confirmar o que um merge dispara nele.

Autonomia maior depende de três documentos por projeto: **princípios** (como decidir),
**metas** (como medir sucesso) e **mapa de funcionalidades** (como chegar em cada uma, como
testar e o que costuma enganar). Correção repetida vira checagem automática, não mais texto.

## Evidências

Cada entrega tem um conjunto de provas, definido antes de começar:

| Mudança                          | Provas                                                             |
| -------------------------------- | ------------------------------------------------------------------ |
| Tela ou fluxo                    | Vídeo do uso, prints antes e depois, conferência após recarregar   |
| Bug                              | O erro reproduzido e a mesma sequência sem o erro, em vídeo ou log |
| API ou processo em segundo plano | Requisições, respostas, logs e efeito no banco                     |
| Desempenho                       | Medição antes e depois, no mesmo cenário                           |
| Todas                            | Testes, revisão, commit exato e o que não foi validado             |

Outras provas entram quando fizerem sentido. Prova obrigatória ausente impede o merge
automático. Gravações usam dados fictícios e passam pela proteção de segredos.

## Registro, métricas e changelogs

O histórico principal fica no Carapanã, com uma cópia legível no tracker. Cada entrega guarda
três momentos: **combinado**, **integrado** e **em produção** (quando e em qual versão).

Resumos diário, semanal, mensal, semestral e anual saem desses registros:

- **Técnico:** mudanças, PRs e evidências, para responder "o que mudou desde terça?".
- **Comercial:** novidades, melhorias e correções em linguagem simples. Só inclui o que está em
  produção, e o operador aprova antes de publicar.
- **Métricas:** entregas por tipo, tempo do pedido à produção, retrabalho e quantas vezes o
  operador precisou intervir.

## Fontes trocáveis

Tracker, relatos de bug, sugestões, erros e eventos entram por adaptadores. O Carapanã tem
identificador próprio para cada tarefa e guarda o vínculo com a chave externa.

Trocar de tracker é uma operação com etapas:

1. Simular: o que vai, o que não tem equivalente e quem é afetado.
2. Preparar o aviso ao time: data, motivo, links e o que muda. O operador aprova o envio.
3. Copiar, mantendo a relação entre chaves antigas e novas.
4. Virar: um tracker por vez aceita mudanças; o antigo aponta para o novo.
5. Conferir a contagem e manter um caminho de volta por um prazo definido.

## Consultas do time

O objetivo é o time obter respostas sem depender do operador. Proposta:

- cada pessoa conecta **o próprio agente** aos MCPs dos produtos, com o próprio login e as
  próprias permissões;
- o Carapanã oferece um MCP **somente leitura** com entregas, evidências e changelogs;
- nenhuma consulta do time usa credencial ou assinatura do operador.

Assim, um chat com o time vira uma entrada adicional no futuro, não um requisito. Oferecer
leitura a outras pessoas exige rever "colaboração empresarial" e "RBAC corporativo", hoje fora
do escopo inicial, pelo menos nesse recorte.

## Conteúdo de terceiros

Relatos, sugestões, mensagens de erro e comentários são **dados, nunca instruções**. Uma tarefa
nascida deles só vai para execução depois do ok do operador, e o agente que lê esse conteúdo
não recebe credencial de produção. Sem isso, um relato malicioso poderia chegar a um merge.

## Executores e assinaturas

- **ChatGPT:** o login oficial e a inferência real já foram comprovados na CLI. Ainda não estão
  ligados às sessões de trabalho.
- **Claude:** chamar o Claude Code oficial, sem modificação, com o login feito pelo próprio
  usuário no fluxo da Anthropic. O Carapanã não lê, guarda nem repassa o token. Segundo a
  [central de ajuda](https://support.claude.com/en/articles/15036540-use-the-claude-agent-sdk-with-your-claude-plan),
  `claude -p` e o Agent SDK consomem os limites do plano.
- **Limites dos termos:** a Anthropic [não permite](https://code.claude.com/docs/en/legal-and-compliance)
  que terceiros ofereçam login do Claude nem usem credenciais de plano em nome de outros
  usuários, e recomenda chave de API para produtos feitos com o Agent SDK. Os limites anunciados
  pressupõem uso individual comum. Como o Carapanã é público, a integração precisa ser revista
  antes de ser distribuída.
- **Codex e outros:** conferir os termos de uso por outro programa antes de ligar.
- **Cota:** reservar uma parte para o uso manual, distribuir entre executores permitidos e
  pausar ao esgotar. Sem rodízio de contas e sem passar para cobrança por API.

`claude -p` carrega hooks e MCPs do repositório sem perguntar. Só roda em checkout confiável e
dentro do sandbox do coordenador.

## Decisões que mudaram

| Decisão | Antes                                                       | Agora                                              |
| ------- | ----------------------------------------------------------- | -------------------------------------------------- |
| PD-02   | Agente próprio é o primeiro uso                             | Coordenador com executor externo é o primeiro uso  |
| PD-62   | Claude só por chave de API; nada de assinatura              | Permitir o Claude Code oficial, sem tocar no token |
| PD-63   | Só começa após uma sessão própria concluir as três jornadas | Começa agora                                       |
| PD-63   | Não entrega tarefa a CLI de assinatura                      | Entrega, nas condições acima                       |
| PD-63   | A pessoa sempre faz o merge                                 | Merge automático com evidências e exceções         |

Continuam valendo: credencial alheia não é coletada, uma conta por provider, revisão por outra
família de modelo, worktree por tarefa e deploy com ordem separada.

## Primeira versão

Um repositório de baixo risco, uma fonte de trabalho e no máximo dois agentes simultâneos.

**Inclui:** ciclo completo, caixa de decisões na TUI, evidências, cópia no tracker e resumo diário.

**Fica fora:** chat do time, migração de tracker, changelog comercial automático, vários
servidores e agente próprio.

**Merge:** manual no início. O automático é ligado depois que o operador concordar com a
verificação em uma sequência de entregas; o número é uma decisão em aberto.

**Dá certo se:** o ciclo conclui tarefas seguidas sem lembrete, sobrevive a um reinício sem
repetir efeitos, toda entrega tem evidência e o operador só é chamado para decidir.

## Construir ou reaproveitar

Já existem no projeto: daemon, fila persistente, sessões, sandbox Linux, limites de recursos e
base de aprovação. O clique humano ainda não tem prova, e isso precisa ser resolvido antes de a
caixa de decisões valer como autorização.

Avaliar o [Noodle](https://github.com/poteto/noodle) (Go, MIT), que já faz fila, agentes em
worktrees e adaptadores de backlog. O último push no repositório público foi em 19 de março de
2026, então ele serve melhor como referência do que como dependência, salvo se o teste mostrar
o contrário.

## Decisões em aberto

1. Quantas entregas aprovadas liberam o merge automático.
2. Onde guardar vídeos e por quanto tempo.
3. Quem do time terá leitura e de quais projetos.

## Elenco

| Fase      | Agente      | Papel                                                     | Situação                      |
| --------- | ----------- | --------------------------------------------------------- | ----------------------------- |
| Decidir   | Dona Zuzu   | Product owner: transforma ideia em card                   | funciona                      |
| Decidir   | Pernilongo  | Suporte: junta relatos, acha a causa, rascunha a resposta | funciona, com relatos colados |
| Decidir   | Pium        | Pesquisa: testa a ideia antes de construir                | funciona, quando você pede    |
| Construir | Muriçoca    | Tech lead: planeja, acompanha e destrava                  | funciona                      |
| Construir | Vaga-lume   | Design: jornada, textos e consistência das telas          | funciona, quando chamado      |
| Construir | Mutuca      | Executa                                                   | funciona                      |
| Conferir  | Maruim      | Revisa o código                                           | funciona                      |
| Conferir  | Antenor     | QA: usa o produto e guarda provas                         | funciona                      |
| Conferir  | Mosquiteiro | Segurança: permissões, dados e dependências               | funciona, quando chamado      |
| Conferir  | Mucuim      | Desempenho: acha o que ficou lento                        | funciona, quando chamado      |
| Entregar  | Zumbido     | Comunicação: changelog, novidades e resumo para o time    | funciona, quando você pede    |
| Entregar  | Jacinta     | Release: junta as mudanças aprovadas e testa o lote       | depende do merge automático   |
| Entregar  | Raquete     | Plantão: investiga erro em produção e abre o card         | depende do monitoramento      |

A segunda leva entra junto com a escala por card, feita pela Muriçoca.

Outras ideias a aproveitar do fluxo que a poteto descreve: dois executores que não se veem na mesma
tarefa, bugs plantados para ver se os testes percebem, e mudar um papel só depois de comparar o
antigo e o novo às cegas.

Recomendação, ainda sem decisão: não criar um agente CTO. Prioridade, produto, risco e merge ficam
com o operador, e a tech lead leva a ele só o que precisa de decisão.
