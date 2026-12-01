# Kern App: plan de construcción

> Plan para construir **Kern App** desde cero, usando **Kern (terminal)** con agentes de **Cursor**.
> Cada bloque "F-xx" es una feature lista para pasarle a Kern.

---

## Índice

1. [Qué vamos a construir](#1-qué-vamos-a-construir)
2. [Arquitectura y stack](#2-arquitectura-y-stack)
3. [Cómo usar Kern terminal para construirlo](#3-cómo-usar-kern-terminal-para-construirlo)
4. [Fase 0: preparación (a mano)](#fase-0-preparación-a-mano)
5. [Fase 1: fundaciones del monorepo](#fase-1-fundaciones-del-monorepo)
6. [Fase 2: núcleo de dominio](#fase-2-núcleo-de-dominio)
7. [Fase 3: agentes](#fase-3-agentes)
8. [Fase 4: git y entrega](#fase-4-git-y-entrega)
9. [Fase 5: motor de workflows (Builder)](#fase-5-motor-de-workflows-builder)
10. [Fase 6: la app](#fase-6-la-app)
11. [Fase 7: endurecimiento y release](#fase-7-endurecimiento-y-release)
12. [Después del MVP](#después-del-mvp)
13. [Riesgos y cómo cubrirlos](#riesgos-y-cómo-cubrirlos)
14. [Seguimiento](#seguimiento)

---

## 1. Qué vamos a construir

**Kern App** es una app de escritorio para macOS que trata a la IA como un **equipo con roles**. Le pasás una feature en lenguaje natural y la lleva por un **workflow** que vos armás y controlás, hasta terminar en **pull requests verificados**.

### Principios

1. **Vos decidís en los puntos importantes.** Se aprueba el brief, el plan y la entrega antes de que se suba nada.
2. **Kern verifica, no le cree al agente.** Corre los checks del repo, levanta las apps, prueba cada criterio y guarda evidencia. Los cambios se leen de `git diff`.
3. **Los agentes nunca ven secretos.** Si necesitan el `.env`, Kern pide permiso, corre el comando y devuelve la salida con los valores tapados.
4. **Tu checkout no se toca.** Cada repo trabaja en su propio worktree.
5. **Rápido.** Toda la lógica vive en un núcleo Rust; la UI solo dibuja. La performance se mide desde el día 1.
6. **Usa tus suscripciones.** Maneja las CLIs de los agentes que ya tenés instaladas (Claude Code, Codex, Cursor) con tu login. No revende tokens.

### Los dos modos

| Modo | Para qué |
|---|---|
| **Chat** | Hablar libre con un agente sobre un repo: preguntar, explorar, pedir cambios chicos. |
| **Builder** | Construir una feature con un workflow de agentes. Es el corazón de Kern. |

### El recorrido del modo Builder

```mermaid
flowchart LR
    a["1. Pedido<br/>nombre + descripción"] --> b["2. Setter<br/>repos, alcance,<br/>explicación simple,<br/>casos de uso → criterios"]
    b --> c["3. Workflow sugerido<br/>editable: pasos, IA,<br/>responsabilidades, reglas"]
    c --> d["4. Ejecución<br/>timeline, inbox,<br/>chat en vivo con cada agente"]
    d --> e["5. Entrega<br/>PRs verificados<br/>+ reporte"]
```

1. **Pedido:** nombre de la feature y qué querés, con adjuntos opcionales (imágenes, links a issues, archivos).
2. **Setter:** agente de solo lectura que entra siempre primero. Elige los repos afectados, marca qué va a tocar en cada uno, explica la feature en simple y arma casos de uso. De esos casos de uso salen los **criterios de aceptación**. Pregunta solo lo que no puede deducir. Su salida es el **brief**, versionado y aprobable.
3. **Workflow:** el Setter sugiere un workflow (de una plantilla o a medida). Podés sacar, agregar y reordenar pasos, prender o apagar aprobaciones y, para cada agente, elegir la IA y el modelo, sus permisos, su **responsabilidad** (qué entrega) y sus **reglas** (cómo trabaja). Las **garantías de Kern** no se pueden apagar.
4. **Ejecución:** timeline de pasos, inbox de lo que espera tu respuesta y chat en vivo con cualquier agente: mirarlo trabajar, escribirle mientras trabaja, aprobar permisos o frenarlo.
5. **Entrega:** commits y PRs que revisás antes del push, matriz de criterios con evidencia y reporte de **Execution Time** (tiempo de trabajo real, sin contar la espera humana).

### Tipos de paso de un workflow

| Tipo | Quién lo hace | Ejemplos |
|---|---|---|
| 🤖 **Agente** | Un agente configurado | Setter, Arquitecto, Dev Back, Dev Web, QA, Reviewer |
| ✋ **Aprobación** | Vos | Aprobar brief, aprobar plan, aprobar entrega |
| ⚙️ **Acción de Kern** | Kern, sin IA | Checks, tests funcionales, tests de browser, commit, PR |

### Glosario

| Término | Significado |
|---|---|
| Workspace | Conjunto de repos de un producto (por ejemplo `api`, `web`, `mobile`). |
| Feature | Unidad de trabajo: del pedido a los PRs. |
| Brief | Salida del Setter: alcance, explicación simple, casos de uso y criterios. |
| Workflow | Secuencia de pasos que se aplica a una feature. |
| Plantilla | Workflow guardado para reusar (`.kern/workflows/*.yaml`). |
| Agente | Rol configurable: IA + modelo + permisos + responsabilidad + reglas. |
| Human Task | Algo que espera al usuario: pregunta, aprobación, permiso, verificación manual. |
| Garantías | Reglas de Kern que ningún workflow puede apagar (worktree, secretos, verificación). |
| Execution Time | Tiempo en que los agentes y Kern trabajaron, sin contar la espera humana. |

> Los nombres "Setter", "agentes" y "plantillas" son provisorios. Todo texto visible va por i18n para poder cambiarlos sin tocar código.

---

## 2. Arquitectura y stack

```mermaid
flowchart LR
    subgraph app["Kern.app (Electron)"]
        ui["Renderer<br/>React 19 · Vite · TS · Tailwind 4"]
        mainp["Main process (mínimo)<br/>ventanas, menú, notificaciones,<br/>updater, browser integrado"]
    end
    subgraph daemon["kernd (Rust)"]
        api["API WebSocket<br/>pedidos + avisos"]
        eng["Motor de workflows"]
        agents["Sesiones con agentes"]
        git["Git y entrega"]
        verify["Verificación"]
        store["SQLite"]
        pty["Terminales"]
    end
    ext["claude · codex · cursor-agent · git · gh · playwright"]

    ui <--> mainp
    ui <-- "WebSocket (tipos generados)" --> api
    mainp -- "lanza y supervisa" --> daemon
    api --> eng --> agents & git & verify
    eng --> store
    api --> pty
    agents & git & verify --> ext
```

**Dos programas en un solo instalador:**
- **`kernd`** (Rust) hace todo el trabajo: agentes, git, verificación, secretos, base de datos y terminales.
- **Kern.app** (Electron + React) muestra y manda pedidos. Al abrirse, lanza `kernd`; al cerrarse, lo detiene, salvo que haya features corriendo, en cuyo caso pregunta.
- Se hablan por **WebSocket** local con una API de **pedidos** (la app pide algo) y **avisos** (`kernd` informa qué pasó). Los tipos se definen en Rust y se generan para TypeScript.

### Stack

| Capa | Elección |
|---|---|
| Núcleo | Rust (edition 2024), tokio, axum (WebSocket), sqlx + SQLite (WAL), serde, tracing, thiserror |
| Contratos | crate `protocol` + specta → tipos TypeScript generados |
| Agentes | `tokio::process`; JSONL y JSON-RPC por stdio; stream-json de Claude; app-server de Codex; `cursor-agent`; ACP |
| Terminal | `portable-pty` en `kernd`, xterm.js en la UI |
| Archivos | `notify` (watcher) |
| Desktop | Electron + electron-vite + electron-builder + electron-updater |
| UI | React 19 + React Compiler, Vite, TypeScript estricto, Tailwind 4, Radix, TanStack Query, TanStack Virtual, Zustand |
| Editor / diff | CodeMirror 6 + `@codemirror/merge` |
| Documentos | Tiptap (ProseMirror) con comentarios |
| Tests | `cargo test`, vitest, Playwright |
| Calidad | rustfmt, clippy `-D warnings`, Biome |
| Monorepo | pnpm workspaces + Cargo workspace |

### Estructura del repo

```
kern-app/
├── AGENTS.md                 # reglas para los agentes que construyen el repo
├── Cargo.toml                # workspace Rust (dependencias declaradas acá)
├── package.json              # workspace pnpm + scripts raíz
├── pnpm-workspace.yaml
├── crates/
│   ├── core/                 # dominio puro: features, workflows, estados, reloj, Human Tasks, redacción
│   ├── store/                # SQLite: migraciones y repositorios
│   ├── protocol/             # API: pedidos, avisos, errores (genera TS)
│   ├── agents/               # contrato de agentes, transportes, adapters
│   ├── git/                  # worktrees, commits, push, PRs
│   ├── verify/               # checks, servicios, Playwright, evidencia
│   ├── engine/               # motor de workflows (une todo)
│   └── kernd/                # binario del daemon
├── apps/
│   └── desktop/
│       ├── src/main/         # proceso principal de Electron
│       ├── src/preload/
│       └── src/renderer/     # React
├── packages/
│   ├── protocol-ts/          # tipos generados (no editar a mano)
│   ├── client/               # cliente WebSocket de kernd (reconexión, suscripciones)
│   └── ui/                   # design system
├── prompts/                  # instrucciones base de cada agente incorporado
├── templates/                # plantillas de workflow incorporadas
├── scripts/                  # check.sh, build de kernd universal, dist
└── docs/
```

### Reglas de arquitectura (van en `AGENTS.md`)

1. **Sin lógica de negocio en Node.** El main de Electron solo maneja ventanas, menú, notificaciones, updater, el browser integrado y el ciclo de vida de `kernd`.
2. **La UI nunca toca disco, git ni procesos.** Todo pasa por la API de `kernd`.
3. **`core` es puro:** sin IO y testeable sin procesos.
4. **Cada cambio de estado se persiste en una sola transacción:** evento + estado + intervalo de reloj.
5. **Las decisiones son código:** transiciones, guardas y reintentos los decide `engine`; los agentes solo proponen contenido.
6. **Ningún secreto en la base, los logs, los eventos, los prompts ni los PRs.** Solo nombres de variables.
7. **El renderer también corre como web** (`pnpm dev:web`) contra un `kernd` real o falso, para poder testear la UI con Playwright.
8. **Código y comentarios en inglés; textos visibles por i18n, español primero.**

---

## 3. Cómo usar Kern terminal para construirlo

### Configuración del workspace

```bash
kern workspace add "Kern App" --repo app=~/Desktop/kern-app
kern workspace use kern-app
kern agents set all cursor
```

Editar el TOML del workspace (`~/Library/Application Support/kern/workspaces/kern-app.toml`):

```toml
name = "Kern App"

[[repository]]
name = "app"
path = "~/Desktop/kern-app"
kind = "other"          # pasa a "web" en la Fase 6 (ver abajo)
base_branch = "main"

[repository.commands]
install   = "pnpm install --frozen-lockfile=false && cargo fetch"
lint      = "pnpm lint && cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings"
typecheck = "pnpm typecheck"
test      = "cargo test --workspace && pnpm test && pnpm exec vitest run --dir tests --reporter=verbose --passWithNoTests"
build     = "cargo build --workspace && pnpm build"

[agents]
analyst   = { provider = "cursor" }
architect = { provider = "cursor" }   # conviene el modelo más fuerte
developer = { provider = "cursor" }
qa        = { provider = "cursor" }
reviewer  = { provider = "cursor" }   # conviene un modelo distinto al del developer

[policy]
max_fix_cycles = 3
review_delivery = true
browser_tests = false   # se prende en la Fase 6
```

**Al empezar la Fase 6 (F-30)**, cuando el renderer ya corre como web, cambiar el repo a `kind = "web"`, agregar `start = "pnpm dev:web"`, `port = 5173` y `health_path = "/"`, y poner `browser_tests = true`. Con `kind = "web"` y `browser_tests = true`, Kern corre tests de browser en **toda** feature, y en las fases 1 a 5 no hay UI web que probar. Como Kern App no tiene login, el usuario de prueba que pide Kern puede ser cualquier valor ficticio.

Para elegir modelos por rol:

```bash
kern agents set architect cursor <modelo-fuerte>
kern agents set reviewer cursor <otro-modelo>
```

### Cómo pasarle cada feature

1. Copiar el bloque **"Pedido para Kern"** de la feature, junto con sus **criterios de aceptación**.
2. `kern` → pegar en la TUI y Enter (o `kern feature new "<texto>"`).
3. Revisar el spec (`/summary`, `/spec`) y comparar con los criterios del plan. Si falta algo, `/reject <qué falta>`.
4. Revisar el plan técnico (`/plan`). Que respete la estructura del repo y las reglas de `AGENTS.md`.
5. Dejar que trabaje. Responder lo que pida en `kern inbox`.
6. Revisar la entrega (`/delivery`) y aprobar.
7. Hacer la verificación manual de la feature (si la tiene). Ajustes con `/change`.
8. **Mergear el PR antes de arrancar la siguiente feature.** Kern trabaja una feature a la vez y cada una parte de `main`.

### Reglas para que salga bien

- **Una feature por vez y en orden.** Las dependencias están marcadas en cada bloque.
- **Cómo cuenta Kern la evidencia de un criterio.** Hay dos caminos:
  1. Un `` verify: `comando` `` cuenta **solo si el comando es idéntico** a uno de los comandos del workspace (`lint`, `typecheck`, `test`, `build` del TOML). Comandos como `` `cargo test -p store` `` **no** coinciden y no cuentan solos.
  2. Un test cuyo título lleva `@AC-n` y que pasa dentro de la corrida de `test` de Kern. Es el camino normal: QA escribe tests en `tests/` (Vitest) que corren los comandos del criterio (por ejemplo `cargo test -p store`) o chequean archivos. Los tests de Rust no sirven para esto, porque `cargo test` no imprime `@AC-n` en sus nombres.

  Por eso el comando `test` **del workspace de Kern** (no el script de `package.json`) termina con `pnpm exec vitest run --dir tests --reporter=verbose --passWithNoTests`: corre la suite de aceptación de `tests/` e imprime cada test con su `@AC-n`. El script `test` del repo queda como `pnpm -r --if-present test`. Los tests de aceptación **no** van dentro de crates de Rust (`crates/core` es puro). Los `verify:` de los criterios del plan sirven como guía para QA sobre qué comando correr.
- **Dependencias declaradas de antemano.** Los agentes de Cursor escriben sin red. Kern reinstala cuando cambia un manifiesto (`package.json`, `Cargo.toml`), pero el agente no puede compilar con una dependencia nueva hasta ese momento. Por eso F-01 declara casi todas las dependencias del proyecto.
- **Si una feature se complica, partirla.** Con `/reject` se puede pedir un alcance más chico, y la parte restante se carga como feature aparte.
- **Medir:** `kern feature report F-xx` al terminar cada una; anotar el Execution Time en [Seguimiento](#seguimiento).

---

## Fase 0: preparación (a mano)

Se hace antes de usar Kern, porque Kern necesita que los comandos del workspace existan desde el primer worktree.

### 0.1 Limpiar el repo
- Sacar del repo los documentos de investigación de otros productos (dejarlos en una carpeta fuera de `kern-app`). Los agentes leen el repo como contexto y no deben copiar nombres, textos ni ideas visuales de terceros.
- Dejar en `docs/` solo este plan y documentos propios de Kern.
- Agregar `.gitignore` (node_modules, target, dist, out, .DS_Store, *.log, .env*).

### 0.2 Esqueleto mínimo para que los comandos funcionen
- `package.json` raíz con scripts `lint`, `typecheck`, `test`, `build` y `dev:web`, que por ahora no hacen nada (`echo ok`).
- `pnpm-workspace.yaml` con `apps/*` y `packages/*`.
- `Cargo.toml` workspace con un crate vacío `crates/core`, para que `cargo build`, `cargo test` y `cargo clippy` pasen.
- `rust-toolchain.toml` fijando la versión estable.
- `.nvmrc` o `engines` con la versión de Node.

### 0.3 `AGENTS.md`
Con la visión corta (sección 1), las reglas de arquitectura (sección 2), la estructura del repo y las convenciones:
- Rust: sin `unwrap`/`expect` fuera de tests, errores con `thiserror`, `unsafe` prohibido.
- TS: `strict`, sin `any`, componentes chicos, nada de lógica de negocio en el renderer.
- Nombres concretos de archivos (nada de `utils`/`helpers`).
- Tests para lógica con riesgo (estados, parsers, redacción, migraciones), no para detalles visuales.

### 0.4 Kern listo
- Commit y push de todo lo anterior a `main`.
- Configurar el workspace de Kern (sección 3) y correr `kern doctor`: tiene que mostrar Cursor logueado, `gh` autenticado y git OK.

**Listo cuando:** `pnpm lint && pnpm typecheck && pnpm test && pnpm build && cargo test` pasan en `main` y `kern doctor` está en verde.

---

## Fase 1: fundaciones del monorepo

Objetivo: al final de esta fase, `pnpm dist:mac` genera un `.dmg` que abre una ventana conectada a `kernd`. Todo lo demás se construye encima.

### F-01 · Tooling del monorepo

**Pedido para Kern:**
> Configurar el monorepo de Kern App con pnpm workspaces y Cargo workspace. Agregar Biome para TypeScript, rustfmt y clippy para Rust, TypeScript estricto compartido (`tsconfig.base.json`), vitest y un script `scripts/check.sh` que corra formato, lint, typecheck, tests y build de todo. Declarar en el `Cargo.toml` del workspace todas las dependencias Rust que va a usar el proyecto (tokio, axum, serde, serde_json, sqlx con sqlite, tracing, tracing-subscriber, thiserror, specta, portable-pty, notify, uuid o ulid, time, directories, regex, walkdir, tokio-util, futures), y en el `package.json` raíz las de desarrollo comunes. Agregar un workflow de GitHub Actions para macOS que corra `scripts/check.sh`.

**Criterios de aceptación:**
- AC-1 El chequeo completo pasa. verify: `scripts/check.sh`
- AC-2 Formato Rust correcto. verify: `cargo fmt --all --check`
- AC-3 Clippy sin warnings. verify: `cargo clippy --workspace --all-targets -- -D warnings`
- AC-4 Existe `.github/workflows/ci.yml` que corre `scripts/check.sh` en macOS.
- AC-5 Las dependencias Rust están en `[workspace.dependencies]` y los crates las usan con `workspace = true`.

**Depende de:** Fase 0.

---

### F-02 · Esqueleto de la app Electron

**Pedido para Kern:**
> Crear `apps/desktop` con electron-vite, React 19 con React Compiler, TypeScript estricto y Tailwind 4. El main process abre una ventana con barra de título integrada en macOS (`hiddenInset`), recuerda tamaño y posición, y aplica seguridad estándar (contextIsolation, sandbox, sin nodeIntegration, CSP). El preload expone una API mínima tipada. El renderer muestra una pantalla "Kern" vacía con el layout base de tres columnas (sidebar, centro, panel derecho). Agregar `pnpm dev` (Electron) y `pnpm dev:web` (solo el renderer en el navegador, puerto 5173). Agregar un test de vitest del renderer.

**Criterios de aceptación:**
- AC-1 La app compila. verify: `pnpm --filter desktop build`
- AC-2 Los tests del renderer pasan. verify: `pnpm --filter desktop test`
- AC-3 Typecheck sin errores. verify: `pnpm typecheck`
- AC-4 `pnpm dev:web` sirve el renderer en `http://localhost:5173` y muestra el texto "Kern".
- AC-5 El main process tiene `contextIsolation: true`, `sandbox: true` y `nodeIntegration: false`.

**Verificación manual:** `pnpm dev` abre la ventana, con la barra de título integrada y las tres columnas.

**Depende de:** F-01.

---

### F-03 · Esqueleto de `kernd`

**Pedido para Kern:**
> Crear el crate binario `crates/kernd`: un daemon con tokio y axum que escucha WebSocket en `127.0.0.1` (puerto configurable o asignado por el sistema) y exige un token en el handshake. Al arrancar imprime una línea JSON con `{ "ready": true, "port": N }` en stdout para que quien lo lanzó sepa dónde conectarse. Tiene logs con tracing a archivo en el directorio de datos (`~/Library/Application Support/Kern/logs`), `--version`, `--data-dir`, `--token` (o variable de entorno) y apagado ordenado con SIGTERM. Responde un pedido `ping`.

**Criterios de aceptación:**
- AC-1 Compila y pasan los tests. verify: `cargo test -p kernd`
- AC-2 `--version` imprime la versión. verify: `cargo run -q -p kernd -- --version`
- AC-3 Un test de integración levanta `kernd`, lee la línea `ready`, conecta con el token correcto y recibe la respuesta a `ping`.
- AC-4 Una conexión con token incorrecto se rechaza (test).
- AC-5 Con SIGTERM el proceso termina con código 0 (test).

**Depende de:** F-01.

---

### F-04 · Protocolo y tipos generados

**Pedido para Kern:**
> Crear el crate `crates/protocol` con la API entre la app y `kernd`. Formato: JSON-RPC 2.0 sobre WebSocket. **Pedidos** con id y respuesta, **avisos** (notificaciones del servidor) y **suscripciones** a temas (por ejemplo `feature:<id>`). Incluye handshake con versión de protocolo, un tipo de error común con código y mensaje, y los primeros mensajes: `ping`, `system.info` (versión, rutas de datos) y el aviso `system.log`. Generar los tipos TypeScript con specta en `packages/protocol-ts` con `pnpm gen:protocol`. CI falla si los tipos generados no están al día. Documentar en `docs/protocol.md` cómo agregar un mensaje nuevo.

**Criterios de aceptación:**
- AC-1 Tests del protocolo (serialización ida y vuelta de cada mensaje). verify: `cargo test -p protocol`
- AC-2 Los tipos generados están al día. verify: `pnpm gen:protocol && git diff --exit-code packages/protocol-ts`
- AC-3 `packages/protocol-ts` compila. verify: `pnpm --filter protocol-ts typecheck`
- AC-4 `kernd` usa los tipos de `protocol` para `ping` y `system.info`.
- AC-5 Existe `docs/protocol.md` con el procedimiento para agregar un mensaje.

**Depende de:** F-03.

---

### F-05 · Cliente de `kernd` y ciclo de vida en Electron

**Pedido para Kern:**
> Crear `packages/client`: cliente WebSocket tipado de `kernd` para el renderer, con pedidos que devuelven promesas, suscripciones a avisos, reconexión con backoff y estado de conexión observable. En Electron, el main process lanza `kernd` al abrir la app (en desarrollo, el binario de `target/debug`; empaquetado, el de `Resources`), genera un token aleatorio, lee la línea `ready` y le pasa al renderer por preload la URL y el token. Si `kernd` se cae, el main lo relanza con backoff y avisa al renderer. Al cerrar la app, apaga `kernd` con SIGTERM. En modo web (`dev:web`), el renderer se conecta a un `kernd` lanzado a mano con la URL y el token en variables de entorno. Mostrar el estado de conexión en la UI (conectado, reconectando, caído).

**Criterios de aceptación:**
- AC-1 Tests del cliente contra un servidor WebSocket de prueba: pedido/respuesta, suscripción, reconexión. verify: `pnpm --filter client test`
- AC-2 Test de integración: lanza `kernd` real, conecta el cliente y obtiene `system.info`.
- AC-3 El renderer muestra el estado de conexión y la versión de `kernd`.
- AC-4 El token nunca aparece en logs (test).

**Verificación manual:** con `pnpm dev`, la app muestra "conectado" y la versión. Si se mata `kernd` con `kill`, muestra "reconectando" y vuelve sola.

**Depende de:** F-02, F-04.

---

### F-06 · Instalador `.dmg`

**Pedido para Kern:**
> Configurar electron-builder para generar `Kern.dmg` con `pnpm dist:mac`. Un script compila `kernd` en release para `aarch64-apple-darwin` y `x86_64-apple-darwin` y los une con `lipo` en un binario universal que se incluye en `Kern.app/Contents/Resources`. La app es universal (arm64 + x64). Ícono provisorio y nombre "Kern". La firma y notarización se activan solo si existen las variables de entorno de Apple (`CSC_LINK`, `CSC_KEY_PASSWORD`, `APPLE_ID`, `APPLE_APP_SPECIFIC_PASSWORD`, `APPLE_TEAM_ID`); sin ellas genera un `.dmg` sin firmar. Documentar el proceso en `docs/release.md`.

**Criterios de aceptación:**
- AC-1 Se genera el instalador. verify: `pnpm dist:mac && test -f apps/desktop/dist/Kern-*.dmg`
- AC-2 `kernd` dentro de la app es universal. verify: `lipo -archs apps/desktop/dist/mac-universal/Kern.app/Contents/Resources/kernd`
- AC-3 Sin variables de Apple, el build no falla.
- AC-4 Existe `docs/release.md` con los pasos de firma y notarización.

**Verificación manual:** instalar el `.dmg`, abrir Kern desde Aplicaciones (clic derecho → Abrir si no está firmado) y comprobar que muestra "conectado" con la versión de `kernd`.

**Depende de:** F-05.

---

## Fase 2: núcleo de dominio

Objetivo: `kernd` sabe qué es un workspace, una feature, sus estados, el reloj y las Human Tasks, y lo guarda en SQLite.

### F-07 · Persistencia

**Pedido para Kern:**
> Crear `crates/store` con sqlx y SQLite (modo WAL, foreign keys activadas) en `<data-dir>/kern.db`. Migraciones versionadas en `crates/store/migrations`. Un helper de transacción que permite escribir evento + estado + intervalo de reloj de forma atómica. Tablas iniciales: `workspaces`, `repositories`, `features`, `feature_events` (append-only), `time_intervals`. IDs internos ULID y un id legible por workspace (`FEAT-001`). Al arrancar, `kernd` aplica las migraciones; si la base es de una versión más nueva que el binario, se niega a abrirla con un mensaje claro.

**Criterios de aceptación:**
- AC-1 Tests de migraciones y repositorios sobre una base temporal. verify: `cargo test -p store`
- AC-2 La transacción es atómica: si falla una escritura no queda ninguna (test).
- AC-3 Los ids legibles son correlativos por workspace (test).
- AC-4 Base de versión futura → error claro, sin modificarla (test).

**Depende de:** F-03.

---

### F-08 · Workspaces y detección de repos

**Pedido para Kern:**
> Agregar workspaces. Un workspace se crea a partir de una carpeta: `kernd` detecta los repos git que contiene (la carpeta misma, sus hijos directos y un nivel más dentro de carpetas que no son repos) o se agregan repos sueltos. Para cada repo detecta el stack (Node con su gestor de paquetes, Rust, Python, Go, Expo) y propone los comandos `install`, `lint`, `typecheck`, `test`, `build`, `start`/`dev`, el puerto y los archivos `.env` presentes (solo nombres). La config del workspace se guarda en SQLite y se puede exportar e importar como `.kern/workspace.toml` dentro de un repo. Pedidos nuevos: `workspace.create`, `workspace.list`, `workspace.get`, `workspace.update`, `workspace.detect` (previsualizar sin guardar), `repo.add`, `repo.remove`.

**Criterios de aceptación:**
- AC-1 Tests de detección con fixtures (Node con pnpm/npm/yarn, Rust, carpeta con varios repos, repo con submódulos). verify: `cargo test -p core detect && cargo test -p kernd workspace`
- AC-2 Nunca se leen valores de `.env`, solo nombres de archivo (test).
- AC-3 La importación y exportación de `.kern/workspace.toml` ida y vuelta conserva todo (test).
- AC-4 Los tipos TS se regeneran. verify: `pnpm gen:protocol && git diff --exit-code packages/protocol-ts`

**Depende de:** F-04, F-07.

---

### F-09 · Máquina de estados y reloj

**Pedido para Kern:**
> En `crates/core`, modelar el ciclo de vida de una feature con dos dimensiones: **paso actual** del workflow (dinámico, viene del workflow aplicado) y **estado** (`running`, `waiting_for_user`, `paused`, `blocked`, `interrupted`, `completed`, `failed`, `cancelled`). Una función pura `transition(estado, comando) -> Result<(nuevo_estado, eventos)>` valida cada cambio. El reloj se guarda como intervalos (`active`, `human_wait`, `manual_pause`, `tech_blocked`, `interrupted`), con exactamente un intervalo abierto por feature no terminada, y cada cambio de estado cierra uno y abre otro en la misma transacción. Un heartbeat cada 5 s; al arrancar, `kernd` convierte los intervalos `active` huérfanos en `interrupted` desde el último heartbeat. Calcular Execution Time (suma de `active`), tiempo transcurrido (sin pausas manuales) y tiempo total.

**Criterios de aceptación:**
- AC-1 Tests de todas las transiciones válidas e inválidas. verify: `cargo test -p core workflow_state`
- AC-2 Tests del reloj: sin solapes, un solo intervalo abierto, cálculo correcto de los tres tiempos. verify: `cargo test -p core timer`
- AC-3 Recuperación tras un corte: un `active` huérfano queda cerrado en el último heartbeat y se agrega un `interrupted` (test con store).
- AC-4 Cada transición escribe evento + estado + intervalo en una sola transacción (test).

**Depende de:** F-07.

---

### F-10 · Human Tasks e inbox

**Pedido para Kern:**
> Modelar las Human Tasks: tipo (`question`, `approval`, `permission`, `missing_setup`, `manual_verification`, `delivery_approval`, `technical_block`), feature y paso de origen, título, instrucciones en Markdown, opciones de respuesta, qué se espera (respuesta, aprobación, confirmación) y estado (`pending`, `resolved`, `cancelled`). Crear una Human Task pone la feature en `waiting_for_user` y el reloj en `human_wait`; resolverla vuelve a `running` en la misma transacción. Pedidos: `inbox.list`, `task.get`, `task.respond`. Avisos: `task.created`, `task.resolved`. Varias tareas abiertas por feature están permitidas (por ejemplo, preguntas de dos agentes).

**Criterios de aceptación:**
- AC-1 Tests del modelo y de los efectos en estado y reloj. verify: `cargo test -p core human_task && cargo test -p store human_task`
- AC-2 Responder una tarea ya resuelta da error claro (test).
- AC-3 El inbox devuelve las tareas pendientes de todas las features, de la más vieja a la más nueva (test).

**Depende de:** F-09.

---

### F-11 · Redacción de secretos y entorno

**Pedido para Kern:**
> En `crates/core`, un redactor que tapa valores secretos en cualquier texto: los valores de los `.env` de los repos del workspace (leídos solo en memoria, nunca persistidos), los de los usuarios de prueba y patrones comunes (tokens de GitHub, claves de AWS, JWT, claves privadas, URLs con contraseña). Todo evento, log, salida de comando o mensaje de agente pasa por el redactor antes de guardarse o enviarse a la UI. Agregar un `EnvPolicy`: un entorno mínimo (PATH, HOME, LANG, TERM…) más una lista explícita de nombres permitidos; nunca hereda el entorno de `kernd`.

**Criterios de aceptación:**
- AC-1 Tests del redactor con cada patrón y con valores de `.env`, incluidos valores cortados entre dos fragmentos de un stream. verify: `cargo test -p core redact`
- AC-2 `EnvPolicy` no deja pasar variables que no estén en la lista (test).
- AC-3 Un test de integración verifica que un valor de `.env` impreso por un proceso hijo llega redactado al aviso y a la base.

**Depende de:** F-07.

---

## Fase 3: agentes

Objetivo: `kernd` puede abrir sesiones con Cursor, Claude Code y Codex, ver lo que hacen en vivo, responder permisos, escribirles mientras trabajan y frenarlos.

### F-12 · Contrato de agentes y supervisor de procesos

**Pedido para Kern:**
> Crear `crates/agents` con el contrato común. Trait `AgentProvider`: `status()` (instalado, versión, logueado, sin abrir sesiones), `capabilities()` (sesión viva, resume, salida estructurada, steer, interrupt, permisos interactivos, uso de tokens, costo), `open_session`, `resume_session`, `start_turn`, `steer_turn`, `interrupt_turn`, `respond_to_request`, `close`. Un `SessionRequest` con rol, carpeta de trabajo, raíces escribibles, permisos (solo lectura / escritura en el worktree), `EnvPolicy`, instrucciones, schema de salida opcional, modelo y timeout. Eventos normalizados: `session_started`, `message_delta`, `message`, `tool_started`, `tool_finished`, `file_changed`, `request` (permiso o pregunta), `usage`, `turn_completed`, `turn_failed` (con clase de error: transitorio, auth, límite de uso con hora de reset, entorno, agente, fatal). Un supervisor de procesos: grupo de procesos propio, cancelación con SIGINT y luego SIGKILL al grupo, timeouts, entorno mínimo y PIDs registrados. Un provider falso que reproduce grabaciones `.jsonl` para tests.

**Criterios de aceptación:**
- AC-1 Tests del supervisor: cancela el árbol completo de procesos, respeta timeouts y no hereda el entorno. verify: `cargo test -p agents supervisor`
- AC-2 El provider falso reproduce una grabación y emite los eventos en orden (test).
- AC-3 Todo evento pasa por el redactor antes de salir del crate (test).

**Depende de:** F-11.

---

### F-13 · Transportes

**Pedido para Kern:**
> En `crates/agents`, transportes reutilizables: `StdioJsonl` (leer y escribir JSON por línea, con límite de tamaño por línea) y `StdioJsonRpc` (JSON-RPC 2.0 por stdio: pedidos con id y respuesta, notificaciones, pedidos entrantes del proceso hijo con su respuesta, timeouts por pedido y cierre limpio cuando el proceso muere). Tests con procesos hijos de prueba escritos en Rust dentro del crate.

**Criterios de aceptación:**
- AC-1 Tests de ambos transportes, incluido proceso que muere a mitad de un pedido y líneas más grandes que el límite. verify: `cargo test -p agents transport`
- AC-2 Ningún pedido queda colgado cuando el proceso termina: todos fallan con error claro (test).

**Depende de:** F-12.

---

### F-14 · Adapter de Cursor

**Pedido para Kern:**
> Adapter para `cursor-agent` en modo `-p --output-format stream-json`: un proceso por turno y continuidad con `--resume <session_id>`. Salida estructurada: como la CLI no tiene flag de schema, se agrega el schema al prompt y se valida la respuesta final; si no valida, se pide una corrección una vez. Aislamiento: una carpeta de config propia por turno (`CURSOR_CONFIG_DIR`) para no cargar la config personal del usuario; roles de solo lectura en modo `ask`; roles de escritura con sandbox activado y reglas que niegan red, MCP y escritura en `.git` y archivos de secretos. `status()` detecta instalación y login sin abrir sesión. Capabilities honestas: sin steer ni permisos interactivos. Grabar fixtures reales y testear con ellas.

**Criterios de aceptación:**
- AC-1 Tests con fixtures grabadas: turno nuevo, resume, salida estructurada válida e inválida, error de auth, límite de uso. verify: `cargo test -p agents cursor`
- AC-2 Los argumentos y el entorno del proceso son los esperados para cada tipo de rol (test).
- AC-3 Las capabilities declaran `steer = false` e `interactive_permissions = false` (test).

**Verificación manual:** con `cargo run -p kernd -- debug-agent cursor "decí hola"` (subcomando de depuración), se ve el stream de eventos de un turno real.

**Depende de:** F-13.

---

### F-15 · Adapter de Claude Code (sesión viva)

**Pedido para Kern:**
> Adapter para `claude` con sesión viva: `-p --input-format stream-json --output-format stream-json --verbose`, manteniendo el proceso abierto entre turnos. Implementar el protocolo de control por stdio: pedidos de permiso del agente → evento `request` (que el motor convierte en Human Task) y su respuesta; interrupción del turno sin cerrar la sesión; mensajes nuevos mientras trabaja (steer). Salida estructurada con `--json-schema` cuando el turno lo pide. Aislamiento: settings propias por rol (`--setting-sources ""`, `--settings <archivo>`, `--strict-mcp-config`), herramientas permitidas según el rol y `--add-dir` solo para las raíces escribibles. Resume con `--resume`. Registrar tokens y costo de cada turno. Fixtures grabadas.

**Criterios de aceptación:**
- AC-1 Tests con fixtures: turno, steer, permiso aprobado y negado, interrupción, resume, salida estructurada, límite de uso. verify: `cargo test -p agents claude`
- AC-2 Un rol de solo lectura no recibe herramientas de escritura (test de argumentos).
- AC-3 El costo y los tokens de cada turno se emiten como evento `usage` (test).

**Depende de:** F-13.

---

### F-16 · Adapter de Codex (sesión viva)

**Pedido para Kern:**
> Adapter para Codex sobre `codex app-server` (JSON-RPC por stdio) con `StdioJsonRpc`: inicializar, crear o retomar thread, iniciar turno, steer, interrumpir, responder aprobaciones de comandos y cambios de archivos, recibir deltas de mensajes, eventos de herramientas y uso de tokens. Sandbox `workspace-write` con raíz en el worktree para roles de escritura y solo lectura para el resto; `shell_environment_policy` según `EnvPolicy`. Salida estructurada con el schema del turno. Fixtures grabadas.

**Criterios de aceptación:**
- AC-1 Tests con fixtures: turno, steer, aprobación aprobada y negada, interrupción, resume, salida estructurada. verify: `cargo test -p agents codex`
- AC-2 La sandbox y la política de entorno son las esperadas por rol (test).

**Depende de:** F-13.

---

### F-17 · Estado de providers y modelos

**Pedido para Kern:**
> Pedidos `providers.list` (para cada provider: instalado, versión, logueado, capabilities y modelos disponibles) y `providers.refresh`. Los chequeos de estado son pasivos: nunca abren sesiones que arranquen MCP, hooks o logins. Cache con vencimiento. Aviso `providers.changed` cuando cambia algo.

**Criterios de aceptación:**
- AC-1 Tests con providers falsos (instalado / no instalado / sin login). verify: `cargo test -p kernd providers`
- AC-2 `providers.list` no lanza ningún proceso que no sea `--version` o el comando de estado de login (test con supervisor espía).

**Depende de:** F-14, F-15, F-16.

---

### F-18 · Modo Chat (backend)

**Pedido para Kern:**
> Implementar el modo Chat en `kernd`: un hilo de conversación libre con un agente sobre un repo (o sin repo), con su sesión viva. Pedidos: `chat.create` (repo, provider, modelo, permisos: solo lectura o escritura en el checkout o en un worktree nuevo), `chat.send`, `chat.steer`, `chat.interrupt`, `chat.respond` (permisos y preguntas), `chat.list`, `chat.get` (historial paginado), `chat.archive`. Avisos en vivo por suscripción `chat:<id>` con los eventos normalizados del agente. Persistir los mensajes y eventos redactados. Si el provider no soporta steer, `chat.steer` encola el mensaje para el próximo turno.

**Criterios de aceptación:**
- AC-1 Tests con el provider falso: crear, enviar, recibir stream, permiso, interrupción, historial paginado. verify: `cargo test -p kernd chat`
- AC-2 Con un provider sin steer, el mensaje queda encolado y se envía al terminar el turno (test).
- AC-3 Tipos TS al día. verify: `pnpm gen:protocol && git diff --exit-code packages/protocol-ts`

**Depende de:** F-17.

---

## Fase 4: git y entrega

### F-19 · Worktrees y cambios

**Pedido para Kern:**
> Crear `crates/git` usando la CLI de `git`. Un worktree y una rama por repo y feature en `~/.kern/worktrees/<workspace>/<FEAT>/<repo>` (configurable), con nombre de rama `kern/<feat-id>-<slug>`, partiendo de la rama base actualizada. Nunca modificar el checkout del usuario ni reescribir sus ramas. Correr el comando `install` del repo en el worktree. Detectar los cambios leyendo `git status` y `git diff` (no lo que dice el agente) y frenar la feature si algo se escribió fuera del worktree. Reinstalar dependencias cuando cambia un manifiesto (`package.json`, lockfiles, `Cargo.toml`…). Al cancelar, borrar los worktrees limpios y conservar los que tienen cambios.

**Criterios de aceptación:**
- AC-1 Tests con repos git temporales: crear worktree, detectar cambios, reinstalar al cambiar un manifiesto, cancelar conservando cambios. verify: `cargo test -p git`
- AC-2 El checkout original queda igual antes y después (test que compara `git status` y HEAD).
- AC-3 Escribir fuera del worktree bloquea la feature (test).

**Depende de:** F-09.

---

### F-20 · Commits, push y pull requests

**Pedido para Kern:**
> Entrega determinista: un commit por repo con trailers `Kern-Feature` y `Kern-Step` para que un reintento nunca lo duplique; escaneo de secretos de lo staged antes de commitear (`.env` y archivos de claves nunca se commitean); push solo fast-forward, nunca forzado; un PR por repo con `gh`, reutilizando uno existente para la misma rama; los PRs de una feature multi-repo se linkean entre sí. Antes de commitear, una Human Task `delivery_approval` muestra el mensaje de commit y el título y la descripción del PR de cada repo, editables. Cada paso reconcilia con la realidad antes de actuar (commit con trailer existente, `git ls-remote`, `gh pr list`).

**Criterios de aceptación:**
- AC-1 Tests con un remoto git local y un `gh` falso: commit idempotente, push ff-only, PR reutilizado, links entre PRs. verify: `cargo test -p git delivery`
- AC-2 Un `.env` staged hace fallar la entrega con mensaje claro (test).
- AC-3 Repetir la entrega después de un corte no duplica commits ni PRs (test).

**Depende de:** F-19, F-10.

---

## Fase 5: motor de workflows (Builder)

Objetivo: `kernd` ejecuta el modo Builder completo de punta a punta, todavía sin UI de Builder (se prueba por API y tests).

### F-21 · Modelo de workflow y plantillas

**Pedido para Kern:**
> Definir el formato de workflow en YAML (`.kern/workflows/<nombre>.yaml` en el repo, más plantillas incorporadas en `templates/`). Un workflow tiene: nombre, descripción, repos a los que aplica (o "los que elija el Setter"), **agentes** (id, nombre visible, provider, modelo, permisos `read`/`write`, repos, **responsabilidad**, **reglas**, entregable: `brief`, `plan`, `code`, `tests`, `review`, `answer`), **pasos** en orden (`agent: <id>`, `approval: <brief|plan|delivery|custom>`, `kern: <checks|functional_tests|browser_tests|commit|pull_request|manual_verification>`) y reglas de fallo (`on_failure: { go_to: <paso>, max_cycles: N }`). Las garantías no son configurables y la validación rechaza workflows que las contradigan (por ejemplo, un agente de escritura sin worktree o entrega sin el paso de aprobación cuando la política lo exige). Validación con mensajes claros que indican línea y campo. Plantillas incorporadas: **Completo**, **Solo back**, **Solo front**, **Hotfix** e **Investigar** (solo responde, sin código). Pedidos: `workflow.templates`, `workflow.validate`, `workflow.save_template`.

**Criterios de aceptación:**
- AC-1 Tests de parseo y validación, incluidos errores con línea y campo. verify: `cargo test -p core workflow_def`
- AC-2 Las cinco plantillas incorporadas validan. verify: `cargo test -p core builtin_templates`
- AC-3 Un workflow que intenta apagar una garantía es rechazado (test).
- AC-4 Existe `docs/workflows.md` con el formato y un ejemplo comentado.

**Depende de:** F-08.

---

### F-22 · Ejecutor de workflows

**Pedido para Kern:**
> Crear `crates/engine`: ejecuta el workflow aplicado a una feature paso a paso sobre el estado persistido. Cada paso es idempotente y tiene checkpoint, así que si `kernd` se reinicia retoma donde quedó. Pasos de agente: arma el `SessionRequest` con el prompt base del rol (`prompts/<rol>.md`) + responsabilidad + reglas + contexto de la feature (brief, plan, hallazgos), abre o retoma la sesión del agente para ese repo y emite sus eventos por la suscripción `feature:<id>`. Las preguntas y pedidos de permiso de los agentes se convierten en Human Tasks. Pasos de aprobación: crean la Human Task y esperan. Ciclos de fallo según `on_failure`, con contador por feature y `blocked` al superar el máximo. Varias features pueden correr en paralelo (una tarea tokio por feature) sin compartir estado mutable. Pedidos: `feature.create`, `feature.apply_workflow`, `feature.start`, `feature.pause`, `feature.resume`, `feature.cancel`, `feature.get`, `feature.list`.

**Criterios de aceptación:**
- AC-1 Tests de punta a punta con el provider falso y un workflow de prueba: corre todos los pasos, espera aprobaciones y termina. verify: `cargo test -p engine e2e_fake`
- AC-2 Reinicio a mitad de un paso: retoma sin repetir efectos ya hechos (test).
- AC-3 Ciclo de fallo: vuelve al paso indicado y bloquea al superar `max_cycles` (test).
- AC-4 Dos features en paralelo no se mezclan (test).

**Depende de:** F-21, F-10, F-12, F-19.

---

### F-23 · Setter

**Pedido para Kern:**
> Agente incorporado **Setter**, de solo lectura, que corre primero en todo workflow del modo Builder. Recibe el nombre y la descripción de la feature y los adjuntos, lee los repos del workspace y produce un **brief** con salida estructurada: repos afectados con el motivo, qué toca en cada repo (módulos, endpoints, pantallas, tablas), explicación en lenguaje simple (un párrafo), casos de uso (incluidos casos borde), criterios de aceptación derivados de los casos de uso (`AC-n`, con método de verificación sugerido) y como máximo dos preguntas esenciales. El usuario puede chatear con el Setter para ajustar el brief (cada ajuste crea una versión nueva) y aprobarlo. Prompt base en `prompts/setter.md`. Pedidos: `feature.brief`, `feature.brief_versions`, `feature.brief_message`, `feature.brief_approve`.

**Criterios de aceptación:**
- AC-1 Tests con el provider falso: brief completo, brief con preguntas, ajuste por chat que crea versión nueva, aprobación. verify: `cargo test -p engine setter`
- AC-2 El schema del brief valida y rechaza salidas incompletas (test).
- AC-3 El Setter corre con permisos de solo lectura (test del `SessionRequest`).
- AC-4 Existe `prompts/setter.md`.

**Depende de:** F-22.

---

### F-24 · Sugerencia de workflow

**Pedido para Kern:**
> Con el brief aprobado, el Setter sugiere un workflow: elige la plantilla más adecuada según los repos y el tipo de cambio, crea un agente Dev por cada repo afectado, propone IA y modelo para cada agente según los providers disponibles y las preferencias del workspace, y explica en una línea por qué. La sugerencia es un borrador editable que el usuario puede modificar por API (agregar, quitar o mover pasos, cambiar agentes) antes de aplicarlo. Pedidos: `feature.suggest_workflow`, `feature.update_workflow_draft`, `feature.apply_workflow`.

**Criterios de aceptación:**
- AC-1 Tests: brief de un solo repo backend → plantilla "Solo back"; brief de tres repos → "Completo" con tres agentes Dev. verify: `cargo test -p engine suggest`
- AC-2 El borrador editado se valida antes de aplicarse (test).
- AC-3 Solo se proponen providers instalados y logueados (test).

**Depende de:** F-23, F-17.

---

### F-25 · Arquitecto y Developers

**Pedido para Kern:**
> Pasos de agente incorporados: **Arquitecto** (solo lectura) produce un plan técnico por repo con salida estructurada (pasos, archivos probables, variables de entorno necesarias por nombre, setup externo, riesgos) a partir del brief aprobado. **Developer** (escritura en su worktree) implementa el plan de su repo con sesión viva, puede preguntar cuando hay una decisión o un cambio de alcance, y retoma desde el checkpoint de su repo. Si necesita correr un comando con el entorno del proyecto (migración, levantar la app), lo pide a Kern: Human Task `permission` con el comando exacto, los nombres de variables y el host de la base; Kern lo corre en el worktree con el `.env` solo si el usuario lo permite (esta vez, o para el resto de la feature en ese repo) y devuelve la salida redactada. Los comandos que podrían filtrar valores (red, imprimir el entorno, referencias `$VAR`) siempre piden permiso. Prompts base en `prompts/architect.md` y `prompts/developer.md`.

**Criterios de aceptación:**
- AC-1 Tests con el provider falso: plan por repo, desarrollo en dos repos, pregunta del developer, pedido de comando con entorno aprobado y negado. verify: `cargo test -p engine develop`
- AC-2 La salida del comando con entorno llega redactada al agente y a la base (test).
- AC-3 Un comando con `$VAR` siempre pide permiso aunque haya permiso para el repo (test).

**Depende de:** F-22, F-11.

---

### F-26 · Checks

**Pedido para Kern:**
> Crear `crates/verify` con la acción `checks`: corre en cada worktree los comandos `lint`, `typecheck`, `test` y `build` del repo, solo con las variables que declaró el plan. Normaliza resultados a `PASSED`, `FAILED`, `BLOCKED` (problema de entorno: herramienta o dependencia faltante, con la línea que lo explica) o `NOT_RUN`, y guarda cada log redactado como evidencia. Los fallos vuelven al Developer de ese repo con el log, según `on_failure`. Un criterio cuya verificación nombra comandos entre comillas invertidas cuenta como verificado cuando todos esos comandos pasaron en la corrida de Kern.

**Criterios de aceptación:**
- AC-1 Tests con repos de prueba: pasa, falla, bloqueado por herramienta faltante, sin comando. verify: `cargo test -p verify checks`
- AC-2 Un fallo vuelve al Developer del repo correcto con el log (test con engine).
- AC-3 Criterio con comando entre comillas invertidas → verificado cuando el comando pasó (test).

**Depende de:** F-25.

---

### F-27 · Tests funcionales y de browser

**Pedido para Kern:**
> En `crates/verify`: levantar los servicios que necesita la feature (`start` + `port` desde los worktrees, cada uno con su entorno), esperar una respuesta HTTP sana en `health_path` y negarse a usar puertos ocupados por otros procesos. Correr el `e2e` del repo si existe, con `BASE_URL`, `API_URL` y los usuarios de prueba inyectados. Para repos web sin e2e propio: un agente **QA** escribe tests de Playwright por criterio (titulados `@AC-n`), guardados fuera del repo, y Kern los corre en Chromium con un usuario de prueba. Mapear resultados a criterios por la etiqueta `@AC-n`, guardar screenshots como evidencia y detener todo servicio que Kern levantó. Antes de la primera corrida de cada feature, Human Task `permission` para levantar las apps mostrando el host de la base. QA solo puede tocar archivos de test: cualquier otro cambio se revierte. Pedidos: `browser.install` (Playwright + Chromium en el directorio de datos) y gestión de usuarios de prueba (`<workspace>.test.env`, modo 0600).

**Criterios de aceptación:**
- AC-1 Tests con una app web de fixture: levanta, health check, corre Playwright, mapea `@AC-n`, guarda screenshots, detiene servicios. verify: `cargo test -p verify functional`
- AC-2 Puerto ocupado → error claro sin matar el proceso ajeno (test).
- AC-3 Un cambio de QA fuera de archivos de test se revierte (test).
- AC-4 Criterio obligatorio sin evidencia → la feature no avanza (test con engine).

**Depende de:** F-26.

---

### F-28 · Reviewer

**Pedido para Kern:**
> Paso de agente **Reviewer**: una sesión nueva y de solo lectura por repo y por ciclo que revisa brief, plan, diff real, resultados de checks y tests y el reporte de QA. Devuelve hallazgos con severidad (`CRITICAL`, `HIGH`, `MEDIUM`, `LOW`), archivo y línea. Los hallazgos con severidad bloqueante (configurable; por defecto `CRITICAL` y `HIGH`) vuelven al Developer y se repiten checks, tests y review. Debe marcar como `HIGH` los tests debilitados para que pasen. Prompt base en `prompts/reviewer.md`.

**Criterios de aceptación:**
- AC-1 Tests con el provider falso: sin hallazgos → avanza; hallazgo `HIGH` → vuelve al Developer; ciclo repetido. verify: `cargo test -p engine review`
- AC-2 Cada ciclo abre una sesión nueva (test).

**Depende de:** F-27.

---

### F-29 · Verificación manual, cambios y reporte

**Pedido para Kern:**
> Después de los PRs, si hay criterios que solo se pueden verificar a mano, Human Task `manual_verification` con un checklist (pasos y resultado esperado por criterio). Mientras no se confirme, cada PR empieza con un aviso de "no mergear" que nombra esos criterios; al confirmar se quita. Rechazar un criterio (`AC-n: qué falló`) vuelve a desarrollo. Durante la verificación manual el usuario puede pedir un **cambio** a un Developer (`feature.request_change`): sigue el camino de un fallo (código, checks, tests, review, PRs actualizados) pero no cuenta como ciclo de fallo. Al completar, la feature termina y se genera un **reporte**: Execution Time, tiempo por paso, intervenciones humanas, ciclos de fallo, costo y tokens por agente, PRs y criterios con su evidencia. Pedidos: `feature.confirm_manual`, `feature.reject_criterion`, `feature.request_change`, `feature.report`, `feature.complete_as_is`, `feature.reopen`.

**Criterios de aceptación:**
- AC-1 Tests: checklist manual, rechazo que vuelve a desarrollo, cambio que no suma ciclo, confirmación que quita el aviso del PR. verify: `cargo test -p engine manual`
- AC-2 El reporte suma bien los tiempos y costos de un caso de prueba conocido (test).

**Depende de:** F-28, F-20.

---

## Fase 6: la app

Objetivo: toda la funcionalidad de `kernd` usable desde la app. Cada feature de UI se verifica con tests de browser sobre `pnpm dev:web` (Kern lo hace solo con `browser_tests = true`) contra un `kernd` real con providers falsos.

> **Para todas las features de UI:** usar los componentes y tokens de `packages/ui`; textos por i18n; navegable con teclado; listas largas virtualizadas; ningún acceso a disco o procesos desde el renderer.

### F-30 · Design system y shell

**Pedido para Kern:**
> Crear `packages/ui`: tokens (colores, tipografía, espaciado, radios, sombras) con tema oscuro y claro, y componentes base sobre Radix (botón, input, textarea, select, menú, diálogo, tooltip, tabs, toggle, badge, toast, panel redimensionable). Identidad visual propia de Kern: tipografía, acento de color y estilo de íconos definidos en `docs/design.md`. Armar el shell de la app: sidebar izquierda (workspaces y features), área central, panel derecho de superficies que se abre y cierra, barra superior con breadcrumb, paleta de comandos (`⌘K`) con registro de comandos, atajos de teclado configurables e i18n (español primero, inglés después).

**Criterios de aceptación:**
- AC-1 Tests de componentes. verify: `pnpm --filter ui test`
- AC-2 `⌘K` abre la paleta y ejecuta un comando de ejemplo (test de browser).
- AC-3 El panel derecho se abre, se redimensiona y recuerda el ancho (test de browser).
- AC-4 Cambiar a tema claro u oscuro se aplica sin recargar (test de browser).
- AC-5 Existe `docs/design.md`.

**Verificación manual:** la app se ve propia, consistente y prolija en los dos temas.

**Depende de:** F-05.

---

### F-31 · Onboarding y workspaces

**Pedido para Kern:**
> Primera apertura: bienvenida, chequeo de providers (instalado, logueado, cómo loguearse), de `git` y `gh`. Crear un workspace eligiendo una carpeta (diálogo nativo vía main process): previsualizar repos detectados, comandos y puertos propuestos, editarlos y guardar. Lista de workspaces en la sidebar, cambiar de workspace y ajustes del workspace (repos, comandos, providers por defecto, políticas).

**Criterios de aceptación:**
- AC-1 Flujo de crear workspace desde una carpeta de fixtures (test de browser con selector de carpeta simulado en modo web).
- AC-2 Editar un comando detectado y guardarlo persiste en `kernd` (test de browser).
- AC-3 Un provider sin login muestra cómo resolverlo (test de browser).

**Depende de:** F-30, F-08, F-17.

---

### F-32 · Composer

**Pedido para Kern:**
> Composer central con toggle **Chat | Builder**. En Builder pide nombre y descripción de la feature. Soporta Markdown, pegar textos largos (más de 32 KB se convierte en adjunto), adjuntar imágenes y archivos (arrastrar y soltar, pegar), mencionar archivos del repo con `@` (búsqueda vía `kernd`) y comandos con `/`. En Chat permite elegir provider, modelo y permisos. Enter envía y Shift+Enter agrega línea.

**Criterios de aceptación:**
- AC-1 Tests del composer: toggle, adjuntos, pegado largo, `@archivo`, `/comando`. verify: `pnpm --filter desktop test composer`
- AC-2 Enviar en modo Builder crea la feature en `kernd` (test de browser).

**Depende de:** F-30.

---

### F-33 · Modo Chat (UI)

**Pedido para Kern:**
> Vista de chat con stream en vivo: mensajes en Markdown con código resaltado, herramientas usadas (colapsables), archivos tocados, tarjetas de permiso con Aprobar / Negar, mensajes mientras el agente trabaja (steer, o encolados si el provider no lo soporta), botón Frenar, selector de modelo, uso de tokens y costo. Lista de chats en la sidebar con archivar. Historial virtualizado.

**Criterios de aceptación:**
- AC-1 Con el provider falso: stream visible, permiso aprobado, steer, frenar (test de browser).
- AC-2 Un historial de 2.000 mensajes hace scroll fluido (test de performance: sin tareas largas de más de 50 ms al scrollear).

**Depende de:** F-32, F-18.

---

### F-34 · Builder: Setter

**Pedido para Kern:**
> Pantalla del Setter: repos afectados como checklist con el motivo (se pueden destildar o agregar), qué toca en cada repo, explicación simple, casos de uso con su criterio `AC-n`, preguntas del Setter con campo de respuesta, chat con el Setter para ajustar, historial de versiones del brief con diff entre versiones, y botones Ajustar / Listo (aprobar). El stream del Setter se ve en vivo mientras arma el brief.

**Criterios de aceptación:**
- AC-1 Con el provider falso: brief visible, responder pregunta, ajustar por chat (versión nueva), ver diff, aprobar (test de browser).
- AC-2 Destildar un repo actualiza el brief (test de browser).

**Depende de:** F-32, F-23.

---

### F-35 · Builder: editor de workflow

**Pedido para Kern:**
> Editor del workflow sugerido: lista de pasos con ícono por tipo (agente, aprobación, acción de Kern), arrastrar para reordenar, agregar y quitar pasos, prender o apagar aprobaciones, reglas de fallo. Al tocar un agente se abre un panel: nombre, IA y modelo (solo providers disponibles), repos, permisos (escritura / solo lectura), **responsabilidad**, **reglas** (lista editable) y la sección de **garantías de Kern** con candado, siempre visible y no editable. Validación en vivo con errores claros. Botones "Guardar como plantilla" (escribe `.kern/workflows/<nombre>.yaml` vía `kernd`) y "Ejecutar".

**Criterios de aceptación:**
- AC-1 Reordenar, agregar y quitar pasos, editar un agente y ejecutar (test de browser).
- AC-2 Un cambio inválido muestra el error y deshabilita "Ejecutar" (test de browser).
- AC-3 "Guardar como plantilla" crea el archivo y aparece en las plantillas (test de browser + archivo).
- AC-4 Las garantías no se pueden editar (test de browser).

**Depende de:** F-34, F-24.

---

### F-36 · Tablero, detalle de feature e inbox

**Pedido para Kern:**
> **Tablero** de features del workspace: tarjeta por feature con paso actual, estado, repos, Execution Time en vivo y si te espera algo; filtros por estado. **Detalle de feature**: timeline de pasos (hecho, en curso, pendiente, ciclos de fallo, tiempo por paso, agente de cada paso), chat en vivo con cualquier agente de la feature (seleccionándolo; escribirle mientras trabaja o preguntarle después de forma read-only), pausar, reanudar y cancelar. **Inbox**: todo lo que espera al usuario en todas las features, con acción directa (responder, aprobar, permitir) y contador en la sidebar.

**Criterios de aceptación:**
- AC-1 Con el engine y el provider falso: la feature avanza en el timeline en vivo (test de browser).
- AC-2 Responder una Human Task desde el inbox desbloquea la feature (test de browser).
- AC-3 Escribirle a un agente en curso llega como steer (test de browser).
- AC-4 Pausar congela el reloj y reanudar lo continúa (test de browser).

**Depende de:** F-35, F-29.

---

### F-37 · Documentos (brief y plan)

**Pedido para Kern:**
> Vista de documento para el brief y el plan: Markdown renderizado con Tiptap, versiones con diff entre ellas, comentarios por párrafo que se mandan al agente autor como pedido de cambio, y Aprobar / Pedir cambios. Una versión resumida en una pantalla (objetivo, qué cambia dónde, supuestos y decisiones abiertas).

**Criterios de aceptación:**
- AC-1 Comentar un párrafo y pedir cambios genera una versión nueva (test de browser con provider falso).
- AC-2 El diff entre versiones resalta lo agregado y lo quitado (test de browser).

**Depende de:** F-36.

---

### F-38 · Diff y archivos

**Pedido para Kern:**
> Superficies del panel derecho **Diff** y **Archivos**. Diff con CodeMirror merge: por repo y por fuente (cambios de la feature contra la base, cambios del último paso, sin commitear), lista de archivos, buscar dentro del diff y comentarios en líneas que se convierten en un pedido de cambio al Developer de ese repo. Archivos: árbol del worktree, visor con resaltado y visor de Markdown, imágenes y PDF, solo lectura (los cambios los hacen los agentes). Los datos vienen de `kernd` (`git.diff`, `files.tree`, `files.read`), con watcher para refrescar.

**Criterios de aceptación:**
- AC-1 Ver el diff de una feature de fixture con dos repos y cambiar de repo (test de browser).
- AC-2 Comentar una línea crea un pedido de cambio al Developer correcto (test de browser).
- AC-3 Un diff de 5.000 líneas abre en menos de 300 ms (test de performance).

**Depende de:** F-36.

---

### F-39 · Terminal

**Pedido para Kern:**
> Superficie **Terminal**: terminales PTY en `kernd` (`portable-pty`) por worktree o repo, con scrollback persistente mientras `kernd` vive, xterm.js con WebGL en la UI, varias pestañas, buscar, copiar y pegar. Además, una vista en vivo (solo lectura) de los comandos que corre Kern en la verificación, con su log.

**Criterios de aceptación:**
- AC-1 Tests de PTY en `kernd`: abrir, escribir, leer, redimensionar, cerrar. verify: `cargo test -p kernd pty`
- AC-2 Abrir una terminal y correr `echo hola` muestra la salida (test de browser).
- AC-3 Reconectar la UI conserva el scrollback (test de browser).

**Depende de:** F-30.

---

### F-40 · Navegador integrado

**Pedido para Kern:**
> Superficie **Browser** en Electron con `WebContentsView` controlado por el main process: barra de URL, atrás/adelante/recargar, tamaños predefinidos (escritorio, tablet, teléfono), lista de servicios levantados por Kern para abrirlos con un clic, y **selector de elementos**: al tocar un elemento captura selector, HTML y estilos relevantes y un recorte de pantalla, y los adjunta a un pedido de cambio o al rechazo de un criterio. En modo web (`dev:web`) la superficie muestra un aviso de que solo funciona en la app de escritorio.

**Criterios de aceptación:**
- AC-1 Tests del main process para crear, navegar y destruir la vista. verify: `pnpm --filter desktop test browser`
- AC-2 El selector devuelve selector, HTML y recorte de una página de fixture (test con Electron en modo headless o de integración).

**Verificación manual:** abrir la app levantada por Kern, usar el selector sobre un botón y adjuntarlo a un pedido de cambio.

**Depende de:** F-36.

---

### F-41 · Evidencia, entrega, permisos y reporte

**Pedido para Kern:**
> Superficie **Evidencia**: matriz de criterios (filas) por repo o tipo de test (columnas), con `PASSED`, `FAILED`, `BLOCKED`, `NOT_RUN` o `MANUAL` y al tocar la celda el log, screenshot o test que lo respalda. **Revisión de entrega**: mensajes de commit y PR por repo, editables, y Aprobar todo. **Diálogo de permisos** para comandos con entorno: comando, variables (solo nombres), host de la base y opciones "Permitir esta vez", "Permitir para este repo" y "Negar", más un historial de lo que se corrió. **Verificación manual guiada**: checklist con pasos, resultado esperado, Confirmar o Rechazar criterio con captura. **Reporte** de la feature (Execution Time, tiempos, costo, PRs).

**Criterios de aceptación:**
- AC-1 La matriz muestra los resultados de una feature de fixture y abre la evidencia de una celda (test de browser).
- AC-2 Editar un mensaje de PR y aprobar la entrega llega a `kernd` con el texto editado (test de browser).
- AC-3 El diálogo de permisos nunca muestra valores de variables (test de browser).
- AC-4 El reporte muestra los mismos números que `feature.report` (test de browser).

**Depende de:** F-36.

---

### F-42 · Notificaciones, ajustes y sistema

**Pedido para Kern:**
> Notificaciones nativas de macOS cuando una feature te necesita o termina (clic abre la feature). Ícono en la barra de menú con features en curso y pendientes. Mantener la Mac despierta mientras trabajan los agentes (`caffeinate -i` ligado a `kernd`) y soltarla cuando la feature espera al usuario. Pantalla de ajustes: providers y modelos por defecto por rol, políticas (aprobaciones, severidades bloqueantes, máximo de ciclos), tema, idioma, atajos. Al cerrar la ventana con features corriendo, preguntar si seguir en segundo plano.

**Criterios de aceptación:**
- AC-1 Tests del main process para notificaciones y ciclo de cierre. verify: `pnpm --filter desktop test system`
- AC-2 Tests de `kernd` para el control de `caffeinate` según el estado de las features. verify: `cargo test -p kernd keep_awake`

**Verificación manual:** una Human Task genera la notificación y el clic abre la feature.

**Depende de:** F-36.

---

## Fase 7: endurecimiento y release

### F-43 · Presupuesto de performance

**Pedido para Kern:**
> Instrumentar y testear la performance: tiempo de arranque en frío hasta "conectado", RAM de la app y de `kernd` en reposo, tiempo de abrir una feature, tareas largas del renderer durante el stream de un agente. Un script `pnpm perf` que lo mida y falle si supera el presupuesto: arranque < 1 s, RAM total en reposo < 250 MB, abrir feature < 100 ms, ninguna tarea > 50 ms durante el stream. Correrlo en CI y documentar en `docs/performance.md`.

**Criterios de aceptación:**
- AC-1 El presupuesto se cumple. verify: `pnpm perf`
- AC-2 CI corre `pnpm perf` en macOS.
- AC-3 Existe `docs/performance.md`.

**Depende de:** F-42.

---

### F-44 · Recuperación y diagnóstico

**Pedido para Kern:**
> Robustez ante cortes: si `kernd` o la app se cierran a mitad de una feature, al volver se reconcilia el estado (procesos que ya no existen, worktrees, commits y PRs) y se ofrece reanudar. Sesiones de agente que no se pueden retomar se reabren con el contexto del checkpoint. Pantalla de diagnóstico con versión, rutas, estado de providers y un botón para exportar un paquete de logs redactados.

**Criterios de aceptación:**
- AC-1 Test que mata `kernd` a mitad de un paso de agente y verifica que al relanzar se retoma sin duplicar efectos. verify: `cargo test -p engine crash_recovery`
- AC-2 El paquete de diagnóstico no contiene secretos (test con valores de `.env` sembrados).

**Depende de:** F-43.

---

### F-45 · Actualizaciones y firma en CI

**Pedido para Kern:**
> Auto-actualización con electron-updater desde GitHub Releases (canales estable y beta). Un workflow de GitHub Actions que, al crear un tag `v*`, compila `kernd` universal, empaqueta, firma y notariza con los secretos del repo, y publica el `.dmg` y los archivos de actualización. Si hay features corriendo, la actualización espera a que terminen o pregunta. Las migraciones de la base se aplican al arrancar la versión nueva.

**Criterios de aceptación:**
- AC-1 Existe `.github/workflows/release.yml` que publica en un tag `v*`.
- AC-2 Tests del flujo de actualización con un servidor de actualizaciones falso. verify: `pnpm --filter desktop test updater`
- AC-3 `docs/release.md` actualizado con el proceso de versión.

**Verificación manual:** publicar una `v0.1.1` de prueba e instalar la actualización desde una `v0.1.0`.

**Depende de:** F-44, F-06.

---

### F-46 · CLI `kern` como cliente de `kernd`

**Pedido para Kern:**
> Crate binario `crates/cli` con el comando `kern`, un cliente liviano de `kernd` por la misma API: `kern status`, `kern feature new "<texto>"`, `kern feature list`, `kern inbox`, `kern feature approve <id>`, `kern feature report <id>`. Si `kernd` no está corriendo, lo lanza. Se incluye en la app y se ofrece instalar en `/usr/local/bin` desde los ajustes.

**Criterios de aceptación:**
- AC-1 Tests de integración contra `kernd` real. verify: `cargo test -p cli`
- AC-2 `kern feature new` crea una feature que aparece en la app (test de integración).

**Depende de:** F-29.

---

## Después del MVP

Por orden de valor estimado:

1. **Adapter ACP genérico:** suma muchos agentes con un solo adapter.
2. **Acceso remoto y app mobile:** `kernd` con autenticación para conexiones de otra máquina; aprobar desde el teléfono.
3. **GitLab y otros forges**, más issues de Linear y Jira como origen de features.
4. **Dispositivos:** iOS Simulator y Android Emulator para features mobile, con tests y evidencia.
5. **Plantillas compartidas** entre equipos (catálogo de workflows).
6. **Automatizaciones:** features disparadas por un issue nuevo, un check fallido o un horario.
7. **Métricas de equipo:** Execution Time por feature, por tipo de workflow y por agente, a lo largo del tiempo.

---

## Riesgos y cómo cubrirlos

| Riesgo | Impacto | Mitigación |
|---|---|---|
| Los agentes de Cursor no tienen red en su sandbox | No pueden compilar con dependencias nuevas | F-01 declara casi todas las dependencias; Kern reinstala al cambiar manifiestos. |
| Features demasiado grandes para un solo ciclo | Muchos ciclos de fallo o resultados flojos | Partir con `/reject` y cargar el resto como feature nueva. |
| Kern no verifica ventanas de Electron | Lo específico de escritorio queda sin prueba automática | El renderer corre como web (`dev:web`) para tests de browser; lo nativo va en verificación manual. |
| Protocolos de las CLIs de los agentes cambian | Un adapter deja de funcionar | Fixtures grabadas, capabilities honestas y chequeo de versión mínima por provider. |
| Firma y notarización de Apple | Instalador con advertencia de seguridad | Funciona sin firmar para pruebas internas; cuenta Apple Developer antes de distribuir. |
| Deriva de arquitectura entre features | Lógica en el lugar equivocado | `AGENTS.md` con reglas claras; el Reviewer las chequea; revisar el plan de cada feature antes de aprobar. |
| Tipos de la API desincronizados | Errores en tiempo de ejecución | Tipos generados y chequeo en CI (F-04). |
| Copiar identidad de otros productos | Problemas legales y de marca | Fase 0 saca la investigación del repo; F-30 define una identidad propia. |

---

## Seguimiento

Completar al cerrar cada feature (`kern feature report`).

| Feature | Estado | PR | Execution Time | Ciclos de fallo | Notas |
|---|---|---|---|---|---|
| Fase 0 | ⬜ | — | — | — | |
| F-01 Tooling | ⬜ | | | | |
| F-02 Electron | ⬜ | | | | |
| F-03 kernd | ⬜ | | | | |
| F-04 Protocolo | ⬜ | | | | |
| F-05 Cliente + ciclo de vida | ⬜ | | | | |
| F-06 .dmg | ⬜ | | | | |
| F-07 Persistencia | ⬜ | | | | |
| F-08 Workspaces | ⬜ | | | | |
| F-09 Estados y reloj | ⬜ | | | | |
| F-10 Human Tasks | ⬜ | | | | |
| F-11 Secretos | ⬜ | | | | |
| F-12 Contrato de agentes | ⬜ | | | | |
| F-13 Transportes | ⬜ | | | | |
| F-14 Cursor | ⬜ | | | | |
| F-15 Claude | ⬜ | | | | |
| F-16 Codex | ⬜ | | | | |
| F-17 Providers | ⬜ | | | | |
| F-18 Chat (backend) | ⬜ | | | | |
| F-19 Worktrees | ⬜ | | | | |
| F-20 Entrega | ⬜ | | | | |
| F-21 Workflows | ⬜ | | | | |
| F-22 Ejecutor | ⬜ | | | | |
| F-23 Setter | ⬜ | | | | |
| F-24 Sugerencia de workflow | ⬜ | | | | |
| F-25 Arquitecto y Developers | ⬜ | | | | |
| F-26 Checks | ⬜ | | | | |
| F-27 Tests funcionales | ⬜ | | | | |
| F-28 Reviewer | ⬜ | | | | |
| F-29 Manual y reporte | ⬜ | | | | |
| F-30 Design system | ⬜ | | | | |
| F-31 Onboarding | ⬜ | | | | |
| F-32 Composer | ⬜ | | | | |
| F-33 Chat (UI) | ⬜ | | | | |
| F-34 Setter (UI) | ⬜ | | | | |
| F-35 Editor de workflow | ⬜ | | | | |
| F-36 Tablero e inbox | ⬜ | | | | |
| F-37 Documentos | ⬜ | | | | |
| F-38 Diff y archivos | ⬜ | | | | |
| F-39 Terminal | ⬜ | | | | |
| F-40 Browser | ⬜ | | | | |
| F-41 Evidencia y entrega | ⬜ | | | | |
| F-42 Notificaciones y ajustes | ⬜ | | | | |
| F-43 Performance | ⬜ | | | | |
| F-44 Recuperación | ⬜ | | | | |
| F-45 Updates | ⬜ | | | | |
| F-46 CLI | ⬜ | | | | |

### Hitos

| Hito | Después de | Qué se puede hacer |
|---|---|---|
| **H1: instalable** | F-06 | Instalar `Kern.dmg` y ver la app conectada a `kernd`. |
| **H2: chat con agentes** | F-18 + F-33 | Usar el modo Chat con Cursor, Claude o Codex. |
| **H3: Builder por API** | F-29 | Una feature completa de punta a punta, controlada por API y tests. |
| **H4: Builder en la app** | F-36 | Crear una feature, Setter, workflow, ejecución e inbox desde la app. |
| **H5: MVP** | F-42 | Todo lo anterior más diff, terminal, browser, evidencia y entrega. |
| **H6: release** | F-45 | Firmado, notarizado y con auto-actualización. |

A partir de **H4** se puede empezar a construir Kern App **con Kern App** en vez de con Kern terminal.
