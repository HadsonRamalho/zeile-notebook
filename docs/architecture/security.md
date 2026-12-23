# Segurança

## Segredo nunca em `NEXT_PUBLIC_*` 🔴

Qualquer variável `NEXT_PUBLIC_*` é inlined no bundle JavaScript servido ao cliente — nunca
recebe segredo. `GITHUB_TOKEN` (usado só para ler contagem de estrelas, zero escopo necessário
no PAT) é server-only por isso; um teste de guarda bloqueia qualquer `NEXT_PUBLIC_*` cujo nome
sugira segredo. Tabela completa de variáveis em [env-vars.md](env-vars.md).

## Cabeçalhos das páginas 🔴

`lib/security-headers.mjs` define os cabeçalhos que o Next envia, no site e no desktop:

- `nosniff`, `Referrer-Policy: strict-origin-when-cross-origin` e `X-Frame-Options: SAMEORIGIN` já valem.
  Nenhuma página do Zeile, nem a pública, pode ser incorporada por outro site.
- A política de conteúdo (CSP) está **só em modo de relatório**: o navegador avisa o que barraria em
  `/api/csp-report`, que registra uma linha `csp-violation` no log, com diretiva, origem e tipo de
  página, sem caminhos completos nem parâmetros. Nada é bloqueado.

Os endereços da API vêm de `NEXT_PUBLIC_*` durante o build. `script-src` não libera nenhum outro host.
Ainda precisa de `'unsafe-inline'` (scripts de início do Next) e `'unsafe-eval'` (Python, TSX e
Sandpack, em iframes que herdam a política da página). O service worker não recebe a política, porque repete os
pedidos das páginas, inclusive imagens de qualquer endereço.

## CORS por ambiente 🔴

Lista de origens permitidas vem de `CORS_ALLOWED_ORIGINS` (env, separado por vírgula), nunca
wildcard. Sem a variável definida, só `localhost:3000`, `127.0.0.1:3000` e `FRONTEND_URL` são
aceitos — suficiente para dev, insuficiente (e proposital) para produção sem configurar.

## Body limit por rota 🔴

1 MB global; override de 100 MB só nas rotas que legitimamente recebem payload grande:
`PUT /notebook/{id}/content` e `POST /notebook/{id}/snapshots`. 100 MB em toda rota, sem rate
limit, é vetor de negação de serviço barato — a combinação dos dois (body limit + rate limit
abaixo) é o que fecha o vetor.

## Rate limit 🔴

Janela fixa por IP, resposta 429 com `Retry-After`, nas rotas onde o custo de abuso é real e
distinto:

| Rota | Razão |
|---|---|
| `POST /user/login` | força bruta de credencial |
| `POST /user/forgot-password` | enumeração de e-mail cadastrado + custo de envio via `lettre` |
| Convite de time | spam de e-mail |
| `/run`, `/run/{go,cpp,zig}`, amostras e submissões de challenge | custo de CPU (compilação + execução) |

As rotas de execução contam por **conta**, não por IP: 60 por minuto somando todas elas
(`EXECUTION_USER`). Contas atrás do mesmo IP não se bloqueiam, e trocar de IP não dá cota nova. O valor
é a soma das seis cotas de 10 por minuto que antes valiam por IP e rota, então nenhuma conta ficou com
menos. Sem conta válida, continua a cota de 10 por minuto por IP e rota (`JUDGE`).

Taxa e **concorrência** são complementares. Uma conta pode ter até 20 execuções rodando ou na fila;
acima disso a resposta é o mesmo 429 com `Retry-After` ([sandbox.md](sandbox.md)).

O IP é o da conexão, no rate limit e nos logs de execução. `X-Forwarded-For` não é lido: quem
escreve o cabeçalho é o cliente. Atrás de um proxy reverso, o IP visto é o do proxy.

A exceção é a chamada repassada pelo servidor do site. Quando `x-zeile-proxy-secret` confere com
`ZEILE_PROXY_SECRET` (comparação em tempo constante), vale o endereço de `x-real-ip`. Sem a variável,
ou com menos de 32 caracteres, o servidor avisa no log ao iniciar e continua usando o IP da conexão.

## Sessão em cookies que a página não lê 🔴

O site chama a API pelo próprio endereço, então os cookies são de primeira parte. O cliente pede esse
modo com `x-zeile-session: cookie` no login, no cadastro e na renovação; a resposta traz só
`expiresInSecs`. `cookieSession: true` em `GET /api/auth/providers` indica que o servidor sabe fazer isso.

| Cookie | Conteúdo | Validade |
|---|---|---|
| `__Host-zeile_access` | token de acesso | 15 min |
| `__Host-zeile_refresh` | token de renovação | 30 dias |
| `__Host-zeile_oauth` | segredo que liga o login ao navegador | 10 min |

Todos são `HttpOnly`, `Secure`, `SameSite=Strict` e sem `Domain`. `Strict` serve porque nenhuma página
depende da sessão na navegação: ela só é usada em chamadas que a própria página faz. Quando
`FRONTEND_URL` não é `https`, os nomes perdem o prefixo `__Host-` e os cookies perdem `Secure`.

Regras que o servidor garante:

- token que chegou em cookie nunca volta no corpo da resposta;
- com `Authorization` presente, os cookies são ignorados;
- mudança de estado com cookie de sessão, ou pedindo cookies, exige `Origin` conhecido; sem `Origin`, 403;
- WebSocket com `Origin` desconhecido recebe 403;
- cookie de renovação sem o de acesso responde 401, em vez de tratar a pessoa como visitante;
- renovação repetida em até 30 s (duas abas) recebe outra sessão. Depois disso, o reuso encerra todas.

**WebSocket.** Conecta direto à API, onde esses cookies não existem. O cliente pede
`POST /api/notebook/{id}/ws-ticket` e envia `zeile_ticket, <tíquete>` em `Sec-WebSocket-Protocol`. O
tíquete vale 30 s, uma vez, para aquela pessoa e aquele caderno. Cada reconexão pede outro.

**OAuth.** Com `?session=cookie` no início, o retorno leva ao site um código de uso único (60 s) no
lugar dos tokens. `POST /api/user/oauth/exchange` troca o código pela sessão, só no navegador que tem
`__Host-zeile_oauth`. O vínculo de conta segue o mesmo desenho e termina em
`POST /api/user/link/{provider}/confirm`, que também confere a pessoa autenticada.

Tíquetes e códigos ficam na memória do processo. Reiniciar o servidor os descarta, e o cliente pede outros.

**No site.** `lib/api/cloud-session.ts` decide o esquema uma vez por página, antes da primeira chamada:

- `/backend/*` é repassado à API pelo `vercel.json`, que acrescenta o segredo do IP a partir do ambiente;
- se `/backend/auth/providers` não anuncia `cookieSession`, a página continua guardando os tokens;
- os tokens antigos só são apagados depois que o servidor os troca por cookies e o navegador os aceita;
- cada espera tem limite, e a página abre em até 12 s mesmo sem resposta de `/backend`. Se a troca dos
  tokens fica sem resposta, a página pede outro token direto à API enquanto o antigo ainda é aceito;
- a renovação é uma por vez entre abas (`navigator.locks`), e uma aba presa não segura as outras. Só uma
  recusa do servidor encerra a sessão;
- o `localStorage` guarda se há sessão e de quem ela é, nunca uma credencial;
- a fila offline guarda a alteração sem cabeçalhos e só a reenvia para a mesma pessoa. Rotas de `/user`
  não entram nela, e o esquema de tokens não usa a fila.

**Esquema anterior.** `Authorization: Bearer`, tokens no corpo e tokens na URL do OAuth continuam
aceitos. O prazo para o site deixar de usá-los é de 30 dias depois da publicação dos cookies. O
aplicativo desktop continua com `Bearer`: ele serve a página por `http` em `127.0.0.1`, onde nem toda
webview aceita cookies `Secure`.

## Erro de infraestrutura nunca vaza no 500 🔴

O cliente recebe mensagem genérica com código; o detalhe completo (nome de tabela, de
constraint, de coluna) vai só para o log estruturado do servidor. `details` é zerado em toda
resposta 5xx — inclusive `MISSING_ENV_VAR`, que citava o nome exato da variável faltante antes
desta regra. Combina com o mapeamento de erro Diesel por causa
([database.md](database.md), [rust-rules.md](rust-rules.md)).

## PII em log: decisão explícita de não regular ⚪

O Zeile coleta e-mail, nome, conteúdo de notebook e mensagem de chat, e **nada proíbe** logar
qualquer um deles hoje. Isso fica registrado como decisão, não omissão — se um caso concreto de
exposição aparecer (ex.: conteúdo de notebook em `console.log` do servidor), a resposta é regra
nova, não "sempre foi proibido".

## Mudou X ⇒ verifique Y

- Chamada nova à API no site ⇒ passe por `createResultApi`. Uma URL montada à mão com
  `NEXT_PUBLIC_API` não leva a sessão.
- `/backend` muda de nome ⇒ mude junto `vercel.json`, `next.config.mjs`, `middleware.ts` e `lib/api/site-api.ts`.
- Rota nova que inicia, renova ou encerra sessão ⇒ entra em `SESSION_ROUTES`
  (`controllers/session_cookies.rs`), para um cookie vencido não bloquear um login novo.
- O navegador passa a acessar um endereço novo ⇒ inclua em `lib/security-headers.mjs`; os testes de
  navegador falham se ele faltar.
- Rota nova que aceita payload grande (upload, import) ⇒ body limit dedicado nessa rota
  específica, nunca subir o limite global.
- Rota nova de custo alto por requisição (envio de e-mail, execução de código, criação em massa)
  ⇒ considerar rate limit dedicado, seguindo a tabela acima como referência de razão.
- Nova var de ambiente com nome que poderia sugerir `NEXT_PUBLIC_*` por engano ⇒ conferir contra
  o teste de guarda e contra [env-vars.md](env-vars.md).
- `ApiError` nova que pode carregar detalhe sensível (mensagem de driver, path de arquivo) ⇒
  confirmar que o campo `details` da resposta 5xx é zerado para ela.
