# 0008 — O Strig decide as permissões

## Contexto

A regra de precedência da [0003](0003-permission-model.md) era código próprio em
`controllers/permissions.rs`. O [Strig](https://docs.rs/strig/1.2.0) implementa a mesma regra, com
validação de catálogo mais rígida e explicação de cada decisão.

## Alternativas e decisão

- **Manter o motor próprio.** Descartada: duplica uma biblioteca testada.
- **Adotar também o armazenamento e o tempo real do Strig** (`strig-postgres`, `strig-sync`).
  Descartada: exige migration, e o `LISTEN zeile_caps` já atende.
- **Usar o Strig no navegador.** Descartada: 1,5 MB de wasm comprimido para substituir 95 linhas que só
  escondem botões.
- **Decisão:** o Strig decide no servidor. O catálogo em `sec/catalog/` e a tabela `permission_grants`
  continuam sendo a fonte de verdade; `sec/policy/` só traduz.

## Consequências

- A estratégia **tem de ser** `MostSpecific`. A padrão do Strig faz um `deny` amplo vencer um `allow`
  específico.
- Alvo sem id significa "qualquer um" no Strig. `to_grant` descarta essas linhas.
- Permissão fora do catálogo é negada até para o dono. Antes, o dono recebia `true` para qualquer texto.
- Ciclo em `implied_by` impede o servidor de subir.
- Toda mudança de membro, cargo ou grant de time passa por `change_team_access`, que trava o time e
  desfaz o que o deixaria sem administrador. A checagem é do estado final, não a `Governance` do Strig:
  ela julga uma mutação por vez, e editar um cargo troca vários grants de uma vez.
- Durante a troca, um teste comparou os dois motores em 22.560 decisões sorteadas, sem divergência. Ele
  saiu junto com o motor antigo; `contracts/permission-decisions.json` ficou como contrato.

## Status

Aceita.
