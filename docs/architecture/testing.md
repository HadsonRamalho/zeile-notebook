# Testes

## Ferramentas 🔴

**Vitest** no frontend — ESM nativo, sem transpilação extra, `@testing-library/react` quando a
suíte alcançar componente de UI. **`#[cfg(test)]`** no Rust — zero dependência nova.
**Playwright** para o comportamento que só aparece em um navegador real.

## Quando uma suíte é obrigatória 🔴

Só quando um **módulo de domínio** é criado ou tocado — não existe piso percentual de
cobertura. Partindo de uma base ampla de código sem teste, qualquer número mínimo seria chute e
incentivaria testar o que é fácil de testar em vez do que importa. Componente de UI **nunca** é
obrigado a ter suíte; se você escolher testar um, a suíte de caminho feliz sozinha é proibida
(ver regra de "como" abaixo).

Os quatro primeiros módulos cobertos, por serem as duas áreas de maior consequência
(autorização e integridade do documento do usuário):

- `lib/permissions/engine.ts` — precedência de nível, `deny` vence `allow` no mesmo nível,
  `implied_by` transitivo e circular, catálogo vazio, default deny.
- `sec/catalog/` + `controllers/permissions.rs` — **teste de paridade cross-linguagem**: a
  mesma regra de precedência está implementada duas vezes (TS e Rust) e nada além do teste
  garante que concordem. O Rust serializa o catálogo em `contracts/permission-catalog.json`
  (snapshot test, `UPDATE_PERMISSION_CATALOG_SNAPSHOT=1` regenera); a suíte TS consome o mesmo
  arquivo repetindo os casos do Rust.
- `models/notebook.rs` — lógica Automerge.
- `lib/drawing-scene.ts` + `free-drawing/engine.ts` — inclusive a invariante de
  `drawing-scene.ts:50` ("só reescreve quando o conteúdo muda"), cuja quebra causa loop de eco.

## Como uma suíte é escrita, quando existe 🔴

Cobre caminho feliz **e** caminho de exceção — erro, vazio, loading — sempre que ambos
existirem no módulo. Uma suíte que só testa o caminho feliz dá sensação de segurança sem pegar
o bug que motivou o teste em primeiro lugar.

## Rede de teste antes de reorganização 🔴

Nenhuma refatoração estrutural grande (mover diretório, quebrar arquivo grande por
responsabilidade) acontece antes de existir cobertura no que ela toca. Isso tornou a ordem das
etapas do plano de execução uma decisão de fato, não só de preferência — a suíte de
`lib/permissions/engine.ts` e `models/notebook.rs`, por exemplo, precisou existir antes da
quebra em camadas do Rust ([rust-rules.md](rust-rules.md)) e antes da reorganização em
`features/` ([frontend-rules.md](frontend-rules.md)).

## Ferramenta ausente no CI é falha 🔴

Vários testes do Rust compilam e executam código de verdade, e outros usam um Postgres real. Todos
decidem se podem rodar em um lugar só, `rust-server/src/test_toolchain.rs`:

- sem a ferramenta e sem `ZEILE_REQUIRE_TOOLCHAINS`, o teste é pulado (máquina de quem desenvolve);
- com `ZEILE_REQUIRE_TOOLCHAINS=1`, que o job `rust-test` define, a ausência **reprova** o teste.

Teste novo que dependa de ferramenta externa usa `test_toolchain::ready(...)` ou
`test_toolchain::database_url()`. Não escreva outro `if` com `return`: um teste pulado aparece como
aprovado.

`rust-server/scripts/install_ci_toolchains.sh` instala as ferramentas no runner, com versão e
checksum fixos, e confere que o `bwrap` isola processos, rede e arquivos. As versões acompanham o
`rust-server/Dockerfile`, com duas diferenças:

- o `Dockerfile` instala o `wasmtime` mais recente; o script fixa uma versão;
- Go e Zig ficam fora de `/usr/bin`, e o sandbox de compilação só procura em `/usr/bin` e `/bin`. O
  script define `GO_PATH`, `ZIG_PATH` e `CPP_PATH` com o caminho completo.

Para rodar tudo na sua máquina, com as ferramentas instaladas e um Postgres descartável e vazio (um
dos testes aplica as migrations do zero):

```bash
ZEILE_REQUIRE_TOOLCHAINS=1 \
TEST_MIGRATION_DATABASE_URL=postgres://zeile:zeilepass@localhost:5432/zeile_migration_test \
cargo test --manifest-path rust-server/Cargo.toml
```

## Testes de navegador 🔴

Ficam em `e2e/`, em arquivos `*.e2e.ts`, e rodam no Playwright com Chromium e Firefox. O Vitest não
os vê. Eles abrem o **app real**, compilado, sem backend:

```bash
pnpm exec playwright install chromium firefox   # uma vez
pnpm test:browser:build                         # compila apontando a API para o próprio app
pnpm test:browser                               # sobe o app nas portas 3100 e 3101 (esta como no desktop) e roda os testes
```

O que `e2e/support/` oferece:

| Arquivo | Papel |
|---|---|
| `test.ts` | `test` e `expect` com tudo ligado. `openNotebook(...blocos)` abre a página do caderno já autenticada. |
| `api.ts` | API HTTP simulada. `api.on("POST", "/run/go", ...)` define a resposta; `api.requestsTo(...)` mostra o que o app enviou. |
| `live-notebook.ts` | O outro lado do WebSocket, com o protocolo real do Automerge. `notebook.block(id)` traz o que o usuário editou. |
| `session.ts` | Sessão que a página guarda (desktop, conta local, servidor sem cookies de sessão). |
| `cookie-session.ts` | Servidor que guarda a sessão em cookies `HttpOnly`, em `/backend`. Sem ele, `/backend` responde 404. |
| `network.ts` | Regra de rede (abaixo). |
| `cdn.ts` | Cópias locais do que o app busca em CDN. |
| `csp.ts` | O que a política de conteúdo teria barrado (abaixo). |

**Nenhum teste acessa a rede externa.** Toda URL fora do app é abortada e registrada em
`network.blocked`. Quando o bloco precisa de um arquivo de CDN, o teste o fornece de `node_modules`
com `network.serveFile(...)` ou `network.serve(...)`. Limites atuais:

- o Python usa o pacote `pyodide`, na mesma versão do app, que não traz numpy, pandas nem matplotlib;
- o Typst usa uma fonte do KaTeX no lugar das fontes padrão, que não estão no npm.

**Todo teste confere a política de conteúdo.** Ele falha ao terminar se a página, um iframe ou um Worker
fez algo que a política barraria ([security.md](security.md)). Um teste que acessa de propósito um
endereço de fora avisa antes, com `policy.expect(url)`. O que um Worker faz só aparece no Chromium: o
Playwright não intercepta os relatórios que o Firefox envia, e eles vão para o log do servidor de teste.

Service workers ficam desligados, porque as requisições deles não passariam por essa regra.

## Mudou X ⇒ verifique Y

- Módulo de domínio novo (frontend ou Rust) ⇒ pergunte se cabe numa das quatro áreas de maior
  consequência do repo (autorização, integridade de documento, execução de código, dado
  financeiro/pessoal) antes de decidir que a suíte pode esperar.
- Regra de precedência de permissão muda em `engine.ts` **ou** em `permissions.rs` ⇒ os dois
  precisam mudar juntos; o teste de paridade cross-linguagem acusa se um ficar atrás.
- Teste de migration novo ⇒ confirme que roda contra Postgres real no CI, não só compila.
- Versão de compilador muda no `rust-server/Dockerfile` ⇒ atualize versão e checksum em
  `install_ci_toolchains.sh`.
- URL de CDN muda em um bloco ⇒ atualize `e2e/support/cdn.ts`.
- Versão do Pyodide ou do compilador do Typst muda ⇒ mude junto o pacote no `package.json`, os hashes no
  código e a URL em `e2e/support/cdn.ts`. `isolation-guard.test.ts` acusa o que ficar para trás.
- Formato da sessão muda ⇒ atualize `e2e/support/session.ts` e `e2e/support/cookie-session.ts`.
