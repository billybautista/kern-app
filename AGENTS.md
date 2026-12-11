# AGENTS.md

Reglas para cualquier agente (o persona) que trabaje en este repo. El plan completo está en [docs/PLAN.md](docs/PLAN.md): leé la feature que te toca y su sección de arquitectura antes de empezar.

## Qué es Kern App

App de escritorio para macOS que funciona como una **fábrica de software con agentes**. El usuario es el cliente y pide en un chat, donde le habla el **Coordinador**: entiende el pedido, propone el equipo y le cuenta cómo va. El **Tech Lead** lo divide en tasks, especifica cada una y se la asigna a un **dev**. Cada dev hace su task, **otro dev** revisa su PR y la task queda **Lista cuando el usuario mergea**. Los agentes del equipo los crea el usuario: cada uno tiene una cadena de modelos (principal y respaldos) y reglas por agente, proyecto y sesión.

Principios que no se negocian:
1. **El usuario decide en los puntos importantes:** confirma el plan y mergea los PRs. Un pedido que es una sola task la hace directo el agente del chat, sin confirmar nada antes (ver 4). Un pedido más grande va al equipo (el agente lo decide con la skill `plan-on-board`), como **mediano** (lo planifica el Tech Lead solo) o **grande** (el Coordinador lo entiende y propone el equipo, y el Tech Lead escribe las tasks). Es un solo plan y una sola aprobación: el usuario aprueba de una vez el equipo y su porqué, lo que se va a construir, las tasks, su especificación y cómo se entregan. Kern solo vuelve a preguntar ante dudas o cuando algo se bloquea.
2. **Kern no corre checks ni tests:** los corre el dev en su worktree, otro dev revisa el PR leyendo el `git diff` contra la base (también lo que el agente commiteó o subió), el CI del repo corre la suite y el merge del usuario es el último control. Los avances del tablero los decide Kern con lo que pasó de verdad (PR abierto, review, merge), no porque un agente diga que terminó.
3. **Los agentes nunca ven los secretos del proyecto** (`.env`, claves). Para git usan el login del usuario (`gh`, el llavero, `~/.ssh`), como un developer.
4. **El checkout del usuario no se toca:** cada repo trabaja en su propio worktree. La única excepción es una task sola pedida en el chat: el agente escribe en el checkout de los repos del proyecto, sin workflow ni worktree, y al terminar cada respuesta Kern commitea solo los archivos que tocó el agente en una branch de la sesión (sin mover la branch, el índice ni los archivos del usuario), la sube y abre el PR. Estar en una sesión de un proyecto es el permiso de escritura sobre todos sus repos. Como las tasks parten de la base en `origin`, antes de aprobarlas Kern avisa si el checkout tiene trabajo sin commitear o sin subir; ahí el usuario puede pedirle que lo commitee y lo suba a la base (la otra vez que Kern escribe en su branch, siempre a pedido).
5. **Rápido:** la lógica vive en Rust; la UI solo dibuja.
6. **Lo más autónomo posible:** los agentes usan git y `gh` como un developer: crean branches, commitean, traen y mergean la base, resuelven conflictos, suben la rama y abren o actualizan PRs. Los de solo lectura leen git y GitHub sin preguntar y Kern les rechaza el resto sin preguntar. El sandbox les cierra la branch, el índice y las operaciones en curso del checkout del usuario (ver 4). Qué pueden correr está en `crates/agents/src/git_access.rs` y `filesystem_sandbox.rs`.

## Arquitectura

Dos programas en un instalador:
- **`kernd`** (Rust): hace todo el trabajo: agentes, git, verificación, secretos, SQLite, terminales.
- **Kern.app** (Electron + React): muestra y manda pedidos. Lanza y supervisa `kernd`.
- Se hablan por **WebSocket** con la API del crate `protocol` (pedidos + avisos). Los tipos TypeScript se **generan**; no se editan a mano.

### Reglas

1. **Sin lógica de negocio en Node.** El main process de Electron solo maneja ventanas, menú, notificaciones, updater, el browser integrado y el ciclo de vida de `kernd`.
2. **La UI nunca toca disco, git ni procesos.** Todo pasa por la API de `kernd`.
3. **`crates/core` es puro:** sin IO, testeable sin procesos ni red.
4. **Cada cambio de estado se persiste en una sola transacción:** evento + estado + intervalo de reloj.
5. **Las decisiones son código:** transiciones, guardas y reintentos los decide `engine`. Los agentes solo proponen contenido.
6. **Ningún secreto** en la base, los logs, los eventos, los prompts ni los PRs. Solo nombres de variables. Todo texto que sale de un proceso hijo pasa por el redactor.
7. **El renderer también corre como web** (`pnpm dev:web`) contra un `kernd` real o falso, para poder testearlo con Playwright.
8. **Código, comentarios y commits en inglés. Textos visibles por i18n, español primero.**

## Estructura

```
crates/core       dominio puro
crates/store      SQLite (migraciones, repositorios)
crates/protocol   API app ↔ kernd (genera TS)
crates/agents     contrato de agentes, transportes, adapters
crates/git        worktrees, commits, push, PRs
crates/verify     comandos de shell del setup local
crates/engine     motor de workflows
crates/kernd      binario del daemon
apps/desktop      Electron (main, preload, renderer)
packages/protocol-ts  tipos generados (no editar)
packages/client   cliente WebSocket de kernd
packages/ui       design system
prompts/          instrucciones base de los agentes incorporados
templates/        plantillas de workflow incorporadas
```

Los crates y paquetes se crean recién en la feature del plan que los necesita.

## Convenciones

### Rust
- Edition 2024; versión fijada en `rust-toolchain.toml`.
- Sin `unwrap()` ni `expect()` fuera de tests; `unsafe` prohibido (lints del workspace).
- Errores tipados con `thiserror`; `anyhow` solo en binarios.
- Async con tokio. Nada bloqueante en tareas async.
- **Dependencias:** se declaran en `[workspace.dependencies]` del `Cargo.toml` raíz y los crates las usan con `workspace = true`.

### TypeScript
- `strict`, sin `any` ni `@ts-ignore`.
- React 19: componentes chicos, estado del servidor con TanStack Query, estado de UI con Zustand.
- Componentes y tokens de `packages/ui`; no inventar colores, tamaños ni sombras.
- Listas largas virtualizadas.

### General
- Nombres de archivo concretos, que digan qué contienen. Nada de `utils`, `helpers`, `common` o `misc`.
- Comentarios solo cuando el código no se explica solo: el porqué, no el cómo.
- **Tests** para lógica donde un error silencioso cuesta caro: máquina de estados, reloj, parsers, protocolos, redacción de secretos, migraciones, git. No testear detalles visuales ni cableado trivial.
- **Identidad propia:** no copiar nombres, textos, íconos ni estilos visuales de otros productos.
- No agregar dependencias nuevas sin necesidad. Si hace falta una, declararla en el manifiesto raíz.

## Verificación

Antes de dar una tarea por terminada, corré una sola vez:

```bash
pnpm check:changed
```

Corre solo lo que tocan tus cambios (los crates afectados y sus dependientes, los paquetes de TypeScript afectados y los tests relacionados), con prioridad baja y un tope de CPU. Si ya pasó con exactamente los mismos archivos, lo informa sin volver a correr; no lo repitas "por las dudas". Usá `--dry-run` para ver el plan.

Mientras iterás, corré solo lo que tocaste: `cargo test -p <crate>`, `pnpm --filter <paquete> typecheck`.

**No corras la suite completa en local** salvo que te lo pidan o toques algo transversal (`Cargo.toml`, `Cargo.lock`, `package.json`, `rust-toolchain.toml`): el CI la corre entera con `scripts/check.sh`. Tampoco lances dos `cargo` a la vez sobre el mismo checkout (por ejemplo `test` y `build --release`): se pisan y saturan la máquina.

Los tests de Playwright (`tests/playwright`) y los de aceptación (`tests/*.test.ts`, que compilan y empaquetan la app) no los corre `check:changed`: ejecutalos cuando el cambio toque la interfaz o el empaquetado.

Para la suite completa de todos modos:

```bash
scripts/check.sh
```

## Disco

Cada worktree compila Rust en su propio `target/` y puede pasar los 10 GB. Para no multiplicarlo:

- Compartí el directorio de compilación entre worktrees: `export CARGO_TARGET_DIR="$HOME/.cache/kern-target"` en tu shell. Las dependencias se compilan una sola vez.
- `pnpm reclaim-space` muestra qué se puede liberar (worktrees ya mergeados y limpios, `target/` y `node_modules/` sin uso en 7 días); `pnpm reclaim-space --apply` lo borra. Nunca toca el checkout principal ni el worktree desde el que lo corrés.
- Borrá el worktree cuando se mergea su PR.

## No hacer

- Escribir fuera del worktree o del repo.
- Leer, imprimir o commitear valores de `.env` o credenciales.
- Matar procesos por nombre o patrón: solo los PIDs que se lanzaron.
- Forzar push o reescribir historia de `main`.
- Cambiar el alcance de la feature sin preguntar.
