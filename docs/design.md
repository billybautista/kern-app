# Sistema de diseño de Kern

Este documento define la identidad visual propia de **Kern**, sus tokens de diseño, sus componentes base en `packages/ui` y las reglas de accesibilidad y uso para toda la interfaz.

## Identidad visual y principios

Kern es un taller de ingeniería asistida: una herramienta sobria, precisa y legible donde el usuario mantiene el control de cada decisión importante.

Principios de diseño:
1. **La tipografía ordena, el color informa:** la jerarquía sale del tamaño, el peso (máximo 500) y el gris del texto. El color solo indica estado o progreso; nunca decora.
2. **Una sola superficie:** lienzo, sidebar y paneles comparten el mismo color y se separan con líneas finas. Las listas son filas con separadores, no cajas dentro de cajas. El verde profundo queda reservado para la acción primaria, el progreso y el ítem activo.
3. **Teclado primero:** cada flujo del shell y cada componente base es operable sin ratón, con foco visible de alto contraste y atajos configurables.
4. **Identidad propia:** queda prohibido copiar nombres, textos, íconos, paletas ni estilos visuales de productos de terceros. La base visual (paleta, letras y densidad) se comparte a propósito con Odin, que es del mismo dueño; el nombre y los textos son de Kern. Todos los componentes usan exclusivamente los tokens de `packages/ui` y nunca colores, tamaños o sombras sueltos.

## Temas (oscuro y claro)

Kern soporta dos temas visuales completos —**oscuro (`dark`)** y **claro (`light`)**— además del modo **sistema (`system`)**, que sigue automáticamente `prefers-color-scheme`.

El tema activo se aplica declarando el atributo `data-theme="dark"` o `data-theme="light"` en el elemento raíz (`:root` / `document.documentElement`), permitiendo cambiar de tema al instante y sin recargar la aplicación.

## Tokens de diseño

Los tokens viven en `packages/ui/src/tokens.css` como CSS custom properties y su espejo tipado se exporta en `TOKENS` desde `packages/ui/src/tokens.ts`.

### Colores (`--kern-color-*`)

Todos los pares texto/fondo cumplen contraste mínimo WCAG 2.1 AA (>= 4.5:1 para texto normal y >= 3:1 para elementos gráficos).

| Token | Tema oscuro (`dark`) | Tema claro (`light`) | Uso |
| --- | --- | --- | --- |
| `--kern-color-bg` | `#171717` | `#ffffff` | Fondo base del lienzo principal |
| `--kern-color-bg-elevated` | `#171717` | `#ffffff` | Barra superior, sidebar, paneles y diálogos (mismo color que el lienzo) |
| `--kern-color-bg-sunken` | `#1c1c1c` | `#fafafa` | Código y contenedores hundidos |
| `--kern-color-surface` | `#242424` | `#f5f5f5` | Hover y opción seleccionada |
| `--kern-color-border` | `#262626` | `#ebebeb` | Separadores y bordes sutiles |
| `--kern-color-border-strong` | `#404040` | `#d4d4d4` | Bordes con énfasis, overlays y foco de borde |
| `--kern-color-text` | `#fafafa` | `#171717` | Texto principal |
| `--kern-color-text-muted` | `#a3a3a3` | `#666666` | Etiquetas secundarias, metadatos y ayuda |
| `--kern-color-text-inverse` | `#171717` | `#ffffff` | Texto sobre superficies invertidas o de peligro |
| `--kern-color-accent` | `#2a5c3c` | `#1e3a2a` | Fondo de la acción primaria |
| `--kern-color-accent-hover` | `#367e4d` | `#162c1f` | Estado hover del acento |
| `--kern-color-accent-fg` | `#ffffff` | `#ffffff` | Texto sobre `--kern-color-accent` |
| `--kern-color-accent-text` | `#90cea9` | `#2a5c3c` | Verde legible sobre el fondo: enlaces, progreso y marca del ítem activo |
| `--kern-color-accent-soft` | `#222923` | `#f2faf5` | Fondo del ítem activo del sidebar |
| `--kern-color-focus` | `#90cea9` | `#2a5c3c` | Anillo de foco visible (`:focus-visible`) |
| `--kern-color-success` | `#4ade80` | `#15803d` | Estados listos, verificados o exitosos |
| `--kern-color-warning` | `#fbbf24` | `#b45309` | Advertencias, sesión pendiente o acción requerida |
| `--kern-color-danger` | `#f87171` | `#b91c1c` | Errores, acciones destructivas o validación inválida |
| `--kern-color-info` | `#60a5fa` | `#1d4ed8` | Información contextual o estados no verificados |

### Tipografía (`--kern-font-*` y `--kern-font-size-*`)

Las fuentes van incluidas en la app (`@fontsource`, subconjunto latino, pesos 400 y 500): no se descarga nada en tiempo de ejecución.

- `--kern-font-sans`: Roboto, con la pila del sistema como respaldo. Cuerpo, controles y filas.
- `--kern-font-chat`: fuente del sistema (SF Pro en macOS) para el texto de los mensajes y del composer del chat.
- `--kern-font-display`: DM Sans. Títulos (`h1` y `h2`).
- `--kern-font-mono`: pila monoespaciada del sistema (`ui-monospace`, `"SF Mono"`, `"JetBrains Mono"`, `Menlo`, `Monaco`, `Consolas`, `monospace`) para comandos, rutas, puertos y atajos.
- Escala de tamaños:
  - `--kern-font-size-xs`: `0.75rem` (12px) — badges, metadatos, atajos.
  - `--kern-font-size-sm`: `0.8125rem` (13px) — controles densos, inputs, listas del shell.
  - `--kern-font-size-md`: `0.875rem` (14px) — cuerpo principal, filas y títulos de sección.
  - `--kern-font-size-chat`: `0.9375rem` (15px) — texto de los mensajes y del composer del chat.
  - `--kern-font-size-lg`: `1rem` (16px) — títulos de diálogos.
  - `--kern-font-size-xl`: `1.25rem` (20px) — encabezados secundarios.
  - `--kern-font-size-2xl`: `1.5rem` (24px) — título de cada pantalla.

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

- `--kern-radius-sm`: `0.25rem` (4px) — controles: botones, inputs, selects e ítems.
- `--kern-radius-md`: `0.5rem` (8px) — superficies contenidas: tarjetas, menús y diálogos.
- `--kern-radius-lg`: `0.75rem` (12px) — solo superficies de marca u onboarding; ningún contenedor del producto lo usa.
- `--kern-radius-full`: `9999px` — puntos de estado e indicadores circulares.

### Sombras (`--kern-shadow-*`)

Definidas por tema para respetar la profundidad visual tanto en oscuro como en claro:

- `--kern-shadow-sm`: elevación mínima. No se usa en superficies fijas (como el composer): solo paneles flotantes llevan sombra.
- `--kern-shadow-md`: menús desplegables, selects y tooltips.
- `--kern-shadow-lg`: diálogos modales y notificaciones toast.

## Íconos

`lucide-react`, con trazo `1.75`: 18px en la navegación y 14–16px dentro de los controles. Un botón de solo ícono siempre lleva `aria-label`.

## Estructura de la ventana

- **Sidebar (256px):** selector de workspace; Inicio, Nuevo chat y Bandeja; features en curso con su estado; chats; Ajustes y conexión al pie.
- **Barra superior (44px):** ubicación, búsqueda (`⌘K`) y terminal. El tema, el idioma y los atajos están en Ajustes.
- **Panel derecho:** cerrado hasta que el usuario lo abre.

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
| `Badge` | Nativo | Estado como punto de color más texto, sin fondo ni borde; `neutral` va sin punto. Tonos: `neutral`, `success`, `warning`, `danger`, `info`. |
| `Toast` | Radix Toast | Confirmaciones y avisos no bloqueantes con `role="status"` y cierre manual (`ToastProvider`, `useToast`). |
| `ResizablePanel` | Propio | Panel lateral redimensionable por puntero y teclado (`role="separator"`, `aria-orientation="vertical"`, flechas, `Home` y `End`, respetando límites mínimo y máximo). |

## Reglas de accesibilidad

1. **Navegación completa con teclado:** `Tab` recorre todos los controles del shell; menús, listas, tabs y paleta usan flechas; diálogos atrapan el foco y lo devuelven al disparador al cerrarse con `Escape`.
2. **Nombres accesibles:** todo botón de ícono, campo de formulario, región y separador debe declarar texto visible, `<label>` asociado o `aria-label`.
3. **Semántica y contraste:** no depender únicamente del color para comunicar estado; acompañar siempre con texto o `Badge` claro, manteniendo contraste AA en ambos temas.
4. **Cero estilos ad-hoc:** ningún componente ni pantalla debe introducir colores hexadecimales, radios o sombras fuera de los tokens `--kern-*`.
