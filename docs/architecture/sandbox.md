# Sandbox — execução não confiável

Cobre as duas metades do mesmo problema: código de usuário executado no navegador (TSX via
iframe, Python via Pyodide, SQL via sql.js) e código de usuário compilado/executado no servidor
(`executor/sandbox.rs`, `bwrap`/`prlimit`). São modelos de ameaça diferentes — o dano do lado
cliente fica local ao navegador de quem executa; o do lado servidor é compartilhado entre
sessões — mas listados lado a lado para que a assimetria entre eles seja decisão, não acidente.

## Servidor: isolamento por camada, já simétrico entre linguagens 🔴

`compile_rust`, `compile_go`, `compile_zig` e `compile_cpp` rodam todos dentro do mesmo envelope
`bwrap` (`--unshare-all --die-with-parent --new-session`, bind read-only de `/usr` `/lib` `/bin`,
workspace da sessão montado em `/app`), decidido em Q106 e registrado em
[0006-sandbox-compile-symmetry](../decisions/0006-sandbox-compile-symmetry.md). `env_clear()`
remove o ambiente do processo servidor (`DATABASE_URL`, `JWT_SECRET` incluídos) antes de invocar
o compilador. `RunLimits` (`cpu_secs`, `mem_kb`, `wall_ms`) é aplicado por completo via `prlimit`
(`--cpu`, `--as`) e `timeout` do tokio — Q107.

Na execução do binário (`run_safe_bin`), escrever a entrada, ler as duas saídas e esperar o fim
correm juntos sob o mesmo `wall_ms`. Cada fluxo guarda até `MAX_OUTPUT_BYTES` (1 MiB): ao passar
disso o grupo de processos é encerrado e a execução volta como erro de execução
(`runtime_error`), com o que coube e o aviso `OUTPUT_LIMIT_NOTICE` no início de `stderr`. Não há
status próprio no contrato. O log do servidor registra só o tamanho das saídas.

### Disponibilidade

`GET /capabilities` só anuncia as linguagens depois que um programa mínimo roda no mesmo envelope da
execução, em até 5 s; se falhar, o motivo vai para o log como aviso. Cada compilador é procurado no mesmo
caminho que a compilação usa (`executor/toolchain.rs`). Um resultado completo vale até o servidor
reiniciar; com algo faltando, a checagem se repete a pedido, no máximo uma por vez e a cada 60 s.

### Vagas, tempo total e limpeza

- **Vagas.** `JUDGE_CONCURRENCY` limita as execuções simultâneas do servidor. Uma conta usa no máximo
  metade delas (e pelo menos uma); o resto espera na fila da própria conta, sem ocupar a fila comum
  (`executor/slots.rs`). A taxa por conta está em [security.md](security.md).
- **Tempo total de uma avaliação.** `JUDGE_EVALUATION_LIMIT_SECS`, 1500 s por padrão. A conta parte do
  maior desafio gerado com o limite de tempo padrão, no pior caso: 200 casos × 5 s da submissão, 200 × 1 s
  da referência e 2 compilações de até 120 s somam 1440 s. Passou disso, a submissão termina como `error`
  com a mensagem do limite. O tempo na fila não conta. Nas amostras, os casos que sobram voltam como
  `TLE` com a mesma mensagem.
- **Submissões interrompidas.** Cada servidor renova `heartbeat_at` das submissões que estão com ele, na
  fila ou em execução, a cada 30 s. Ao iniciar, e depois a cada 30 s, ele encerra como `error` as
  pendentes sem renovação há 2 minutos. Assim um servidor não encerra as de outro que divide o mesmo
  banco. Se um resultado atrasado chegar, ele substitui o erro.
- **Limpeza.** `files/` perde a cada 20 minutos as pastas paradas há mais de 20 minutos, exceto as que
  uma compilação ou execução está usando (`executor/in_use.rs`) e o cache de compilação. O cache tem teto próprio
  (`ZEILE_BUILD_CACHE_MAX_MB`), conferido a cada 5 minutos: acima dele, novas compilações usam um cache
  privado, as que estão em andamento terminam, e então sai o cache inteiro da ferramenta que mais
  ocupa. O registro de uso fica na memória do processo: cada servidor precisa do seu próprio
  `files/` e do seu próprio cache.

Este é o lado de referência: qualquer garantia nova do lado cliente que pretenda ter paridade
com o servidor testa a hipótese contra este parágrafo primeiro.

## Cliente: Python em Worker dentro de iframe 🔴 (Q113)

O Pyodide roda em um Worker criado **dentro** de um iframe `sandbox="allow-scripts"`
(`lib/sandbox/python-frame.ts`). O iframe dá a origem opaca, que o Worker herda: sem cookies, sem
armazenamento e sem a página do app. Um Worker criado pela própria página teria a origem do app, e
por isso não basta. O Worker permite interromper um código que não termina sem travar a aba.

- **Um ambiente por caderno.** `PythonProvider` (`features/notebook/context/python-context.tsx`)
  dá um `PythonSandbox` aos blocos de uma página e o descarta quando ela fecha. Blocos do mesmo
  caderno compartilham variáveis e rodam um por vez.
- **Limite de tempo.** 60 s (`PYTHON_TIME_LIMIT_MS`), contados só durante o programa: o download do
  Pyodide e dos pacotes que o código importa fica de fora. Um download pedido pelo próprio programa
  (`micropip.install`) conta. No limite, ou no botão de parar, o iframe é removido; o próximo bloco
  abre outro, e a tela avisa que as variáveis foram perdidas.
- **Mensagens.** Página e iframe conversam por uma porta privada (`MessageChannel`), entregue uma
  vez ao iframe recém-criado. O código do usuário controla o Worker inteiro, então tudo o que vem
  dele passa por `parseFromPython` (`lib/sandbox/python-protocol.ts`), que confere forma, id da
  execução e tamanho: 1 MiB de texto, 20 figuras, 16 MiB de figuras. O script do iframe, fora do
  alcance desse código, encerra um Worker que envia mensagens sem parar.
- **Arquivos do Pyodide.** O service worker não controla um iframe de origem opaca, e o cache do
  navegador pode não valer para ele. A página baixa os arquivos da distribuição do Pyodide, só pelo nome e sem
  credenciais, e os entrega ao Worker. Assim o cache e o uso offline continuam valendo.
- **Sem página.** `js.document` não existe, e `input()` mostra um erro. `plt.show()` entrega a figura
  como PNG, que aparece no bloco.

O TSX (`lib/sandbox/tsx-sandbox.ts`) roda em iframe, mas ainda sem limite de tempo. sql.js
(`stores/sql-db-store.ts`) roda na página e precisa do mesmo tratamento.

## `allow-same-origin` é proibido no iframe TSX, para sempre 🔴 (Q114)

O iframe de preview hoje usa `sandbox="allow-scripts"` (`tsx-editor.tsx:51`). Isso é
correto **enquanto `allow-same-origin` nunca for adicionado** — a combinação dos dois anula o
isolamento: o conteúdo do iframe passa a poder acessar o DOM da página pai. O iframe do Python
segue a mesma regra. Um teste de guarda (`lib/sandbox/isolation-guard.test.ts`) falha se
`allow-same-origin` aparecer no código do app, ou se o Pyodide for carregado fora do Worker isolado.

A neutralização adicional de `window.parent` (`Object.defineProperty(window, 'parent', { get:
() => undefined })`, `tsx-sandbox.ts:69`) continua existindo como defesa em profundidade, não
como substituto do atributo correto.

## Rede: `esm.sh` no importmap do TSX é um gap conhecido, não fechado ⚪

`tsx-sandbox.ts:58-59` resolve `react`/`react-dom` via CDN em runtime, dentro do próprio
`iframeHtml`. Isso é rede irrestrita para o preview de TSX — fora do escopo desta etapa (nenhuma
Q fecha isso), mas registrado aqui para não ficar invisível: qualquer decisão futura de travar
o `sandbox.md` mais a fundo revisita este ponto primeiro.

## Rede: o Python acessa a internet, sem a sessão ⚪

O código Python pode usar a rede (`js.fetch`, `WebSocket`, `micropip`). As requisições saem com
`Origin: null` e sem os cookies da sessão, mesmo com `credentials: "include"`. Isso depende do
`SameSite=Lax` gravado em `lib/api/session.ts`, porque nem todo navegador o assume. O que sobra: ele alcança
qualquer servidor que o navegador de quem executa alcança, e pode enviar para fora o que o próprio
caderno contém. Bloquear isso quebraria a leitura de dados externos.

## Paridade cliente↔servidor declarada com gaps explícitos 🟡 (Q115)

Toda garantia nova do lado servidor exige a mesma pergunta do lado cliente — mesmo que a
resposta seja "não se aplica, e é por isso":

| Garantia | Servidor | Cliente |
|---|---|---|
| Tempo (`wall_ms`/timeout) | `prlimit --cpu` + `timeout` do tokio | Python: 60 s, ambiente recriado (Q113). TSX e SQL: **gap conhecido** |
| Tamanho da saída | `MAX_OUTPUT_BYTES` por fluxo, com aviso de corte | Python: 1 MiB, com aviso de corte. TSX e SQL: **gap aceito** — a saída fica na aba do próprio usuário |
| Memória | `prlimit --as` | **Gap aceito** — Worker não impõe teto de heap do V8/WASM; dano fica local à aba do próprio usuário |
| Rede | `env_clear()` remove credenciais; sem egress arbitrário do compilador | **Gap conhecido** — `esm.sh` no importmap do TSX (acima); Python com rede livre e sem a sessão (acima) |
| Filesystem | `bwrap` com bind read-only, workspace isolado por sessão | Não se aplica — não há filesystem real no navegador |
| Isolamento de processo | `--unshare-all --die-with-parent --new-session` | iframe `sandbox="allow-scripts"` (sem `allow-same-origin`, Q114) + Worker |

## Mudou X ⇒ verifique Y

- Novo campo em `RunLimits` (servidor) ⇒ atualizar a tabela de paridade acima; decidir e
  registrar o equivalente do lado cliente, mesmo que seja "gap aceito".
- Novo bloco executável no cliente (linguagem nova via WASM, por exemplo) ⇒ entra na mesma
  auditoria de Worker + timeout do Q113 antes de sair de protótipo.
- Import de CDN novo em qualquer sandbox de cliente ⇒ mesmo tratamento do gap de `esm.sh`
  documentado aqui — não adicionar silenciosamente.
- Atributo `sandbox` de iframe tocado em qualquer bloco ⇒ o teste de guarda do Q114 precisa
  continuar cobrindo esse iframe, não só o do TSX.
