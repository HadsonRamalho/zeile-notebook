# Plano: migrar o motor de permissões para o Strig

Status: **concluído** (2026-12-30), fases 0 a 5; ver a [ADR 0008](decisions/0008-strig-decides-permissions.md).
Falta rodar em produção a consulta da fase 3 **antes** do deploy. Alvo: [`strig` 1.2.0](https://docs.rs/strig/1.2.0), a versão mais
recente no crates.io nesta data.

O plano troca **quem decide** (`CapabilitySet::evaluate`) pelo Strig. Continuam iguais: a tabela
`permission_grants`, o catálogo em `sec/catalog/`, as rotas, o JSON de `/capabilities` e os pontos que
chamam `can`, `require` e `require_team_permission`. Não há migration, então voltar atrás é reverter
um PR.

## 1. O encaixe foi medido

Um crate descartável comparou uma cópia de `evaluate`/`target_level` com o Strig 1.2.0, usando o
`contracts/permission-catalog.json` real: 94 permissões, 5 alvos e grants sorteados com semente fixa.

| Configuração do Strig | Decisões | Abriu acesso indevido | Negou acesso devido |
|---|---:|---:|---:|
| `MostSpecific` + guarda de alvo nulo | 235.000 | **0** | **0** |
| Estratégia padrão (`DenyOverrides`) | 235.000 | 0 | 19.562 |
| `MostSpecific` sem a guarda de alvo nulo | 235.000 | 12.397 | 8.896 |

Custo por decisão com 8 grants: 0,6 µs hoje, 1,4 µs no Strig, sem contar a montagem do recurso. É
irrelevante perto da consulta ao banco que carrega os grants.

O que o experimento **não** cobre: a cópia do motor não é o código do repositório, e o sujeito foi
fixado em `Any`. A fase 2 refaz a comparação contra o código real e com sujeitos reais.

## 2. Mapeamento

| Zeile | Strig |
|---|---|
| `implied_by` | `PermissionDef::implied_by` |
| alvos `block > block_type > notebook > team > global` | ordem do caminho em `Resource::from_path`; `global` é implícito |
| `team` e `global` aceitos por qualquer permissão | `broad_target("team")`; `global` já é amplo |
| nível mais específico decide, `deny` vence no empate | `strategy(MostSpecific)` |
| dono do notebook | `override_with(ResourceOwner::new("owner"))` |
| `team.manage` libera tudo | `override_with(PermissionHolder::new("team.manage"))` |
| `public_baseline` (sintético) | grant com `SubjectMatcher::Any` |
| `ensure_team_not_locked` | invariante `NoLockout` |
| `is_self_subject` | invariante `NoSelfManagement` |

`tier`, `label` e `view` seguem no catálogo do Zeile, que continua sendo a fonte de verdade.

### Armadilhas: cada uma vira teste antes do código

1. **A estratégia padrão é outra.** Sem `MostSpecific`, um `deny` amplo passa a vencer um `allow`
   específico.
2. **Alvo sem id significa o oposto.** No Zeile, `block_type` com `target_value` nulo não casa com
   nada. No Strig, `TargetSelector { id: None }` casa com **qualquer** bloco. O adaptador descarta essas
   linhas.
3. **Chave fora do catálogo.** Hoje o dono recebe `true` para qualquer texto. O Strig nega antes de
   consultar os overrides. É mais seguro, mas quebra um caso real (fase 0).
4. **`public_baseline` não é um principal de ninguém.** Traduzido ao pé da letra, notebook público
   deixa de abrir.
5. **`Subject::user` já é `authenticated`.** Os grants públicos continuam no banco quando o notebook
   volta a ser privado. O filtro `if ctx.is_public` da consulta **tem de permanecer**.
6. **`PermissionHolder` avalia no recurso pedido**, e o motor atual avalia `team.manage` sem bloco. Só
   diverge se houver `team.manage` mirando bloco, o que `validate_grant` já recusa. A consulta da fase
   3 confirma.
7. **Alvo `chat` não tem efeito hoje** (`target_level` devolve `None`), apesar do que diz
   `permissions-design.md`. A migração preserva isso: `chat` não entra no caminho do recurso.

## 3. Como o TDD se aplica

Cada fase é um PR com commits nesta ordem:

1. **Vermelho**: o teste, falhando pelo motivo esperado. A saída da falha vai na descrição do PR.
2. **Verde**: o mínimo que faz passar.
3. **Refatoração**: sem mudar teste.

Testes de caracterização (fase 0) nascem verdes, porque descrevem o que já existe. Para provar que
detectam erro, quebre o motor de propósito (por exemplo, troque `>` por `>=` em `level > best_level`),
veja o teste falhar e desfaça.

**Correção de comportamento nunca vai no mesmo PR que a troca do motor.** Se o PR da troca mudar uma
decisão, é bug.

## 4. Fases

### Fase 0 — Rede de segurança

**0a. Tabela de decisões compartilhada.** Hoje o teste TS repete à mão os casos do Rust.

- Teste: `decision_table_matches_engine` (Rust) e `engine.parity.test.ts` leem o mesmo
  `contracts/permission-decisions.json`, com `{ name, all, grants, key, target, expected }`.
- Casos: os 7 atuais; cada par de níveis vizinhos nos dois sentidos; empate nas duas ordens; implicação
  transitiva; ids de outro notebook, bloco e tipo; alvo nulo; `deny` em `chat`.
- Os valores de `expected` são escritos à mão, não gerados pelo motor sob teste.

**0b. Bug: a chave de TypeScript não existe.** `Language::Typescript` vira
`notebook.blocks.typescript.execute`, mas o catálogo só tem `tsx`. Hoje só dono e `team.manage` passam,
e só porque o atalho aceita qualquer texto. Com o Strig, ninguém passaria.

```rust
#[test]
fn every_language_has_an_execute_permission() {
    for language in Language::ALL {
        let key = language.execute_permission();
        assert!(catalog().contains(&key), "{key} is not in the catalog");
    }
}
```

- Verde: criar `Language::ALL` e `execute_permission()`, com `Typescript => "tsx"`, e usá-los nas duas
  chamadas de `domain/challenge/controller.rs`. O `block_type` do alvo também passa a ser `tsx`.
- Efeito: quem tem `notebook.blocks.execute` passa a poder enviar solução em TypeScript.

**Pronto quando:** Rust e TS leem a mesma tabela, e a mutação proposital reprova os dois.

### Fase 1 — Catálogo no Strig

```toml
strig = { version = "1.2", default-features = false }
```

Sem as features padrão ficam de fora `audit` e `tz`, que esta migração não usa.

- Testes, em `sec/policy/catalog.rs`:
  - `strig_accepts_the_catalog`: a construção não falha;
  - `same_keys_and_same_implications`: para cada chave, `effective()` do Strig é igual a
    `effective_keys()`;
  - `same_targets`: `allows_target` concorda com a regra de `validate_grant` para as 94 permissões × 6
    alvos;
  - `an_implication_cycle_is_refused`: proteção nova, que o catálogo atual não tem.
- Verde: `to_strig_catalog(&Catalog)`, chamado em `catalog::init()` para falhar no boot.

**Pronto quando:** o servidor sobe validando os dois catálogos e nenhuma decisão usa o Strig.

### Fase 2 — Adaptador e motor, ainda sem uso

Um teste por armadilha da seção 2, em `sec/policy/engine.rs`:

| Teste | Armadilha |
|---|---|
| `specific_allow_beats_broad_deny` | 1 |
| `a_target_without_id_matches_nothing` (notebook, bloco e tipo) | 2 |
| `unknown_key_is_denied_even_for_the_owner` | 3 |
| `public_baseline_opens_for_anonymous_and_signed_in` | 4 |
| `chat_target_has_no_effect` | 7 |

Verde:

```rust
/// `None` drops the row: in Strig a target without an id matches every instance.
fn to_target(grant: &PermissionGrant) -> Option<TargetSelector> {
    let id = |id: Option<Uuid>| id.map(|id| id.to_string());
    match grant.target_kind {
        GrantTargetKind::Global => Some(TargetSelector::global()),
        GrantTargetKind::Team => Some(TargetSelector::kind("team")),
        GrantTargetKind::Notebook => Some(TargetSelector::exact("notebook", id(grant.target_id)?)),
        GrantTargetKind::Block => Some(TargetSelector::exact("block", id(grant.target_id)?)),
        GrantTargetKind::BlockType => {
            Some(TargetSelector::exact("block_type", grant.target_value.clone()?))
        }
        GrantTargetKind::Chat => None,
    }
}

let engine = Engine::builder(catalog)
    .strategy(MostSpecific)
    .override_with(ResourceOwner::new("owner"))
    .override_with(PermissionHolder::new("team.manage"))
    .build()?;
```

O caminho do recurso é `[block?, block_type?, notebook, team]`. O passo `team` entra sempre, com id nulo
quando não há time, porque o motor atual aceita grant de time sem conferir o id.

**Teste diferencial**, `strig_agrees_with_the_legacy_engine`: grants sorteados com semente fixa, motor
real contra Strig, zero divergência. Ele precisa de duas salvaguardas:

- sortear 80% das chaves entre as que implicam a chave pedida; senão quase tudo dá "negado" e o teste
  passa sem testar nada;
- exigir um mínimo de decisões `true` (no experimento foram 34%).

A única divergência aceita é chave fora do catálogo, coberta por teste próprio.

**Pronto quando:** a tabela da fase 0 e o diferencial passam com o Strig.

### Fase 3 — A troca

Antes, em produção e só leitura, procure linhas que a API recusaria hoje:

```sql
SELECT id, permission_key, target_kind, target_id, target_value, effect
FROM permission_grants
WHERE (target_kind IN ('notebook', 'block', 'chat') AND target_id IS NULL)
   OR (target_kind = 'block_type' AND target_value IS NULL)
   OR (permission_key = 'team.manage' AND target_kind NOT IN ('team', 'global'));

SELECT DISTINCT permission_key FROM permission_grants ORDER BY 1;
```

A primeira deve voltar vazia. Na segunda, toda chave deve existir em `permission-catalog.json`. Se algo
aparecer, decida linha a linha antes de trocar.

- Testes contra Postgres (`test_toolchain::database_url()`), escritos e **verdes com o motor antigo**
  antes da troca:
  - `private_notebook_ignores_leftover_public_grants` (armadilha 5);
  - `user_deny_beats_role_allow_in_the_same_team`;
  - `role_of_another_team_grants_nothing`;
  - `anonymous_reads_public_and_cannot_edit`;
  - `snapshot_json_is_unchanged`, comparando o JSON de `/capabilities`.
- Verde: `CapabilitySet::can` monta `Request` e chama `engine.check`. Assinaturas públicas ficam iguais.
- Refatoração: o motor antigo vai para `#[cfg(test)]` e segue servindo ao diferencial.

**Pronto quando:** toda a suíte passa sem editar nenhum teste existente. **Reversão:** reverter o PR.

### Fase 4 — Validação e regras de escrita

**4a. `validate_grant`** passa a usar `Engine::validate_grant` para chave e alvo. A checagem de formato
(id nulo) **continua no Zeile**, porque para o Strig alvo sem id é válido. Os 6 testes atuais não mudam.

**4b. Bloqueio do time.** Hoje `ensure_team_not_locked` grava, confere e desfaz em caso de erro, com até
4 permissões × N membros consultas. Se o processo cair no meio, o time fica bloqueado.

- Testes: `last_admin_cannot_be_demoted`, `refused_change_writes_nothing`,
  `two_concurrent_demotions_keep_one_admin`.
- Verde: em uma transação, travar a linha do time (`FOR UPDATE`), carregar membros e grants uma vez,
  chamar `Governance::apply` com `NoLockout` e `NoSelfManagement` e gravar só no `Ok`.
- Saída de membro é `Mutation::RevokeRole`; troca de cargo são duas mutações, e a edição de cargo troca
  vários grants. Nesses casos confira só o **estado final** com `engine.check`: `apply` passo a passo
  recusaria um estado intermediário válido.
- As mensagens de `ApiError` continuam as do Zeile.

**Como ficou:** a 4b não usa `Governance`. Tudo passa por `change_team_access`, que aplica a mudança na
transação, confere o estado final com o Strig e desfaz se for recusada. É um caminho só para mudanças
simples e em lote. `is_self_subject` continua no Zeile.

### Fase 5 — Limpeza

- Remover o motor antigo e o teste diferencial. A tabela de decisões passa a ser o contrato.
- ADR `0008`, substituindo a parte "motor" da [0003](decisions/0003-permission-model.md).
- Atualizar `permissions-design.md` (seção 6 e o caso `chat`) e `architecture/testing.md`, que ainda
  aponta `lib/permissions/engine.ts`; o arquivo está em `domain/permissions/`.

## 5. Falhas que já existiam

Reproduzidas por teste e corrigidas antes da fase 0, em `routes/permission_test.rs`.

| Prioridade | Falha | Primeiro teste |
|---|---|---|
| **Antes de tudo** | `PATCH /team/{id}/roles` exige só `team.roles.edit_role_name`, mas aceita `canManageTeam` e os outros bools. Quem pode renomear cargo pode se promover a administrador. Também não passa por `is_self_subject` nem por `ensure_team_not_locked`. | `renaming_a_role_does_not_allow_changing_its_permissions` |
| Alta | O WebSocket guarda as permissões na conexão e não as relê. Quem perde `notebook.edit` segue editando até desconectar, ao contrário do que diz a ADR 0003. | `revoked_editor_cannot_send_changes_on_an_open_socket` |
| Média | `replace_team_role_grants` apaga **todos** os grants do cargo, inclusive `deny` e os por notebook. Mudar um bool pode reabrir um acesso negado. | `toggling_a_flag_keeps_granular_denies` |

## 6. Fora do escopo

- **Strig no navegador.** O wasm do pacote npm tem 6,8 MB (1,5 MB com gzip) para substituir 95 linhas que
  só escondem botão. O `engine.ts` fica, preso à tabela da fase 0.
- **`strig-postgres` e `strig-sync`.** O `LISTEN zeile_caps` já resolve o tempo real, e adotar o
  armazenamento deles exigiria migration.
- **Auditoria, aprovações, ReBAC e `NoEscalation`.** Ficam possíveis depois, cada um com decisão própria.

## 7. Verificação de cada PR

```bash
cargo fmt --all --check --manifest-path rust-server/Cargo.toml
cargo clippy --all-targets --manifest-path rust-server/Cargo.toml -- -D warnings
TEST_MIGRATION_DATABASE_URL=postgres://zeile:zeilepass@localhost:5432/zeile_migration_test \
  cargo test --manifest-path rust-server/Cargo.toml
pnpm lint && pnpm types:check && pnpm test
```

Sem `TEST_MIGRATION_DATABASE_URL` os testes de banco são **pulados e aparecem como aprovados**. Nas fases
3 e 4, defina também `ZEILE_REQUIRE_TOOLCHAINS=1` ou confira no CI.

## 8. Ordem

```
correção do PATCH de cargos ─┐
fase 0 ──────────────────────┴─> 1 ─> 2 ─> 3 ─> 4 ─> 5
```

As outras duas falhas da seção 5 cabem em qualquer ponto depois da fase 3.
