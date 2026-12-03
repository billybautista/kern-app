# Sistema de diseño de Kern

Este documento define la identidad visual propia de **Kern**, sus tokens de diseño, sus componentes base en `packages/ui` y las reglas de accesibilidad y uso para toda la interfaz.

## Identidad visual y principios

Kern es un taller de ingeniería asistida: una herramienta sobria, precisa y legible donde el usuario mantiene el control de cada decisión importante.

Principios de diseño:
1. **Claridad técnica sobre adorno:** superficies limpias, bordes definidos y jerarquía tipográfica clara. La atención va al contenido (repositorios, decisiones, código y evidencia), no al cromo de la interfaz.
2. **Base mineral neutra con acento propio:** grafito profundo en tema oscuro y papel mineral cálido en tema claro, combinados con un acento cobre forjado que destaca acciones primarias y el foco de teclado sin saturar la pantalla.
3. **Teclado primero:** cada flujo del shell y cada componente base es operable sin ratón, con foco visible de alto contraste y atajos configurables.
4. **Identidad propia:** queda prohibido copiar nombres, textos, íconos, paletas ni estilos visuales de otros productos. Todos los componentes usan exclusivamente los tokens de `packages/ui` y nunca colores, tamaños o sombras sueltos.

## Temas (oscuro y claro)

Kern soporta dos temas visuales completos —**oscuro (`dark`)** y **claro (`light`)**— además del modo **sistema (`system`)**, que sigue automáticamente `prefers-color-scheme`.

El tema activo se aplica declarando el atributo `data-theme="dark"` o `data-theme="light"` en el elemento raíz (`:root` / `document.documentElement`), permitiendo cambiar de tema al instante y sin recargar la aplicación.

## Tokens de diseño

Los tokens viven en `packages/ui/src/tokens.css` como CSS custom properties y su espejo tipado se exporta en `TOKENS` desde `packages/ui/src/tokens.ts`.

### Colores (`--kern-color-*`)

Todos los pares texto/fondo cumplen contraste mínimo WCAG 2.1 AA (>= 4.5:1 para texto normal y >= 3:1 para elementos gráficos).

| Token | Tema oscuro (`dark`) | Tema claro (`light`) | Uso |
| --- | --- | --- | --- |
| `--kern-color-bg` | `#0e1013` | `#f7f6f3` | Fondo base del lienzo principal |
| `--kern-color-bg-elevated` | `#14171c` | `#ffffff` | Barra superior, sidebar, paneles y diálogos |
| `--kern-color-bg-sunken` | `#090b0d` | `#eeece7` | Campos de entrada, listas internas y contenedores hundidos |
| `--kern-color-surface` | `#1b1f26` | `#f1efe9` | Tarjetas, botones secundarios, elementos activos y hover |
| `--kern-color-border` | `#282e38` | `#dcd8cf` | Separadores y bordes sutiles |
| `--kern-color-border-strong` | `#3c4554` | `#b9b2a4` | Bordes con énfasis, overlays y foco de borde |
| `--kern-color-text` | `#eceff4` | `#171a1f` | Texto principal |
| `--kern-color-text-muted` | `#9aa3b2` | `#545b67` | Etiquetas secundarias, metadatos y ayuda |
| `--kern-color-text-inverse` | `#0e1013` | `#f7f6f3` | Texto sobre superficies invertidas o de peligro |
| `--kern-color-accent` | `#e09145` | `#a85112` | Acción primaria y marcador activo |
| `--kern-color-accent-hover` | `#eba25c` | `#8d420d` | Estado hover del acento |
| `--kern-color-accent-fg` | `#120d07` | `#ffffff` | Texto sobre `--kern-color-accent` |
| `--kern-color-focus` | `#f0ab64` | `#a85112` | Anillo de foco visible (`:focus-visible`) |
| `--kern-color-success` | `#4cc38a` | `#1c7d4d` | Estados listos, verificados o exitosos |
| `--kern-color-warning` | `#e5b54c` | `#8f5e00` | Advertencias, sesión pendiente o acción requerida |
| `--kern-color-danger` | `#f06a6a` | `#c23232` | Errores, acciones destructivas o validación inválida |
| `--kern-color-info` | `#5ca9e6` | `#1d669f` | Información contextual o estados no verificados |

### Tipografía (`--kern-font-*` y `--kern-font-size-*`)

Kern usa pilas tipográficas nativas del sistema para mantener rendimiento instantáneo y cero descargas de fuentes externas.

- `--kern-font-sans`: pila sans-serif del sistema (`-apple-system`, `BlinkMacSystemFont`, `"SF Pro Text"`, `"Segoe UI"`, `system-ui`, `sans-serif`).
- `--kern-font-mono`: pila monoespaciada del sistema (`ui-monospace`, `"SF Mono"`, `"JetBrains Mono"`, `Menlo`, `Monaco`, `Consolas`, `monospace`) para comandos, rutas, puertos y atajos.
- Escala de tamaños:
  - `--kern-font-size-xs`: `0.75rem` (12px) — badges, metadatos, atajos.
  - `--kern-font-size-sm`: `0.8125rem` (13px) — controles densos, inputs, listas del shell.
  - `--kern-font-size-md`: `0.875rem` (14px) — cuerpo principal.
  - `--kern-font-size-lg`: `1rem` (16px) — títulos de sección y diálogos.
  - `--kern-font-size-xl`: `1.25rem` (20px) — encabezados de vista.
  - `--kern-font-size-2xl`: `1.5rem` (24px) — título principal de bienvenida.

### Espaciado (`--kern-space-*`)

Escala modular en múltiplos de 4px:

- `--kern-space-1`: `0.25rem` (4px)
- `--kern-space-2`: `0.5rem` (8px)
- `--kern-space-3`: `0.75rem` (12px)
- `--kern-space-4`: `1rem` (16px)
- `--kern-space-5`: `1.25rem` (20px)
- `--kern-space-6`: `1.5rem` (24px)
- `--kern-space-7`: `2rem` (32px)
- `--kern-space-8`: `2.5rem` (40px)

### Radios (`--kern-radius-*`)

- `--kern-radius-sm`: `0.25rem` (4px) — ítems internos, tooltips, chips compactos.
- `--kern-radius-md`: `0.5rem` (8px) — botones, inputs, menús y tarjetas.
- `--kern-radius-lg`: `0.75rem` (12px) — diálogos y paneles contenedores.
- `--kern-radius-full`: `9999px` — badges tipo píldora e indicadores circulares.

### Sombras (`--kern-shadow-*`)

Definidas por tema para respetar la profundidad visual tanto en oscuro como en claro:

- `--kern-shadow-sm`: elevación sutil para controles activos.
- `--kern-shadow-md`: menús desplegables, selects y tooltips.
- `--kern-shadow-lg`: diálogos modales y notificaciones toast.

## Foco y movimiento

- **Foco visible:** todo control interactivo aplica la clase `.kern-focus-ring` (`outline: 2px solid var(--kern-color-focus); outline-offset: 2px;` en `:focus-visible`). Nunca se elimina el indicador de foco.
- **Movimiento respetuoso:** las transiciones son breves y funcionales (color y borde). Bajo `@media (prefers-reduced-motion: reduce)` se desactivan animaciones y transiciones para respetar la preferencia del sistema.

## Catálogo de componentes base (`packages/ui`)

Los componentes interactivos complejos se construyen sobre primitivas accesibles de `radix-ui`; el panel redimensionable es propio.

| Componente | Base | Cuándo usarlo |
| --- | --- | --- |
| `Button` | Nativo | Acciones explícitas. Variantes `primary`, `secondary`, `ghost` y `danger`; tamaños `sm` y `md`. |
| `Input` | Nativo | Campos de texto o número de una sola línea (nombres, rutas, comandos, puertos). Soporta `aria-invalid`. |
| `Textarea` | Nativo | Entradas multilínea o descripciones extensas. Soporta `aria-invalid`. |
| `Select` | Radix Select | Selección exclusiva entre una lista corta de opciones conocidas (por ejemplo, preferencia de tema). |
| `Menu` | Radix DropdownMenu | Menú contextual de acciones agrupadas (`Root`, `Trigger`, `Content`, `Item`, `Separator`). |
| `Dialog` | Radix Dialog | Ventanas modales con trampa de foco y cierre con `Escape` (`Root`, `Trigger`, `Content`, `Title`, `Description`, `Close`), como la paleta `⌘K` y el editor de atajos. |
| `Tooltip` | Radix Tooltip | Explicaciones breves al enfocar o pasar el puntero sobre un control compacto (`TooltipProvider`, `Tooltip`). |
| `Tabs` | Radix Tabs | Cambio entre vistas hermanas dentro de una misma región (`Root`, `List`, `Trigger`, `Content`). |
| `Toggle` | Radix Toggle | Botón con estado binario presionado (`aria-pressed`), ideal para activar o desactivar paneles o filtros. |
| `Badge` | Nativo | Etiquetas compactas de estado o categoría. Tonos: `neutral`, `success`, `warning`, `danger`, `info`. |
| `Toast` | Radix Toast | Confirmaciones y avisos no bloqueantes con `role="status"` y cierre manual (`ToastProvider`, `useToast`). |
| `ResizablePanel` | Propio | Panel lateral redimensionable por puntero y teclado (`role="separator"`, `aria-orientation="vertical"`, flechas, `Home` y `End`, respetando límites mínimo y máximo). |

## Reglas de accesibilidad

1. **Navegación completa con teclado:** `Tab` recorre todos los controles del shell; menús, listas, tabs y paleta usan flechas; diálogos atrapan el foco y lo devuelven al disparador al cerrarse con `Escape`.
2. **Nombres accesibles:** todo botón de ícono, campo de formulario, región y separador debe declarar texto visible, `<label>` asociado o `aria-label`.
3. **Semántica y contraste:** no depender únicamente del color para comunicar estado; acompañar siempre con texto o `Badge` claro, manteniendo contraste AA en ambos temas.
4. **Cero estilos ad-hoc:** ningún componente ni pantalla debe introducir colores hexadecimales, radios o sombras fuera de los tokens `--kern-*`.
