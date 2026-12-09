# Workflows de Kern

Un **workflow** define cómo un equipo de agentes de IA y pasos deterministas de Kern llevan una feature desde el brief inicial hasta pull requests verificados. Los workflows se escriben en formato **YAML**.

Kern carga plantillas desde dos orígenes:

- **Plantillas incorporadas** (embebidas en `kernd`): `completo`, `rapido`, `solo-back`, `solo-front`, `hotfix` e `investigar`. [token-usage.md](token-usage.md) compara `completo` con `rapido`.
- **Plantillas del repositorio**: archivos `.kern/workflows/<nombre>.yaml` dentro de cada repo del workspace.

## Estructura general

```yaml
name: <texto obligatorio>
description: <texto obligatorio>
repos: setter | [<repo1>, <repo2>, ...]
agents:
  - ...
steps:
  - ...
```

### Campos raíz

| Campo | Tipo | Obligatorio | Descripción |
| --- | --- | --- | --- |
| `name` | string | Sí | Nombre visible del workflow. |
| `description` | string | Sí | Explicación breve de cuándo usar este workflow. |
| `repos` | `"setter"` o `string[]` | No (por defecto `"setter"`) | `"setter"` usa los repos elegidos por el Setter en el brief; una lista fija nombres concretos del workspace. |
| `agents` | lista de objetos | Sí | Definición de cada agente que participa en el flujo. |
| `steps` | lista de objetos | Sí | Pasos en orden estricto de ejecución. |

## Definición de agentes (`agents`)

Cada entrada en `agents` declara un rol del equipo:

| Campo | Tipo | Obligatorio | Descripción |
| --- | --- | --- | --- |
| `id` | string | Sí | Identificador único del agente dentro del workflow. |
| `name` | string | Sí | Nombre visible en la UI y en el historial. |
| `provider` | string | Sí | Provider registrado en `kernd` (`claude`, `codex`, `cursor`, etc.). |
| `model` | string | No | Modelo específico del provider (si se omite, usa el modelo por defecto). |
| `permissions` | `"read"` \| `"write"` | Sí | Permiso de filesystem: solo lectura o escritura restringida al worktree. |
| `repos` | `string[]` | No | Subconjunto de repositorios en los que corre este agente. |
| `responsibility` | string | Sí | Responsabilidad principal que se agrega al prompt base del rol. |
| `rules` | `string[]` | No | Lista de reglas concretas para el agente. |
| `deliverable` | `"brief"` \| `"plan"` \| `"code"` \| `"tests"` \| `"review"` \| `"answer"` | Sí | Entregable esperado del rol. |

## Tipos de paso (`steps`)

Cada elemento de `steps` declara un `id` opcional (si se omite, Kern lo deriva del agente o del tipo y lo desambigua automáticamente) y **exactamente uno** de los siguientes tres tipos:

### 1. Paso de agente (`agent`)

```yaml
- id: developer
  agent: developer
```

Ejecuta el agente referenciado por su `id`. Las sesiones se abren o retoman por `(feature, agent, repo)`.

### 2. Paso de aprobación (`approval`)

```yaml
- id: plan_approval
  approval: plan
```

Valores permitidos:

- `brief`: aprobación del brief generado por el Setter.
- `plan`: aprobación del plan técnico.
- `delivery`: aprobación previa a la entrega (commit y PR), con mensajes editables por repo.
- `custom`: puerta de aprobación personalizada; requiere el campo `title` y acepta `instructions` opcional.

### 3. Paso determinista de Kern (`kern`)

```yaml
- id: checks
  kern: checks
```

Valores permitidos:

- `checks`: corre lint, typecheck, build y tests unitarios configurados en el repo.
- `functional_tests`: corre tests funcionales / integración.
- `browser_tests`: corre pruebas de navegador (Playwright).
- `commit`: escanea secretos staged, commitea con trailers `Kern-Feature` y `Kern-Step` y pushea fast-forward.
- `pull_request`: crea o reutiliza el PR con `gh` y linkea PRs entre sí en features multi-repo.
- `manual_verification`: abre la checklist de verificación manual después de los PRs. Si el paso no está en el workflow, Kern igual abre esa tarea al entregar cuando hay criterios manuales.

## Ciclos de fallo (`on_failure`)

Cualquier paso puede declarar una regla `on_failure` para volver a un paso anterior pasando los hallazgos como contexto:

```yaml
on_failure:
  go_to: developer
  max_cycles: 3
```

- `go_to`: debe apuntar al `id` de un paso **anterior** en el mismo workflow.
- `max_cycles`: entero entre `1` y `10`. Si el paso vuelve a fallar al superar el máximo, la feature pasa a `blocked` con una Human Task `technical_block`.
- `escalate_to`: opcional. Id de un agente que puede escribir en los repositorios del paso. Kern lo usa como rescate cuando un hallazgo bloqueante sigue abierto después de dos ciclos de review, o al llegar a `max_cycles` con bloqueantes abiertos. Esos intentos no suman ciclo.

Un paso `review` puede declarar `blocking_severities`, una lista de `CRITICAL`, `HIGH`, `MEDIUM` y `LOW`. Si se omite, bloquean `CRITICAL` y `HIGH`. Una lista vacía no bloquea ninguna severidad.

#### Review que corrige (`fixes: small`)

Apagado por defecto: sin `fixes`, el Reviewer es de solo lectura. Con `fixes: small`:

1. El Reviewer revisa en solo lectura y marca cada hallazgo como chico o grande.
2. En un segundo turno, con escritura en el worktree, corrige los chicos (bloqueantes o no). Un hallazgo en un manifiesto de dependencias nunca es chico. Si el provider pide permiso para editar uno de esos archivos, lo decide el usuario, igual que con el Developer; los comandos y los otros archivos se niegan solos.
3. Kern compara el worktree con `git`. Si cambió algo fuera de los archivos de esos hallazgos, o hubo un commit, descarta la corrección entera.
4. Los checks que ya habían pasado vuelven a correr antes de la entrega, porque el código cambió. Los que van después de la review corren una sola vez. Cuánto cuesta una corrección está medido en [token-usage.md](token-usage.md).
5. Los hallazgos bloqueantes que quedan vuelven al Developer como **tasks nuevas**, una por hallazgo, cada una en su propia sesión. Si además falló un check, o es un intento de escalamiento, el Developer recibe un solo turno de reparación como siempre.

Si un paso `review` no declara `on_failure`, Kern vuelve al último Developer (agente de escritura con `deliverable: code`) anterior a ese paso y usa un máximo de dos ciclos.

El destino de reparación de un `review` tiene que ser un Developer que pueda escribir en todos los repositorios revisados. Una aprobación, un paso `kern` o un agente de lectura se rechazan.

Un criterio rechazado, un cambio pedido o una reapertura abren una **revisión de entrega**. Dentro de esa revisión valen las mismas reglas `on_failure`: un check fallido o un hallazgo bloqueante vuelve a `go_to`, y los hallazgos pasan por el intento enfocado y el rescate antes de bloquear. Cada revisión cuenta sus fallos desde cero contra `max_cycles` y no suma ciclos a la feature. Las aprobaciones que están después de un agente de escritura se piden de nuevo: ningún código nuevo se commitea con la aprobación de una entrega anterior.

### Agente de rescate

1. Si `escalate_to` está definido, ese agente debe existir, no ser el Developer original del repositorio, tener permiso de escritura y cubrir los repositorios del paso. Un agente de solo lectura o sin acceso al repo se rechaza con el código `invalid_escalate_to`, en la línea y el campo `steps[i].on_failure.escalate_to`.
2. Si no está definido, Kern elige el primer agente de escritura del workflow que cubre el repositorio y usa otro provider o modelo.
3. Cuando el alcance real lo resuelve el Setter, Kern vuelve a comprobar ese acceso al iniciar la feature.
4. Si en la ejecución no hay un agente elegible, Kern abre una Human Task para que el usuario asigne uno. El intento enfocado lo hace el mismo Developer, en una sesión nueva, antes del rescate.

## Workflow del proyecto y recorrido corto

Un proyecto guarda una copia de un workflow. Sus tasks la usan al empezar salvo que tengan uno propio; sin ninguno, "completo". Cambiarlo no afecta a las empezadas.

Una task chica sin workflow propio ni backlog usa `templates/corto.yaml`: Setter, aprobación del brief (la da `feature.start`), desarrollo, checks, review, aprobación de entrega, commit y PR. No levanta la app. Si el proyecto tiene workflow, toma de él el provider y el modelo de cada tipo de agente.

En una task `normal`, `approval: brief` y `approval: plan` se contestan en una sola decisión, antes de que corra ningún agente que escriba.

## Garantías no configurables

Las garantías de seguridad e integridad de Kern **no se pueden apagar ni modificar** desde el YAML. La validación rechaza cualquier workflow que intente vulnerarlas:

1. **Aislamiento en worktree**: todo agente de escritura corre dentro de su worktree; el checkout original del usuario nunca se modifica.
2. **Escaneo de secretos**: Kern escanea lo staged antes de commitear y redacta toda salida.
3. **Setter primero y solo lectura**: todo workflow comienza con `agent: setter` (`permissions: read`) seguido de `approval: brief`.
4. **Roles de análisis en solo lectura**: todo agente cuyo `deliverable` sea `brief`, `plan`, `review` o `answer` debe tener `permissions: read`.
5. **Checks obligatorios antes de commitear**: si hay `kern: commit`, debe existir `kern: checks` después del último agente de escritura y antes del commit.
6. **Aprobación de entrega antes del commit**: `kern: commit` requiere un paso `approval: delivery` previo sin agentes de escritura intermedios.
7. **Orden de entrega**: `kern: pull_request` solo puede ejecutarse después de `kern: commit`.
8. **Sin entrega en flujos de solo lectura**: los workflows sin agentes `write` no pueden incluir `kern: commit` ni `kern: pull_request`.
9. **Sin force push**: el push siempre es fast-forward.
10. **Claves bloqueadas**: cualquier intento de declarar claves como `worktree`, `isolation`, `secret_scan`, `skip_checks`, `force_push` o `guarantees` se rechaza con el código `guarantee_locked`.

## Códigos de error de validación

Cada error devuelto por `workflow.validate` incluye `{ code, field, line, column, message }`:

| Código | Significado |
| --- | --- |
| `yaml_syntax` | Error de sintaxis YAML (indentación, comillas sin cerrar, clave duplicada, tabulación). |
| `invalid_type` | Tipo de dato incorrecto para el campo (por ejemplo entero en lugar de texto). |
| `invalid_value` | Valor fuera de la enumeración permitida (permiso, entregable, tipo de paso). |
| `missing_field` | Falta un campo obligatorio. |
| `empty_field` | Campo obligatorio vacío. |
| `unknown_field` | Campo no reconocido en el objeto. |
| `missing_step_kind` | Paso sin `agent`, `approval` ni `kern`. |
| `multiple_step_kinds` | Paso que declara más de un tipo a la vez. |
| `duplicate_agent_id` | Dos agentes comparten el mismo `id`. |
| `duplicate_step_id` | Dos pasos comparten el mismo `id`. |
| `unknown_agent` | Un paso referencia un agente no definido en `agents`. |
| `invalid_go_to` | `on_failure.go_to` apunta a un paso inexistente o no anterior. |
| `invalid_review_repair` | El destino de reparación de un paso `review` no es un Developer, o entre él y los Developers siguientes (uno por repositorio) no pueden escribir en todos los repositorios revisados. |
| `invalid_max_cycles` | `on_failure.max_cycles` está fuera del rango `1..=10`. |
| `invalid_escalate_to` | `on_failure.escalate_to` apunta al agente original, a un agente de solo lectura, a uno inexistente o a uno sin acceso a los repositorios del paso. |
| `unknown_repo` | Repositorio no encontrado en el workspace validado. |
| `unknown_provider` | Provider no registrado en `kernd`. |
| `guarantee_locked` | Intento de usar una clave prohibida para desactivar una garantía. |
| `guarantee_violated` | El workflow incumple una garantía obligatoria de Kern. |

## Ejemplo comentado

<!-- kern:workflow-example:start -->
```yaml
# Nombre y descripción visibles en el selector de workflows
name: Feature estándar
description: Ejemplo completo con Setter, desarrollo, checks obligatorios, review y PR.

# Dejar que el Setter elija los repositorios afectados en el brief
repos: setter

# Equipo de agentes del workflow
agents:
  - id: setter
    name: Setter
    provider: claude
    permissions: read # Garantía: el Setter siempre es solo lectura
    responsibility: Leer los repos afectados y redactar el brief con criterios AC-n.
    rules:
      - Hacer como máximo dos preguntas esenciales.
    deliverable: brief

  - id: developer
    name: Developer
    provider: claude
    model: sonnet
    permissions: write # Solo puede escribir dentro de su worktree
    responsibility: Implementar los cambios acordados con tests reproducibles.
    rules:
      - No commitear ni tocar archivos fuera del worktree.
    deliverable: code

  - id: reviewer
    name: Reviewer
    provider: claude
    permissions: read # Garantía: review siempre es solo lectura
    responsibility: Revisar el diff completo contra el brief aprobado.
    rules:
      - Verificar ausencia de secretos y regresiones.
    deliverable: review

# Pasos ejecutados en orden
steps:
  - id: setter
    agent: setter
  - id: brief_approval
    approval: brief
  - id: developer
    agent: developer
  - id: checks
    kern: checks
    on_failure:
      go_to: developer # Si fallan los checks, vuelve a developer con los hallazgos
      max_cycles: 3
  - id: reviewer
    agent: reviewer
    on_failure:
      go_to: developer
      max_cycles: 2
  - id: delivery_approval
    approval: delivery # El usuario revisa y edita mensaje de commit y PR
  - id: commit
    kern: commit
  - id: pull_request
    kern: pull_request
```
<!-- kern:workflow-example:end -->
