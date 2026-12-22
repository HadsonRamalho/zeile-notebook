# Container do servidor

O servidor compila e executa código de usuário dentro do `bwrap`, e o `bwrap` roda dentro do container
de `rust-server/docker-compose.yml`. Este documento diz o que o container pode fazer, por quê, o que o
host precisa ter e como fazer o deploy. O isolamento do código em si está em [sandbox.md](sandbox.md).

## O que é concedido e por quê 🔴

O processo roda como `zeile` (uid 10001), sem nenhuma capability e com `no-new-privileges`. O `bwrap`
cria um user namespace próprio e só tem privilégios lá dentro. Para isso ele precisa de três
liberações, e o job `container-test` prova que ele não inicia quando falta qualquer uma:

| Opção | O que libera | Sem ela |
|---|---|---|
| `seccomp:./container/seccomp.json` | perfil padrão do Docker mais `clone`, `unshare`, `mount`, `umount2` e `pivot_root` | o Docker nega a criação de namespaces e a montagem do sandbox |
| `systempaths=unconfined` | `/proc` do container sem as máscaras do Docker | o kernel recusa um `/proc` novo no namespace enquanto o do container tiver partes escondidas |
| `apparmor:zeile-server` | perfil padrão do Docker mais `userns`, `mount`, `umount` e `pivot_root` | o perfil padrão nega `mount`; no Ubuntu 23.10+, `apparmor:unconfined` também não serve, porque o host só permite user namespace a programa com perfil |

`systempaths=unconfined` deixa `/proc/sys` e `/proc/kcore` visíveis, mas o kernel só os abre para root,
e o container não tem root. O perfil do AppArmor volta a negar esses caminhos.

`SYS_ADMIN`, `privileged`, `seccomp=unconfined` e `apparmor=unconfined` não são necessários, e
`rust-server/container/check_config.mjs` os recusa.

## Limites 🔴

Valem para o servidor e tudo o que ele compila e executa. Todos mudam por variável em
`rust-server/.env`:

| Limite | Default | Por quê |
|---|---|---|
| `ZEILE_MEMORY_LIMIT` | `5g` | uma compilação pode usar até 4 GiB (`COMPILE_LIMITS`); sobra 1 GiB para o servidor |
| `ZEILE_CPU_LIMIT` | `2` | uma CPU para cada execução simultânea (`JUDGE_CONCURRENCY`, 2 por default) |
| `ZEILE_PIDS_LIMIT` | `2048` | duas compilações com 512 processos cada, mais o servidor |

O limite de memória só protege o host se for menor que a RAM dele: em um host de 4 GB, use `3g`. Nesse
caso, uma compilação muito grande pode ser interrompida por falta de memória.

**Em host com mais de 4 CPUs, defina `ZEILE_CPUSET=0-3`.** O `wasmtime` abre uma thread por CPU
visível, e com 12 CPUs os blocos Rust passam do 1 GiB que cada execução pode usar e terminam em erro.
`ZEILE_CPU_LIMIT` não resolve, porque limita o tempo de CPU e não quantas CPUs o processo enxerga.

`init: true` põe no container um processo que recolhe os filhos encerrados do `bwrap`, para que eles
não contem no limite de processos. Sem ele, o próprio `container-test` deixa dezenas acumulados.

## O que o host precisa ter

- Docker Compose v2.
- User namespaces: `sysctl user.max_user_namespaces` maior que zero e, se a chave existir,
  `kernel.unprivileged_userns_clone` igual a 1.
- Com AppArmor (Ubuntu e Debian), o perfil `zeile-server` carregado:
  `sudo bash container/install_apparmor.sh`. Não mude `kernel.apparmor_restrict_unprivileged_userns`:
  o perfil existe para que essa proteção continue ligada no resto do host.
- Pelo menos tantas CPUs quanto `ZEILE_CPU_LIMIT`. O Docker recusa criar o container se houver menos.

## Arquivos e donos

| Caminho | Onde fica | Conteúdo |
|---|---|---|
| `/app/files` | volume `api_files` | diretórios de compilação e cache, recriáveis; o servidor apaga o que passa de 20 minutos |
| `/app/logs` | camada do container | registros de execução, retidos por `ZEILE_LOG_RETENTION_DAYS` |

O volume é criado vazio e recebe da imagem o dono `zeile`. Por isso **o deploy não troca o dono de
nada**: o diretório `./files`, que a versão anterior montava e que pertence a root, fica intocado e
serve para voltar atrás.

Se você precisar montar um diretório do host em `/app/files`, ele tem de pertencer a `10001:10001`.
Crie um novo (`sudo install -d -o 10001 -g 10001 <dir>`) em vez de aplicar `chown -R` em um existente.

## Preflight 🔴

A imagem leva `preflight.sh`, que confere, com as opções reais do compose, se o usuário não é root, se
`files` e `logs` aceitam escrita e se o `bwrap` inicia. O workflow de deploy o executa depois de baixar
a imagem e **antes** de trocar o container: se falhar, o deploy termina em erro e o container atual
continua no ar.

## Deploy da mudança para usuário comum

Uma vez por host, no diretório `rust-server` do servidor. Os passos 1 a 4 não afetam o container em
execução e vêm antes do push para `prod`.

1. Veja se os arquivos do host foram alterados à mão e guarde a imagem e o compose em uso:

   ```bash
   git status --short .
   docker tag "$(docker inspect --format '{{.Image}}' rust-server)" zeile-server:anterior
   cp docker-compose.yml ~/zeile-compose-anterior.yml
   ```

   A tag é necessária: o deploy remove imagens sem nome.
2. Atualize `docker-compose.yml` e o diretório `container/` para a versão nova, sem rodar
   `docker compose up`: a imagem antiga não funciona com o compose novo.
3. Em host com AppArmor: `sudo bash container/install_apparmor.sh`.
4. Compare `free -g` e `nproc` com os limites e ajuste `ZEILE_MEMORY_LIMIT` e `ZEILE_CPU_LIMIT` no
   `.env`, se preciso. Com mais de 4 CPUs, defina também `ZEILE_CPUSET=0-3`.
5. Faça o deploy: push para `prod` ou execução manual do workflow. À mão, na mesma ordem dele:

   ```bash
   docker compose pull api
   docker compose run --rm --no-deps -T api ./preflight.sh   # pare aqui se falhar
   docker compose up -d api
   ```

6. Confira, e depois execute um bloco de cada linguagem no app:

   ```bash
   docker compose exec -T api ./preflight.sh
   curl -fsS http://127.0.0.1:3099/health/ready
   ```

7. Alguns dias depois, com tudo em ordem, `./files` e a tag `zeile-server:anterior` podem ser removidos.

### Voltar atrás

A imagem e o compose voltam juntos; um não funciona com o outro trocado.

```bash
cp ~/zeile-compose-anterior.yml docker-compose.yml
docker tag zeile-server:anterior hadsonramalho/notebook-api:latest
docker compose up -d api
```

O banco não muda e `./files` continua como estava. O volume `api_files` e o perfil do AppArmor podem
ficar: nada mais os usa.

## Postgres 🔴

O banco só é publicado em `127.0.0.1`. O compose da raiz é o de desenvolvimento, e os exemplos de
`DATABASE_URL` já usam `localhost`. Entre containers, o servidor fala com `db:5432` pela rede do
compose, sem porta publicada. Para acessar de outra máquina, use um túnel SSH.

## Mudou X ⇒ verifique Y

- Opção de `bwrap` nova no envelope (`src/file/mod.rs`, `src/executor/sandbox.rs`) ⇒ repita-a em
  `container/preflight.sh` se ela exigir algo do kernel.
- `COMPILE_LIMITS`, `COMPILE_MAX_PROCESSES` ou o default de `JUDGE_CONCURRENCY` mudam ⇒ reveja os
  limites do container.
- Diretório novo em que o servidor grava ⇒ crie-o no `Dockerfile` com o dono `zeile` e inclua-o no
  preflight.
- `apparmor-profile` muda ⇒ rode `install_apparmor.sh` de novo no host antes do deploy.
- Arquivo compose novo ⇒ o `check_config.mjs` já o examina.
