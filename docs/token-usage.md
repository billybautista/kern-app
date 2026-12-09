# Consumo de tokens: Completo y Rápido

La misma feature chica, corrida una vez con cada plantilla. Los números son los del reporte de Kern (`kern feature report`, que los toma de lo que informa la CLI del provider).

## Qué se midió

- **Fecha:** 8 de diciembre de 2026, con Claude Code 2.1.340.
- **Repo:** un proyecto Node mínimo (una función y su test, sin dependencias), con remoto local y un `gh` falso: no se publicó nada.
- **Feature:** agregar `slugify(text)` con sus casos borde, tests y una línea en el README.
- **Permisos:** las aprobaciones se respondieron con un script. Permitió editar archivos del worktree y negó todos los comandos, así que ningún Developer corrió los tests; los corrió Kern en `checks`.
- **Resultado:** las dos llegaron a PR sin ciclos de reparación, con los mismos tres archivos cambiados.

## Por rol

Completo usó `claude-opus-5-5` en todo (el modelo por defecto de la CLI). Rápido usó Opus para planear y revisar, y Haiku para la única task, que el plan marcó como chica.

| Plantilla | Rol | Modelo | Entrada | Salida | Caché leída | Caché escrita | Costo (USD) | Tiempo |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Completo | Setter | Opus | 4 | 1111 | 14152 | 1554 | 0,037 | 10,3 s |
| Completo | Arquitecto | Opus | 4 | 1306 | 15462 | 2559 | 0,050 | 11,4 s |
| Completo | Developer (1 task) | Opus | 8 | 1952 | 89180 | 8894 | 0,128 | 29,3 s |
| Completo | Reviewer | Opus | 2 | 80 | 6141 | 3848 | 0,034 | 1,5 s |
| **Completo** | **Total** | | **18** | **4449** | **124935** | **16855** | **0,249** | **52,5 s** |
| Rápido | Setter | Opus | 4 | 1050 | 11558 | 4774 | 0,062 | 8,7 s |
| Rápido | Arquitecto | Opus | 4 | 1236 | 11996 | 6139 | 0,076 | 11,4 s |
| Rápido | Developer (1 task) | Haiku | 16 | 5116 | 199523 | 17249 | 0,008 | 38,5 s |
| Rápido | Reviewer | Opus | 2 | 80 | 0 | 9875 | 0,081 | 1,7 s |
| **Rápido** | **Total** | | **26** | **7482** | **223077** | **38037** | **0,226** | **60,3 s** |

Cada rol corrió un ciclo.

## Qué muestra

- **El código sale mucho más barato en Haiku:** el Developer pasó de 0,128 a 0,008 USD, aunque gastó más del doble de tokens y tardó 9 segundos más.
- **El total bajó solo un 9 %.** En una feature tan chica pesan el Setter, el plan y la review, que siguen en Opus. La diferencia en esos tres roles entre una corrida y otra es de caché (leída o escrita), no de la plantilla.
- **El Setter no usa el modelo de la plantilla:** el brief se escribe antes de elegir el workflow, así que corre con el modelo por defecto.

## Cuánto cuesta corregir en la review

Ninguna de las dos reviews encontró algo, así que se hizo una tercera corrida de Rápido con una regla extra en el Reviewer para forzar un hallazgo chico en el README. Kern retomó su sesión, pidió permiso para editar ese archivo, validó el cambio con `git diff` y cerró el hallazgo sin otro turno del Developer.

| Turno | Modelo | Salida | Caché leída | Caché escrita | Costo (USD) | Tiempo |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Review | Opus | 249 | 3698 | 6399 | 0,057 | 2,8 s |
| Corrección | Opus | 389 | 52399 | 26584 | 0,288 | 8,6 s |

**La corrección costó cinco veces la review.** Al pasar a escritura cambian las herramientas de la sesión y buena parte de la caché se vuelve a escribir. Con un Developer en Haiku, devolver el hallazgo habría costado probablemente menos (un turno barato más otra review), aunque no se midió. `fixes: small` ahorra ciclos; no se puede dar por hecho que ahorre dinero.

## Límites de esta medición

Es una sola corrida por plantilla sobre una feature mínima. Sirve para ver dónde se va el gasto, no para prometer un porcentaje de ahorro.
