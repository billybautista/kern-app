# Protocolo app ↔ kernd

La API entre Kern.app y `kernd` es **JSON-RPC 2.0 sobre WebSocket**. El contrato vive solo en `crates/protocol`; los tipos TypeScript de `packages/protocol-ts` se **generan** de ahí y no se editan a mano (`packages/protocol-ts/src/generated.ts` lleva el encabezado `@generated`).

## Transporte

- WebSocket en `ws://127.0.0.1:<puerto>/ws`, solo en loopback. El puerto lo informa la línea `ready` que `kernd` imprime en stdout.
- La conexión se autentica **antes** del upgrade con el token, ya sea como `Authorization: Bearer <token>` o como `?token=<token>`. Sin token o con uno incorrecto la respuesta es HTTP 401 y no hay WebSocket. El token nunca viaja en mensajes del protocolo.
- Solo se usan frames de texto con un objeto JSON por frame. Un frame binario responde `-32700` con `id: null`.
- `GET /health` no pide autenticación y devuelve `{"status":"ok","version":"<kernd>"}`.
- Ante SIGTERM/SIGINT `kernd` cierra los sockets con el código 1001 (`shutting down`) y sale con código 0.

## Un `kernd` por carpeta de datos

`kernd` toma un lock exclusivo (`kernd.lock`) en su carpeta de datos antes de abrir la base o tocar cualquier otra cosa, y lo conserva mientras vive; el sistema lo suelta si el proceso muere. Ya escuchando, escribe `kernd-endpoint.json` (`{port, token, pid, version}`, modo 0600 desde su creación, de forma atómica) y lo borra al cerrar limpio. El token no se imprime ni se loguea.

Si el lock está tomado, el segundo `kernd` imprime una sola línea `{"alreadyRunning":true,"version":"<la suya>","endpointFile":"<ruta>"}`, sale con el código **75** y no cambia nada. Los clientes (la app y `kern`) leen el archivo de endpoint y se conectan al que ya corre.

`--exit-when-idle` hace que `kernd` termine tras 10 minutos sin clientes conectados ni features en ejecución o en cola (una feature que espera al usuario o está en pausa no cuenta). Un cliente conectado lo mantiene vivo.

## Handshake y versión

`PROTOCOL_VERSION` es una constante entera en `crates/protocol` (hoy `1`) y también se exporta a TypeScript. Cliente y servidor tienen que coincidir **exactamente**; no hay negociación de rangos.

El primer pedido de cada conexión debe ser `handshake`:

```json
{"jsonrpc":"2.0","id":0,"method":"handshake","params":{"protocolVersion":1,"client":{"name":"kern-app","version":"0.1.0"}}}
```

`client` es opcional. Respuesta exitosa:

```json
{"jsonrpc":"2.0","id":0,"result":{"protocolVersion":1,"serverVersion":"0.1.0"}}
```

- Si la versión no coincide, `kernd` responde el error `-32001` con `data: {"supportedVersion":1,"receivedVersion":<n>}` y cierra el socket con el código 1008 (`protocol version mismatch`).
- Cualquier otro pedido antes de un handshake exitoso recibe `-32000` y la conexión sigue abierta.
- Un segundo `handshake` en la misma conexión recibe `-32002`.
- Un `handshake` con `params` inválidos (falta `protocolVersion`, no es un entero ≥ 0) recibe `-32602` y **no** cuenta como handshake.

## Sobres

Todo mensaje lleva `"jsonrpc":"2.0"`.

Pedido (cliente → servidor):

```json
{"jsonrpc":"2.0","id":1,"method":"system.info","params":{}}
```

Respuesta exitosa (nunca lleva `error`):

```json
{"jsonrpc":"2.0","id":1,"result":{"version":"0.1.0","protocolVersion":1,"dataDir":"/…/app.kern.desktop","logsDir":"/…/app.kern.desktop/logs"}}
```

Respuesta de error (nunca lleva `result`; `data` es opcional):

```json
{"jsonrpc":"2.0","id":1,"error":{"code":-32601,"message":"unknown method: nope"}}
```

Aviso del servidor (sin `id`, nadie lo responde):

```json
{"jsonrpc":"2.0","method":"system.log","params":{"level":"info","message":"…","target":"kernd","timestamp":"2026-12-02T16:38:00Z"}}
```

Los campos JSON van en camelCase. Los nombres de método van en minúscula con punto (`system.info`). No hay pedidos por lotes (batch): un array recibe un único `-32600` con `id: null`.

## Ids

- El `id` es un **entero** o un **string** y `kernd` lo devuelve tal cual. `0` y `""` son ids válidos.
- Los **floats** (incluido `1.0`), los booleanos, `null`, los objetos y los arrays **no** son ids válidos: el pedido se responde con `-32600` e `id: null`. Los enteros fuera del rango de `i64` tampoco.
- Si el id no se puede determinar (JSON inválido, frame binario, estructura inválida) la respuesta de error lleva `id: null`.
- En TypeScript el id es `number | string`.

## Notificaciones del cliente

Un mensaje del cliente **sin `id`** es una notificación JSON-RPC y `kernd` no lo responde, aunque el método no exista o todavía no haya handshake. Ningún método actual está pensado como notificación del cliente. Un mensaje sin `id` pero estructuralmente inválido (por ejemplo sin `jsonrpc`) sí recibe `-32600`.

## Códigos de error

El error común es `{code, message, data?}`. `code` es un entero, `message` es legible y va en inglés (no se muestra traducido al usuario), y ningún mensaje incluye el token, la URL ni los headers. Los códigos están en `crates/protocol/src/error.rs` (`ErrorCode`) y se exportan a TypeScript como la constante `ErrorCode`.

| Código | Nombre | Cuándo |
| --- | --- | --- |
| -32700 | `ParseError` | JSON inválido o frame binario (`id: null`) |
| -32600 | `InvalidRequest` | Estructura inválida, falta `jsonrpc:"2.0"`, `method` no es string, id inválido, batch |
| -32601 | `MethodNotFound` | Método desconocido (después del handshake) |
| -32602 | `InvalidParams` | Params de tipo incorrecto, o tema inválido |
| -32603 | `InternalError` | Falló la serialización de la respuesta |
| -32000 | `HandshakeRequired` | Pedido distinto de `handshake` antes del handshake |
| -32001 | `ProtocolVersionMismatch` | La versión de protocolo no coincide (el socket se cierra con 1008) |
| -32002 | `HandshakeAlreadyCompleted` | Segundo `handshake` en la misma conexión |
| -32003 | `NotFound` | Workspace, repositorio o entidad inexistente |
| -32004 | `AlreadyExists` | Ya existe una entidad con el mismo nombre o ruta |
| -32005 | `InvalidPath` | Ruta ausente, inválida o que no es un directorio |
| -32006 | `InvalidState` | La entidad está en un estado que rechaza la operación (p. ej. Human Task ya resuelta o cancelada) |
| -32007 | `ChatBusy` | El chat ya tiene un turno en ejecución (usar `chat.steer` en lugar de `chat.send`) |
| -32008 | `WorkflowInvalid` | El workflow YAML falló la validación de sintaxis, esquema o garantías (`data.errors` detalla cada error) |
| -32009 | `FeatureNotReady` | La feature todavía no cumple las precondiciones para la transición (p. ej. `feature.start` sin brief, o con preguntas pendientes) |
| -32010 | `BriefVersionStale` | `feature.brief_approve` apuntó a una versión anterior a la última del brief |

Los códigos propios de Kern van en el rango de servidor `-32000..-32099`.

## Temas

`subscribe` y `unsubscribe` trabajan con temas. Los temas válidos son `system`, `feature:<id>` y `chat:<id>` con `<id>` no vacío (`feature:abc`, `chat:abc`). Cualquier otro valor (`""`, `feature:`, `chat:`, `otro`) da `-32602`. En TypeScript un tema es un `string`.

`kernd` registra los temas por conexión. Las dos operaciones son idempotentes: suscribirse dos veces o desuscribirse de un tema no suscripto no es un error. Cuando un aviso se publica en varios temas a la vez (por ejemplo `system` y `feature:<id>`), `kernd` deduplica la entrega para cada conexión suscripta a ambos.

## Mensajes

Los nombres están en `crates/protocol/src/methods.rs` y `notifications.rs`, y en TypeScript en `METHODS`, `MethodMap`, `NOTIFICATIONS` y `NotificationMap`.

| Método | Params | Result |
| --- | --- | --- |
| `handshake` | `{protocolVersion, client?: {name, version}}` | `{protocolVersion, serverVersion}` |
| `ping` | ausentes, `null` o `{}` | `"pong"` |
| `system.info` | ausentes, `null` o `{}` | `{version, protocolVersion, dataDir, logsDir}` |
| `diagnostics.get` | ausentes, `null` o `{appVersion?}` | `{appVersion?, kerndVersion, protocolVersion, schemaVersion, os, arch, dataDir, logsDir, worktreesDir, providers, providersCheckedAt?, featureCounts}` (sin títulos, textos ni rutas de repos; no corre chequeos nuevos) |
| `diagnostics.export` | ausentes, `null` o `{appVersion?}` | `{path, bytes}` (un `.txt` 0600 en `<dataDir>/diagnostics`, con el final de los logs, redactado) |
| `subscribe` | `{topic}` | `{topics}` (los temas de la conexión, ordenados) |
| `unsubscribe` | `{topic}` | `{topics}` |
| `workspace.detect` | `{rootPath}` | `{rootPath, repositories: DetectedRepository[]}` (previsualiza sin persistir) |
| `workspace.create` | `{name, rootPath?, repositories?}` | `WorkspaceDetail` |
| `workspace.list` | ausentes, `null` o `{}` | `{workspaces: WorkspaceSummary[]}` |
| `workspace.get` | `{id}` | `WorkspaceDetail` |
| `workspace.update` | `{id, name?, rootPath?, repositories?, agentIdleTimeoutSeconds?}` | `WorkspaceDetail` (ver Actividad en vivo) |
| `repo.add` | `{workspaceId, projectId?, path, name?, stack?, packageManager?, commands?, port?, envFiles?}` | `RepositoryConfig` |
| `repo.remove` | `{workspaceId, repoId}` | `{workspaceId, repoId, removed}` |
| `repo.clone` | `{workspaceId, projectId?, url, parentDir, name?}` | repository |
| `repo.branches` | `{repoId}` | `{current?, branches[], dirty}` |
| `repo.switch_branch` | `{repoId, branch, create}` | `{current?, branches[], dirty}` |
| `inbox.list` | ausentes, `null`, `{}` o `{workspaceId?, featureId?}` | `{tasks: HumanTaskItem[]}` (pendientes, de la más vieja a la más nueva) |
| `task.get` | `{id}` | `HumanTaskItem` |
| `task.respond` | `{id, selectedOption?, text?, data?}` | `{task: HumanTaskItem, featureStatus, remainingPendingTasks}` |
| `providers.list` | ausentes, `null` o `{}` | `{providers: ProviderInfo[], cached, checkedAt, expiresAt}` |
| `providers.refresh` | ausentes, `null` o `{}` | `{providers: ProviderInfo[], changed, checkedAt, expiresAt}` |
| `chat.create` | `{workspaceId?, repoId?, provider, model?, permission: "read_only"\|"write_checkout"\|"write_worktree", title?}` | `ChatSummary` |
| `chat.send` | `{chatId, text}` | `{messageId, turnId}` (error `ChatBusy` si hay un turno en curso) |
| `chat.steer` | `{chatId, text}` | `{messageId, delivery: "steered"\|"queued"}` |
| `chat.interrupt` | `{chatId}` | `{}` |
| `chat.respond` | `{chatId, requestId, decision: "allow"\|"deny", text?}` | `{}` |
| `chat.list` | `{workspaceId?, includeArchived?}` | `{chats: ChatSummary[]}` |
| `chat.get` | `{chatId, beforeSeq?, limit?}` | `{chat: ChatSummary, messages: ChatMessage[], nextBeforeSeq?}` |
| `chat.archive` | `{chatId}` | `ChatSummary` |
| `chat.changes` | `{chatId}` | `{branch?, additions, deletions, files: [{path, additions, deletions}]}`: lo que difiere de `HEAD` en los repos del proyecto del chat (con varios repos, la ruta lleva la carpeta del repo), leído de `git`. Vacío si el chat no tiene repo |
| `workflow.templates` | `{repoId?}` | `{templates: WorkflowTemplateInfo[]}` |
| `workflow.validate` | `{yaml, workspaceId?}` | `{valid, errors: WorkflowIssue[], summary?: WorkflowSummary}` |
| `workflow.save_template` | `{repoId, name, yaml, overwrite?}` | `WorkflowTemplateInfo` |
| `feature.create` | `{workspaceId, title, description, attachments?}` | `FeatureDetail` |
| `feature.apply_workflow` | `{featureId, yaml?, templateId?}` (exactamente uno) | `FeatureDetail` |
| `feature.start` | `{featureId}` | `FeatureDetail` |
| `feature.set_size` | `{featureId, briefVersion, size: "small"\|"normal"\|"large"}` (solo antes de empezar; `BriefVersionStale` si el brief cambió) | `FeatureDetail` |
| `feature.pause` | `{featureId}` | `FeatureDetail` |
| `feature.resume` | `{featureId}` | `FeatureDetail` |
| `feature.cancel` | `{featureId, reason?}` | `FeatureDetail` |
| `feature.get` | `{featureId}` | `FeatureDetail` |
| `feature.list` | `{workspaceId}` | `{features: FeatureSummary[]}` |
| `feature.brief` | `{featureId, version?}` | `BriefVersion` |
| `feature.brief_versions` | `{featureId}` | `{versions: BriefVersion[]}` |
| `feature.brief_message` | `{featureId, text}` | `{accepted: true}` |
| `feature.brief_approve` | `{featureId, version}` | `BriefVersion` |
| `feature.findings` | `{featureId}` | `{featureId, findings}` |
| `feature.report` | `{featureId}` | reporte de ejecución, con uso por rol (`usageByAgent`) y por task (`usageByTask`) |
| `feature.confirm_manual` | `{featureId, revision}` | `FeatureDetail` |
| `feature.reject_criterion` | `{featureId, revision, criterionId, reason}` | `FeatureDetail` |
| `feature.request_change` | `{featureId, revision, description, repoId?}` | `FeatureDetail` |
| `feature.complete_as_is` | `{featureId, revision, reason}` | `FeatureDetail` |
| `feature.reopen` | `{featureId, revision, reason}` | `FeatureDetail` |
| `feature.planned_tasks` | `{featureId}` | `{tasks: FeatureTaskInfo[]}` (las tasks del último plan, también antes de aprobarlo) |
| `feature.set_task_model` | `{featureId, repoId, taskId, provider?, model?}` | `{task: FeatureTaskInfo, appliesToNextAttempt, message}` |
| `settings.queue_limits.get` | ausentes, `null` o `{}` | `{current, recommended, customized, max}` (cada uno `{agents, heavy}` salvo `customized`) |
| `settings.queue_limits.set` | `{agents?, heavy?, reset?}` | igual que `settings.queue_limits.get` |
| `project.create` | `{workspaceId, name, goal?, repoIds?}` (sin `repoIds`, todos los repos del workspace) | `ProjectInfo` |
| `project.list` | `{workspaceId}` | `{projects: ProjectInfo[]}` ("General" primero) |
| `project.update` | `{projectId, name?, goal?, repoIds?, workflowYaml?}` (`goal` vacío lo borra; `repoIds` reemplaza la lista; `workflowYaml` vacío vuelve a "completo" y uno inválido es `WorkflowInvalid` sin cambiar nada) | `ProjectInfo` |
| `project.delete` | `{projectId}` | `{movedThreads}` |
| `project.knowledge` | `{projectId}` | `{context, notes[], memories[]}` |
| `project.context.set` | `{projectId, context}` | knowledge |
| `project.note.save` | `{projectId, noteId?, title, body, shared}` | knowledge |
| `project.note.delete` | `{noteId}` | knowledge |
| `project.memory.add` | `{projectId, text}` | knowledge |
| `project.memory.decide` | `{memoryId, accept}` | knowledge |
| `thread.create` | `{projectId, repoId?, provider, model?, permission, title?}` | `ThreadInfo` |
| `thread.list` | `{projectId, includeArchived?}` | `{threads: ThreadInfo[]}` (el usado más recientemente primero) |
| `thread.board` | `{threadId}` | `{cards: BoardCard[]}` (las tasks del thread, en orden) |
| `thread.backlog` | `{threadId}` | `{backlog?: Backlog}` (la última versión) |
| `thread.backlog_save` | `{threadId, items}` | `Backlog` (versión nueva) |
| `thread.waves` | `{threadId}` | `{waves: string[][], criticalPath, held}` |
| `thread.backlog_message` | `{threadId, message?, splitFeatureId?}` | `{started}` (el orquestador sigue en segundo plano) |
| `thread.backlog_versions` | `{threadId}` | `{versions: Backlog[], running, error?}` |
| `thread.backlog_approve` | `{threadId, version}` | `Backlog` (con el `featureId` de las tasks creadas) |
| `thread.plan_classify` | `{threadId, version, kind}` | `Backlog` (versión nueva, con `edit`) |
| `thread.plan_advise` | `{threadId, version, step, provider, model?}` | `Backlog` (versión nueva, con `edit`) |
| `thread.plan_rules` | `{threadId, version, step, rules}` | `Backlog` (versión nueva, con `edit` `{type: "ruled", step}`) |
| `thread.plan_save_workflow` | `{threadId, version}` | `Backlog` (el mismo; escribe el plan en el workflow del proyecto) |
| `thread.delivery_get` | `{threadId}` | `StageDelivery` |
| `thread.delivery_verify` | `{threadId}` | `StageDelivery` (inicia verificación en segundo plano) |
| `thread.delivery_approve` | `{threadId, heads, verified}` | `StageDelivery` (con los `prs`) |
| `thread.delivery_reject` | `{threadId, key, note}` | `StageDelivery` (con la task de corrección) |
| `thread.move` | `{threadId, projectId}` | `ThreadInfo` |
| `thread.create_task` | `{threadId?, projectId?, title, description, attachments?}` (exactamente uno de los dos ids) | `{thread: ThreadInfo, featureId}` |
| `worktrees.list` | `{workspaceId}` | `{worktrees: WorktreeUsageInfo[], totalBytes, removed}` (los que siguen en disco, el más pesado primero) |
| `worktrees.cleanup` | `{workspaceId}` | igual; antes borra lo ya entregado y `removed` dice cuántos fueron |
| `git.diff` | `{workspaceId, featureId, repoId, source: feature\|last_step\|uncommitted, knownVersion?}` | `{source, version, unchanged, files: DiffFileInfo[]}`; cada archivo trae `original` y `modified` (vacíos si es binario o `truncated`). Sin secretos. Con `knownVersion` igual a la actual vuelve `unchanged` y sin archivos |
| `files.tree` | `{workspaceId, repoId, featureId?, knownVersion?}` | `{version, unchanged, paths, truncated}` (lo que git conoce o agregaría; sin ignorados) |
| `files.read` | `{workspaceId, repoId, featureId?, path}` | `{path, kind: text\|markdown\|image\|pdf\|unsupported, size, content, mime?}`; imagen y PDF en base64. Rechaza rutas fuera del worktree y archivos que parecen secretos |

Los params siempre son un objeto con nombre: un array se rechaza con `-32602`.

### Proyectos, threads y tablero (F-18a y F-18g)

En la API una task sigue siendo una `feature` y una sesión es un `thread`.

- **Proyectos.** Cada workspace tiene un proyecto "General" (`isGeneral`), que no se borra. Borrar otro pasa sus threads y sus repos a "General"; con tasks en curso responde `InvalidState`.
- **Repos del proyecto.** `ProjectInfo.repoIds` son los únicos repos que ven sus chats y sus tasks: el Setter, los workflows y los worktrees. Un repo puede estar en varios proyectos del mismo workspace. `repo.add` con `projectId` lo agrega a ese proyecto y sin él a "General". Abrir un thread con un repo de otro proyecto, o moverlo a un proyecto que no tiene el repo de su chat, es `-32602`. Una task conserva los repos en los que ya trabaja aunque el proyecto los saque. Si el proyecto saca un repo del brief antes de empezar, `feature.start` falla y dice cuál.
- **Threads.** Un thread tiene una conversación (`chatId`) y las tasks que haga falta (`features`, en orden). Puede faltar cualquiera de las dos. Los mensajes siguen yendo por `chat.*` y la task por `feature.*`. `chat.create` y `feature.create` crean su thread en "General"; un chat sin workspace no tiene thread. Mover un thread a un proyecto de otro workspace es un error, y mover uno con una task empezada es `InvalidState`.
- **`thread.create_task`.** Con `threadId`, la task queda en ese thread, después de las otras, y el Setter recibe la conversación hasta ese momento, redactada y con los mensajes más nuevos si es muy larga. Con `projectId`, crea un thread nuevo.
- **`thread.board`.** Cada `BoardCard` trae `column` (`todo`, `in_progress`, `review`, `done`) y `waitingFor?` (`user`, `agent_slot`, `heavy_slot`, `usage_limit`, `paused`, `blocked`, `interrupted`, `failed`), que salen de lo que `kernd` registró. Una task está en `todo` hasta que la toma un agente después del brief, en `review` después del último paso que escribe código y en `done` al completarse. Las canceladas no aparecen. No hay avisos nuevos: el tablero se vuelve a pedir con `feature.updated` y `system.activity_changed`.

### Backlog y olas (F-16a)

Cada sesión puede tener un backlog versionado. Cada `BacklogItem` trae `key`, `title`, `summary`, `criteria`, `zones` (`{repo, paths}`, sin rutas es todo el repo), `dependsOn`, `size`, `stage?` y `featureId?` (la task de la sesión que lo hace).

- **`thread.backlog_save`** rechaza con `-32602`: identificadores vacíos o repetidos, dependencias inexistentes o en círculo, tasks sin zona o con un repo que no es del proyecto, y un `featureId` de otra sesión.
- **`thread.waves`** se calcula al pedirlo con el estado de las tasks. Una ola reúne tasks sin dependencias pendientes y con zonas que no se pisan. Las completadas salen; las bloqueadas, fallidas o canceladas van en `held` junto con lo que depende de ellas.

### Orquestador y confirmación (F-16b)

El orquestador es un agente de solo lectura, con el proveedor de la sesión. Propone una versión del backlog con `summary`, `stages`, las tasks y una propuesta de `workflow`. No hace preguntas: las hace el agente del chat antes de llamarlo (ver "Preguntas en el chat").

- Arranca con `thread.backlog_message`, o solo cuando la respuesta del chat trae la línea `[[kern:tasks]]` (varias tasks o etapas). El agente de la sesión clasifica el pedido con `prompts/intake.md`. El renderer oculta los marcadores.
- **Task sola (F-18j).** La respuesta trae `[[kern:task]]` y el agente no cambia archivos en ese turno. Si el chat tiene repo con permiso de escritura, `kernd` mira `git status` de todos los repos del proyecto: limpio, encola un mensaje `[kern:proceed]` y el chat la hace directo en la branch actual, sin workflow, sin worktree y sin Orquestador. Con cambios sin commitear, escribe un aviso y espera la respuesta del usuario, que el agente recibe con el prefijo `[kern:uncommitted]`; sin confirmar no cambia nada. Si el chat no tiene repo o es de solo lectura, el pedido va al Orquestador como antes. Una sesión de un proyecto tiene permiso de escritura sobre todos los repos del proyecto y arranca en el primero. Un marcador mal escrito no hace nada.
- Kern valida la propuesta, parte las tasks que pasan el máximo de criterios del workspace (6) y no cambia las ya creadas.
- **Clasificación (F-18i):** cada versión trae `kind`: `task` (una sola task), `set` (varias) o `stages` (etapas). Lo deriva Kern de la propuesta.
- **Una task arranca sola.** Si la primera propuesta es una sola task, sin etapas, Kern la confirma él mismo y el planificador la arranca. Un cambio pedido después, o una pregunta abierta, sigue esperando al usuario.
- **Preguntas en el chat (F-18l).** Lo que falta saber lo pregunta el agente del chat como un mensaje más y sin marcador, así que no arranca nada. Si la pregunta tiene pocas respuestas claras, el mensaje termina con una línea `[[kern:options: una | otra | otra]]` (hasta 4): el renderer la oculta y muestra un botón por opción, que envía el texto como mensaje del usuario. Con la respuesta, el agente termina con `[[kern:tasks]]` y recién ahí corre el Orquestador. `questions` queda en `Backlog` por compatibilidad y viaja siempre vacío.
- **Workflow propuesto (F-18l).** El orquestador propone `route` (`short`: Developer, checks y review, sin arquitectura; `full`: el workflow del proyecto) con su motivo, y solo los pasos cuyo agente o modelo conviene cambiar. Kern valida en código: la ruta `short` solo existe si el proyecto no escribió su propio workflow y nunca en etapas; un paso desconocido, un proveedor no instalado o sin sesión, o un modelo que el proveedor no ofrece se descartan y el paso corre como dice el proyecto. La cuota no se valida porque los proveedores no la informan. `Backlog.route` y `routeReason` guardan lo que quedó; `advice` lista **solo las excepciones** respecto del workflow del proyecto (paso, agente, proveedor, modelo y el motivo en `note`); sin excepciones va vacío. Se propone en la fase `workflow` (o en la de entender, cuando un pedido chico y claro salta las fases y llega directo con sus tasks; así el feature chico queda en una tarjeta con un solo botón); la fase de tasks conserva lo que el usuario confirmó. Al confirmar, la ruta y las excepciones se aplican al workflow con el que arranca cada task del plan.
- **El plan en el chat (F-18m).** El renderer muestra cada versión del backlog como texto en la conversación (entendimiento, tasks con una línea, ruta y excepciones); la última lleva "Aprobar y empezar" y las anteriores quedan colapsadas. Un cambio se pide hablando: el agente del chat responde y termina con `[[kern:tasks]]`, y el Orquestador arma la versión siguiente con toda la conversación. Confirmar también se puede diciendo "dale", "aprobado" o "empezá": al enviar un mensaje, `kernd` (`kern_core::is_plan_approval`) mira si es un mensaje corto hecho solo de palabras de aprobación y, si hay un plan esperando y el Orquestador no trabaja, llama a la misma aprobación que `thread.backlog_approve` (confirma la fase que toca, igual que el botón). Una frase que además pide un cambio no aprueba. Al agente le llega el mensaje con el prefijo `[kern:approved]` para que conteste en una frase. "Ver plan" y "Pantalla grande" solo se ofrecen con más de 4 tasks o con etapas.
- **Cambios desde el plan (F-18i).** `thread.plan_classify` y `thread.plan_advise` crean una versión nueva del backlog (evento y estado en una sola transacción) y la anotan en `edit`: `{type: "classified", from, to}` o `{type: "advised", step, provider, model?}`. Piden la última versión sin confirmar y sin el orquestador trabajando; si no, rechazan (versión vieja, plan confirmado u orquestador ocupado). `plan_classify` a `task` junta las tasks en una (criterios y zonas sumados, el mayor tamaño); a `set` quita las etapas y fija el conjunto aunque quede una sola task; `stages` no se puede elegir porque las propone el orquestador. Con tasks ya creadas no se puede reclasificar. `plan_advise` cambia proveedor y modelo de un paso agente de la ruta del plan (el proveedor debe ser conocido; sin `model` queda el predeterminado). Si la elección coincide con el workflow del proyecto, la excepción se quita. Queda guardado en el plan y se aplica a sus tasks: no cambia el workflow del proyecto.

- **Reglas por paso (F-18m).** Cada paso del workflow lleva `rules` (texto libre, hasta 20 reglas de 600 caracteres) que el engine inyecta en las instrucciones del agente de ese paso, antes de las garantías de Kern, que siempre van al final y fijas. En el YAML: `rules:` en el paso (agente o `kern: pull_request`) y `branch:` (plantilla con `{task}`, solo en pasos de agente; por defecto `feat/{task}`). `StepAdvice` suma `rules` y `Backlog.workflowSteps` lista los pasos del plan con las reglas del proyecto. `thread.plan_rules` cambia las reglas de un paso solo para esa feature (vacío vuelve a las del proyecto) y `thread.plan_save_workflow` escribe agentes, modelos y reglas del plan en el workflow del proyecto (si el proyecto usaba el predeterminado, queda como propio con los ajustes de roles ya aplicados). Ambos piden la última versión sin confirmar. Ninguna regla puede desactivar una garantía: las claves bloqueadas se rechazan al validar el YAML y el texto de las garantías no es editable.
- **`thread.backlog_approve`** exige la última versión. Crea las tasks de la etapa que toca, con su brief aprobado, en "Por hacer". Nada empieza a correr.

### Ejecución e integración de una lista confirmada (F-16c y F-16d)

- **Arranque:** `kernd` revisa cada 3 s las sesiones con backlog confirmado y arranca, con el workflow propio de cada task o el de su proyecto (o "completo"), las tasks sin dependencias pendientes y con zonas libres, hasta el límite de agentes. Con 3 tasks esperando al usuario no arranca más. `thread.waves` trae en `queued` por qué espera cada una.
- **Aprobaciones:** el brief, el plan y la entrega de cada task se dan por hechos y el evento lleva `coveredByBacklog`. El plan o el diff que toca esquema de datos, permisos o pagos vuelve a pedir aprobación. Si el workflow no tiene `approval: plan`, el mismo control corre antes del primer agente que escribe (rechazar bloquea la task). Un workflow sin `kern: commit` no puede correr en un backlog.
- **Integración:** la task se commitea sin push y se mergea de a una a `kern/session-<id>`. Archivos fuera de la zona piden permiso, las migraciones repetidas se renumeran, y después de cada merge corren los checks y los tests. Si algo falla, la task vuelve a desarrollo con el log.
- **Entrega:** `thread.delivery_get` devuelve los commits integrados y marca la etapa lista cuando coinciden con la última corrida completa. `thread.delivery_verify` repite los checks sobre esos commits si falta una corrida vigente. `thread.delivery_approve` exige la verificación manual y publica los SHA verificados. `thread.delivery_reject` crea una task de corrección y conserva cualquier borrador pendiente.

### Workflow del proyecto y tamaños de task (F-18c)

- **Workflow.** `ProjectInfo.workflowYaml` es una copia del YAML elegido; falta si el proyecto usa "completo". Al empezar, una task usa el workflow propio (`feature.apply_workflow`), si no el del proyecto, si no "completo". En ese momento queda fijo con sus modelos: `feature.apply_workflow` con otro YAML responde `InvalidState`.
- **Tamaño.** El brief del Setter trae `suggestedSize`, `sizeReason` y `scopeRisks`; los briefs anteriores no los traen y siguen el recorrido de siempre. `FeatureDetail.size` es `{suggested?, reason?, chosen?, effective, promotionReasons, splitRequested}` y falta en las tasks sin tamaño y en las de un backlog.
- **Task de un plan.** No corre el Setter: Kern escribe el brief desde el Technical Plan confirmado y suma `featuresPlan` (el Features Plan de todo el pedido: `goal`, `scope`, `outOfScope`, `assumptions`) y `developerPlan` (los pasos para el developer que confirmó el usuario). El Arquitecto los sigue en vez de rediseñar. `PlanStepInfo.responsibility` trae qué hace el agente de cada paso, del workflow del proyecto.
- **Promoción.** Una task chica con `product_decision`, `schema_change`, `cross_repo_contract`, `permissions`, `payments`, `new_configuration`, o con criterios que necesitan la app (`services_required`) o prueba manual (`manual_criteria`), corre como `normal`. Publica un `feature.event` `taskSizePromoted` con `{from, to, reasonCodes, briefVersion}`, una vez por versión del brief.
- **`feature.start` sin brief aprobado** (tasks con tamaño). La pregunta del brief ofrece `start` y `revise`. Una `small` sin workflow propio aprueba el brief y corre el workflow corto: desarrollo, checks, review y aprobación de la entrega. Las demás arrancan planificando, solo con agentes de lectura.
- **Brief y plan juntos.** Kern abre una Human Task en el paso `brief_plan` con `approve`, `revise_brief` y `revise_plan` (los dos últimos con el cambio en `text`). `approve` cubre `approval: brief` y `approval: plan`. Un cambio en el plan conserva el brief; un cambio en el brief solo rehace el plan si cambian sus repos o criterios. Sin planner, el plan sale del brief. Una respuesta a una pareja vieja no autoriza a escribir.
- **Dividir.** `thread.backlog_message` con `splitFeatureId` pide un backlog que reemplaza a esa task sin empezar. Confirmar una versión posterior cancela la original; empezarla antes descarta el pedido.

### Modelo según la task, límites de uso y cola (F-12e)

- **`feature.planned_tasks`** lista las tasks del último plan en orden de ejecución, con lo que usará cada una. Sirve en la aprobación del plan, cuando todavía no existen las filas de tasks (se crean al empezar el Developer). Cada `FeatureTaskInfo` trae `provider`, `model?` (el efectivo para el próximo intento), `modelChosen` (lo eligió el usuario), `attempts` (turnos fallidos de la corrida actual), `escalated` (el próximo intento sube un tamaño) y `status` (`pending` si no empezó). `FeatureDetail.tasks` trae los mismos campos una vez que el Developer empezó.
- **`feature.set_task_model`** fija el provider y el modelo de una task que no terminó, o los borra si falta `provider`. `model` sin `provider` es `-32602`, igual que un provider que `kernd` no tiene. Sobre una task terminada responde `InvalidState` con "la task 'x' ya terminó: no se le puede cambiar el modelo". Sobre la que corre, `appliesToNextAttempt` es `true` y `message` lo dice: el intento en curso no cambia. La elección vale antes de aprobar el plan, sobrevive a reiniciar `kernd` y a volver a leer el mismo plan, y se descarta si llega un plan distinto. Si la task espera un límite de uso, la despierta. Publica `feature.updated`.
- **Elección del modelo.** Primero la del usuario; si no hay, el tamaño de la task en `models` del agente (`small`, `normal`, `delicate`); si ese tamaño no está, el provider y el modelo del agente. Se decide cuando la task empieza.
- **Reintento y subir de tamaño.** Un fallo común (`transient` o `agent`) reintenta la task en una sesión nueva con el error en el prompt. Tras dos fallos el tercer intento usa el modelo del tamaño de arriba, una sola vez, y deja un `feature.event` de tipo `escalation` con `payload: {stage: "task_model", repoId, stepId, taskId, from, to, size, attempts, reason}`. Si falla también, no hay tamaño de arriba o da el mismo modelo, el paso falla como antes. Una task con modelo elegido por el usuario no sube. No se reintenta una escritura fuera del área permitida, ni `environment`, `fatal` o `auth`.
- **Límite de uso.** Un fallo `rate_limit` no gasta intento ni ciclo. `kernd` recuerda en memoria hasta cuándo está limitado cada provider (`reset_at`; sin hora válida, 5 minutos que se duplican hasta 1 hora mientras se repite). El turno espera sin ocupar un lugar de la cola y la feature sigue `running`, como cuando espera en la cola. `FeatureDetail.limitWait` es `{provider, resetAt}` mientras espera, y `feature.updated` se publica al empezar y al terminar la espera. Pausar, cancelar o cambiar el modelo de la task cortan la espera. Vale también para los turnos sin tasks (Arquitecto, reviewers, Developer sin tasks).
- **`settings.queue_limits.get`/`set`** leen y cambian cuántos agentes (1 a 8) y cuántos trabajos pesados (1 a 4) corren a la vez, para todo `kernd`. `recommended` es lo que sale de la RAM del equipo; `customized` es `true` mientras haya valores guardados. `set` con `reset: true` vuelve a lo recomendado e ignora lo demás; un valor ausente conserva el actual; fuera de rango es `-32602`. Se aplica sin reiniciar: subir reparte lugares al instante y bajar nunca interrumpe lo que corre. Se guarda y se lee al arrancar.

### Review que corrige, uso por task y limpieza (F-12f)

- **`fixes: small`** en un paso de review deja un `feature.event` de tipo `review_fix` por repo, con lo que se corrigió o por qué se descartó.
- **Uso.** Cada fila de `usageByAgent` y de `usageByTask` trae tokens, costo, `executionMs` y `cycles`. Una task que no reporta un número lo omite.
- **Limpieza.** Un worktree se borra solo si su feature está completada, no tiene cambios sin commitear y un PR mergeado de su rama contiene su commit. La rama se conserva. `kernd` lo intenta al arrancar, cada 30 minutos y con `worktrees.cleanup`.

`system.info`: `version` es la versión de `kernd`; `dataDir` y `logsDir` son rutas absolutas y `logsDir` es `<dataDir>/logs`. Solo se sirve tras el token y el handshake.

| Aviso | Tema | Params |
| --- | --- | --- |
| `system.log` | `system` | `{level: "trace"\|"debug"\|"info"\|"warn"\|"error", message, target, timestamp}` (`timestamp` en RFC 3339, UTC; redactado) |
| `task.created` | `system`, `feature:<id>` | `{task: HumanTaskItem}` |
| `task.resolved` | `system`, `feature:<id>` | `{task: HumanTaskItem, featureStatus, remainingPendingTasks}` |
| `providers.changed` | `system` | `{providers: ProviderInfo[], checkedAt}` |
| `chat.event` | `chat:<id>` | `{chatId, seq?, turnId?, event: AgentEventInfo}` (`seq` ausente en deltas; redactado) |
| `chat.updated` | `chat:<id>` | `{chat: ChatSummary}` |
| `feature.event` | `feature:<id>` | `{featureId, seq?, kind, turnId?, payload}` (redactado) |
| `turn.activity` | `chat:<id>` o `feature:<id>` | `{turnId, chatId?, featureId?, stepId?, startedAt, lastEventAt, elapsedSeconds, idleSeconds, state: "running"\|"idle"\|"finished"}` |
| `turn.idle` | `chat:<id>` o `feature:<id>` | igual que `turn.activity`, sin `state` |
| `feature.updated` | `feature:<id>` | `{feature: FeatureSummary}` |

Todo texto saliente de `kernd` en avisos (`system.log`, `task.created`, `task.resolved`, `providers.changed`, `chat.event`, `chat.updated`, `feature.event`, `feature.updated`) pasa por el redactor de secretos antes de enviarse por WebSocket.

### Actividad en vivo de los agentes (F-10b)

- **Eventos de un turno.** `AgentEventInfo` suma `reasoning_delta {text}`, `reasoning {text}` (resumen público completo de un bloque; nunca el razonamiento crudo), `command_output_delta {callId, text}` y `plan_updated {entries: [{text, status: "pending"|"in_progress"|"completed"}]}` (siempre el plan entero).
- **Qué se guarda.** `message_delta`, `reasoning_delta` y `command_output_delta` solo viajan en vivo, sin `seq`. El resto se guarda en orden (en tandas cortas) y sale con `seq`: en un chat en `chat_events`, en una feature como `feature.event` de tipo `agent_event`.
- **Payload en features.** El `payload` de un `agent_event` tiene los mismos tipos que `AgentEventInfo`, con los campos en snake_case (`call_id`, `is_error`, `final_text`, `error_class`, `reset_at`, …).
- **Reloj del turno.** `turn.activity` sale al empezar, cada segundo, cuando vuelve la actividad y al terminar (`finished`). `turn.idle` sale una vez por período de silencio, a los 120 s. Ninguno se guarda. Los tiempos son RFC 3339 en UTC y los contadores los calcula `kernd`. Cada intento es otro `turnId`.
- **Silencio.** Un turno sin señales durante `agentIdleTimeoutSeconds` (por workspace, 600 por defecto, mayor que 120; los chats sin workspace usan 600) se interrumpe, se limpian sus procesos y termina con `turn_failed` de clase `transient`; el motor aplica su política de reintento. Mientras hay un pedido esperando al usuario no cuenta. Un cambio del valor vale desde el próximo turno. Un valor de 120 o menos responde `invalid params` y queda el anterior.
- **Un turno a la vez.** Una sesión no admite un segundo turno mientras hay uno activo, y el motor no empieza el siguiente intento de un paso hasta que el anterior liberó sus recursos.
- **Límite de uso.** `429` o `RESOURCE_EXHAUSTED` es `rate_limit`: la feature espera hasta `resetAt` (o el tiempo estimado de F-12e) sin reintentar enseguida, también en el Setter.

### Privacidad en estado de providers

`providers.list`, `providers.refresh` y `providers.changed` **nunca** exponen datos de la cuenta del usuario (email, nombre, organización, plan o id de cuenta), salida cruda de las CLIs ni rutas locales de binarios (`binaryPath`). Cada `ProviderInfo` informa únicamente:

- `authenticated`: `"authenticated" | "unauthenticated" | "unknown"`
- `statusNote?`: enum cerrado `"binary_not_found" | "version_check_failed" | "auth_check_failed" | "auth_check_timed_out"` (sin campos de texto libre)
- `version?`: token de versión normalizado (por ejemplo `1.2.3`)

Los chequeos son estrictamente pasivos (`--version` y chequeo de login): nunca abren sesiones interactivas, MCP, hooks ni flujos de login. `providers.changed` se publica en `system` únicamente cuando cambia el estado observado de algún provider.

## Agregar un mensaje nuevo

1. **Definir los tipos en `crates/protocol`.** Para un pedido, agregá `XxxParams` y `XxxResult` en `src/methods.rs` (derivan `Serialize`, `Deserialize` y `specta::Type`, con `#[serde(rename_all = "camelCase")]`), la constante con el nombre, un tipo marcador que implemente `Method` y el nombre en `methods::ALL`. Para un aviso, hacelo en `src/notifications.rs` con `NotificationSpec`, la constante y `notifications::ALL`. Los campos de tipo "JSON cualquiera" llevan `#[specta(type = Unknown)]` y los enteros de 64 bits `#[specta(type = Number)]`, porque specta no exporta `bigint`.
2. **Registrarlo en `crates/protocol-gen`.** En `collect()` agregá `method!(Marcador)` (o `notification_entry`) para que el tipo y su entrada en `MethodMap` / `NotificationMap` salgan en el TypeScript. Un test del generador falla si la lista registrada no coincide con `methods::ALL` / `notifications::ALL`; si hay tipos auxiliares que ningún método referencia, registralos con `.register::<Tipo>()`.
3. **Escribir el test de ida y vuelta** en `crates/protocol/tests/roundtrip.rs`: Rust → JSON comparado con un JSON fijo, y JSON → Rust con igualdad. Corré `cargo test -p protocol`.
4. **Regenerar los tipos TypeScript** con `pnpm gen:protocol`. Escribe `packages/protocol-ts/src/generated.ts`. Verificá con `pnpm --filter protocol-ts typecheck`. Nunca edites ese archivo a mano.
5. **Manejarlo en kernd.** Agregá la rama en `crates/kernd/src/rpc.rs` (`Connection::run`, con `match` contra la constante de `protocol::methods`) y sus tests unitarios y de integración.
6. **Decidir si sube `PROTOCOL_VERSION`.** Subila (`crates/protocol/src/lib.rs`) ante cualquier cambio **incompatible**: quitar o renombrar un mensaje o un campo, cambiar un tipo, hacer obligatorio un campo opcional o cambiar el significado de un valor. Agregar un método, un aviso o un campo opcional es compatible y no la sube. Actualizá los tests que mencionan la versión.
7. **Commitear `packages/protocol-ts`.** Los tipos generados se commitean; el paso `Check generated protocol types` de CI corre `pnpm gen:protocol` y falla si hay cambios o archivos sin trackear en `packages/protocol-ts`.
