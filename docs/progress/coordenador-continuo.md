# Tarefa: primeira versão do coordenador contínuo

- ID: coordenador-continuo
- Responsável: agente desta execução; operador para o piloto
- Atualizado: 2027-01-01, revisão 8
- Estado: parcial
- Checkout: `feat/coordenador-continuo`, a partir de `c1a3617`

## Objetivo e limites

Executar uma tarefa aprovada com agentes externos, verificar, guardar evidências e parar para o
operador. Fora: merge automático, várias tarefas ao mesmo tempo, leitura de trackers.

## Checklist e progresso

- [x] Proposta aprovada e decisões PD-66, PD-67 e PD-68 registradas.
- [x] Crate `carapana-coordinator` e comandos `carapanan work`.
- [x] Teste real com Claude Code e um revisor de outra família em repositório descartável.
- [x] Agentes em documentos editáveis (PD-69), com testador que usa o programa.
- [x] Teste real de tela: o testador abriu o navegador, guardou prints em três tamanhos e aprovou.
- [x] Tech lead que planeja, acompanha falhas e pode parar a tarefa.
- [x] Product owner e suporte que propõem tarefas (PD-70), testados com relatos fictícios.
- [x] Checagens na base antes da execução, para achar ambiente quebrado sem gastar cota.
- [x] Chat no terminal com o Claude Code (PD-71), testado com o programa real.
- [x] Web e celular com dados reais e pareamento (PD-72), testados com o programa real.
- [x] Chat com OpenCode (PD-73), testado com o programa real.
- [x] Editar agentes pela web (PD-74).
- [x] Escala de agentes por card (PD-75), testada com a tech lead real.
- [x] Pesquisa de uma ideia antes dos cards (PD-77).
- [x] Repetir uma vez a checagem que falhou e apontar a instável (PD-78).
- [x] Textos sobre as entregas e marca de "no ar" (PD-76).
- [x] Abrir uma PR real.
- [x] Primeiras tarefas no repositório do piloto.
- [x] Trazer uma tarefa do tracker e comentar a entrega (PD-79), com tracker simulado.
- [ ] Conectar o tracker real e fazer uma entrega completa.
- [ ] Vídeo de interface como checagem do piloto.
- [ ] Prova de que a aprovação veio de uma pessoa.

## Decisões e referências

- O agente não faz commit: a sandbox do Claude Code não escreve no `.git` do repositório.
- `opencode run` executa comandos sem perguntar. O revisor usa `--standalone` com tudo negado.
- Hooks, configurações e MCPs do repositório não são carregados pelo executor.
- A documentação do Claude Code avisa que a sandbox de Bash não é uma fronteira de segurança.
  Usar só em repositório confiável.
- O Claude Code cria arquivos vazios (`.bashrc`, `.mcp.json`) no projeto enquanto usa a sandbox. Com
  SIGTERM ele os apaga e salva a sessão em menos de um segundo; com SIGKILL eles ficam. Por isso a
  interrupção pede antes de matar, e a tarefa interrompida continua a mesma sessão.

## Evidências e validação

- `crates/carapana-coordinator/tests/opencode.rs` cobre o OpenCode com um programa simulado. O teste
  ignorado usa o real e prova que uma pasta que libera tudo ainda pergunta.
- `crates/carapana-coordinator/tests/cycle.rs` cobre o ciclo com Git e isolamento reais.

## Bloqueios e próxima ação

Teste do operador no celular. Depois, os próximos agentes.
