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
8. [Fase 4: trabajo en paralelo](#fase-4-trabajo-en-paralelo)
9. [Ola 1: arranca ya](#ola-1-arranca-ya)
10. [Ola 2](#ola-2)
11. [Ola 3](#ola-3)
12. [Ola 4](#ola-4)
13. [Fase 4b: fábrica de tasks](#fase-4b-fábrica-de-tasks)
14. [Fase 5: gobierno de modelos](#fase-5-gobierno-de-modelos)
15. [Fase 6: deploy](#fase-6-deploy)
16. [Después del MVP](#después-del-mvp)
17. [Riesgos y cómo cubrirlos](#riesgos-y-cómo-cubrirlos)
18. [Seguimiento](#seguimiento)

---

## 1. Qué vamos a construir

**Kern App** es una app de escritorio para macOS que trata a la IA como un **equipo con roles**. Le pasás un pedido en lenguaje natural, sea un arreglo chico o un proyecto entero, y lo lleva por un **workflow** que vos armás y controlás, hasta terminar en **pull requests verificados**. El rumbo es una **fábrica de software con agentes**: el trabajo se divide en tasks chicas, varios agentes las hacen a la vez y vos decidís.

> **Posicionamiento: un orquestador para gobernar la IA.** Otras herramientas te muestran a tus agentes trabajando; Kern te entrega el trabajo terminado y verificado contra criterios que vos aprobaste. Sabe qué providers tenés conectados, cuánta cuota te queda y qué modelo rinde mejor en cada tipo de tarea, y con eso organiza el trabajo y asigna modelos. Las decisiones las toma con reglas; la IA solo propone contenido.

### Principios

1. **Vos decidís en los puntos importantes.** Cuánto se aprueba depende del [tamaño de la task](#tamaños-de-task). Con un backlog, se decide por backlog y por etapa, no task por task. La entrega se aprueba siempre, antes de que se suba nada.
2. **Kern verifica, no le cree al agente.** Corre los checks del repo, levanta las apps, prueba cada criterio y guarda evidencia. Los cambios se leen de `git diff`.
3. **Los agentes nunca ven los secretos del proyecto.** Si necesitan el `.env`, Kern pide permiso, corre el comando y devuelve la salida con los valores tapados. Para git sí usan tu login (`gh`, el llavero, `~/.ssh`), como lo usaría un developer.
4. **Tu checkout no se toca.** Cada repo trabaja en su propio worktree.
5. **Rápido.** Toda la lógica vive en un núcleo Rust; la UI solo dibuja. La performance se mide desde el día 1.
6. **Usa tus suscripciones.** Maneja las CLIs de los agentes que ya tenés instaladas (Claude Code, Codex, Cursor) con tu login. No revende tokens.
7. **Gobierna con reglas.** Qué modelo para qué, qué datos van a qué provider, cuánto se puede gastar y quién aprueba qué. Cada asignación y cada cambio de modelo queda registrado con su motivo.
8. **Lo más autónomo posible.** Los agentes usan git como un developer: crean branches, commitean, traen y mergean la base, resuelven conflictos, suben la rama y abren o actualizan PRs. Los de solo lectura leen git y GitHub sin preguntar. El sandbox les cierra la branch, el índice y las operaciones en curso de tu checkout.

### La estructura

```
Workspace          agrupa proyectos: trabajo, personales
└─ Proyecto        los repos donde se trabaja, con su workflow
   └─ Sesión       un chat: para preguntar o para pedir trabajo
      └─ Task      termina en PRs verificados. Una sesión tiene ninguna, una o muchas
         └─ Subtask    una parte chica del plan de la task
```

| Nivel | Qué es | Quién lo gobierna |
|---|---|---|
| **Workspace** | Un grupo de proyectos, con sus agentes, reglas y límites. Ejemplo: uno de trabajo y otro personal | El usuario |
| **Proyecto** | Los repos donde se trabaja, que elige el usuario, y su workflow. Un repo puede estar en más de un proyecto | El usuario |
| **Sesión** | Un chat dentro de un proyecto. Según lo que se pida queda en preguntas o tiene tasks, y con varias abre su tablero | El usuario confirma el backlog; Kern ordena, encola e integra |
| **Task** | Del pedido a los PRs verificados | El workflow del proyecto o el propio de la task |
| **Subtask** | Una parte del plan, con archivos, dependencias y criterios | Developer líder y cola de trabajo |

**Para el usuario, "feature" no existe: todo es una task.** En el código, la base y las features ya entregadas de este plan se conservan los nombres viejos: una task es una `feature`, una subtask es una fila de `feature_tasks` y una sesión es un `thread`. Desde la [Fase 4b](#fase-4b-fábrica-de-tasks), este plan usa los nombres nuevos. "F-xx" sigue siendo el número de cada pedido de construcción.

### Qué sale de una sesión

| Pedido | Qué crea | Tablero |
|---|---|---|
| "¿Cómo funciona el login?" | Nada: el agente responde | No |
| "Agregá un color a un mail" | Una task | No: se sigue en el chat |
| "Agregá la funcionalidad de mail" | Un conjunto de tasks | Sí, al lado del chat |
| "Quiero crear una app de gastos personales" | Etapas, cada una con su conjunto de tasks | Sí, agrupado por etapa |

El agente arma el plan en tres pasos y el usuario confirma cada uno antes del siguiente: primero **entender** qué hay que hacer (objetivo, alcance, lo que queda afuera, supuestos y preguntas), después el **workflow** (qué agente y modelo hace cada paso) y por último las **tasks**, cada una con el detalle de lo que hará el developer. Un pedido que es una sola task chica sin preguntas salta los dos primeros pasos. Nada empieza antes de confirmar las tasks. Con etapas, se confirman primero las etapas y después el detalle de cada una cuando le toca. Una vez confirmado, Kern lleva las tasks solo.

### Qué aprueba el usuario en un backlog

| Momento | Qué decide |
|---|---|
| **Al empezar** | Confirma el backlog. Eso aprueba el brief y los criterios de cada task; el plan de cada una ya no se aprueba aparte |
| **Mientras corre** | Nada, salvo que una task tenga una duda que no se puede deducir o un bloqueo. Frena esa task y las que dependen de ella; el resto sigue |
| **Al terminar cada etapa** | Nada: con todo integrado y verificado, Kern abre los PRs solo. Un backlog sin etapas cuenta como una |

No se sube nada antes de aprobar la entrega de la etapa. Kern sigue corriendo los checks, las pruebas y la review de cada task: lo que se agrupa son las decisiones del usuario, no la verificación. Una task suelta se aprueba según su tamaño.

### Tamaños de task

Esta tabla vale para una task suelta. Las de un backlog siguen [sus propias aprobaciones](#qué-aprueba-el-usuario-en-un-backlog).

| Tamaño | Ejemplo | Qué aprueba el usuario |
|---|---|---|
| **Chica** | Un arreglo o un cambio de texto | La entrega |
| **Normal** | Varios criterios o decisiones de producto | El brief con el plan, la entrega y la verificación manual |
| **Grande** | Una feature grande o un plan entero | El backlog. Se divide en tasks de la misma sesión, y la entrega se aprueba por etapa |

Kern propone el tamaño y el usuario lo puede cambiar. Una task chica que necesita una decisión de producto, un cambio de esquema, un contrato entre repos, permisos, pagos o configuración nueva pasa a normal y avisa.

### El tablero

Cada sesión tiene su tablero desde el primer pedido, también con una sola task, en un panel al lado del chat que también se ve como lista. Kern mueve las tarjetas según lo que verificó; no se arrastran ni se mueven porque un agente diga que terminó.

| Columna | Una task entra cuando |
|---|---|
| **Por hacer** | Está aprobada y espera lugar, otra task o una respuesta. La tarjeta dice qué espera |
| **En curso** | Un agente la toma, o vuelve con un hallazgo o una prueba fallida |
| **Code review** | Terminaron sus subtasks: corren las pruebas, el QA y la review final, y después espera la aprobación de la entrega o, en un backlog, su turno para integrarse |
| **Listo** | Suelta: el usuario aprobó la entrega y el PR está abierto. De un backlog: está integrada y verificada en la rama de la sesión; los PRs se abren al aprobar la etapa |

Una decisión pendiente se muestra como una sola tarjeta arriba del tablero, con las opciones. Si una task necesita el código de otra, espera a que esté integrado.

### El workflow de un proyecto

Cada proyecto tiene un workflow configurable que usan sus tasks. Una task puede tener el suyo, y las chicas usan uno corto.

| Paso | Quién | Qué se configura |
|---|---|---|
| **Planner** | Un agente de solo lectura. Divide la task en subtasks | Modelo y reglas |
| **Developers** | Un líder y varios developers a la vez | Cuántos como máximo, modelo del líder y modelos por tamaño de subtask |
| **Testing** | Kern: tipos, lint, suite completa y pruebas funcionales | Qué pruebas corren |
| **QA** | Un agente que prueba los criterios en la app | Prendido o apagado, y modelo |
| **Code review** | Un agente: por subtask mientras se desarrolla y del conjunto al final | Modelo, y si corrige lo chico |

El orden, los pasos y las aprobaciones se pueden cambiar. Las garantías de Kern no se apagan.

### Un solo lugar para pedir

El usuario escribe en una sesión. El agente del chat decide si es una pregunta (responde) o una acción. Si es una acción, **clasifica el pedido** con una instrucción compartida que recibe cualquier proveedor, y las aprobaciones, el avance y los PRs aparecen en esa sesión. Esto reemplaza los modos **Chat** y **Builder**. El chat puede escribir en el repo en cualquier etapa: no pide permiso de escritura.

| El pedido es | Qué pasa |
|---|---|
| **Una task** | La hace directo el agente del chat, en el checkout de los repos del proyecto (estar en la sesión es el permiso de escritura sobre todos): sin workflow, sin worktree, sin Orquestador y sin checks ni tests de Kern. Al terminar cada respuesta, Kern commitea solo lo que tocó el agente en una branch de la sesión, la sube y abre el PR, sin mover la branch ni los archivos del usuario. |
| **Un conjunto de tasks** | Se arma un plan. En el chat queda una tarjeta compacta; al hacer clic se abre el plan completo en pantalla grande o en el panel derecho, y desde ahí se confirma o se piden cambios. Nada corre hasta confirmar. |
| **Un conjunto de conjuntos** | Lo mismo, dividido en etapas. Se detalla solo la primera. |

Para un conjunto, el plan incluye un **consejo por paso**: qué agente, qué modelo y por qué. El usuario cambia cualquiera antes de confirmar. Hasta que exista el asignador de la [Fase 5](#fase-5-gobierno-de-modelos) es una sugerencia del agente, no una elección automática.

El agente propone la clasificación, con su motivo, y el usuario la puede cambiar en un conjunto o en etapas. El tablero de la sesión se ve con varias tasks.

### El recorrido de una task

```mermaid
flowchart LR
    a["1. Pedido<br/>nombre + descripción"] --> b["2. Setter<br/>repos, alcance,<br/>explicación simple,<br/>casos de uso → criterios"]
    b --> c["3. Workflow sugerido<br/>editable: pasos, IA,<br/>responsabilidades, reglas"]
    c --> d["4. Ejecución<br/>timeline, inbox,<br/>chat en vivo con cada agente"]
    d --> e["5. Entrega<br/>PRs verificados<br/>+ reporte"]
```

1. **Pedido:** qué querés (el nombre sale del texto y se puede editar), con adjuntos opcionales (imágenes, links a issues, archivos).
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
| Workspace | Grupo de proyectos (por ejemplo, trabajo o personales). |
| Sesión | Chat dentro de un proyecto, con ninguna, una o muchas tasks. En el código se llama `thread`. |
| Task | Unidad de trabajo: del pedido a los PRs. En el código se llama `feature`. |
| Subtask | Parte chica del plan de una task. En el código es una fila de `feature_tasks`. |
| Orquestador | Agente que propone cómo dividir el pedido de una sesión en tasks. El orden y la cola los decide Kern. |
| Developer líder | Agente que define los contratos entre subtasks y resuelve los choques al juntarlas. |
| Brief | Salida del Setter: alcance, explicación simple, casos de uso y criterios. |
| Workflow | Secuencia de pasos que se aplica a una feature. |
| Plantilla | Workflow guardado para reusar (`.kern/workflows/*.yaml`). |
| Agente | Rol configurable: IA + modelo + permisos + responsabilidad + reglas. |
| Human Task | Algo que espera al usuario: pregunta, aprobación, permiso, verificación manual. |
| Garantías | Reglas de Kern que ningún workflow puede apagar (worktree, secretos, verificación). |
| Execution Time | Tiempo en que los agentes y Kern trabajaron, sin contar la espera humana. |
| Asignador | Código de Kern que elige provider y modelo para cada tarea y explica por qué. |
| Reglas de gobierno | Políticas del workspace: modelos por tipo de tarea, providers permitidos por repo, presupuesto, aprobaciones. |
| Historial de rendimiento | Qué modelo pasó la verificación en cada tipo de tarea y repo, guardado solo en tu máquina. |
| Proyecto | Los repos donde se trabaja y sus sesiones (por ejemplo `api`, `web`, `mobile`). |
| Backlog | La división que propone el orquestador para una sesión: etapas, tasks, zonas, dependencias y orden. Versionado y aprobable. |
| Zona | Repos, carpetas y módulos que una feature puede tocar. |
| Ola | Grupo de features sin dependencias pendientes entre sí y con zonas que no se pisan. Corren en paralelo. |
| Rama de integración | Rama de la sesión donde se mergean las features de a una, verificando lo ya integrado después de cada merge. |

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
| Agentes | `tokio::process`; JSONL y JSON-RPC por stdio; stream-json de Claude; app-server de Codex; `cursor-agent`; ACP de Antigravity (`agy acp`) |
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
kind = "other"
base_branch = "main"

[repository.commands]
install   = "pnpm install --frozen-lockfile=false && cargo fetch"
lint      = "pnpm lint && cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings"
typecheck = "pnpm typecheck"
test      = "cargo test --workspace && pnpm test && pnpm exec vitest run --dir tests --reporter=verbose --passWithNoTests"
build     = "cargo build --workspace && pnpm build"

[agents]
analyst   = { provider = "cursor" }
architect = { provider = "claude", model = "opus" }   # conviene el modelo más fuerte
developer = { provider = "cursor" }
qa        = { provider = "cursor" }
reviewer  = { provider = "cursor" }   # conviene un modelo distinto al del developer

[policy]
max_fix_cycles = 5
max_parallel_features = 4   # desde la Fase 4 corren varias features a la vez
review_delivery = true
browser_tests = false   # queda apagado: ver las reglas de paralelo
```

`browser_tests` queda en `false` todo el proyecto: los tests de browser de la UI se lanzan desde la suite Vitest de `tests/` (ver [las reglas de paralelo](#reglas-para-trabajar-en-paralelo)). Así las features de backend que corren al mismo tiempo no tienen que pasar tests de browser.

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
8. **Mergear el PR antes de arrancar una feature que dependa de él.** Cada feature parte de `main`. Desde la Fase 4 varias features corren en paralelo (ver [las reglas](#reglas-para-trabajar-en-paralelo)).

### Reglas para que salga bien

- **Respetar las dependencias.** Hasta F-10 se hizo una feature por vez; desde la Fase 4 corren varias en paralelo por olas. Las dependencias están marcadas en cada bloque.
- **Cómo cuenta Kern la evidencia de un criterio.** Hay dos caminos:
  1. Un `` verify: `comando` `` cuenta **solo si el comando es idéntico** a uno de los comandos del workspace (`lint`, `typecheck`, `test`, `build` del TOML). Comandos como `` `cargo test -p store` `` **no** coinciden y no cuentan solos.
  2. Un test cuyo título lleva `@AC-n` y que pasa dentro de la corrida de `test` de Kern. Es el camino normal: el Developer escribe tests en `tests/` (Vitest) que corren los comandos del criterio (por ejemplo `cargo test -p store`) o chequean archivos. Los tests de Rust no sirven para esto, porque `cargo test` no imprime `@AC-n` en sus nombres.

  Por eso el comando `test` **del workspace de Kern** (no el script de `package.json`) termina con `pnpm exec vitest run --dir tests --reporter=verbose --passWithNoTests`: corre la suite de aceptación de `tests/` e imprime cada test con su `@AC-n`. El script `test` del repo queda como `pnpm -r --if-present test`. Los tests de aceptación **no** van dentro de crates de Rust (`crates/core` es puro). Los `verify:` de los criterios del plan sirven como guía para el Developer sobre qué comando correr.
- **Dependencias declaradas de antemano.** F-01 declara casi todas las dependencias del proyecto y Kern reinstala cuando cambia un manifiesto (`package.json`, `Cargo.toml`). Los agentes que escriben tienen red (la usan para git), así que también pueden instalar una dependencia nueva.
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

Objetivo: `kernd` sabe qué es un workspace, una feature, sus estados, el reloj y las Human Tasks, lo guarda en SQLite y nunca deja pasar un secreto.

> **Para todas las features desde acá:** la evidencia de cada criterio son tests Vitest en `tests/` (raíz) con `@AC-n` en el título, que corren los comandos del criterio (por ejemplo `cargo test -p store <filtro>`) y exigen código 0. Ningún test depende del estado de git ni del directorio de datos real. Ninguna feature pide variables de entorno obligatorias: lo opcional se declara como opcional.

### F-07 · Persistencia y workspaces

**Pedido para Kern:**
> **Previo: separar el directorio de datos.** En macOS el disco no distingue mayúsculas, así que `~/Library/Application Support/Kern` es la misma carpeta que usa otra herramienta llamada kern. Cambiar `default_data_dir()` de `kernd` a `~/Library/Application Support/app.kern.desktop` (el appId de `electron-builder.yml`) y, en el main de Electron, llamar `app.setPath('userData', <esa carpeta>)` antes de `app.whenReady()`. Actualizar tests y documentación que nombran la ruta vieja.
>
> **Persistencia.** Crear `crates/store` con sqlx y SQLite (modo WAL, foreign keys activadas) en `<data-dir>/kern.db`, solo con consultas en tiempo de ejecución (`sqlx::query`/`query_as`, sin las macros `query!` ni `DATABASE_URL`). Migraciones versionadas en `crates/store/migrations`. Un helper de transacción que escribe evento + estado + intervalo de reloj de forma atómica. Tablas iniciales: `workspaces`, `repositories`, `features`, `feature_events` (append-only), `time_intervals`. IDs internos ULID y un id legible por workspace (`FEAT-001`). Al arrancar, `kernd` aplica las migraciones; si la base es de una versión más nueva que el binario, se niega a abrirla con un mensaje claro y sin modificarla.
>
> **Workspaces.** Un workspace se crea a partir de una carpeta: `kernd` detecta los repos git que contiene (la carpeta misma, sus hijos directos y un nivel más dentro de carpetas que no son repos) o se agregan repos sueltos. Para cada repo detecta el stack (Node con su gestor de paquetes, Rust, Python, Go, Expo) y propone los comandos `install`, `lint`, `typecheck`, `test`, `build`, `start`/`dev`, el puerto y los archivos `.env` presentes (solo nombres, nunca valores). La config se guarda en SQLite y se puede exportar e importar como `.kern/workspace.toml`. Pedidos: `workspace.create`, `workspace.list`, `workspace.get`, `workspace.update`, `workspace.detect` (previsualizar sin guardar), `repo.add`, `repo.remove`. Tipos TS regenerados.

**Criterios de aceptación:**
- AC-1 El directorio de datos por defecto de `kernd` y el `userData` de Electron son `~/Library/Application Support/app.kern.desktop` (test).
- AC-2 Tests de migraciones y repositorios sobre una base temporal.
- AC-3 La transacción es atómica: si falla una escritura no queda ninguna (test).
- AC-4 Los ids legibles son correlativos por workspace (test).
- AC-5 Base de versión futura → error claro, sin modificarla (test).
- AC-6 Tests de detección con fixtures (Node con pnpm/npm/yarn, Rust, carpeta con varios repos, repo con submódulos).
- AC-7 Nunca se leen valores de `.env`, solo nombres de archivo (test).
- AC-8 Exportar e importar `.kern/workspace.toml` ida y vuelta conserva todo (test).
- AC-9 Los tipos TS generados están al día (el chequeo de CI de F-04 pasa).

**Depende de:** F-06.

---

### F-08 · Estados, reloj, Human Tasks y secretos

**Pedido para Kern:**
> **Máquina de estados y reloj.** En `crates/core`, modelar el ciclo de vida de una feature con dos dimensiones: **paso actual** del workflow (dinámico, viene del workflow aplicado) y **estado** (`running`, `waiting_for_user`, `paused`, `blocked`, `interrupted`, `completed`, `failed`, `cancelled`). Una función pura `transition(estado, comando) -> Result<(nuevo_estado, eventos)>` valida cada cambio. El reloj se guarda como intervalos (`active`, `human_wait`, `manual_pause`, `tech_blocked`, `interrupted`), con exactamente un intervalo abierto por feature no terminada; cada cambio de estado cierra uno y abre otro en la misma transacción. Heartbeat cada 5 s; al arrancar, `kernd` convierte los intervalos `active` huérfanos en `interrupted` desde el último heartbeat. Calcular Execution Time (suma de `active`), tiempo transcurrido (sin pausas manuales) y tiempo total.
>
> **Human Tasks e inbox.** Tipos `question`, `approval`, `permission`, `missing_setup`, `manual_verification`, `delivery_approval`, `technical_block`, con feature y paso de origen, título, instrucciones en Markdown, opciones de respuesta, qué se espera y estado (`pending`, `resolved`, `cancelled`). Crear una pone la feature en `waiting_for_user` y el reloj en `human_wait`; resolver la última vuelve a `running`, en la misma transacción. Se permiten varias abiertas por feature. Pedidos: `inbox.list`, `task.get`, `task.respond`. Avisos: `task.created`, `task.resolved`.
>
> **Secretos y entorno.** En `crates/core`, un redactor que tapa valores secretos en cualquier texto: valores de los `.env` de los repos (leídos solo en memoria, nunca persistidos), usuarios de prueba y patrones comunes (tokens de GitHub, claves de AWS, JWT, claves privadas, URLs con contraseña), incluidos valores cortados entre dos fragmentos de un stream. Todo evento, log, salida de comando o mensaje de agente pasa por el redactor antes de guardarse o enviarse a la UI. Un `EnvPolicy`: entorno mínimo (PATH, HOME, LANG, TERM…) más una lista explícita de nombres permitidos; nunca hereda el entorno de `kernd`.

**Criterios de aceptación:**
- AC-1 Tests de todas las transiciones válidas e inválidas.
- AC-2 Tests del reloj: sin solapes, un solo intervalo abierto, cálculo correcto de los tres tiempos.
- AC-3 Recuperación tras un corte: un `active` huérfano se cierra en el último heartbeat y se agrega un `interrupted` (test con store).
- AC-4 Cada transición escribe evento + estado + intervalo en una sola transacción (test).
- AC-5 Human Tasks: efectos en estado y reloj; responder una ya resuelta da error claro; el inbox las devuelve de la más vieja a la más nueva (tests).
- AC-6 Tests del redactor con cada patrón, con valores de `.env` y con valores partidos entre fragmentos.
- AC-7 `EnvPolicy` no deja pasar variables fuera de la lista (test).
- AC-8 Un valor de `.env` impreso por un proceso hijo llega redactado al aviso y a la base (test de integración).

**Depende de:** F-07.

---

## Fase 3: agentes

Objetivo: `kernd` puede abrir sesiones con Cursor, Claude Code y Codex, ver lo que hacen en vivo, responder permisos, escribirles mientras trabajan y frenarlos.

### F-09 · Contrato de agentes, transportes y Cursor

**Pedido para Kern:**
> **Contrato.** Crear `crates/agents`. Trait `AgentProvider`: `status()` (instalado, versión, logueado, sin abrir sesiones), `capabilities()` (sesión viva, resume, salida estructurada, steer, interrupt, permisos interactivos, uso de tokens, costo), `open_session`, `resume_session`, `start_turn`, `steer_turn`, `interrupt_turn`, `respond_to_request`, `close`. Un `SessionRequest` con rol, carpeta de trabajo, raíces escribibles, permisos (solo lectura / escritura en el worktree), `EnvPolicy`, instrucciones, schema de salida opcional, modelo y timeout. Eventos normalizados: `session_started`, `message_delta`, `message`, `tool_started`, `tool_finished`, `file_changed`, `request` (permiso o pregunta), `usage`, `turn_completed`, `turn_failed` (clase de error: transitorio, auth, límite de uso con hora de reset, entorno, agente, fatal). Todo evento pasa por el redactor antes de salir del crate. Supervisor de procesos: grupo de procesos propio, cancelación con SIGINT y luego SIGKILL al grupo, timeouts, entorno mínimo y PIDs registrados. Un provider falso que reproduce grabaciones `.jsonl` para tests.
>
> **Transportes.** `StdioJsonl` (JSON por línea, con límite de tamaño por línea) y `StdioJsonRpc` (JSON-RPC 2.0 por stdio: pedidos con id, notificaciones, pedidos entrantes del hijo con su respuesta, timeouts por pedido y cierre limpio cuando el proceso muere: ningún pedido queda colgado).
>
> **Adapter de Cursor.** `cursor-agent` en modo `-p --output-format stream-json`: un proceso por turno y continuidad con `--resume <session_id>`. Salida estructurada: el schema va en el prompt y se valida la respuesta final; si no valida, se pide una corrección una vez. Aislamiento: carpeta de config propia por turno (`CURSOR_CONFIG_DIR`); roles de solo lectura en modo `ask`; roles de escritura con sandbox y reglas que niegan MCP, la edición directa de `.git` y los archivos de secretos; git y la red quedan abiertos para fetch, push y PRs. Capabilities honestas: sin steer ni permisos interactivos. Fixtures grabadas. Subcomando de depuración `kernd debug-agent <provider> "<texto>"` que muestra el stream de un turno real.

**Criterios de aceptación:**
- AC-1 Supervisor: cancela el árbol completo de procesos, respeta timeouts y no hereda el entorno (test).
- AC-2 El provider falso reproduce una grabación y emite los eventos en orden (test).
- AC-3 Todo evento pasa por el redactor antes de salir del crate (test).
- AC-4 Transportes: proceso que muere a mitad de un pedido y líneas más grandes que el límite; todos los pedidos pendientes fallan con error claro (tests).
- AC-5 Cursor con fixtures: turno nuevo, resume, salida estructurada válida e inválida, error de auth, límite de uso (tests).
- AC-6 Argumentos y entorno del proceso de Cursor según el tipo de rol, y capabilities con `steer = false` e `interactive_permissions = false` (tests).

**Verificación manual:** `cargo run -p kernd -- debug-agent cursor "decí hola"` muestra el stream de eventos de un turno real.

**Depende de:** F-08.

---

### F-10 · Claude Code, Codex y estado de providers

**Pedido para Kern:**
> **Claude Code (sesión viva).** Adapter para `claude` con `-p --input-format stream-json --output-format stream-json --verbose`, con el proceso abierto entre turnos. Protocolo de control por stdio: pedidos de permiso → evento `request` y su respuesta; interrupción del turno sin cerrar la sesión; steer. Salida estructurada con `--json-schema` cuando el turno lo pide. Aislamiento: settings propias por rol (`--setting-sources ""`, `--settings <archivo>`, `--strict-mcp-config`), herramientas según el rol y `--add-dir` solo para las raíces escribibles. Resume con `--resume`. Tokens y costo de cada turno como evento `usage`.
>
> **Codex (sesión viva).** Adapter sobre `codex app-server` con `StdioJsonRpc`: inicializar, crear o retomar thread, iniciar turno, steer, interrumpir, responder aprobaciones de comandos y de cambios de archivos, deltas de mensajes, eventos de herramientas y uso de tokens. Sandbox `workspace-write` con raíz en el worktree para roles de escritura y solo lectura para el resto; `shell_environment_policy` según `EnvPolicy`. Salida estructurada con el schema del turno.
>
> **Estado de providers.** Pedidos `providers.list` (instalado, versión, logueado, capabilities y modelos de cada provider) y `providers.refresh`, con cache con vencimiento y aviso `providers.changed`. Los chequeos son pasivos: nunca abren sesiones que arranquen MCP, hooks o logins. Los modelos y los esfuerzos que acepta cada uno se le preguntan a cada CLI, también sin abrir una conversación. Fixtures grabadas para los dos adapters.

**Criterios de aceptación:**
- AC-1 Claude con fixtures: turno, steer, permiso aprobado y negado, interrupción, resume, salida estructurada, límite de uso (tests).
- AC-2 Un rol de solo lectura de Claude no recibe herramientas de escritura, y el costo y los tokens salen como `usage` (tests).
- AC-3 Codex con fixtures: turno, steer, aprobación aprobada y negada, interrupción, resume, salida estructurada (tests).
- AC-4 La sandbox y la política de entorno de Codex son las esperadas por rol (test).
- AC-5 `providers.list` con providers falsos (instalado, no instalado, sin login) (tests).
- AC-6 `providers.list` no lanza ningún proceso que no sea `--version` o el chequeo de login (test con supervisor espía).

**Depende de:** F-09.

---

## Fase 4: trabajo en paralelo

Objetivo: terminar `kernd` y la app corriendo varias features a la vez en Kern. Lo que quedaba (F-11 a F-14) se partió en features chicas agrupadas en **olas**: las de una misma ola no dependen entre sí y tocan zonas distintas del repo, así que Kern las trabaja al mismo tiempo. No se sacó nada: los 47 criterios siguen, renumerados dentro de cada feature.

| Ola | Features | Depende de |
|---|---|---|
| 1 | F-11a · Worktrees y entrega | F-10 |
| 1 | F-11b · Modo Chat (backend) | F-10 |
| 1 | F-11c · Modelo de workflow y plantillas | F-10 |
| 1 | F-13a · Design system, shell y onboarding | F-10 |
| 2 | F-11d · Ejecutor y Setter | F-11a, F-11c |
| 2 | F-12a · Biblioteca de verificación: checks y servicios | F-10 |
| 2 | F-13b · Composer y modo Chat (UI) | F-11b, F-13a |
| 2 | F-14a · Terminal y sistema | F-13a |
| 2 | F-14b · Actualizaciones y release | F-10 |
| 3 | F-12b · Arquitecto, Developers y verificación en el ejecutor | F-11d, F-12a |
| 3 | F-12c · Reviewer, verificación manual y reporte | F-11d |
| 3 | F-13c · Builder en la app: composer, Setter y editor de workflow | F-11d, F-13b |
| 3 | F-14c · Recuperación, diagnóstico y CLI | F-11d |
| 4 | F-13d · Tablero, inbox, documentos, evidencia, entrega y performance | F-12b, F-12c, F-13c |
| 4 | F-14d · Diff, archivos y navegador integrado | F-11a, F-12c, F-13a |
| 4 | F-12d · Tasks y cola de trabajo | F-12b, F-12c |
| 4 | F-12e · Modelo según la task | F-12d |
| 4 | F-12f · Review que corrige, plantilla Rápido y limpieza | F-12e |

### Reglas para trabajar en paralelo

- **Una feature arranca solo cuando sus dependencias están mergeadas en `main`.** Kern crea cada worktree desde `main`; si arranca antes, el agente no encuentra lo que necesita y lo inventa.
- **Cada feature toca su zona.** La línea **Toca** de cada feature dice qué carpetas le corresponden. Si una propuesta se sale de su zona, `/reject`.
- **Protocolo sin choques:** cada feature agrega sus pedidos en un módulo propio de `crates/protocol` y sus handlers en un módulo propio de `crates/kernd`; los archivos compartidos (registro de métodos, `lib.rs`) solo suman una línea. Los tipos TS se regeneran con `pnpm gen:protocol` después de resolver un conflicto.
- **Migraciones:** cada migración usa el siguiente número libre de `main`. Si dos features en paralelo agregan el mismo número, la segunda en mergearse renumera la suya antes del merge.
- **Lockfiles:** si `Cargo.lock` o `pnpm-lock.yaml` chocan, se regeneran (`cargo fetch`, `pnpm install`), no se editan a mano.
- **Mergear en el orden en que terminan.** Después de cada merge, los otros PRs abiertos se actualizan con `main` ("Update branch") y su CI vuelve a correr antes de mergearlos.
- **Tests de browser:** `browser_tests` queda en `false` en el workspace, porque si se prende Kern exige tests de browser también a las features de backend. Los tests de browser de la UI son Playwright sobre `pnpm dev:web`, lanzados desde la suite Vitest de `tests/` con `@AC-n`, igual que los tests de Rust. F-13b agrega `@playwright/test`; Chromium se instala una vez a mano (`pnpm exec playwright install chromium`).
- **Cuántas a la vez:** `max_parallel_features = 4` en el workspace. Si hay más cargadas, Kern las encola y las arranca solo cuando se libera un lugar.

> **Para toda la UI:** usar los componentes y tokens de `packages/ui`; textos por i18n; navegable con teclado; listas largas virtualizadas; ningún acceso a disco o procesos desde el renderer.

---

## Ola 1: arranca ya

Todo lo de esta ola depende solo de F-10, que ya está en `main`, y cada feature toca una zona distinta del repo.

### F-11a · Worktrees y entrega

**Toca:** `crates/git` (nuevo) y tests con repos temporales. No toca el protocolo.

**Pedido para Kern:**
> **Worktrees.** Crear `crates/git` sobre la CLI de `git`. Un worktree y una rama por repo y feature en `~/.kern/worktrees/<workspace>/<FEAT>/<repo>` (configurable), rama `kern/<feat-id>-<slug>`, partiendo de la rama base actualizada. Nunca modificar el checkout del usuario ni reescribir sus ramas. Correr `install` en el worktree. Detectar cambios con `git status` y `git diff` (no lo que dice el agente) y frenar la feature si algo se escribió fuera del worktree. Reinstalar cuando cambia un manifiesto. Al cancelar, borrar los worktrees limpios y conservar los que tienen cambios.
>
> **Entrega.** Un commit por repo con trailers `Kern-Feature` y `Kern-Step` para que un reintento nunca lo duplique; escaneo de secretos de lo staged antes de commitear (`.env` y claves nunca se commitean); push solo fast-forward; un PR por repo con `gh`, reutilizando uno existente para la rama; los PRs de una feature multi-repo se linkean entre sí. Antes de commitear, una Human Task `delivery_approval` con mensaje de commit, título y descripción del PR de cada repo, editables. Cada paso reconcilia con la realidad antes de actuar (trailer existente, `git ls-remote`, `gh pr list`).

**Criterios de aceptación:**
- AC-1 Worktrees con repos git temporales: crear, detectar cambios, reinstalar al cambiar un manifiesto, cancelar conservando cambios (tests).
- AC-2 El checkout original queda igual antes y después (test que compara `git status` y HEAD), y escribir fuera del worktree bloquea la feature (test).
- AC-3 Entrega con un remoto local y un `gh` falso: commit idempotente, push ff-only, PR reutilizado, links entre PRs (tests).
- AC-4 Un `.env` staged hace fallar la entrega con mensaje claro, y repetir la entrega tras un corte no duplica commits ni PRs (tests).

**Nota:** Los tests usan repos temporales creados por el propio test (`git init` y un remoto local `--bare`), nunca el repo de Kern App ni la red. El `gh` falso es un script en fixtures, indicado por una ruta configurable. La Human Task `delivery_approval` usa las Human Tasks de F-08.

**Depende de:** F-10.

---

### F-11b · Modo Chat (backend)

**Toca:** módulo de chat en `crates/kernd`, `crates/protocol` (pedidos `chat.*` en un módulo propio) y una migración de `crates/store`.

**Pedido para Kern:**
> **Modo Chat (backend).** Un hilo de conversación libre con un agente sobre un repo (o sin repo), con sesión viva. Pedidos: `chat.create` (repo, provider, modelo, permisos: solo lectura, o escritura en el checkout o en un worktree nuevo), `chat.send`, `chat.steer`, `chat.interrupt`, `chat.respond`, `chat.list`, `chat.get` (historial paginado), `chat.archive`. Avisos por suscripción `chat:<id>`. Mensajes y eventos persistidos redactados. Si el provider no soporta steer, `chat.steer` encola el mensaje para el próximo turno.

**Criterios de aceptación:**
- AC-1 Chat con el provider falso: crear, enviar, stream, permiso, interrupción, historial paginado (tests).
- AC-2 Con un provider sin steer, el mensaje queda encolado y se envía al terminar el turno (test).

**Nota:** Reutiliza el contrato `AgentProvider`, el `FakeProvider` y el redactor de F-08 a F-10. Los tipos TS se regeneran con `pnpm gen:protocol`.

**Depende de:** F-10.

---

### F-11c · Modelo de workflow y plantillas

**Toca:** `crates/engine` (nuevo, solo el modelo y la validación), `templates/`, `docs/workflows.md` y los pedidos `workflow.*` en un módulo propio de `crates/protocol`.

**Pedido para Kern:**
> **Modelo de workflow.** Formato YAML (`.kern/workflows/<nombre>.yaml` en el repo, más plantillas incorporadas en `templates/`): nombre, descripción, repos (o "los que elija el Setter"), **agentes** (id, nombre visible, provider, modelo, permisos `read`/`write`, repos, **responsabilidad**, **reglas**, entregable: `brief`, `plan`, `code`, `tests`, `review`, `answer`), **pasos** en orden (`agent: <id>`, `approval: <brief|plan|delivery|custom>`, `kern: <checks|functional_tests|browser_tests|commit|pull_request|manual_verification>`) y reglas de fallo (`on_failure: { go_to: <paso>, max_cycles: N }`). Las garantías no son configurables: la validación rechaza workflows que las contradigan, con mensajes que indican línea y campo. Plantillas: **Completo**, **Solo back**, **Solo front**, **Hotfix** e **Investigar**. Pedidos: `workflow.templates`, `workflow.validate`, `workflow.save_template`. Documentar en `docs/workflows.md`.

**Criterios de aceptación:**
- AC-1 Parseo y validación de workflows, incluidos errores con línea y campo; las cinco plantillas validan; un workflow que intenta apagar una garantía es rechazado (tests).
- AC-2 Existe `docs/workflows.md` con el formato y un ejemplo comentado.

**Nota:** Esta feature solo define, parsea y valida workflows. El ejecutor llega en F-11d. Si hace falta un parser YAML, es la única dependencia nueva y va en `[workspace.dependencies]`.

**Depende de:** F-10.

---

### F-13a · Design system, shell y onboarding

**Toca:** `packages/ui` (nuevo) y el renderer de `apps/desktop`. No toca `crates/` ni el protocolo.

**Pedido para Kern:**
> **Design system y shell.** Crear `packages/ui`: tokens (colores, tipografía, espaciado, radios, sombras) con tema oscuro y claro, y componentes base sobre Radix (botón, input, textarea, select, menú, diálogo, tooltip, tabs, toggle, badge, toast, panel redimensionable). Identidad visual propia definida en `docs/design.md`. Shell: sidebar izquierda (workspaces y features), área central, panel derecho de superficies que se abre, se redimensiona y recuerda el ancho, barra superior con breadcrumb, paleta de comandos (`⌘K`) con registro de comandos, atajos configurables e i18n (español primero). Reemplaza el i18n mínimo de F-05.
>
> **Onboarding y workspaces.** Primera apertura: bienvenida y chequeo de providers (instalado, logueado, cómo loguearse), `git` y `gh`. Crear un workspace eligiendo una carpeta (diálogo nativo vía main; en modo web, selector simulado): previsualizar repos detectados, comandos y puertos, editarlos y guardar. Lista de workspaces en la sidebar, cambio de workspace y ajustes del workspace.

**Criterios de aceptación:**
- AC-1 Tests de componentes de `packages/ui`, y existe `docs/design.md`.
- AC-2 `⌘K` abre la paleta y ejecuta un comando; el panel derecho se redimensiona y recuerda el ancho; el tema cambia sin recargar (tests).
- AC-3 Crear un workspace desde una carpeta de fixtures y editar un comando detectado persiste en `kernd` (tests).
- AC-4 Un provider sin login muestra cómo resolverlo (test).

**Verificación manual:** la app se ve propia, consistente y prolija en los dos temas (`pnpm dev:web`).

**Nota:** Usa solo pedidos que ya existen (workspaces de F-07 y `providers.list` de F-10). Los tests son de componentes (Vitest + Testing Library con jsdom) contra un `kernd` falso.

**Depende de:** F-10.

---

## Ola 2

Cada feature arranca apenas se mergean sus dependencias, sin esperar al resto de la ola. F-12a y F-14b no dependen de la ola 1: se pueden cargar en Kern en cualquier momento.

### F-11d · Ejecutor y Setter

**Toca:** `crates/engine` (ejecutor), `prompts/setter.md`, los pedidos `feature.*` y `feature.brief*` en un módulo propio de `crates/protocol`.

**Pedido para Kern:**
> **Ejecutor.** Crear `crates/engine`: ejecuta el workflow de una feature paso a paso sobre el estado persistido, con pasos idempotentes y checkpoint (si `kernd` se reinicia, retoma donde quedó). Pasos de agente: `SessionRequest` con el prompt base del rol (`prompts/<rol>.md`) + responsabilidad + reglas + contexto (brief, plan, hallazgos), sesión abierta o retomada por repo y eventos por la suscripción `feature:<id>`. Preguntas y permisos de los agentes → Human Tasks. Pasos de aprobación: Human Task y espera. Ciclos de fallo según `on_failure`, con `blocked` al superar el máximo. Varias features en paralelo (una tarea tokio por feature) sin estado mutable compartido. Pedidos: `feature.create`, `feature.apply_workflow`, `feature.start`, `feature.pause`, `feature.resume`, `feature.cancel`, `feature.get`, `feature.list`.
>
> **Setter.** Agente incorporado de solo lectura que corre primero en todo workflow Builder. Recibe nombre, descripción y adjuntos, lee los repos y produce un **brief** estructurado: repos afectados con el motivo, qué toca en cada repo, explicación simple (un párrafo), casos de uso (incluidos casos borde), criterios `AC-n` derivados con método de verificación sugerido y como máximo dos preguntas esenciales. El usuario chatea con el Setter para ajustarlo (cada ajuste es una versión nueva) y lo aprueba. Prompt base en `prompts/setter.md`. Pedidos: `feature.brief`, `feature.brief_versions`, `feature.brief_message`, `feature.brief_approve`.

**Criterios de aceptación:**
- AC-1 Ejecutor de punta a punta con el provider falso: corre todos los pasos, espera aprobaciones y termina (test).
- AC-2 Reinicio a mitad de un paso: retoma sin repetir efectos ya hechos (test).
- AC-3 Ciclo de fallo: vuelve al paso indicado y bloquea al superar `max_cycles`; dos features en paralelo no se mezclan (tests).
- AC-4 Setter con el provider falso: brief completo, brief con preguntas, ajuste que crea versión, aprobación; el schema rechaza salidas incompletas; corre con solo lectura (tests).

**Nota:** Usa el modelo de workflow de F-11c y los worktrees de F-11a. Las pruebas corren con el `FakeProvider` y repos temporales.

**Depende de:** F-11a, F-11c.

---

### F-12a · Biblioteca de verificación: checks y servicios

**Toca:** `crates/verify` (nuevo). No toca el ejecutor ni el protocolo.

**Pedido para Kern:**
> **Alcance.** `crates/verify` como biblioteca, todavía sin conectarla al ejecutor: correr los checks y levantar servicios, esperar health, correr Playwright, mapear `@AC-n`, guardar screenshots y detener lo que levantó. La conexión con el ejecutor (fallos que vuelven al Developer, agente QA, Human Task de permiso, criterio sin evidencia) va en F-12b.
>
> **Checks.** Crear `crates/verify` con la acción `checks`: corre en cada worktree `lint`, `typecheck`, `test` y `build` del repo, solo con las variables que declaró el plan. Resultados `PASSED`, `FAILED`, `BLOCKED` (herramienta o dependencia faltante, con la línea que lo explica) o `NOT_RUN`, con cada log redactado como evidencia. Los fallos vuelven al Developer de ese repo con el log, según `on_failure`. Un criterio cuya verificación nombra comandos entre comillas invertidas cuenta como verificado cuando todos pasaron en la corrida de Kern.
>
> **Tests funcionales y de browser.** En `crates/verify`: levantar los servicios de la feature (`start` + `port` desde los worktrees, cada uno con su entorno), esperar HTTP sano en `health_path` y negarse a usar puertos ocupados por otros procesos. Correr el `e2e` del repo si existe, con `BASE_URL`, `API_URL` y usuarios de prueba inyectados. Para repos web sin e2e propio, un agente **QA** escribe tests de Playwright por criterio (`@AC-n`), guardados fuera del repo, y Kern los corre en Chromium. Mapear resultados por `@AC-n`, guardar screenshots y detener todo servicio que Kern levantó. Antes de la primera corrida, Human Task `permission` para levantar las apps mostrando el host de la base. QA solo puede tocar archivos de test: cualquier otro cambio se revierte. Un criterio obligatorio sin evidencia no deja avanzar la feature. Pedidos: `browser.install` (Playwright + Chromium en el directorio de datos) y gestión de usuarios de prueba (`<workspace>.test.env`, modo 0600).

**Criterios de aceptación:**
- AC-1 Checks con repos de prueba: pasa, falla, bloqueado por herramienta faltante, sin comando (tests).
- AC-2 Con una app web de fixture: levanta, health check, corre Playwright, mapea `@AC-n`, guarda screenshots y detiene servicios (test).

**Nota:** Puede arrancar apenas haya lugar en Kern: no depende de nada de la ola 1. Los servicios de prueba son hijos propios y se detienen solo por su PID o grupo. Si Chromium no está instalado, el test lo informa claramente en vez de descargarlo.

**Depende de:** F-10.

---

### F-13b · Composer y modo Chat (UI)

**Toca:** el renderer de `apps/desktop` (pantallas de chat y composer). No toca `crates/`.

**Pedido para Kern:**
> **Composer.** Composer central con toggle **Chat | Builder**. En Builder pide nombre y descripción. Markdown, pegado largo (más de 32 KB se convierte en adjunto), imágenes y archivos (arrastrar, pegar), `@` para mencionar archivos del repo (búsqueda vía `kernd`) y `/` para comandos. En Chat elige provider, modelo y permisos. Enter envía y Shift+Enter agrega línea. En esta feature el composer funciona en modo Chat; el envío en modo Builder se conecta en F-13c.
>
> **Modo Chat (UI).** Stream en vivo: Markdown con código resaltado, herramientas usadas (colapsables), archivos tocados, tarjetas de permiso con Aprobar / Negar, mensajes mientras el agente trabaja (steer, o encolados si el provider no lo soporta), botón Frenar, selector de modelo, tokens y costo. Lista de chats en la sidebar con archivar. Historial virtualizado.

**Criterios de aceptación:**
- AC-1 Chat con el provider falso: stream visible, permiso aprobado, steer y frenar (test de browser).
- AC-2 Un historial de 2.000 mensajes hace scroll sin tareas largas de más de 50 ms (test de performance).

**Nota:** Usa los pedidos `chat.*` de F-11b y los componentes de F-13a. Los tests de browser son Playwright sobre `pnpm dev:web`, lanzados desde la suite Vitest de `tests/` (ver las reglas de paralelo).

**Depende de:** F-11b, F-13a.

---

### F-14a · Terminal y sistema

**Toca:** módulo de PTY en `crates/kernd`, pedidos `terminal.*` en un módulo propio de `crates/protocol`, el main de Electron (notificaciones, ícono de barra de menú, cierre) y la pantalla de terminal y ajustes del renderer.

**Pedido para Kern:**
> **Terminal.** PTY en `kernd` (`portable-pty`) por worktree o repo, scrollback persistente mientras `kernd` vive, xterm.js con WebGL, pestañas, buscar, copiar y pegar. Vista en vivo de solo lectura de los comandos de verificación de Kern.
>
> **Sistema.** Notificaciones nativas cuando una feature te necesita o termina (el clic abre la feature). Ícono en la barra de menú con features en curso y pendientes. `caffeinate -i` ligado a `kernd` mientras trabajan los agentes, soltado cuando la feature espera al usuario. Ajustes: providers y modelos por rol, políticas, tema, idioma, atajos. Al cerrar con features corriendo, preguntar si seguir en segundo plano.

**Criterios de aceptación:**
- AC-1 PTY en `kernd`: abrir, escribir, leer, redimensionar, cerrar; `echo hola` se ve en la UI y reconectar conserva el scrollback (tests).
- AC-2 Tests del main process para notificaciones y cierre, y de `kernd` para `caffeinate` según el estado de las features.

**Verificación manual:** una Human Task genera la notificación y el clic abre la feature.

**Nota:** Las notificaciones y `caffeinate` se basan en los estados y Human Tasks de F-08. `caffeinate` es un hijo propio que se detiene solo por su PID.

**Depende de:** F-13a.

---

### F-14b · Actualizaciones y release

**Toca:** el main de Electron (updater), `.github/workflows/release.yml` y `docs/release.md`.

**Pedido para Kern:**
> **Actualizaciones y release en CI.** electron-updater desde GitHub Releases (estable y beta). `.github/workflows/release.yml`: en un tag `v*` compila `kernd` universal, empaqueta, firma y publica el `.dmg` y los archivos de actualización. Firma ad-hoc; si los secretos de Apple existen, los usa para firmar con Developer ID y notarizar, pero conseguirlos y probar esa ruta es parte de la [Fase 6](#fase-6-deploy). Con features corriendo, la actualización espera o pregunta. Las migraciones se aplican al arrancar la versión nueva. `docs/release.md` actualizado.

**Criterios de aceptación:**
- AC-1 Existe `release.yml` que publica en un tag `v*`, y el flujo de actualización pasa contra un servidor de actualizaciones falso (test).

**Verificación manual:** publicar una `v0.1.1` de prueba e instalar la actualización desde una `v0.1.0`.

**Nota:** Puede arrancar apenas haya lugar en Kern: no depende de nada de la ola 1. Firma ad-hoc, igual que F-06; los tests no necesitan secretos. La cuenta Apple Developer, los secretos del repo y la primera versión pública quedan para la [Fase 6](#fase-6-deploy).

**Depende de:** F-10.

---

## Ola 3

Al cerrar esta ola, `kernd` ejecuta el modo Builder completo por API (**H2**).

### F-12b · Arquitecto, Developers y verificación en el ejecutor

**Toca:** `crates/engine` (pasos nuevos), `prompts/architect.md`, `prompts/developer.md`, `prompts/qa.md` y los pedidos de sugerencia de workflow.

**Pedido para Kern:**
> **Sugerencia de workflow.** Con el brief aprobado, el Setter elige la plantilla más adecuada según repos y tipo de cambio, crea un agente Dev por repo afectado, propone IA y modelo por agente (solo providers instalados y logueados, según las preferencias del workspace) y explica en una línea por qué. Es un borrador editable por API antes de aplicarlo, y se valida antes de aplicarse. Pedidos: `feature.suggest_workflow`, `feature.update_workflow_draft`, `feature.apply_workflow`.
>
> **Arquitecto y Developers.** **Arquitecto** (solo lectura): plan técnico estructurado por repo (pasos, archivos probables, variables de entorno necesarias por nombre, setup externo, riesgos). **Developer** (escritura en su worktree): implementa el plan de su repo con sesión viva, pregunta ante decisiones o cambios de alcance y retoma desde su checkpoint. Si no puede implementar sin un comando que usa el entorno del proyecto (por ejemplo, generar código a partir de la base), lo pide a Kern: Human Task `permission` con el comando exacto, nombres de variables y host de la base; Kern lo corre con el `.env` solo si el usuario lo permite (esta vez o para el resto de la feature en ese repo con esas mismas variables; si pide otras, vuelve a preguntar) y devuelve la salida redactada. Los comandos que podrían filtrar valores (red, imprimir el entorno, `$VAR`) siempre piden permiso. Si el comando no necesita variables del proyecto y solo choca con el sandbox (abrir una PTY, escuchar en un puerto, usar el llavero: el agente lo marca, o Kern lo detecta por `EPERM`/`Operation not permitted` en su salida), Kern lo corre en el worktree **sin el `.env` y sin pedir permiso**, con el mismo límite de tiempo y redacción, y le devuelve la salida al Developer. Pedir el `.env` para algo que no lo usa expone secretos sin motivo. Prompts en `prompts/architect.md` y `prompts/developer.md`.
>
> **Probar con el entorno real le queda al usuario.** El Developer nunca pide el `.env` para comprobar su trabajo: ni un test contra la base real, ni levantar la app para probar un endpoint. Ese pedido frena la feature por algo que el usuario va a probar igual, y el `.env` puede apuntar a una base remota o compartida.
> - El Developer corre lo que no necesita el `.env` (tests con mocks, tipos, lint, build) y reporta el resto como `pendiente de prueba manual`: criterio, pasos, resultado esperado y por qué no lo pudo probar. Sigue sin esperar respuesta.
> - Kern no abre ninguna Human Task en ese momento. Suma esas pruebas a la checklist de `manual_verification` (F-12c), después de los PRs. Si algo no funciona, el usuario lo rechaza y vuelve al Developer.
> - Si el Developer igual pide un comando con entorno solo para probar, Kern no lo corre ni le pregunta al usuario: lo pasa a la checklist y le dice al Developer que siga.
>
> **Setup local: lo hace Kern, avisando.** El Arquitecto separa el setup del plan en dos tipos. **Local** es todo lo que Kern puede resolver en la máquina sin cuentas ni credenciales: Chromium de Playwright (`browser.install`), targets de Rust, dependencias del repo, herramientas que se instalan en el directorio de datos de Kern. Kern lo ejecuta solo antes del paso que lo necesita, lo muestra como evento en el timeline ("Instalando Chromium de Playwright…") con su log redactado, y si falla lo vuelve un `technical_block` con el error. Solo pide permiso (Human Task `permission`) cuando el comando escribe fuera del directorio de datos y del worktree, necesita `sudo` o descarga algo que el plan no nombra. **Externo** es lo que requiere al usuario: cuentas, credenciales, pagos, configuración de servicios de terceros. Eso sigue siendo `missing_setup`, con cómo verificarlo. Un setup local nunca deja la feature esperando al usuario.
>
> **Los fallos los resuelve el Developer, no el usuario.** `max_cycles` frena a un agente trabado, no a uno que avanza.
> - **Avance.** Kern compara los fallos de cada ciclo (repo, check y error, sin números ni orden) con los de los ciclos anteriores del mismo paso. Si son otros, el arreglo anterior funcionó y el tope pasa a ser `max_cycles` × 3. Si se repiten, vale `max_cycles`.
> - **Retomar.** `feature.resume` sobre una feature bloqueada por el tope da un juego nuevo de ciclos y le manda los fallos al Developer; nunca repite los checks para volver a bloquear. El número de ciclo no se reinicia (logs y checkpoints dependen de él). Retomar solo tras un reinicio de `kernd` no renueva el tope.
> - **Todos los checks.** El pedido de arreglo incluye la lista completa de checks del repo: el Developer corre los que su sandbox permita antes de reportar, no solo los que fallaron.
> - **Instalación sin terminal.** Si pnpm se niega a recrear `node_modules` (`ERR_PNPM_ABORTED_REMOVE_MODULES_DIR_NO_TTY`), Kern borra los `node_modules` del worktree y reinstala, sin gastar un ciclo. No usa `CI=true`, que congela el lockfile y falla si el Developer agregó una dependencia.
>
> **Verificación en el ejecutor.** Conectar `crates/verify` (F-12a) al ejecutor: los fallos de checks vuelven al Developer de ese repo con el log, según `on_failure`; un criterio cuya verificación nombra comandos entre comillas invertidas cuenta como verificado cuando todos pasaron en la corrida de Kern. Los tests de cada criterio los escribe el Developer junto con el código. Un criterio obligatorio sin evidencia vuelve al Developer para que agregue el test, según `on_failure`; nunca prende QA por su cuenta. La excepción es el criterio que solo se puede probar con el entorno real: queda `MANUAL`, no vuelve al Developer y no frena la entrega. Antes de la primera corrida de las apps, Human Task `permission` para levantar las apps mostrando el host de la base. Cualquier otro criterio obligatorio sin evidencia no deja avanzar la feature. Pedidos: `browser.install` (Playwright + Chromium en el directorio de datos) y gestión de usuarios de prueba (`<workspace>.test.env`, modo 0600).
>
> **QA es opcional.** Es un paso de agente del workflow, apagado por defecto: ninguna plantilla incorporada lo trae prendido y una feature llega a sus PRs sin él. El usuario lo prende por workflow o por feature, y tiene sentido en features con pantalla: QA escribe tests de Playwright por criterio (`@AC-n`) que usan la app como una persona, guardados fuera del repo. Solo puede tocar archivos de test y cualquier otro cambio se revierte. Con QA apagado no se abre ninguna sesión suya ni se piden usuarios de prueba para él; los checks, los tests del repo y el review corren igual.

**Criterios de aceptación:**
- AC-1 Sugerencia: brief de un repo backend → "Solo back"; brief de tres repos → "Completo" con tres Dev; solo providers disponibles; el borrador editado se valida (tests).
- AC-2 Con el provider falso: plan por repo, desarrollo en dos repos, pregunta del developer, comando con entorno aprobado y negado (tests).
- AC-3 La salida del comando con entorno llega redactada al agente y a la base, y un comando con `$VAR` siempre pide permiso (tests).
- AC-4 Un fallo vuelve al Developer del repo correcto con el log, y un criterio con comando entre comillas invertidas queda verificado cuando el comando pasó (tests).
- AC-5 Puerto ocupado → error claro sin matar el proceso ajeno; con QA prendido, un cambio suyo fuera de archivos de test se revierte; criterio obligatorio sin evidencia → la feature no avanza (tests).
- AC-6 Un plan que pide Chromium de Playwright lo instala Kern sin Human Task y deja el evento en el timeline; un setup que pide una cuenta crea `missing_setup`; un comando local que escribe fuera del directorio de datos pide `permission` (tests con el provider falso).
- AC-7 Un test que el sandbox bloquea (`openpty EPERM`) y no usa variables lo corre Kern sin `.env` ni Human Task y el Developer recibe la salida; uno que necesita variables del proyecto no se corre ni pide `permission` (ver AC-11) (tests con el provider falso).
- AC-8 Con `max_cycles: 1`, tres fallos distintos seguidos se arreglan sin bloquear; el mismo fallo repetido bloquea, y `feature.resume` lo devuelve al Developer con ciclos nuevos (tests con el provider falso).
- AC-9 Una instalación que falla por falta de terminal se reintenta limpia y no suma ciclo (test con un comando falso).
- AC-10 Con QA apagado (valor por defecto) la feature llega a la entrega sin abrir sesiones de QA, y un criterio sin evidencia vuelve al Developer; con QA prendido corre después del Developer y sus tests cuentan como evidencia (tests con el provider falso).
- AC-11 Un test que necesita el `.env` no abre ninguna Human Task durante el desarrollo: la feature llega a sus PRs, el criterio queda `MANUAL` y aparece en la checklist con sus pasos (tests con el provider falso).

**Nota:** Corre con el `FakeProvider` y repos temporales. Ningún test lee un `.env` real: los valores se arman en tiempo de ejecución.

**Depende de:** F-11d, F-12a.

---

### F-12c · Reviewer, verificación manual y reporte

**Toca:** `crates/engine` (pasos de review, escalado, verificación manual y reporte), `crates/store` (migraciones del registro de rendimiento y del seguimiento de hallazgos), el modelo de workflow (campo `escalate_to`), `prompts/reviewer.md`, `prompts/developer.md` (respuesta por hallazgo) y los pedidos de hallazgos, manual, cambios y reporte.

**Pedido para Kern:**
> **Reviewer.** Sesión nueva y de solo lectura por repo y por ciclo que revisa brief, plan, diff real, checks, tests y, si corrió, el reporte de QA. Hallazgos con severidad (`CRITICAL`, `HIGH`, `MEDIUM`, `LOW`), archivo y línea. Los bloqueantes (configurable; por defecto `CRITICAL` y `HIGH`) vuelven al Developer y se repiten checks, tests y review. Marca como `HIGH` los tests debilitados para que pasen. Que falte correr una prueba pendiente de verificación manual no es un hallazgo bloqueante. Prompt en `prompts/reviewer.md`.
>
> **Hallazgos que no se cierran.** Una feature no se frena solo porque un hallazgo sobrevivió a los ciclos: antes de bloquear, Kern intenta resolverlo con el mismo agente y después con otro.
> - **Seguimiento.** Cada hallazgo tiene un id estable (repo, archivo, categoría y título normalizado) para reconocerlo entre ciclos. El Developer responde cada hallazgo bloqueante con `corregido` (y el cambio) o `discutido` (y el motivo). El Reviewer del ciclo siguiente lo confirma o lo reabre. Un hallazgo discutido dos veces pasa a una Human Task para que decida el usuario.
> - **Cuándo escala.** Cuando un mismo hallazgo bloqueante sigue abierto después de dos ciclos, o al llegar a `max_cycles` con bloqueantes abiertos. Los no bloqueantes nunca escalan.
> - **1) Intento enfocado.** El mismo Developer, en sesión nueva, recibe solo los hallazgos abiertos, lo que probó cada intento anterior y por qué el Reviewer lo reabrió. Primero escribe un test que reproduzca el problema; después lo corrige.
> - **2) Rescate.** Si sigue abierto, otro agente con escritura en ese repo trabaja en el mismo worktree con el mismo contexto: el de `on_failure.escalate_to` o, si no hay, un Developer con provider o modelo distinto al original. Después se repiten checks, tests y review como en cualquier ciclo.
> - **3) Bloqueo con diagnóstico.** Recién si el rescate tampoco lo cierra, la feature pasa a `blocked` con una Human Task `technical_block` que lista cada hallazgo abierto, qué probó cada intento y qué recomienda el Reviewer.
> - Los intentos de escalado no cuentan como ciclo, pero quedan como eventos y aparecen en el reporte y en el registro de rendimiento. La validación del workflow rechaza un `escalate_to` que apunte a un agente de solo lectura o sin acceso al repo. Pedido: `feature.findings` (estado de cada hallazgo por ciclo).
>
> **Verificación manual, cambios y reporte.** Después de los PRs, si hay criterios solo verificables a mano o pruebas que el Developer dejó pendientes por necesitar el entorno real (F-12b), Human Task `manual_verification` con checklist. Mientras no se confirme, cada PR empieza con un aviso de "no mergear" que nombra esos criterios; al confirmar se quita. Rechazar un criterio (`AC-n: qué falló`) vuelve a desarrollo. El usuario puede pedir un **cambio** (`feature.request_change`): sigue el camino de un fallo pero no cuenta como ciclo. Al completar, **reporte**: Execution Time, tiempo por paso, intervenciones humanas, ciclos, costo y tokens por agente, PRs y criterios con evidencia. Pedidos: `feature.confirm_manual`, `feature.reject_criterion`, `feature.request_change`, `feature.report`, `feature.complete_as_is`, `feature.reopen`.
>
> **Registro de rendimiento.** Al cerrar cada paso de agente se guarda una fila: provider, modelo, rol, repo, tipo de cambio (según el plan), si pasó la verificación y el review al primer intento, ciclos, Execution Time, tokens y costo. En el MVP no se usa para decidir nada: se junta para que la Fase 5 arranque con datos. Nunca guarda prompts, código ni secretos, y no sale de la máquina.

**Criterios de aceptación:**
- AC-1 Reviewer con el provider falso: sin hallazgos avanza, `HIGH` vuelve al Developer, cada ciclo abre una sesión nueva (tests).
- AC-2 Checklist manual, rechazo que vuelve a desarrollo, cambio que no suma ciclo, confirmación que quita el aviso del PR (tests).
- AC-3 El reporte suma bien tiempos y costos de un caso conocido (test).
- AC-4 Una feature completa con el provider falso deja una fila de rendimiento por paso de agente, sin prompts, código ni secretos (tests).
- AC-5 Un hallazgo `HIGH` abierto dos ciclos dispara el intento enfocado y después el rescate con otro agente. Si el rescate lo cierra, la feature sigue hasta los PRs sin bloquearse; si no, queda `blocked` con el resumen de intentos. Los intentos no suman ciclo (tests con el provider falso).
- AC-6 Un hallazgo discutido dos veces crea una Human Task; un `MEDIUM` repetido no escala; un `escalate_to` de solo lectura falla la validación con línea y campo (tests).

**Nota:** Corre con el `FakeProvider`. Puede trabajar al mismo tiempo que F-12b porque solo necesita el ejecutor de F-11d; los pasos nuevos van en archivos propios dentro de `crates/engine`.

**Depende de:** F-11d.

---

### F-13c · Builder en la app: composer, Setter y editor de workflow

**Toca:** el renderer de `apps/desktop` (pantallas de Builder). No toca `crates/`.

**Pedido para Kern:**
> **Composer en modo Builder.** Conectar el modo Builder del composer de F-13b a `feature.create`: nombre, descripción y adjuntos crean la feature en `kernd`.
>
> **Builder: Setter.** Repos afectados como checklist con el motivo (destildar o agregar actualiza el brief), qué toca en cada repo, explicación simple, casos de uso con su `AC-n`, preguntas con campo de respuesta, chat para ajustar, historial de versiones con diff, y Ajustar / Listo. El stream del Setter se ve en vivo.
>
> **Builder: editor de workflow.** Pasos con ícono por tipo, arrastrar para reordenar, agregar y quitar, prender o apagar aprobaciones, reglas de fallo. Panel de agente: nombre, IA y modelo (solo providers disponibles), repos, permisos, **responsabilidad**, **reglas** y las **garantías de Kern** con candado, siempre visibles y no editables. Validación en vivo (un error deshabilita "Ejecutar"). "Guardar como plantilla" (escribe `.kern/workflows/<nombre>.yaml` vía `kernd`) y "Ejecutar".

**Criterios de aceptación:**
- AC-1 Composer: toggle, adjuntos, pegado largo, `@archivo`, `/comando`; enviar en Builder crea la feature en `kernd` (tests).
- AC-2 Setter: brief visible, responder pregunta, ajustar (versión nueva), ver diff, destildar un repo y aprobar (tests de browser).
- AC-3 Editor: reordenar, agregar y quitar pasos, editar un agente y ejecutar; un cambio inválido muestra el error y deshabilita "Ejecutar"; las garantías no se pueden editar (tests de browser).
- AC-4 "Guardar como plantilla" crea el archivo y aparece en las plantillas (test).

**Nota:** Usa los pedidos de F-11c y F-11d. Tests de browser con Playwright desde la suite de `tests/`.

**Depende de:** F-11d, F-13b.

---

### F-14c · Recuperación, diagnóstico y CLI

**Toca:** `crates/kernd` (reconciliación al arrancar y diagnóstico), `crates/cli` (nuevo) y la pantalla de diagnóstico.

**Pedido para Kern:**
> **Recuperación y diagnóstico.** Si `kernd` o la app se cierran a mitad de una feature, al volver se reconcilia el estado (procesos, worktrees, commits, PRs) y se ofrece reanudar; las sesiones que no se pueden retomar se reabren con el contexto del checkpoint. Pantalla de diagnóstico con versión, rutas, estado de providers y exportación de logs redactados.
>
> **CLI `kern`.** Crate `crates/cli`, cliente liviano de `kernd` por la misma API: `kern status`, `kern feature new "<texto>"`, `kern feature list`, `kern inbox`, `kern feature approve <id>`, `kern feature report <id>`. Si `kernd` no corre, lo lanza. Se incluye en la app y se ofrece instalar en `/usr/local/bin` desde ajustes.

**Criterios de aceptación:**
- AC-1 Matar `kernd` a mitad de un paso de agente y relanzarlo retoma sin duplicar efectos (test).
- AC-2 El paquete de diagnóstico no contiene secretos (test con valores de `.env` sembrados).
- AC-3 La CLI contra un `kernd` real: `kern feature new` crea una feature que aparece en `feature.list` (test de integración).

**Nota:** El test que mata `kernd` usa solo el PID que lanzó el propio test. El paquete de diagnóstico se prueba con valores de `.env` sembrados en tiempo de ejecución.

**Depende de:** F-11d.

---

### F-10b · Actividad en vivo de los agentes y Antigravity

**Toca:** `crates/agents` (eventos, adapters, supervisor), `crates/protocol` (avisos nuevos) y la vista del turno en el renderer de `apps/desktop`.

**Pedido para Kern:**
> **Qué hace el agente, mientras lo hace.** Cada turno se ve en vivo, como una conversación: "Trabajando · 18 s", el resumen de lo que el agente está pensando (en gris, colapsable), el texto de su respuesta mientras lo escribe, y las herramientas, comandos y archivos tocados a medida que pasan. Nunca hay un turno vivo sin señal en pantalla.
>
> **Eventos.** El contrato de F-09 suma `reasoning_delta` y `reasoning` (resumen del razonamiento cuando el provider lo da, nunca el razonamiento crudo si no lo expone), `command_output_delta` y `plan_updated`. `kernd` lleva por turno `started_at` y `last_event_at` y los publica en el aviso `turn.activity`, así la UI muestra el tiempo sin calcularlo.
>
> **Cada provider por su vía más rica** (sin SDKs de Node: todo desde Rust, sobre los mismos CLIs):
> - **Claude:** la sesión viva de F-10 suma `--include-partial-messages`, que trae los deltas de texto y de razonamiento.
> - **Codex:** `codex app-server` ya da deltas de mensaje, de resumen de razonamiento, de salida de comandos y actualizaciones de plan; se mapean todos.
> - **Cursor:** `--stream-partial-output` para los deltas de texto.
> - **Antigravity (nuevo):** adapter sobre `agy acp` con `StdioJsonRpc`: `initialize`, `session/new` y `session/load`, `session/prompt`, `session/cancel`; los `session/update` (`agent_message_chunk`, `agent_thought_chunk`, `tool_call`, `tool_call_update`, `plan`) se vuelven eventos normalizados y `session/request_permission` se vuelve `request`. Un 429 o `RESOURCE_EXHAUSTED` es `turn_failed` con clase límite de uso y la hora de reset cuando viene en el mensaje. Salida estructurada: el schema va en el prompt y se valida la respuesta final, como en Cursor.
>
> **Un turno trabado no se esconde.** Un solo turno vivo por sesión: `start_turn` con un turno vivo falla con `TurnAlreadyActive`, y el motor nunca lanza dos turnos para el mismo paso. Si un turno pasa `idle_warn` (2 min) sin eventos, aviso `turn.idle` y la UI muestra "Sin actividad hace 3 min"; si pasa `idle_timeout` (10 min, configurable por workspace), Kern lo interrumpe y lo cuenta como fallo transitorio, que el motor reintenta según su política. Un límite de uso pausa la feature en el momento, con la hora de reset.
>
> **Guardar sin inflar la base.** Los eventos se guardan a medida que llegan, en lotes cortos dentro de una transacción. Los deltas viajan en vivo a la UI pero no se guardan uno por uno: se guarda el mensaje o razonamiento completo al cerrarse. El redactor trabaja sobre el stream: un secreto partido entre dos deltas también se tapa (guarda la cola del delta anterior hasta poder decidir).

**Criterios de aceptación:**
- AC-1 Con fixtures de cada provider, un turno emite `reasoning_delta`, `message_delta`, herramientas y `turn_completed` en orden (tests).
- AC-2 Antigravity con fixtures: turno, cancelación, permiso aprobado y negado, salida estructurada válida e inválida, y límite de uso con hora de reset (tests).
- AC-3 Un segundo `start_turn` con un turno vivo falla con `TurnAlreadyActive` (test).
- AC-4 Un turno sin eventos emite `turn.idle` al pasar `idle_warn` y se interrumpe al pasar `idle_timeout`, sin dejar procesos vivos (test con reloj falso y supervisor espía).
- AC-5 Un secreto partido entre dos deltas no aparece en ningún evento, aviso ni fila de la base (test).
- AC-6 Un turno de 5.000 deltas guarda los mensajes completos, no 5.000 filas (test).
- AC-7 La vista del turno muestra el tiempo trabajando, el razonamiento colapsable y el texto en vivo con el provider falso (test de browser).

**Verificación manual:** `cargo run -p kernd -- debug-agent antigravity "decí hola"` muestra el stream de un turno real, y en la app un chat con Claude muestra el razonamiento y la respuesta mientras se escriben.

**Depende de:** F-10, F-11b, F-13b.

---

## Ola 4

Al cerrar esta ola, todo se usa desde la app (**H3**) y el MVP está completo (**H4**).

### F-13d · Tablero, inbox, documentos, evidencia, entrega y performance

**Toca:** el renderer de `apps/desktop` (tablero, detalle, inbox, documentos, evidencia y entrega) y `scripts/` para `pnpm perf`.

**Pedido para Kern:**
> **Tablero, detalle e inbox.** Tablero de features: tarjeta con paso actual, estado, repos, Execution Time en vivo y si te espera algo; filtros por estado. Detalle: timeline de pasos (hecho, en curso, pendiente, ciclos, tiempo y agente por paso), chat en vivo con cualquier agente de la feature (steer mientras trabaja, o preguntas read-only después), pausar, reanudar y cancelar. Inbox: todo lo que espera al usuario, con acción directa y contador en la sidebar.
>
> **Documentos.** Brief y plan en Markdown renderizado con Tiptap, versiones con diff, comentarios por párrafo que se mandan al agente autor como pedido de cambio, y Aprobar / Pedir cambios. Versión resumida en una pantalla (objetivo, qué cambia dónde, supuestos, decisiones abiertas).
>
> **Evidencia y entrega.** Superficie **Evidencia**: matriz de criterios por repo o tipo de test con `PASSED`, `FAILED`, `BLOCKED`, `NOT_RUN` o `MANUAL`, y al tocar la celda el log, screenshot o test que la respalda. **Revisión de entrega**: commit y PR por repo editables y Aprobar todo. **Diálogo de permisos** para comandos con entorno (comando, nombres de variables, host de la base, "Permitir esta vez", "Permitir para este repo", "Negar") con historial. **Verificación manual guiada** con Confirmar o Rechazar criterio. **Reporte** de la feature.
>
> **Performance.** `pnpm perf` mide arranque en frío hasta "conectado", RAM de la app y de `kernd` en reposo, tiempo de abrir una feature y tareas largas del renderer durante un stream, y falla si supera el presupuesto: arranque < 1 s, RAM total en reposo < 250 MB, abrir feature < 100 ms, ninguna tarea > 50 ms. Corre en CI. `docs/performance.md`.

**Criterios de aceptación:**
- AC-1 Con el engine y el provider falso, la feature avanza en el timeline en vivo; responder desde el inbox la desbloquea (tests de browser).
- AC-2 Escribirle a un agente en curso llega como steer; pausar congela el reloj y reanudar lo continúa (tests de browser).
- AC-3 Comentar un párrafo y pedir cambios genera una versión nueva, y el diff resalta lo agregado y lo quitado (tests de browser).
- AC-4 La matriz abre la evidencia de una celda, y editar un PR y aprobar la entrega llega a `kernd` con el texto editado (tests de browser).
- AC-5 El diálogo de permisos nunca muestra valores de variables, y el reporte muestra los mismos números que `feature.report` (tests de browser).
- AC-6 El presupuesto se cumple con `pnpm perf`, CI lo corre en macOS y existe `docs/performance.md`.

**Verificación manual:** se puede crear una feature desde el composer y seguirla hasta la entrega.

**Nota:** Es la feature más grande del plan. Si se bloquea, partirla con `/reject` en "tablero, inbox y documentos" (AC-1 a AC-3) y cargar el resto como feature nueva.

**Depende de:** F-12b, F-12c, F-13c.

---

### F-14d · Diff, archivos y navegador integrado

**Toca:** pedidos `git.diff`, `files.*` en un módulo propio de `crates/protocol`, el main de Electron (`WebContentsView`) y las pantallas de diff, archivos y navegador.

**Pedido para Kern:**
> **Diff y archivos.** Diff con CodeMirror merge por repo y por fuente (feature contra la base, último paso, sin commitear), lista de archivos, búsqueda y comentarios en líneas que se convierten en pedido de cambio al Developer del repo. Archivos: árbol del worktree, visor con resaltado, Markdown, imágenes y PDF, solo lectura. Datos de `kernd` (`git.diff`, `files.tree`, `files.read`) con watcher.
>
> **Navegador integrado.** `WebContentsView` controlado por el main: URL, atrás/adelante/recargar, tamaños (escritorio, tablet, teléfono), servicios levantados por Kern con un clic y **selector de elementos** que captura selector, HTML, estilos y recorte, y los adjunta a un pedido de cambio o rechazo de criterio. En modo web muestra un aviso de que solo funciona en escritorio.

**Criterios de aceptación:**
- AC-1 Diff de una feature de fixture con dos repos y cambio de repo; comentar una línea crea un pedido de cambio al Developer correcto (tests de browser).
- AC-2 Un diff de 5.000 líneas abre en menos de 300 ms (test de performance).
- AC-3 Tests del main process para crear, navegar y destruir la vista del browser, y el selector devuelve selector, HTML y recorte de una página de fixture.

**Verificación manual:** usar el selector sobre un botón de la app levantada y adjuntarlo a un pedido de cambio.

**Nota:** Los comentarios en líneas usan `feature.request_change` de F-12c. Puede trabajar al mismo tiempo que F-13d.

**Depende de:** F-11a, F-12c, F-13a.

---

### F-12d · Tasks y cola de trabajo

**Toca:** `crates/engine` (schema del plan, módulos nuevos de tasks y de cola, ejecución del Developer), `crates/store` (migración de tasks), `crates/protocol` (tasks en el detalle de la feature), `prompts/architect.md`, `prompts/developer.md` y el seguimiento de la feature en el renderer.

**Por qué:** hoy el Developer recibe el plan entero de un repo en una sola sesión, cada agente vuelve a explorar el código y nada limita cuántas compilaciones corren a la vez. Eso gasta tokens y RAM de más.

**Pedido para Kern:**
> **Plan en tasks.** El plan del Arquitecto trae, por repo, una lista de **tasks**: `id`, `title`, `size` (`small`, `normal`, `delicate`), `files`, `context` (lo que el Arquitecto ya averiguó: funciones, contratos y patrones a seguir), `dependsOn` (tasks del mismo repo), `criteria` (`AC-n`) y `tests` (qué probar mientras se trabaja). Una feature chica puede tener una sola. La validación rechaza ids repetidos, dependencias que no existen o cíclicas, tasks sin criterio y criterios del brief sin task. Un plan sin tasks sigue funcionando como hasta ahora.
>
> **Ejecución.** El Developer recibe **una task por vez**, en orden de dependencias y en el mismo worktree: hay un worktree por repo y por feature, nunca uno por task. Cada task abre una sesión nueva con el brief, su contexto y un resumen de las tasks ya hechas. Así el contexto no crece y se puede cambiar de modelo entre tasks sin releer todo. El estado de cada task se guarda: al pausar y reanudar no se repiten las terminadas, y la que quedó a medias sigue donde estaba.
>
> **Tests.** Durante una task, el Developer corre solo los tests de lo que tocó y los tipos. La suite completa la corre Kern en el paso `checks`, una vez al final, y se repite solo si hubo arreglos.
>
> **Cola de trabajo.** Una sola cola para todas las features de `kernd`, con dos tipos de lugar: **agente** (un turno de cualquier rol) y **pesado** (checks, servicios, navegador, instalación de dependencias y comandos delegados). Los lugares salen de la RAM del equipo: con 16 GB, 2 agentes y 1 pesado. Un agente que espera una respuesta del usuario no ocupa lugar. Primero sale la feature a la que le falta menos; la espera suma prioridad, para que ninguna quede siempre última. Pausar o cancelar saca el pedido de la cola. La feature muestra que está en cola y qué espera.
>
> **Comandos dentro del turno.** Los agentes también compilan y corren tests por su cuenta, fuera de la cola. Sus sesiones limitan los procesos en paralelo de las herramientas conocidas (Cargo, Make, Go, Vitest) según los núcleos del equipo y los lugares de agente.
>
> **Progreso.** El detalle de la feature muestra las tasks con su estado, y el porcentaje cuenta las terminadas dentro del paso de desarrollo. Una task terminada es trabajo hecho, no verificado: la verificación sigue siendo de Kern.

**Criterios de aceptación:**
- AC-1 Un plan con tasks válido parsea. Ids repetidos, dependencias inexistentes o cíclicas, tasks sin criterio y criterios sin task se rechazan con un mensaje claro; un plan sin tasks sigue corriendo en un solo turno (tests).
- AC-2 Con el provider falso, tres tasks con dependencias corren en orden, en el mismo worktree, con una sesión por task y el resumen de las anteriores en el prompt; los checks corren una sola vez al final (tests).
- AC-3 Pausar en la segunda task y reanudar no repite la primera. Reiniciar `kernd` entre dos tasks tampoco (tests).
- AC-4 Dos features a la vez nunca corren más trabajos pesados ni más agentes que los lugares disponibles. Esperar al usuario libera el lugar, y cancelar en la cola no deja un lugar ocupado (tests).
- AC-5 La cola elige la feature a la que le falta menos, y una que esperó lo suficiente pasa adelante (tests de la función pura).
- AC-6 Las sesiones de los agentes reciben los límites de procesos en paralelo (test).
- AC-7 La app muestra las tasks con su estado, el porcentaje avanza al terminar cada una y se ve cuándo la feature está en cola (tests de browser).

**Nota:** Adelanta el "Plan en tareas" que estaba en F-15a. Dentro de una feature las tasks no corren en paralelo: comparten worktree y se pisarían.

**Depende de:** F-12b, F-12c.

---

### F-12e · Modelo según la task

**Toca:** `crates/engine` (elección de modelo por task), el modelo de workflow y su editor, `crates/store` y `crates/protocol` (modelo de cada task y límites de la cola) y los ajustes de la app.

**Pedido para Kern:**
> **Modelo por tamaño.** Un agente de escritura puede definir `models` con provider y modelo para `small`, `normal` y `delicate`. Si falta uno, usa el del agente. La aprobación del plan muestra con qué se hará cada task, y el usuario puede cambiar las que no empezaron, también con la feature en marcha.
>
> **Subir de modelo.** Si una task falla dos veces, la siguiente vuelta usa el tamaño de arriba en lugar de repetir con el mismo modelo. El cambio queda como evento, con su motivo.
>
> **Límite de uso.** Si un provider llega a su límite, sus tasks esperan hasta el reset y las de otros providers siguen. La feature muestra qué espera, y el usuario puede cambiar el modelo para no esperar.
>
> **Límites de la cola.** En ajustes se puede cambiar cuántos agentes y cuántos trabajos pesados corren a la vez, con el valor recomendado para el equipo a la vista.

**Criterios de aceptación:**
- AC-1 Cada task usa el modelo de su tamaño o, si no hay, el del agente; un provider desconocido falla la validación con línea y campo (tests).
- AC-2 Cambiar el modelo de una task pendiente se aplica al empezarla; no se puede cambiar una que ya terminó (tests).
- AC-3 Dos fallos de una task suben de tamaño una sola vez por vuelta y dejan el evento (tests con el provider falso).
- AC-4 Un límite de uso deja en espera solo a las tasks de ese provider (tests).
- AC-5 Cambiar los límites de la cola se aplica sin reiniciar `kernd` y se conserva después (tests).

**Nota:** Es la versión simple de F-15b: la elección la define el workflow. Reglas, presupuesto e historial siguen en la Fase 5.

**Depende de:** F-12d.

---

### F-12f · Review que corrige, plantilla Rápido y limpieza

**Toca:** `crates/engine` (review y limpieza), `crates/git` (estado de los worktrees), `prompts/reviewer.md`, `templates/`, `docs/` y la lista de worktrees en la app.

**Pedido para Kern:**
> **Review que corrige.** Con `fixes: small` en el paso de review, después de la revisión de solo lectura el Reviewer puede corregir en el mismo turno los hallazgos chicos y acotados. Kern valida con `git diff` que solo haya tocado los archivos de esos hallazgos y vuelve a correr los checks. Los demás hallazgos bloqueantes vuelven al Developer como **tasks nuevas**, no como el plan entero. Apagado por defecto: el Reviewer sigue siendo de solo lectura en las plantillas actuales.
>
> **Plantilla Rápido.** Un modelo fuerte planea y revisa, uno más barato codea por tasks, la review corrige lo chico y los checks corren al final. Mantiene las aprobaciones de brief, plan y entrega.
>
> **Medición.** El reporte compara tokens, costo, tiempo y ciclos por rol y por task. `docs/token-usage.md` muestra la misma feature chica con Completo y con Rápido, con los números medidos.
>
> **Limpieza.** Al completar una feature, Kern borra lo compilado de sus worktrees (carpetas ignoradas por git y conocidas, como `target`). El worktree se borra cuando el PR está mergeado y no quedan cambios sin commitear ni commits sin subir. La app muestra cuánto ocupa cada uno.

**Criterios de aceptación:**
- AC-1 Un hallazgo chico se corrige en la review, se repiten los checks y no hay otro turno del Developer. Tocar un archivo fuera de los hallazgos descarta la corrección (tests con el provider falso).
- AC-2 Un hallazgo bloqueante grande crea una task nueva que recibe solo ese hallazgo (tests).
- AC-3 La plantilla Rápido valida y llega hasta los PRs con el provider falso (tests).
- AC-4 El reporte separa tokens y costo por task, y existe `docs/token-usage.md` con una medición real.
- AC-5 La limpieza nunca borra un worktree con cambios sin commitear, commits sin subir o PR sin mergear, ni una carpeta que git sigue (tests).

**Depende de:** F-12e.

---

## Fase 4b: fábrica de tasks

Objetivo: que el usuario vea una sola cosa, la **task**, y que un pedido grande salga entero: se divide en un backlog, las tasks corren a la vez y Kern las integra verificando. Después, que cada task tarde menos: review mientras se desarrolla y varios developers. El modelo está en [La estructura](#la-estructura).

| Orden | Feature | Depende de |
|---|---|---|
| Hecha | F-18a · Proyectos y threads | F-12e |
| Hecha | F-18b · Threads y tablero en la app | F-18a |
| Hecha | F-18d · Una sola instancia para probar | F-12e |
| 1 | F-18g · Repos en el proyecto y sesiones con varias tasks | F-18a |
| 2 | F-18h · Sesiones y su tablero en la app | F-18b, F-18g |
| 2 | F-16a · Backlog y olas | F-18g |
| 3 | F-16b · Orquestador y aprobación de la división | F-16a, F-18h |
| 3 | F-16d · Integración de la sesión | F-16a, F-12b |
| 4 | F-16c · Planificador de ejecución de la sesión | F-16b, F-16d |
| 5 | F-18i · Pedido clasificado y plan en el chat | F-18c, F-16b, F-18h |
| 5 | F-18j · El chat clasifica y hace la task sola | F-18i |
| 5 | F-18k · Contexto, memoria y notas del proyecto | F-18g |
| 5 | F-18l · El plan crece con el pedido | F-18i, F-18j, F-18c |
| 5 | F-18n · El workflow es del proyecto y los pasos tienen reglas | F-18l, F-18c |
| 5 | F-18m · El plan se lee y se conversa en el chat | F-18l |
| 5 | F-16e · La fábrica en la app | F-16b, F-16c, F-16d |
| 6 | F-18e · Review mientras se desarrolla | F-12f |
| 6 | F-18c · Workflow por proyecto y tamaños de task | F-18a, F-16b |
| 7 | F-18f · Varios developers con un líder | F-18c, F-18e |

**Con F-16e, Kern ya es una fábrica:** pedís "funcionalidad de mail", confirmás el backlog y recibís el conjunto integrado y probado. Por eso va antes que F-18e, F-18c y F-18f, que la hacen más rápida y barata, y que el gobierno de modelos de la [Fase 5](#fase-5-gobierno-de-modelos). F-18f puede ir a la par de la Fase 5: varias tasks en paralelo ya dan buena parte de esa velocidad.

F-18a y F-18b se entregaron con un modelo anterior: repos en el workspace, una task por thread y un tablero por proyecto. F-18g y F-18h lo corrigen. Hasta F-16b, el tablero muestra las tasks que crea el usuario.

---

### F-18a · Proyectos y threads

**Toca:** `crates/store` (migración y repositorios), `crates/protocol` (pedidos `project.*` y `thread.*`), `crates/engine` (crear una task desde un thread).

**Pedido para Kern:**
> **Proyectos.** Un proyecto tiene nombre, objetivo opcional y workspace. Cada workspace tiene un proyecto "General" que no se puede borrar. La migración pone ahí todos los chats y features que ya existen, sin perder mensajes, eventos ni worktrees.
>
> **Threads.** Un thread pertenece a un proyecto, tiene sus mensajes y como máximo una task. Un chat existente pasa a ser un thread sin task, y una feature existente, un thread con su task. Crear una task desde un thread le pasa la conversación como contexto. Pedir otra task crea otro thread en el mismo proyecto. Un thread se puede mover de proyecto si su task no empezó.
>
> **Estado del tablero.** Función pura que convierte el estado de una task en su columna (`todo`, `in_progress`, `review`, `done`) y en el motivo de espera, si lo hay. Pedidos: `project.create`, `project.list`, `project.update`, `project.delete` (sus threads pasan a "General"; no se puede con tasks en curso), `project.board`, `thread.create`, `thread.list`, `thread.move`, `thread.create_task`.

**Criterios de aceptación:**
- AC-1 La migración sobre una base con chats y features deja todo en "General", con sus mensajes y su estado (tests).
- AC-2 Un thread no acepta una segunda task, y la task creada desde un thread recibe su conversación (tests).
- AC-3 Cada estado de una task tiene su columna; una que vuelve de review pasa a `in_progress` y una que espera dice qué espera (tests de la función pura).
- AC-4 "General" no se borra, y un thread con la task empezada no se mueve (tests).

**Depende de:** F-12e.

---

### F-18b · Threads y tablero en la app

**Toca:** el renderer de `apps/desktop` (barra lateral, inicio, thread, tablero y textos). No toca `crates/`.

**Pedido para Kern:**
> **Barra lateral.** Workspace, proyectos y los threads de cada uno. Se ve cuáles esperan al usuario.
>
> **Inicio.** "¿Qué querés hacer?" como acción principal; debajo, lo que espera al usuario y lo que está en curso.
>
> **Thread.** Una sola conversación en lugar de Chat y Builder. El brief, el plan, las aprobaciones, el avance y los PRs aparecen ahí, con una decisión por vez y los detalles cerrados. La actividad de los agentes se resume en una línea que se puede abrir. Se muestran nombres, no ids.
>
> **Tablero.** Las cuatro columnas del proyecto, con vista de lista. Cada tarjeta muestra repos, subtasks hechas, quién trabaja y qué espera; abrirla lleva a su thread. Arriba, las decisiones pendientes.
>
> **Textos.** "Task" y "subtask" en toda la app; "feature" no aparece en ningún texto visible.

**Criterios de aceptación:**
- AC-1 Crear un proyecto, escribir en un thread, crear la task y verla en el tablero (tests de browser).
- AC-2 La tarjeta cambia de columna con los avisos de `kernd`, sin recargar, y no se puede arrastrar (tests de browser).
- AC-3 Una decisión se responde desde el tablero y desde el thread, y desaparece de los dos (tests de browser).
- AC-4 Ningún texto visible de los archivos de i18n dice "feature" (test).

**Depende de:** F-18a.

---

### F-18c · Workflow por proyecto y tamaños de task

**Toca:** el modelo de workflow y `crates/engine` (elegir workflow y tamaño), `crates/store`, `crates/protocol`, `prompts/setter.md`, `templates/`, `AGENTS.md`, `docs/workflows.md` y el editor en el renderer.

**Pedido para Kern:**
> **Workflow del proyecto.** Un proyecto guarda un workflow, elegido de una plantilla y editable. Sus tasks lo usan salvo que tengan el suyo. Cambiarlo afecta solo a las que no empezaron. La vista simple muestra los pasos (planner, developers, testing, QA y code review) con su modelo e interruptor; el editor completo queda detrás de "Personalizar".
>
> **Tamaños.** El Setter propone `small`, `normal` o `large` con su motivo y el usuario lo puede cambiar. `small` usa un workflow corto: desarrollo, checks, review y aprobación de entrega. `normal` usa el del proyecto, con brief y plan en una sola aprobación. `large` ofrece dividirla en un backlog de F-16b, en la misma sesión y con su conversación. Las tasks de un backlog conservan las aprobaciones de F-16c, sea cual sea su tamaño. Una task chica que cumple una de las condiciones de [Tamaños de task](#tamaños-de-task) pasa a normal antes de escribir código y deja el evento con el motivo.

**Criterios de aceptación:**
- AC-1 Una task usa el workflow de su proyecto o el propio, y cambiar el del proyecto no afecta a las empezadas (tests).
- AC-2 Una task chica llega al PR con una sola aprobación y sin levantar la app; nada se sube sin aprobar la entrega (tests con el provider falso).
- AC-3 Cada condición que saca a una task de chica la pasa a normal y deja el motivo (tests).
- AC-4 Brief y plan se aprueban juntos en una task normal, y pedir un cambio en uno no pierde el otro (tests).
- AC-5 Configurar los pasos desde la vista simple guarda un workflow válido, y ninguna garantía se puede apagar (tests de browser).

**Depende de:** F-18a, F-16b.

---

### F-18d · Una sola instancia para probar

**Toca:** `crates/verify` (sesión de servicios compartida), `crates/engine` (pasos de prueba y QA).

**Por qué:** hoy las pruebas funcionales, las de navegador y el QA levantan la app cada uno por su lado, y lo repiten por repo.

**Pedido para Kern:**
> **Sesión de prueba.** Cada task tiene como máximo una instancia de sus servicios, con todos sus repos. La levanta el primer paso que la necesita y la comparten las pruebas funcionales, las de navegador y el QA. Ocupa un lugar pesado de la cola mientras vive. Se cierra al terminar las pruebas, al pausar, al cancelar y después de un tiempo sin uso.
>
> **Código al día.** La sesión guarda de qué versión del código se levantó. Si el código cambió, se reinicia antes de probar: nunca se prueba una versión vieja.
>
> **Repetir lo justo.** Después de un arreglo corre primero lo que falló. Cuando pasa, corre todo una vez más antes de la entrega.
>
> **Entre tasks.** Dos tasks que usan el mismo puerto esperan su turno aunque haya más de un lugar pesado. Un puerto ocupado por un proceso ajeno a Kern se informa con su número; Kern no mata ese proceso.

**Criterios de aceptación:**
- AC-1 Una task con dos repos, pruebas funcionales, de navegador y QA levanta cada servicio una sola vez si el código no cambia (tests).
- AC-2 Un cambio de código reinicia la sesión antes de la prueba siguiente (tests).
- AC-3 Tras un fallo corre primero lo que falló, y la entrega exige una corrida completa en verde sobre el código final (tests).
- AC-4 Dos tasks con el mismo puerto no se pisan, con dos lugares pesados (tests).
- AC-5 Pausar, cancelar o reiniciar `kernd` no deja servicios vivos ni lugares ocupados (tests).

**Depende de:** F-12e.

---

### F-18e · Review mientras se desarrolla

**Toca:** `crates/git` (foto de una subtask), `crates/engine` (review por subtask), `crates/store`, `crates/protocol`, `prompts/reviewer.md`.

**Pedido para Kern:**
> **Foto fija.** Al terminar una subtask, Kern guarda su cambio como un commit interno que no aparece en la rama de entrega. El Reviewer lee esa foto, no el worktree donde el Developer sigue trabajando.
>
> **A la vez.** La review de una subtask corre en otro lugar de agente mientras sigue el desarrollo. Con un solo lugar, se turnan. Las subtasks muestran su estado: por hacer, en curso, en review o lista.
>
> **Hallazgos.** Uno bloqueante crea una subtask de arreglo, que va antes de las que dependen de la revisada. Si otra subtask ya cambió ese código, el arreglo se hace sobre la versión actual. Los chicos siguen la regla de F-12f.
>
> **Review final.** Con todo listo, una review del conjunto busca lo que solo se ve junto: contratos, repeticiones y criterios sin cubrir.

**Criterios de aceptación:**
- AC-1 Con dos lugares de agente, la review de la subtask 1 corre mientras se desarrolla la 2; con uno, se turnan sin trabarse (tests con el provider falso).
- AC-2 La review ve solo el cambio de su subtask aunque el worktree haya cambiado (tests con repos temporales).
- AC-3 Un hallazgo bloqueante crea una subtask antes de las que dependen de ella, y la task no llega a la entrega con uno abierto (tests).
- AC-4 Los commits internos no aparecen en el PR (test).
- AC-5 Reiniciar `kernd` con una review en curso no la pierde ni la repite si ya terminó (tests).

**Depende de:** F-12f.

---

### F-18f · Varios developers con un líder

**Toca:** `crates/core` (reparto de subtasks), `crates/git` (worktrees temporales y unión), `crates/engine` (developers en paralelo), el modelo de workflow, `prompts/lead-developer.md` y el seguimiento en el renderer.

**Por qué:** F-12d hace las subtasks de a una porque comparten worktree. Esta feature cambia esa regla: en paralelo, cada developer tiene el suyo.

**Pedido para Kern:**
> **Reparto.** Función pura: con dependencias y archivos, decide qué subtasks pueden ir a la vez. Dos que tocan los mismos archivos, migraciones o lockfiles van una después de la otra. El paso de desarrollo define `developers`, el máximo en paralelo (por defecto 2). El número real es el menor entre ese máximo, los lugares de agente libres y las subtasks que pueden ir juntas.
>
> **Líder.** Antes de repartir, un turno del líder fija lo que las subtasks comparten: tipos, contratos y nombres. Después interviene solo si hay un choque al juntar o una duda de un developer que pueda resolver sin el usuario. No ocupa lugar mientras espera. Qué corre y en qué orden lo decide Kern, no el líder. Con una subtask, o si todas van en fila, no hay líder y funciona como F-12d.
>
> **Worktrees.** Cada developer en paralelo trabaja en un worktree temporal que sale del estado actual de la task. Al terminar, Kern comprueba con `git diff` qué tocó, junta el cambio en el worktree de la task, de a uno, y corre tipos y los tests de esa subtask. Un choque va al líder; si no lo resuelve en dos intentos, la subtask se rehace sobre el estado actual. Los worktrees temporales se borran después de juntar y nunca con trabajo sin guardar.
>
> **En la app.** La task muestra cada developer, su subtask y su estado. Se puede abrir y escribirle a cualquiera.

**Criterios de aceptación:**
- AC-1 Reparto: subtasks independientes van juntas; con dependencias, archivos, migraciones o lockfiles en común van en fila; se respetan el máximo y los lugares libres (tests de la función pura).
- AC-2 Tres subtasks independientes con dos developers terminan en un solo worktree, con todos los cambios y un PR por repo (tests con repos temporales y el provider falso).
- AC-3 Un choque llega al líder; sin solución, la subtask se rehace y no se pierde el trabajo de las otras (tests).
- AC-4 Una subtask que toca archivos que no declaró se detecta antes de juntar y se vuelve a comprobar contra las que están en curso (tests).
- AC-5 Pausar, cancelar o reiniciar `kernd` con dos developers trabajando conserva lo terminado y no deja worktrees sueltos (tests).
- AC-6 La app muestra los developers activos y permite escribirle a uno sin frenar al otro (tests de browser).

**Nota:** Más developers no siempre es más rápido: cada worktree necesita sus dependencias y cada agente consume cuota y RAM. Con 16 GB hay 2 lugares de agente para developers y Reviewer juntos. El reporte compara el tiempo real con la suma de las subtasks.

**Depende de:** F-18c, F-18e.

---

### F-18g · Repos en el proyecto y sesiones con varias tasks

**Toca:** `crates/store` (migración y repositorios), `crates/protocol`, `crates/engine` (qué repos ve una task y tablero de la sesión), `crates/kernd`, `docs/protocol.md` y la adaptación mínima del renderer.

**Por qué:** F-18a dejó los repos en el workspace y una sola task por thread. Así un workspace no puede agrupar proyectos distintos, y un pedido grande no entra en un chat.

**Pedido para Kern:**
> **Repos del proyecto.** Un proyecto tiene sus repos, elegidos al crearlo y editables. Un repo puede estar en más de uno. Los chats y las tasks de un proyecto solo ven esos repos. Una task empezada conserva los suyos aunque el proyecto cambie. La migración le da a cada proyecto existente todos los repos de su workspace, que son los que ya podía usar.
>
> **Varias tasks.** Una sesión acepta las tasks que haga falta, en orden. Cada una guarda la conversación tal como estaba cuando se creó. La migración conserva la task y la conversación de cada thread.
>
> **Tablero de la sesión.** Pedido `thread.board`: las tarjetas de las tasks de una sesión, en orden. `project.board` sigue hasta F-18h.

**Criterios de aceptación:**
- AC-1 La migración sobre una base con proyectos, threads y tasks conserva todo y da a cada proyecto los repos de su workspace (tests).
- AC-2 El Setter, el workflow y los worktrees de una task solo usan los repos de su proyecto; una empezada conserva los suyos si el proyecto cambia (tests).
- AC-3 Una sesión acepta varias tasks, cada una con su conversación, y `thread.board` las devuelve en orden (tests).
- AC-4 No se puede abrir un chat con un repo de otro proyecto, ni mover una sesión a un proyecto que no tiene el repo de su chat (tests).
- AC-5 Borrar un proyecto no borra sus repos ni sus sesiones (tests).

**Depende de:** F-18a.

---

### F-18h · Sesiones y su tablero en la app

**Toca:** el renderer de `apps/desktop` (barra lateral, crear proyecto, sesión, tablero y textos) y sacar `project.board`.

**Pedido para Kern:**
> **Barra lateral.** Selector de workspace arriba; debajo, sus proyectos y las sesiones de cada uno. Se ve cuáles esperan al usuario.
>
> **Workspace.** Crearlo es ponerle nombre. Las carpetas se agregan en sus proyectos.
>
> **Proyecto.** Crearlo es ponerle nombre y agregar sus carpetas; también se puede elegir un repo que ya está en el workspace. Se edita, se borra y se abre una sesión desde su menú en la barra lateral. "General" solo se muestra si tiene sesiones.
>
> **Contexto.** El agente de una sesión recibe el nombre, el objetivo y los repos de su proyecto, y los puede leer aunque no se elija uno. Nunca lee sus `.env`.
>
> **Sesión.** El chat ocupa el centro. Con una sola task, todo se sigue en el chat. Con más de una aparece el tablero en un panel al costado, que se puede cerrar y volver a abrir. Abrir una tarjeta muestra esa task sin salir de la sesión.
>
> **Textos.** "Sesión" en toda la app; "thread" no aparece en ningún texto visible.

**Criterios de aceptación:**
- AC-1 Crear un workspace, un proyecto con dos repos elegidos y una sesión; el chat solo ofrece esos repos (tests de browser).
- AC-2 Con una task no hay tablero; al crear la segunda aparece al lado del chat, y las tarjetas cambian con los avisos de `kernd` (tests de browser).
- AC-3 Abrir una task desde el tablero, responder una decisión y volver al chat sin perder lo escrito (tests de browser).
- AC-4 Ningún texto visible dice "thread" (test).

**Depende de:** F-18b, F-18g.

---

### F-16a · Backlog y olas

**Toca:** `crates/core` (módulos nuevos `backlog` y `waves`), `crates/store` (migración del backlog) y los pedidos `thread.backlog` y `thread.waves`.

**Pedido para Kern:**
> **Backlog.** Las sesiones de F-18g suman una rama de integración y un **backlog**: tasks con brief resumido, criterios, **zona** (repos y rutas), dependencias, tamaño y, si el pedido es muy grande, su **etapa**. Cada task del backlog es una task normal de Kern, en la misma sesión.
>
> **Olas.** Función pura: con dependencias y zonas calcula olas (tasks sin dependencias pendientes y con zonas que no se pisan) y la ruta crítica. Rechaza ciclos y dependencias a tasks inexistentes. Recalcula cuando una task termina, se bloquea o cambia el backlog. Pedidos: `thread.backlog`, `thread.waves`.

**Criterios de aceptación:**
- AC-1 Grafo válido → olas y ruta crítica esperadas; ciclo o dependencia inexistente → error claro (tests).
- AC-2 Dos tasks sin dependencias pero con zonas que se pisan van en olas distintas (tests).
- AC-3 El backlog se guarda y se lee por API; la migración corre sobre una base existente (tests).

**Depende de:** F-18g.

---

### F-16b · Orquestador y aprobación de la división

**Toca:** `crates/engine` (paso de la sesión), `prompts/orchestrator.md`, los pedidos `thread.backlog_*` y el backlog en el chat del renderer.

**Pedido para Kern:**
> **Orquestador.** Agente de solo lectura que recibe la conversación y los adjuntos (documentos, links, un PRD), lee los repos y propone el backlog: tasks chicas, cada una con un resultado que se puede probar por separado, con brief resumido, criterios, zona, dependencias y tamaño. Parte toda task que supere el máximo de criterios del workspace (por defecto 6). Pregunta solo lo que no puede deducir. Un pedido como una app entera se divide primero en etapas, y el detalle de cada etapa se propone cuando le toca.
>
> **Aprobación.** El backlog es versionado y aprobable, igual que el brief: el usuario puede sacar, agregar, reordenar, cambiar dependencias o marcar "esta primero", y cada ajuste es una versión nueva. Al aprobar, cada task se crea en "Por hacer" en la misma sesión con su brief inicial, se abre el tablero y entran al planificador. La sesión ofrece armar un backlog cuando el pedido no entra en una task, y el usuario también lo puede pedir. Confirmarlo aprueba el brief y los criterios de cada task. Pedidos: `thread.backlog_message`, `thread.backlog_versions`, `thread.backlog_approve`.
>
> **En el chat.** El backlog aparece en la conversación, con sus tasks, dependencias y etapas, la diferencia con la versión anterior, Confirmar y Pedir cambios.

**Criterios de aceptación:**
- AC-1 Con el provider falso: backlog completo, backlog con preguntas, ajuste que crea versión y aprobación que crea las tasks (tests).
- AC-2 Una task con más criterios que el máximo se parte; el schema rechaza tasks sin zona (tests).
- AC-3 El orquestador corre con solo lectura (test).
- AC-4 Aprobar la división crea las tarjetas en "Por hacer", y nada empieza antes (tests).
- AC-5 Un pedido con etapas crea solo las tasks de la etapa confirmada (tests).
- AC-6 Pedir algo grande en una sesión, ajustar el backlog y confirmarlo desde el chat abre el tablero con sus tasks (tests de browser).

**Depende de:** F-16a, F-18h.

---

### F-16c · Planificador de ejecución de la sesión

**Toca:** `crates/core` (módulo `scheduler`), `crates/engine` (lanzar y encolar tasks, y aprobaciones de un backlog) y `AGENTS.md` (principio 1).

**Pedido para Kern:**
> **Cuántas a la vez.** Función pura que decide qué tasks de la sesión arrancan ahora según las olas, `max_parallel_features`, los lugares de agente libres y las Human Tasks pendientes (si el usuario tiene muchas sin responder, no arranca más). Las demás quedan en cola con el motivo visible. La cuota y el presupuesto se suman en F-15b.
>
> **Sin frenos de más.** Una task de un backlog confirmado no espera la aprobación del brief, del plan, de la verificación manual ni de la entrega propias. Frena con una Human Task solo por una duda que el agente no puede deducir o un bloqueo. Un cambio de esquema, permisos o pagos no la frena: la confirmación del backlog ya lo cubrió. Cada aprobación que se da por hecha queda como evento, con la versión del backlog que la cubre. Las tasks sueltas no cambian.
>
> **Bloqueos.** Si una task queda `blocked` o espera al usuario, las que dependen de ella esperan y el resto sigue; la ruta crítica se recalcula. Las tasks en cola arrancan desde la rama de integración actualizada, no desde una vieja.

**Criterios de aceptación:**
- AC-1 Planificador: respeta concurrencia, olas, lugares de agente y Human Tasks pendientes, con el motivo de cada task encolada (tests).
- AC-2 Task bloqueada o en espera del usuario → sus dependientes esperan y las demás siguen (tests con el provider falso).
- AC-3 Una task encolada arranca desde la punta actual de la rama de integración (test con repos temporales).
- AC-4 Una task de un backlog confirmado llega a estar lista para integrar sin ninguna Human Task, y sus eventos nombran la versión del backlog (tests con el provider falso).
- AC-5 Una duda frena la task; un cambio de esquema, permisos o pagos no; una task suelta conserva todas sus aprobaciones (tests).
- AC-6 Reiniciar `kernd` con tasks en curso y en cola no repite ni pierde ninguna (tests).

**Depende de:** F-16b, F-16d.

---

### F-16d · Integración de la sesión

**Toca:** `crates/git` (rama de integración y merge en orden), `crates/engine` (paso de integración y entrega por etapa), `crates/verify` (verificar lo integrado), `crates/store` y los pedidos `thread.delivery_*`.

**Pedido para Kern:**
> **Merge de a una.** Cuando una task de la sesión termina, se mergea a la rama de integración, que es local, en orden de dependencias. Después de cada merge se vuelven a correr los checks y los criterios de las tasks ya integradas. Un conflicto o algo que antes pasaba y ahora falla vuelve al desarrollo de esa task con el error como contexto (cuenta como ciclo de fallo).
>
> **Zonas y archivos compartidos.** Antes del merge, Kern compara el `git diff` de la task con su zona; tocar fuera de ella es una Human Task con los archivos. Archivos que todos tocan tienen reglas: migraciones se renumeran al siguiente número libre, lockfiles se regeneran, tipos generados se regeneran; nunca se editan a mano. Las reglas por archivo se configuran en el workspace.
>
> **Entrega por etapa.** Con todas las tasks de la etapa integradas y una corrida completa en verde, Kern abre los PRs solo: la confirmación del backlog ya aprobó la entrega. Si falla (sin `gh`, sin remote), la etapa muestra el botón para reintentar. Si el usuario encuentra un problema, vuelve a la task que corresponde, o crea una nueva en la etapa, y se integra y verifica otra vez. Si el código cambia después de aprobar, la aprobación no vale. Al aprobar se abre un PR por task contra la rama base o un PR de integración por repo, según elija el usuario, con el reporte de la etapa: tasks, criterios con evidencia, Execution Time total y por ola, y costo por task y por modelo. La etapa siguiente sale de lo ya integrado. Pedidos: `thread.delivery_get`, `thread.delivery_approve`, `thread.delivery_reject`.

**Criterios de aceptación:**
- AC-1 Tres tasks mergeadas en orden de dependencias; después de cada merge se verifican las anteriores (tests con repos temporales).
- AC-2 Un merge que rompe un criterio ya integrado vuelve a la task con el log y suma ciclo (tests).
- AC-3 Cambio fuera de la zona → Human Task con los archivos; dos migraciones con el mismo número → la segunda se renumera (tests).
- AC-4 Una etapa de tres tasks pide una verificación manual y una aprobación, y nada se sube antes; un cambio posterior invalida la aprobación (tests).
- AC-5 Un problema encontrado al verificar la etapa vuelve a su task sin perder las demás (tests).
- AC-6 El reporte de la etapa suma bien tiempos y costos de un caso conocido (test).

**Nota:** Va antes que F-16c: el planificador necesita la rama de integración para lanzar las tasks que dependen de otras.

**Depende de:** F-16a, F-12b.

---

### F-16e · La fábrica en la app

**Toca:** el renderer de `apps/desktop` (sesión y tablero). No toca `crates/`.

**Pedido para Kern:**
> **Tablero.** El de F-18h suma etapas, dependencias, cola con motivo, bloqueadas y Execution Time total. Lo que espera al usuario aparece arriba, como una sola tarjeta.
>
> **Entrega de la etapa.** Una sola pantalla con lo integrado: criterios con evidencia, la app para probar, los PRs que se van a abrir y su reporte. Desde ahí se aprueba o se marca un problema.

**Criterios de aceptación:**
- AC-1 Con un backlog confirmado, el tablero muestra la cola con sus motivos y avanza solo hasta la entrega, con el engine y el provider falso (tests de browser).
- AC-2 Aprobar la entrega de la etapa muestra los PRs; marcar un problema devuelve la task a "En curso" (tests de browser).
- AC-3 Una task que frena por una duda se responde desde el tablero mientras las otras siguen (tests de browser).

**Depende de:** F-16b, F-16c, F-16d.

---

### F-18i · Pedido clasificado y plan en el chat

**Toca:** `crates/kernd` (chat de la sesión), `crates/engine` (clasificar el pedido y crear la task sola), `prompts/orchestrator.md`, `crates/protocol`, `AGENTS.md`, `docs/protocol.md` y el renderer de `apps/desktop` (tarjeta, vista del plan y tablero).

**Pedido para Kern:**
> **Clasificar.** Al pedir trabajo en una sesión, un agente de solo lectura decide si es una task, un conjunto de tasks o un conjunto de conjuntos (etapas), con su motivo. El usuario puede cambiarlo antes de confirmar. Hoy cualquier pedido pasa por el orquestador y termina en una tarjeta de confirmación, aunque sea una sola cosa.
>
> **Una task, de una.** Se crea sola, con el tamaño que propone el Setter, y arranca sin tarjeta de confirmar. Aprueba la entrega, o lo que pida su tamaño si pasa a normal.
>
> **Un conjunto: tarjeta y plan.** En el chat queda una tarjeta compacta con el título y la cantidad de tasks. Al hacer clic se abre el plan en pantalla grande o en el panel derecho: cada task con sus criterios, dependencias y olas, y el consejo por paso (agente, modelo y motivo, editable). Desde ahí se confirma o se piden cambios.
>
> **Tablero.** Se ve desde la primera task, también con una sola.

**Criterios de aceptación:**
- AC-1 Un pedido de una sola cosa crea una task y arranca sin tarjeta de confirmar; solo pide la entrega. Cubre "quiero borrar documentos" (tests con el provider falso).
- AC-2 Un pedido de varias cosas deja una tarjeta compacta en el chat y nada corre hasta confirmar (tests del engine).
- AC-3 La tarjeta abre el plan en pantalla grande y en el panel derecho, con criterios, dependencias, olas y consejo; confirmar y pedir cambios funcionan desde ahí (tests de browser).
- AC-4 Un pedido del tamaño de una aplicación deja etapas y detalla solo la primera (tests del engine).
- AC-5 Cambiar la clasificación o el consejo de un paso antes de confirmar queda guardado en el evento (tests).
- AC-6 El tablero se ve con una sola task (tests de browser).

**Nota:** Se hace antes que F-16e, porque las dos tocan el tablero y la tarjeta. El consejo de modelos se vuelve elección automática con F-15.

**Depende de:** F-18c, F-16b, F-18h.

### F-18j · El chat clasifica y hace la task sola

**Toca:** `prompts/intake.md` (nuevo), `crates/kernd` (chat de la sesión y marcadores), `crates/engine` (llamar al Orquestador solo para conjuntos y etapas), `crates/protocol`, `AGENTS.md`, `docs/protocol.md` y el renderer de `apps/desktop` (tarjeta y aviso de cambios sin commitear).

**Pedido para Kern:**
> **El chat decide.** El agente de la sesión decide si es una pregunta o una acción. Si es una acción, la clasifica en task, conjunto de tasks o etapas. La instrucción vive en `prompts/intake.md` y la recibe el proveedor que el usuario tenga en la sesión; la respuesta trae un marcador por caso.
>
> **Una task, directo.** El mismo agente la hace en el checkout de los repos del proyecto: sin workflow, sin worktree, sin Orquestador, sin tarjeta de plan y sin checks ni tests de Kern. El chat no pide permiso de escritura. Solo un pedido grande va al tablero. El criterio vive en `prompts/intake.md`, que todos los providers leen entero, para que el mismo pedido se decida igual con cualquiera: va al tablero si agrega una pantalla, página o flujo; guarda datos nuevos o cambia cómo se guardan; muestra o comparte algo con gente de afuera o toca permisos; toca más de un repo; tiene partes que se pueden hacer y revisar por separado; o no está claro qué construir. Si no cumple ninguna, lo hace el agente. Si duda, no cambia nada: dice qué haría y ofrece «Hacelo ahora» y «Armá un plan» como botones. El agente decide antes de editar el primer archivo. La skill `plan-on-board` (`prompts/skills/`) solo explica cómo mandarlo al tablero; Claude Code la carga como plugin con `--plugin-dir` y el resto de los providers la recibe en sus instrucciones.

> **PR de la sesión.** Al terminar cada respuesta, Kern commitea solo los archivos que el agente tocó en esa respuesta en la branch `kern/<sesión>` (con un índice propio: no mueve la branch, el índice ni los archivos del usuario), la sube y abre o actualiza un único PR contra la branch en la que estaba el repo. No sube archivos de secretos ni archivos con valores secretos.
>
> **Antes de escribir.** Si el repo tiene cambios sin commitear, Kern avisa y pide confirmar antes de empezar. Sin confirmar no escribe.
>
> **Conjunto y etapas.** Siguen como en F-18i: Orquestador, plan, workflow y worktree.

**Criterios de aceptación:**
- AC-1 Una pregunta recibe respuesta y no crea tasks (tests con el provider falso).
- AC-2 "Eliminar la sección de documentos" se hace directo en la branch actual, sin worktree, sin Orquestador y sin tarjeta de plan (tests con el provider falso).
- AC-3 Con cambios sin commitear, el pedido de una task sola queda esperando confirmación y no toca archivos hasta que el usuario confirma (tests de `git` y del engine).
- AC-4 Un pedido de varias cosas llama al Orquestador y deja la tarjeta compacta; nada corre hasta confirmar (tests del engine).
- AC-5 Un pedido del tamaño de una aplicación deja etapas y detalla solo la primera (tests del engine).
- AC-6 El mismo pedido se clasifica igual con cualquier proveedor que lea `prompts/intake.md` (tests con provider falso por proveedor).
- AC-7 Un marcador mal escrito o ausente deja el pedido como chat y no crea nada (tests de parser).

**Nota:** Reemplaza el "Una task, de una" de F-18i, que pasaba por el Setter y un worktree. El principio 4 de `AGENTS.md` tiene esta única excepción.

**Depende de:** F-18i.

### F-18l · El plan crece con el pedido

**Toca:** `prompts/intake.md`, `prompts/orchestrator.md`, `crates/engine` (propuesta de workflow y su validación), `crates/protocol`, `docs/protocol.md` y el renderer de `apps/desktop` (chat, tarjeta y vista del plan).

**Pedido para Kern:**
> **Cuanto más chico el pedido, menos pantalla.** Una task sola no muestra plan ni confirmación (F-18j). Un feature chico (2 a 4 tasks) hace como mucho una pregunta corta en el chat, con opciones, y deja una tarjeta con las tasks y un solo botón "Aprobar y empezar". Un feature grande o por etapas abre el plan completo con una sola confirmación.
>
> **Las preguntas viven en el chat.** El agente pregunta como un mensaje más, con botones si hay pocas respuestas claras, y se contesta ahí. No existe tarjeta ni plan mientras no haya tasks.
>
> **El agente propone el workflow, Kern lo valida.** El plan trae la ruta (corta: Developer más review, sin Arquitecto salvo modelo de datos nuevo; completa para lo grande) con su motivo, y solo los pasos donde el agente o el modelo difieren del workflow del proyecto, editables en el lugar. Si nada difiere, no se muestra nada. Lo que no puede correr (paso desconocido, proveedor no instalado o sin sesión, modelo inexistente) se descarta y corre el workflow del proyecto.

**Criterios de aceptación:**
- AC-1 Una pregunta del agente aparece en el chat con sus opciones como botones y no deja tarjeta ni plan; responder con un botón sigue la conversación (tests de browser).
- AC-2 Un feature chico se aprueba desde su tarjeta con un solo botón; abrir el plan es opcional (tests de browser).
- AC-3 El plan muestra la ruta, su motivo y solo las excepciones al workflow del proyecto; no hay sección fija de consejo por rol (tests de browser).
- AC-4 Kern descarta de la propuesta lo que no puede correr y nunca da la ruta corta a etapas ni a un proyecto con workflow propio (tests del engine).
- AC-5 La ruta y las excepciones confirmadas se aplican al workflow con el que arranca cada task del plan (tests del engine).

**Nota:** reemplaza el "consejo por paso" de F-18i, que mostraba los cuatro roles aunque no difirieran del proyecto y no cambiaba nada al correr. La cuota no se valida: los proveedores no la informan.

**Depende de:** F-18i, F-18j, F-18c.

### F-18n · El workflow es del proyecto y los pasos tienen reglas

**Toca:** `crates/engine` (modelo, parser y validación del workflow, instrucciones de agente, texto del PR, propuesta del orquestador), `crates/git` (plantilla de branch), `crates/agents` (`claude.rs`), `crates/protocol`, `crates/kernd`, `prompts/orchestrator.md`, `docs/protocol.md` y el renderer de `apps/desktop` (task, plan y ajustes del proyecto).

**Pedido para Kern:**
> **El workflow es cómo trabajamos, no algo de la task.** La task muestra su brief, criterios, estado, progreso y evidencia, con una etiqueta simple («Desarrollando», «En review») en vez de la línea de tiempo del workflow; no tiene editor, plantillas ni «Ejecutar». El editor (plantillas y garantías) vive en los ajustes del proyecto. Una task aprobada que no arrancó solo ofrece «Empezar» con el workflow del proyecto.
>
> **Reglas por paso.** Cada paso lleva reglas de texto libre que el engine inyecta en las instrucciones de su agente. Se editan en el plan (valen solo para esa feature) o se guardan en el proyecto («Guardar en el proyecto»). Las garantías de Kern son fijas, visibles y no editables: ninguna regla las apaga, y el YAML que intente tocarlas se rechaza.
>
> **Branch y PR.** El paso de developer tiene una plantilla de branch (por defecto `feat/{task}`, con el slug del título y sufijo si ya existe). Las reglas del review y del paso de pull request definen idioma y estilo del título y cuerpo del PR; Kern no agrega líneas de atribución salvo que una regla lo pida.
>
> **El agente propone el workflow antes que las tasks.** Con reglas cuando el pedido las implica; el engine valida y el usuario confirma el workflow antes de que se escriban las tasks, que se confirman aparte. En el worktree aislado, Developer y review-fix trabajan sin pedir permiso por cada edición (lo denegado y el sandbox siguen).

**Criterios de aceptación:**
- AC-1 La task no muestra editor de workflow, plantillas ni «Ejecutar»; muestra una etiqueta de estado y, si no arrancó, «Empezar» (tests de browser).
- AC-2 Las reglas de un paso se editan en el plan para esa feature, o se guardan en el workflow del proyecto (tests de browser y del engine).
- AC-3 Las garantías de Kern se muestran fijas y ninguna regla ni clave del YAML las desactiva (tests del engine y de browser).
- AC-4 La branch sale de la plantilla del paso, sin chocar con otra existente (tests de `crates/git`).
- AC-5 El título y el cuerpo del PR siguen las reglas del paso de review/PR y no llevan línea de atribución (tests del engine y de `claude.rs`).
- AC-6 La propuesta del orquestador trae las reglas de los pasos y el workflow queda definido antes de las tasks, con una sola confirmación (tests del engine).

**Nota:** las branches con plantilla (`feat/...`) ya no empiezan con `kern/`, así que la limpieza al cancelar deja la branch vacía en vez de borrarla (solo borra `kern/`). El editor del proyecto todavía no conserva `blocking_severities` ni `fixes` de los pasos al reescribir el YAML (ya pasaba antes).

**Depende de:** F-18l, F-18c.

---
### F-18m · El plan se lee y se conversa en el chat

**Toca:** `prompts/intake.md`, `crates/core` (reconocer la aprobación), `crates/kernd` (chat), `docs/protocol.md` y el renderer de `apps/desktop` (tarjeta del plan en el chat).

**Pedido para Kern:**
> **El plan se lee en el chat.** La tarjeta muestra, como texto, lo que se entendió, las tasks con una línea cada una, la ruta con su motivo y, solo si las hay, las excepciones de agente o modelo. No hace falta abrir otra pantalla para leerlo.
>
> **Se cambia hablando.** El usuario pide el cambio en el chat; el agente lo toma, el Orquestador arma la versión N+1 y la anterior queda colapsada.
>
> **Se confirma con el botón o diciéndolo.** "Aprobar y empezar" va debajo de la última versión; un mensaje corto que solo aprueba ("dale", "aprobado", "empezá") confirma el mismo plan. Lo decide `kernd` con las palabras del usuario, no el agente. Sigue habiendo una sola confirmación.
>
> **"Ver plan" y "Pantalla grande" son opcionales.** Solo aparecen en planes grandes (más de 4 tasks o con etapas); ahí vive también el editor de clasificación.

**Criterios de aceptación:**
- AC-1 Un mensaje que solo aprueba confirma el plan que espera; uno que pide un cambio o que mezcla aprobación y cambio no lo confirma (tests de `kern_core`).
- AC-2 El plan chico se lee en el chat y no ofrece otra pantalla (tests de browser).
- AC-3 Un cambio pedido en el chat deja la versión nueva y colapsa la anterior (tests de browser).
- AC-4 Decir "dale" confirma el plan igual que el botón (tests de browser).
- AC-5 Un plan grande ofrece el plan en pantalla con el editor de clasificación (tests de browser).

**Nota:** `kernd` confirma con la misma llamada que el botón (`thread.backlog_approve`) y avisa al agente con `[kern:approved]` para que responda en una frase.

**Depende de:** F-18l.

---

## Fase 5: gobierno de modelos

Objetivo: que Kern pase de ejecutar tasks a **gobernar** con qué se hacen. El plan de una task se parte en subtasks y Kern asigna a cada una el provider y el modelo según lo conectado, la cuota, el presupuesto, las reglas del workspace y el historial de qué modelo pasa la verificación en cada tipo de trabajo. En F-15, "feature" es la task del usuario y "tarea" es la subtask.

Arranca después de **H4b**, con la fábrica funcionando. Mismas reglas de trabajo en paralelo que la Fase 4.

| Ola | Features | Depende de |
|---|---|---|
| 5 | F-15a · Catálogo de modelos y cuota | F-12e |
| 6 | F-15b · Asignador de modelos y reglas de gobierno | F-15a, F-16c |
| 7 | F-15c · Historial de rendimiento | F-15b |
| 8 | F-15d · Gobierno en la app | F-15c, F-13d |

> **Decisiones son código:** en toda esta fase y en F-16 la IA propone (tareas, backlog, estimaciones) y `crates/core` decide (asignación, olas, cola, orden de merge) con funciones puras y testeadas. Toda decisión se guarda como evento con su motivo.

---


### F-18k · Contexto, memoria y notas del proyecto

**Toca:** `crates/store` (migración 0026, `project_knowledge`), `crates/protocol` (`project.knowledge`, `project.context.set`, `project.note.*`, `project.memory.*`), `crates/kernd` (`project_knowledge`, `project_knowledge_rpc`, instrucciones del chat), `prompts/memory.md` (nuevo) y la pantalla del proyecto en `apps/desktop`.

**Pedido para Kern:**
> **Contexto.** Cada proyecto tiene un texto que escribe el usuario (qué es, cómo se corre, convenciones). Las sesiones nuevas lo reciben en sus instrucciones.
>
> **Memoria.** Un agente puede proponer algo durable con una línea `[[kern:remember: …]]` al final de su respuesta (hasta dos por respuesta). La propuesta queda esperando: el usuario la guarda o la descarta. Solo las guardadas llegan a las sesiones siguientes. Un texto repetido no se vuelve a proponer y hay un tope de propuestas pendientes.
>
> **Notas.** Notas libres del usuario. Los agentes solo leen las que él marca como compartidas.
>
> Todo texto pasa por el redactor de secretos antes de guardarse y antes de mostrarse. La lista de repos del proyecto ya estaba en su pantalla.

**Criterios de aceptación:**
- AC-1: guardar el contexto lo recorta y uno vacío lo borra.
- AC-2: una propuesta de memoria espera; repetirla no la duplica; guardarla la acepta y descartarla la borra.
- AC-3: una nota compartida entra en las instrucciones y una no compartida no.
- AC-4: el marcador `[[kern:remember: …]]` no se ve en el chat.

### F-15a · Catálogo de modelos y cuota

**Toca:** `crates/core` (módulos nuevos `model_catalog` y `quota`), `prompts/architect.md` y el schema del plan.

**Pedido para Kern:**
> **Datos para asignar.** Las tasks de F-12d suman zona (carpetas o módulos), tipo (`backend`, `frontend`, `migration`, `tests`, `docs`, `research`, `infra`) y riesgo (`low`, `medium`, `high`). Su `size` es la complejidad. Un plan sin estos datos sigue siendo válido.
>
> **Catálogo de modelos.** Tabla por provider y modelo con nivel (`fast`, `balanced`, `top`), capacidades (salida estructurada, contexto largo, imágenes) y tipos de tarea recomendados. Viene incorporada, el usuario la puede ajustar en el workspace y se cruza con `providers.list` para usar solo lo instalado y logueado.
>
> **Cuota.** Estado puro por provider armado con los eventos `usage` y los errores de límite de uso: consumo en la ventana actual, último límite alcanzado y hora de reset. Si el provider no informa cuánto queda, se estima con el consumo y se marca como estimado.

**Criterios de aceptación:**
- AC-1 Una task con zona, tipo y riesgo parsea; un tipo o riesgo desconocido se rechaza con un mensaje claro, y los planes anteriores siguen siendo válidos (tests).
- AC-2 El catálogo filtrado por `providers.list` solo devuelve modelos instalados y logueados (tests).
- AC-3 La cuota con una secuencia grabada de `usage` y un límite alcanzado devuelve consumo, reset y si es estimada (tests).

**Nota:** Todo en `crates/core`, sin IO.

**Depende de:** F-12e.

---

### F-15b · Asignador de modelos y reglas de gobierno

**Toca:** `crates/core` (módulo `assigner` y cuota en `scheduler`), `crates/engine` (aplicar y reasignar), `.kern/governance.yaml` (formato y validación), `docs/governance.md` y los pedidos `governance.*` en un módulo propio de `crates/protocol`.

**Pedido para Kern:**
> **Asignador.** Función pura: entra una tarea, el catálogo, la cuota, el presupuesto restante, las reglas y (cuando exista) el historial; sale provider, modelo y **motivo** concreto en una línea ("migración de riesgo alto → modelo top por regla"; "pasó 9 de 10 tareas de front en este repo, con un tercio de la cuota"). Nunca un motivo genérico como "recomendado". Es determinista: la misma entrada da la misma salida. Si ningún modelo cumple las reglas, devuelve un error que explica qué regla lo impide.
>
> **Qué optimiza, en orden.** 1) Que la tarea pase la verificación. 2) Que no se agote la cuota de un provider en medio de la feature: con suscripciones, la ventana de uso es el recurso escaso. 3) El costo en dinero, que pesa solo con API keys o cuando hay presupuesto configurado. Las reglas del usuario están por encima de los tres.
>
> **Recomienda, no decide.** En esta feature el asignador solo **recomienda**: la asignación se aprueba con el plan y el usuario puede cambiarla. En un backlog, confirmar el backlog aprueba las reglas, y cada asignación se puede cambiar sin frenar la task. El modo automático llega en F-15c, cuando haya historial que lo respalde.
>
> **Reglas de gobierno.** `.kern/governance.yaml`: modelo mínimo por tipo o riesgo de tarea, providers permitidos o prohibidos por repo, "review con un provider distinto al del Developer", presupuesto por feature, por sesión y por mes, y qué pasos requieren aprobación. Las garantías de Kern siguen sin poder apagarse.
>
> **En el ejecutor.** La asignación se calcula con el plan y se muestra en su aprobación o, en un backlog, en la task; el usuario puede cambiar cualquier asignación (queda registrado). Mientras corre: si un provider llega al límite, la tarea se reasigna a otro modelo que cumpla las reglas o espera al reset, lo que termine antes según la estimación; si una tarea falla la verificación dos veces, sube un nivel de modelo. El agente de rescate de F-12c también se asigna con estas reglas, prefiriendo un provider distinto al del Developer que no pudo cerrar el hallazgo. Antes de pasar el presupuesto, Human Task para aprobar o frenar; nunca se pasa sin aviso. Cada asignación, reasignación y cambio manual es un evento con motivo. Pedidos: `governance.get`, `governance.validate`, `feature.assignments`, `feature.override_assignment`.
>
> **En la cola de la sesión.** El planificador de F-16c suma la cuota por provider (no lanza varias features que van a depender del mismo provider casi sin cuota) y el presupuesto restante de la sesión, con su motivo visible.

**Criterios de aceptación:**
- AC-1 Asignador: regla de modelo mínimo, provider prohibido en un repo, review con provider distinto y sin modelo posible (error con la regla), con salida determinista (tests).
- AC-2 Con suscripciones y un provider cerca del límite, el asignador prefiere otro modelo que cumpla las reglas antes que el más barato en dinero; todo motivo nombra la regla o el dato que lo justifica (tests).
- AC-3 Límite de uso a mitad de una tarea → reasignación o espera según el reset; dos fallos de verificación → sube de nivel (tests con el provider falso).
- AC-4 Presupuesto: al llegar al tope se crea la Human Task y la feature no sigue sin respuesta (tests).
- AC-5 Cada asignación y cambio queda como evento con motivo y aparece en el reporte (tests); existe `docs/governance.md`.
- AC-6 Con poca cuota o presupuesto, el planificador encola en vez de lanzar y muestra el motivo (tests).

**Depende de:** F-15a, F-16c.

---

### F-15c · Historial de rendimiento

**Toca:** `crates/store` (ampliar el registro de rendimiento de F-12c), `crates/core` (puntaje), `crates/engine` (registrar por tarea) y los pedidos `governance.performance` y `governance.autopilot`.

**Pedido para Kern:**
> **Registro por tarea.** El registro de rendimiento de F-12c pasa de paso de agente a **tarea**: suma tipo, complejidad y riesgo de la tarea y el nivel del modelo. Las filas viejas se conservan y cuentan como tareas de tipo desconocido. Solo datos de la máquina; nunca sale de ella.
>
> **Puntaje justo.** Por modelo × tipo × riesgo × complejidad × repo: tasa de éxito al primer intento, cuota y costo medios, y tiempo medio. Se compara siempre dentro del mismo tipo, riesgo y complejidad: si el modelo top recibe las tareas difíciles, su tasa no se compara contra la del modelo rápido en las fáciles. Mínimo de muestras para contar; por debajo, pesa el catálogo. Las reglas siempre ganan sobre el historial.
>
> **Modelos nuevos.** Un modelo sin muestras propias hereda el puntaje de su nivel en el catálogo hasta juntar el mínimo. El catálogo incorporado se actualiza con la app.
>
> **Probar a propósito (opt-in).** Si el usuario lo activa en las reglas de gobierno, en tareas de riesgo bajo el asignador puede recomendar de vez en cuando un modelo de nivel menor para juntar datos, marcado como prueba en el motivo y en el reporte. Apagado por defecto; nunca en riesgo medio o alto.
>
> **Modo automático (opt-in).** Recién con historial suficiente: para tareas de riesgo bajo cuyo puntaje supera el umbral con el mínimo de muestras, el usuario puede dejar que Kern aplique la asignación sin pedir aprobación. En una task suelta, riesgo medio y alto siempre se aprueban; en un backlog vale lo que define F-15b. Toda asignación automática queda como evento con su motivo y aparece en el reporte. Apagado por defecto.

**Criterios de aceptación:**
- AC-1 Cerrar tareas con el provider falso guarda los registros esperados, y las filas de F-12c siguen legibles después de la migración (tests).
- AC-2 Con historial sembrado, el asignador elige el modelo más barato en cuota que supera el umbral de éxito; bajo el mínimo de muestras usa el catálogo; una regla le gana al historial (tests).
- AC-3 Historial sesgado (top solo con tareas difíciles, rápido solo con fáciles) no hace que el rápido gane en tareas difíciles (test).
- AC-4 Un modelo nuevo hereda el puntaje de su nivel; la prueba a propósito solo ocurre si está activada, solo en riesgo bajo y queda marcada (tests).
- AC-5 Modo automático: apagado por defecto; activado, aplica sin aprobación solo en riesgo bajo con muestras suficientes y deja el evento (tests).
- AC-6 Los registros no contienen prompts, código ni secretos (test).

**Depende de:** F-15b.

---

### F-15d · Gobierno en la app

**Toca:** el renderer de `apps/desktop` (pantallas de gobierno). No toca `crates/`.

**Pedido para Kern:**
> **Gobierno.** En la aprobación del plan, cada tarea con su modelo asignado, el motivo y un selector para cambiarlo. Editor de reglas de gobierno con validación en vivo. Presupuesto de la feature y del mes con consumo actual. Vista de cuota por provider (marcando lo estimado). **Historial de rendimiento** por modelo, tipo y riesgo de tarea en tu repo: se muestra desde el primer día, aunque todavía no influya, para que el usuario vea en qué se basan las recomendaciones antes de confiar en ellas. Interruptores de "probar a propósito" y "modo automático", apagados por defecto, con lo que habilita cada uno; las asignaciones de prueba y las automáticas se marcan en el plan y en el reporte.

**Criterios de aceptación:**
- AC-1 Cambiar una asignación en la aprobación del plan o en una task de un backlog llega a `kernd` y queda en el reporte (tests de browser).
- AC-2 Una regla inválida muestra el error y no se guarda; los interruptores de prueba y modo automático arrancan apagados y las asignaciones marcadas se ven como tales (tests de browser).

**Depende de:** F-15c, F-13d.

---

## Fase 6: deploy

Es el último paso: pasar de "funciona en mi Mac" a "cualquiera lo instala y se actualiza solo". Hasta acá, el `.dmg` y las actualizaciones usan firma ad-hoc (F-06, F-14b), que alcanza para probar internamente pero en otra Mac muestra la advertencia de Gatekeeper ("no se puede verificar el desarrollador"), y las actualizaciones automáticas no son confiables porque macOS compara la firma de la versión nueva con la instalada.

Si querés distribuir el MVP antes de terminar la Fase 5, esta fase puede correr apenas se llegue a **H4**: no depende de la fábrica ni del gobierno.

### 6.0 Preparación (a mano)

1. **Cuenta Apple Developer** (USD 99 por año) a nombre de quien firma.
2. **Certificado Developer ID Application:** crearlo, exportarlo como `.p12` con contraseña. Van a GitHub como `CSC_LINK` (el `.p12` en base64) y `CSC_KEY_PASSWORD`.
3. **Notarización:** contraseña específica de app para el Apple ID y el Team ID. Van como `APPLE_ID`, `APPLE_APP_SPECIFIC_PASSWORD` y `APPLE_TEAM_ID`.
4. **GitHub:** Actions habilitadas, permiso `contents: write` para el job que publica y releases públicos, para que las instalaciones lean el feed de actualizaciones sin autenticación.

Ningún valor se guarda en el repo ni lo ven los agentes: solo los secretos del repo en GitHub.

### F-17 · Firma, notarización y primera versión pública

**Toca:** `.github/workflows/release.yml` (verificaciones de firma), `scripts/verify-mac-release.ts`, `docs/release.md`. No toca `crates/` ni el renderer.

**Pedido para Kern:**
> **Release firmado y verificado.** Cuando los secretos de Apple existen, el workflow de release no puede terminar con una versión ad-hoc: firma con Developer ID, notariza, engrapa el ticket (`stapler`) al `.app` y al `.dmg`, y verifica con `codesign --verify --deep --strict`, `spctl --assess --type execute` y `xcrun stapler validate`. Si falta una sola de las variables, el job falla nombrando cuál falta (sin mostrar ningún valor) en lugar de publicar sin firma. Las versiones beta usan la misma firma. `docs/release.md` explica cómo renovar el certificado y qué hacer si Apple rechaza la notarización.

**Criterios de aceptación:**
- AC-1 Con un conjunto incompleto de variables de Apple, el workflow falla antes de compilar y el mensaje nombra la variable que falta sin su valor (tests del script).
- AC-2 Las verificaciones de firma y notarización corren sobre el `.app` y el `.dmg`, y un bundle sin ticket hace fallar el release (tests del script con un bundle de prueba).
- AC-3 `docs/release.md` cubre preparación, renovación del certificado y rechazo de notarización.

**Verificación manual:**
1. Publicar `v1.0.0` desde un tag e instalarla en una Mac que nunca tuvo Kern: abre sin advertencia de Gatekeeper.
2. Publicar `v1.0.1` y comprobar que la `v1.0.0` instalada se actualiza sola, también con una feature corriendo (espera o pregunta).
3. Una beta (`v1.1.0-beta.1`) llega solo a quien eligió el canal beta.

**Depende de:** F-14b y la preparación 6.0.

---

## Después del MVP

Además de la [Fase 5](#fase-5-gobierno-de-modelos), por orden de valor estimado:

1. **Ciclo de PR:** un check fallido o un comentario de review en el PR vuelve al workflow de la feature como un ciclo nuevo, con el log o el comentario como contexto.
2. **Automatizaciones:** features disparadas por un issue nuevo, un check fallido o un horario.
3. **Aprobar desde el teléfono:** `kernd` con autenticación para conexiones de otra máquina (por Tailscale o SSH, sin relay propio) y una app mobile chica: inbox, aprobaciones de brief, plan, backlog y entrega, permisos y evidencia. No es una terminal remota. Toda aprobación remota queda auditada y los secretos siguen sin salir de `kernd`.
4. **Adapter ACP genérico:** suma muchos agentes con un solo adapter. Parte de la base ya existe por F-10b (Antigravity habla ACP).
5. **Agente genérico de terminal:** un paso que lanza cualquier CLI de agente en el worktree, lee su estado si lo reporta por secuencias de escape (OSC) y, al terminar, verifica igual con `git diff`, checks y criterios. Kern no necesita conocer al agente para garantizar el resultado.
6. **Checkpoints por paso:** volver una feature al último estado verificado, y traspasar contexto entre providers al reasignar una tarea.
7. **Secretos pedidos en el momento:** un agente pide un secreto por nombre, el usuario lo carga en una tarjeta privada (o desde un gestor de contraseñas) y el valor nunca entra al historial ni al prompt.
8. **Varias máquinas:** correr un paso o una feature en otro host (un devbox o servidor Linux) con worktree y verificación allá y resultado acá.
9. **API pública y CLI estable:** la API de `kernd` documentada y versionada para disparar features o proyectos desde CI, scripts o issues.
10. **GitLab y otros forges**, más issues de Linear y Jira como origen de features y proyectos.
11. **Dispositivos:** iOS Simulator y Android Emulator para features mobile, con tests y evidencia.
12. **Galería de plantillas** compartidas entre equipos (workflows y reglas de gobierno).
13. **Métricas de equipo:** Execution Time, costo y tasa de éxito por feature, por tipo de workflow, por agente y por modelo, a lo largo del tiempo.
14. **Windows y Linux** para la app.

---

## Riesgos y cómo cubrirlos

| Riesgo | Impacto | Mitigación |
|---|---|---|
| Features en paralelo que chocan | Conflictos al mergear | Cada feature tiene su zona (**Toca**), el protocolo se suma en módulos propios y las migraciones se renumeran al mergear. |
| Features demasiado grandes para un solo ciclo | Muchos ciclos de fallo o resultados flojos | Desde la Fase 4 las features son chicas (2 a 6 criterios) y `max_fix_cycles` es 5. Si una se bloquea, partirla con `/reject` y cargar el resto como feature nueva. |
| Un ciclo de arreglo destapa otro fallo y se agota el tope | La feature se bloquea por errores chicos que el Developer podía resolver | El tope solo frena fallos repetidos; con fallos nuevos se extiende, y retomar da ciclos nuevos (F-12b). |
| Un hallazgo bloqueante que el Developer no logra cerrar | La feature se frena en review y hay que arreglarla a mano | Kern sigue cada hallazgo entre ciclos y, antes de bloquear, prueba un intento enfocado del mismo Developer y un rescate con otro agente; si se bloquea igual, deja el diagnóstico de cada intento (F-12c). |
| Kern no verifica ventanas de Electron | Lo específico de escritorio queda sin prueba automática | El renderer corre como web (`dev:web`) para tests de browser; lo nativo va en verificación manual. |
| Protocolos de las CLIs de los agentes cambian | Un adapter deja de funcionar | Fixtures grabadas, capabilities honestas y chequeo de versión mínima por provider. |
| Firma y notarización de Apple | Instalador con advertencia de seguridad y actualizaciones poco confiables | Firma ad-hoc para pruebas internas; la cuenta Apple Developer, la notarización y la primera versión pública son la Fase 6, antes de distribuir. |
| Deriva de arquitectura entre features | Lógica en el lugar equivocado | `AGENTS.md` con reglas claras; el Reviewer las chequea; revisar el plan de cada feature antes de aprobar. |
| Tipos de la API desincronizados | Errores en tiempo de ejecución | Tipos generados y chequeo en CI (F-04). |
| Copiar identidad de otros productos | Problemas legales y de marca | Fase 0 saca la investigación del repo; F-13a define una identidad propia. |
| La cuota de las suscripciones se ve solo en parte | El asignador manda trabajo a un provider casi sin cuota | F-15a estima con el consumo y lo marca como estimado; F-15b reacciona al límite reasignando o esperando el reset. |
| El Arquitecto estima mal complejidad o riesgo | Modelo flojo en una tarea difícil | El usuario aprueba las asignaciones con el plan; dos fallos de verificación suben de nivel (F-15b). |
| Sin historial al principio | Asignaciones poco finas | F-12c registra rendimiento desde el MVP; el catálogo y las reglas deciden hasta juntar muestras suficientes (F-15c). |
| Historial sesgado | El modelo top parece peor porque recibe las tareas difíciles | Comparación dentro del mismo tipo, riesgo y complejidad, con mínimo de muestras (F-15c). |
| Modelos nuevos cada pocas semanas | Catálogo viejo y modelos sin datos | Un modelo nuevo hereda el puntaje de su nivel; el catálogo se actualiza con la app (F-15c). |
| Asignaciones malas en silencio | El usuario deja de confiar en la función | Recomendar y aprobar por defecto; modo automático opcional, solo en riesgo bajo y con historial (F-15b, F-15c). |
| Gasto que se dispara con varias features en paralelo | Costo inesperado | Hasta F-15b, máximo de tasks en paralelo (F-16c) y costo en el reporte. Después, presupuesto por feature, sesión y mes, con Human Task antes del tope (F-15b). |
| Menos aprobaciones dejan pasar un error de rumbo | Una etapa entera construida sobre un malentendido | El backlog se confirma con criterios, las etapas son chicas, las dudas y los riesgos frenan la task, y nada se sube sin aprobar la etapa (F-16c, F-16d). |
| Features que pasan solas pero rompen al juntarse | Proyecto que no funciona integrado | Merge de a una en la rama de integración y nueva verificación de lo ya integrado (F-16d). |
| Varios developers se pisan o gastan de más | Choques al juntar, más RAM y más cuota | Reparto por dependencias y archivos, un worktree por developer, unión de a uno y máximo configurable (F-18f). |
| La app de prueba no es la del código final | Se aprueba algo que no se probó | La sesión se reinicia si cambió el código y la entrega exige una corrida completa en verde (F-18d). |
| Una feature se sale de su zona | Choques con features en paralelo | Comparación del `git diff` contra la zona antes del merge (F-16d). |

---

## Seguimiento

Completar al cerrar cada feature (`kern feature report`). El plan pasó de 47 a 20 features, después a 14 y por último se partió lo que faltaba en features chicas que corren en paralelo por olas: F-01 a F-10 (y F-02b) quedan como se hicieron, y lo que eran F-11 a F-14 pasó a F-11a a F-14d sin sacar nada.

| Feature | Estado | PR | Execution Time | Ciclos de fallo | Notas |
|---|---|---|---|---|---|
| Fase 0 | ✅ | — | — | — | |
| F-01 Tooling | ✅ | #1 | | | |
| F-02 Electron | ✅ | #2 | | | |
| F-02b Endurecer el main process | ✅ | #3 | | | |
| F-03 kernd | ✅ | #4 | | | |
| F-04 Protocolo | ✅ | #5 | | | Arregla el CI |
| F-05 Cliente + ciclo de vida | ✅ | #6 | | | |
| F-06 .dmg | ✅ | #7 | | | |
| F-07 Persistencia y workspaces | ✅ | #9 | | | Datos en `app.kern.desktop` |
| F-08 Estados, reloj, Human Tasks y secretos | ✅ | #10 | | | |
| F-09 Contrato de agentes, transportes y Cursor | ✅ | #11 | | | |
| F-10 Claude, Codex y providers | ✅ | #13 | | | |
| F-11a Worktrees y entrega (ola 1) | ✅ | #15 | | | Entregada junto con F-11b y F-11c (F-11) |
| F-11b Modo Chat (backend) (ola 1) | ✅ | #15 | | | Entregada junto con F-11a y F-11c (F-11) |
| F-11c Modelo de workflow y plantillas (ola 1) | ✅ | #15 | | | Entregada junto con F-11a y F-11b (F-11) |
| F-13a Design system, shell y onboarding (ola 1) | ✅ | #16 | | | |
| F-11d Ejecutor y Setter (ola 2) | ✅ | #18 | | | Arranca en #15 |
| F-12a Biblioteca de verificación: checks y servicios (ola 2) | ✅ | #20 | | | |
| F-13b Composer y modo Chat (UI) (ola 2) | ✅ | #29 | | | |
| F-14a Terminal y sistema (ola 2) | ✅ | #30 | | | |
| F-14b Actualizaciones y release (ola 2) | ✅ | #22 | | | |
| F-12b Arquitecto, Developers y verificación en el ejecutor (ola 3) | ✅ | #37 | | | |
| F-12c Reviewer, verificación manual y reporte (ola 3) | ✅ | #35 | | | |
| F-13c Builder en la app: composer, Setter y editor de workflow (ola 3) | ✅ | #34 | | | |
| F-14c Recuperación, diagnóstico y CLI (ola 3) | ✅ | #41 | | | |
| F-10b Actividad en vivo de los agentes y Antigravity (ola 3) | 🟡 | #59 | | | Migración 0023. Turnos reales probados con Antigravity, Claude y Codex. Faltan Cursor real (sin cuota), ver el resumen de Claude en la app y elegir modelo en Antigravity |
| F-13d Tablero, inbox, documentos, evidencia, entrega y performance (ola 4) | 🟡 | #38 | | | Parte 1. Faltan steer, documentos, evidencia, reporte y performance |
| F-14d Diff, archivos y navegador integrado (ola 4) | 🟡 | #71, #72, #75, #76 | | | Hecho: `git.diff`, `files.tree` y `files.read`, pestañas Diff, Archivos y Navegador, comentarios en líneas, selector de elementos, diff de los cambios sin commitear en sesiones de chat y apertura del diff desde el chip de cambios. AC-1 y AC-2 pasan en Chromium. Faltan: adjuntar el recorte del selector al pedido (hoy viaja selector, HTML y estilos), servicios con un clic que esperen a que el servicio esté arriba y la verificación manual en la app real |
| F-12d Tasks y cola de trabajo (ola 4) | ✅ | #40 | | | |
| F-12e Modelo según la task (ola 4) | ✅ | #42 | | | |
| F-12f Review que corrige, plantilla Rápido y limpieza (ola 4) | ✅ | #55 | | | |
| F-18a Proyectos y threads (fase 4b) | ✅ | #45 | | | Modelo corregido en F-18g |
| F-18b Threads y tablero en la app (fase 4b) | ✅ | #45 | | | Pantallas corregidas en F-18h |
| F-18c Workflow por proyecto y tamaños de task (fase 4b) | ✅ | #60 | | | Falta probarla con un agente real |
| F-18d Una sola instancia para probar (fase 4b) | ✅ | #46 | | | |
| F-18e Review mientras se desarrolla (fase 4b) | ⬜ | | | | |
| F-18f Varios developers con un líder (fase 4b) | ⬜ | | | | |
| F-18g Repos en el proyecto y sesiones con varias tasks (fase 4b) | ✅ | #48 | | | |
| F-18h Sesiones y su tablero en la app (fase 4b) | ✅ | #49 | | | |
| F-16a Backlog y olas (fase 4b) | ✅ | #53, #55 | | |  |
| F-16b Orquestador y aprobación de la división (fase 4b) | ✅ | #54, #55 | | | Falta probarlo con un agente real |
| F-16d Integración de la sesión (fase 4b) | 🟡 | #56, #55, #58 | | | #58 sumó la recuperación de merges interrumpidos, el rollback entre repos y la re-verificación de las suites. Faltan PR por task, reglas para lockfiles y tipos generados, y reabrir la task con un problema |
| F-16c Planificador de ejecución de la sesión (fase 4b) | 🟡 | #56, #55, #58 | | | Faltan pruebas de reinicio y un límite propio de tasks en paralelo |
| F-18i Pedido clasificado y plan en el chat (fase 4b) | 🟡 | #64, #65, #80 | | | Se puede cambiar la clasificación y el consejo desde el plan, con su evento (`thread.plan_classify`, `thread.plan_advise`); falta probarlo con un agente real |
| F-18j El chat clasifica y hace la task sola (fase 4b) | 🟡 | #70, #74, #73 | | | Hecho: `prompts/intake.md` con marcadores, la task sola se hace en la branch actual sin worktree ni tarjeta de plan, aviso de cambios sin commitear, y la sesión de un proyecto escribe en todos sus repos (#74). #73 suma las filas de trabajo y los archivos editados en el chat. La espera de la respuesta sobre cambios sin commitear se guarda en SQLite (migración 0025) y sobrevive a un reinicio de `kernd`; se borra al responder o al borrar la sesión. Escritos pero **no corridos**: los tests con provider falso de AC-1, AC-2 y AC-3 y de la espera persistida (`crates/kernd/tests/f18j_solo_task.rs`). Faltan: correr esos tests, que la respuesta sobre cambios sin commitear la lee el agente, y probarlo con un agente real |
| F-18k Contexto, memoria y notas del proyecto (fase 4b) | 🟡 | | | | Hecho: migración 0026, métodos `project.*` de conocimiento, instrucciones del chat con contexto, memorias y notas compartidas, propuestas por marcador y la sección en la pantalla del proyecto. Tests del store y del parser corridos. **Falta:** que una sesión ya abierta vea los cambios (solo las nuevas los leen), probarlo con un agente real y un test del chat con provider falso |
| F-18l El plan crece con el pedido (fase 4b) | 🟡 | #88 | | | Hecho: preguntas del agente en el chat con botones de opciones, la tarjeta y el plan solo existen con tasks, aprobación con un botón desde la tarjeta de un feature chico, propuesta de workflow (ruta y excepciones) validada por el engine y aplicada al arrancar las tasks. Escritos pero **no corridos**: tests de `workflow_proposal`, de `splitReplyOptions`, ajustes de `chat_rpc.rs` y `tests/playwright/f18k-plan-scales.pw.ts`. Faltan: correrlos y probarlo con un agente real (que pregunte bien y que el Orquestador elija bien la ruta) |
| F-18n El workflow es del proyecto y los pasos tienen reglas (fase 4b) | 🟡 | | | | Hecho: la task ya no tiene editor de workflow ni línea de tiempo (muestra una etiqueta de estado y un botón «Empezar» con el workflow del proyecto); `WorkflowEditor` queda en los ajustes del proyecto con reglas y plantilla de branch por paso; reglas por paso inyectadas en el agente (garantías de Kern fijas, validadas en el YAML), editables desde el plan solo para esa feature (`thread.plan_rules`) o guardadas en el proyecto (`thread.plan_save_workflow`); branch `feat/{task}` por defecto con sufijo si choca; título y cuerpo del PR escritos por un agente según las reglas del paso de review/PR (sin línea de atribución); `acceptEdits` también para Developer y review-fix en su worktree; el orquestador propone el workflow (con reglas) antes de las tasks y se confirma todo junto. Escritos pero **no corridos**: `workflow_step_rules.rs`, tests de `workflow_proposal` y `claude.rs`, el de ramas en `crates/git/tests/worktree.rs`, `builder-ui.test.tsx` y `tests/playwright/f19-workflow-rules.pw.ts`. Faltan: correrlos y probarlo con un agente real (reglas de PR, nombres de branch) |
| F-18o Un escritor no sale de su worktree; el plan vive en el chat | 🟡 | | | | Hecho: `Bash` ya no se aprueba solo si el agente no tiene perfil de sandbox (`lets_writer_work_unasked`); los prompts del Developer reescriben rutas del checkout original al worktree y le dicen dónde trabaja (`worktree_paths.rs`); el plan es un mensaje al final del historial (scrollea con el chat, ancho completo), queda como «Aprobado» con progreso, muestra los pasos del workflow con sus reglas y abre el tablero al aprobarse; la migración 0028 y `approve_brief_for_start` cierran/evitan la aprobación «Elegir workflow» en sesiones con chat. Escritos pero **no corridos** (tests en `claude.rs`, `filesystem_sandbox.rs`, `worktree_paths.rs`). Faltan: causa real de la escritura fuera del worktree sin confirmar; rama/PR por paso en el mensaje del plan; panel lateral con tablero a pantalla completa, workflow, contexto y memoria; Playwright |
| F-18m El plan se lee y se conversa en el chat (fase 4b) | 🟡 | | | | Hecho: la tarjeta muestra el plan como texto con versiones anteriores colapsadas, la aprobación por chat decidida en `kernd` (`kern_core::is_plan_approval`) y el plan en pantalla solo para planes grandes. Escritos pero **no corridos**: tests de `is_plan_approval` y de `tests/playwright/f18k-plan-scales.pw.ts`. **Falta:** un test de `kernd` para la aprobación por chat, correr todo y probarlo con un agente real |
| F-16e La fábrica en la app (fase 4b) | ⬜ | | | | |
| F-15a Catálogo de modelos y cuota (ola 5) | 🟡 | | | | Hecho, todo en `crates/core` sin IO: `task_traits` (tipo y riesgo de una task, con mensaje claro si el valor no existe), `model_catalog` (catálogo incorporado, ajustes del usuario y cruce con lo instalado y logueado) y `quota` (consumo en la ventana, último límite y reset, marcado como estimado si el provider no lo informa). El plan acepta `zone`, `kind` y `risk` por task y `prompts/architect.md` los pide; los planes anteriores siguen siendo válidos. Tests de AC-1, AC-2 y AC-3 corridos. **Falta:** alimentar la cuota con los eventos `usage` y los límites reales del engine, cruzar el catálogo con `providers.list` en `kernd` y guardar y editar los ajustes del catálogo por workspace (en core solo existe `with_overrides`) |
| F-15b Asignador de modelos y reglas de gobierno (ola 6) | ⬜ | | | | |
| F-15c Historial de rendimiento (ola 7) | ⬜ | | | | |
| F-15d Gobierno en la app (ola 8) | ⬜ | | | | |
| F-17 Firma, notarización y primera versión pública (deploy) | ⬜ | | | | |

### Hitos

| Hito | Después de | Qué se puede hacer |
|---|---|---|
| **H1: instalable** | F-06 | Instalar `Kern.dmg` y ver la app conectada a `kernd`. |
| **H2: Builder por API** | F-12b y F-12c | Una feature completa de punta a punta, controlada por API y tests. |
| **H3: Builder en la app** | F-13d | Chat con agentes, crear una feature, Setter, workflow, ejecución, inbox y entrega desde la app. |
| **H4: MVP y release** | todas las de la ola 4, más F-14a a F-14c | Todo lo anterior más diff, terminal, browser y sistema, con release y auto-actualización (firma ad-hoc, para uso interno). |
| **H4b: Fábrica** | F-16e | Pedir algo grande en una sesión, confirmar el backlog y recibir cada etapa integrada y probada, con una sola aprobación de entrega. No espera a H4. |
| **H4c: Fábrica más rápida** | F-18c y F-18e | Review mientras se desarrolla, workflow por proyecto y un recorrido corto para las tasks chicas. |
| **H5: Gobierno** | F-15d | Kern recomienda modelo por tarea con reglas, cuota, presupuesto e historial, explica cada decisión y, si lo activás, aplica solo en tareas de riesgo bajo. |
| **H6: Equipo de developers** | F-18f | Varios developers en una misma task, con un líder. Puede llegar antes que H5. |
| **H7: Deploy** | F-17 | Kern firmado y notarizado: cualquiera lo instala sin advertencias y se actualiza solo. |

A partir de **H3** se puede empezar a construir Kern App **con Kern App** en vez de con Kern terminal.
