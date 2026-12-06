export const messagesEs = {
  // Brand & environment
  "app.name": "Kern",
  "app.webMode": "Modo web",
  "app.platformVersion": "{platform} · v{version}",

  // Connection status
  "connection.connecting": "Conectando…",
  "connection.connected": "Conectado",
  "connection.reconnecting": "Reconectando…",
  "connection.down": "Caído",
  "connection.kerndVersion": "kernd v{version}",

  // Shell & layout
  "shell.breadcrumbAria": "Ruta de navegación",
  "shell.view.welcome": "Bienvenida",
  "shell.view.workspaceHome": "Inicio",
  "shell.view.workspaceSettings": "Ajustes",
  "shell.view.workspaceCreate": "Nuevo workspace",
  "shell.sidebar.workspaces": "Workspaces",
  "shell.sidebar.newWorkspace": "Nuevo workspace",
  "shell.sidebar.noWorkspaces": "Todavía no hay workspaces.",
  "shell.sidebar.workspaceSettings": "Ajustes del workspace",
  "shell.sidebar.features": "Features",
  "shell.sidebar.featuresEmpty":
    "Las features aparecerán acá cuando empieces a trabajar.",
  "shell.rightPanel.title": "Superficies",
  "shell.rightPanel.empty":
    "Las superficies del workspace (diff, archivos, navegador y terminal) se mostrarán en este panel.",
  "shell.rightPanel.resizeAria": "Redimensionar panel derecho",
  "shell.rightPanel.toggle": "Panel derecho",
  "shell.rightPanel.close": "Cerrar panel derecho",
  "shell.paletteButton": "Comandos",
  "shell.shortcutsButton": "Atajos",
  "shell.workspaceHome.heading": "Workspace activo: {name}",
  "shell.workspaceHome.reposCount": "{count} repositorios configurados",
  "shell.workspaceHome.openSettings": "Abrir ajustes",
  "shell.workspaceHome.noWorkspace": "Elegí o creá un workspace para empezar.",

  // Theme
  "theme.label": "Tema",
  "theme.dark": "Oscuro",
  "theme.light": "Claro",
  "theme.system": "Sistema",

  // Command sections
  "commands.section.general": "General",
  "commands.section.appearance": "Apariencia",
  "commands.section.layout": "Diseño",
  "commands.section.workspaces": "Workspaces",

  // Command titles
  "commands.palette.open": "Abrir paleta de comandos",
  "commands.theme.toggle": "Cambiar tema (oscuro / claro)",
  "commands.theme.dark": "Usar tema oscuro",
  "commands.theme.light": "Usar tema claro",
  "commands.theme.system": "Usar tema del sistema",
  "commands.rightPanel.toggle": "Mostrar u ocultar panel derecho",
  "commands.workspace.create": "Crear workspace",
  "commands.workspace.settings": "Abrir ajustes del workspace",
  "commands.workspace.switch": "Cambiar al workspace {name}",
  "commands.onboarding.open": "Abrir bienvenida y chequeo de entorno",
  "commands.shortcuts.open": "Configurar atajos de teclado",

  // Command palette
  "palette.title": "Paleta de comandos",
  "palette.description": "Buscá y ejecutá cualquier comando con el teclado.",
  "palette.searchPlaceholder": "Buscar un comando…",
  "palette.searchAria": "Buscar comandos",
  "palette.listAria": "Lista de comandos",
  "palette.empty": "No se encontraron comandos.",

  // Shortcuts dialog
  "shortcuts.title": "Atajos de teclado",
  "shortcuts.description":
    "Elegí un comando y presioná la nueva combinación de teclas.",
  "shortcuts.none": "Sin atajo",
  "shortcuts.change": "Cambiar",
  "shortcuts.listening": "Presioná una combinación…",
  "shortcuts.cancel": "Cancelar",
  "shortcuts.reset": "Restablecer",
  "shortcuts.close": "Cerrar",
  "shortcuts.conflict": "El atajo {shortcut} ya está asignado a «{command}».",

  // Onboarding & providers
  "onboarding.title": "Bienvenido a Kern",
  "onboarding.subtitle":
    "Revisá tus proveedores de IA y herramientas base antes de crear tu primer workspace.",
  "onboarding.providersHeading": "Proveedores de IA",
  "onboarding.recheck": "Volver a chequear",
  "onboarding.rechecking": "Chequeando…",
  "onboarding.loading": "Consultando proveedores…",
  "onboarding.error": "No se pudo consultar el estado de los proveedores.",
  "onboarding.retry": "Reintentar",
  "onboarding.status.ready": "Listo",
  "onboarding.status.unauthenticated": "Sin sesión",
  "onboarding.status.notInstalled": "No instalado",
  "onboarding.status.unknown": "Desconocido",
  "onboarding.installed": "Instalado",
  "onboarding.notInstalled": "No instalado",
  "onboarding.version": "v{version}",
  "onboarding.guide.claude.install":
    "Instalá Claude Code CLI (por ejemplo con npm install -g @anthropic-ai/claude-code) y volvé a chequear.",
  "onboarding.guide.claude.login":
    "Ejecutá «claude login» en tu terminal para iniciar sesión y luego presioná Volver a chequear.",
  "onboarding.guide.claude.unknown":
    "No pudimos confirmar tu sesión en Claude. Probá «claude auth status» o «claude login» en tu terminal.",
  "onboarding.guide.codex.install":
    "Instalá Codex CLI (por ejemplo con npm install -g @openai/codex) y volvé a chequear.",
  "onboarding.guide.codex.login":
    "Ejecutá «codex login» en tu terminal para iniciar sesión y luego presioná Volver a chequear.",
  "onboarding.guide.codex.unknown":
    "No pudimos confirmar tu sesión en Codex. Probá «codex login» en tu terminal y volvé a chequear.",
  "onboarding.guide.cursor.install":
    "Instalá Cursor CLI desde la aplicación de Cursor y volvé a chequear.",
  "onboarding.guide.cursor.login":
    "Iniciá sesión desde Cursor CLI («cursor-agent login») y luego presioná Volver a chequear.",
  "onboarding.guide.cursor.unknown":
    "No pudimos confirmar tu sesión en Cursor. Revisá tu sesión desde la terminal y volvé a chequear.",
  "onboarding.guide.generic.install":
    "Instalá la herramienta CLI del proveedor en tu PATH y luego presioná Volver a chequear.",
  "onboarding.guide.generic.login":
    "Iniciá sesión en el CLI del proveedor desde tu terminal y luego presioná Volver a chequear.",
  "onboarding.guide.generic.unknown":
    "No pudimos verificar el estado del proveedor. Revisá la instalación y sesión en tu terminal.",
  "onboarding.toolsHeading": "Requisitos del sistema",
  "onboarding.toolsUnverified": "No verificado",
  "onboarding.tools.git.name": "git",
  "onboarding.tools.git.guide":
    "Instalá Git (en macOS: «xcode-select --install» o «brew install git») y configurá tu nombre y correo.",
  "onboarding.tools.gh.name": "gh (GitHub CLI)",
  "onboarding.tools.gh.guide":
    "Instalá GitHub CLI («brew install gh») e iniciá sesión con «gh auth login» para crear pull requests.",
  "onboarding.actions.createWorkspace": "Crear workspace",
  "onboarding.actions.skip": "Saltar por ahora",

  // Folder picker (simulated web dialog)
  "folderPicker.title": "Elegir carpeta del workspace",
  "folderPicker.description":
    "En modo web, ingresá la ruta absoluta de la carpeta que querés inspeccionar.",
  "folderPicker.pathLabel": "Ruta absoluta",
  "folderPicker.pathPlaceholder": "/ruta/a/tu/proyecto",
  "folderPicker.confirm": "Usar carpeta",
  "folderPicker.cancel": "Cancelar",

  // Workspace creation & settings
  "workspace.create.title": "Crear workspace",
  "workspace.create.subtitle":
    "Elegí una carpeta para detectar repositorios, comandos y puertos automáticamente.",
  "workspace.create.pickFolder": "Elegir carpeta",
  "workspace.create.changeFolder": "Cambiar carpeta",
  "workspace.create.detecting": "Detectando repositorios…",
  "workspace.create.selectedPath": "Carpeta seleccionada: {path}",
  "workspace.create.nameLabel": "Nombre del workspace",
  "workspace.create.nameRequired": "Ingresá un nombre para el workspace.",
  "workspace.create.noRepos": "No se detectaron repositorios en esta carpeta.",
  "workspace.create.save": "Guardar workspace",
  "workspace.create.saving": "Guardando…",
  "workspace.create.toastSaved": "Workspace «{name}» creado.",
  "workspace.settings.title": "Ajustes del workspace",
  "workspace.settings.subtitle":
    "Editá el nombre, los comandos y el puerto de cada repositorio.",
  "workspace.settings.loading": "Cargando ajustes del workspace…",
  "workspace.settings.save": "Guardar cambios",
  "workspace.settings.saving": "Guardando…",
  "workspace.settings.toastSaved": "Cambios del workspace guardados.",
  "workspace.settings.noChanges": "No hay cambios para guardar.",
  "workspace.repo.commandsHeading": "Comandos",
  "workspace.repo.command.install": "Instalar (install)",
  "workspace.repo.command.lint": "Lint (lint)",
  "workspace.repo.command.typecheck": "Typecheck (typecheck)",
  "workspace.repo.command.test": "Tests (test)",
  "workspace.repo.command.build": "Build (build)",
  "workspace.repo.command.start": "Arranque (start)",
  "workspace.repo.portLabel": "Puerto",
  "workspace.repo.portPlaceholder": "Ej. 3000",
  "workspace.repo.portInvalid": "El puerto debe ser un número entre 1 y 65535.",
  "workspace.repo.envFiles": "Archivos de entorno detectados",
  "workspace.repo.envFilesNone": "Ninguno",

  // RPC errors (mapped by ErrorCode, never raw server messages)
  "errors.notFound": "No se encontró el recurso solicitado.",
  "errors.alreadyExists":
    "Ya existe un workspace con esos datos o esa carpeta.",
  "errors.invalidPath": "La carpeta elegida no existe o no es una ruta válida.",
  "errors.invalidParams": "Algunos datos ingresados no son válidos.",
  "errors.notConnected":
    "No hay conexión con kernd. Revisá el estado de conexión.",
  "errors.generic":
    "Ocurrió un error al comunicarse con kernd. Intentá nuevamente.",

  "shell.view.feature": "Feature",
  "shell.surface.terminal": "Terminal",
  "terminal.new": "Nueva terminal",
  "terminal.worktree": "Worktree {name} · {branch}",
  "terminal.worktreeTab": "{name} · worktree",
  "terminal.openNotFound":
    "No se encontró el worktree de la feature o el repositorio.",
  "terminal.directoryUnavailable":
    "El directorio de la terminal no está disponible: el worktree o el checkout ya no existe.",
  "terminal.checkout": "Checkout {name}",
  "terminal.close": "Cerrar pestaña",
  "terminal.search": "Buscar en la terminal",
  "terminal.copy": "Copiar",
  "terminal.paste": "Pegar",
  "terminal.empty": "Elegí un workspace para abrir una terminal.",
  "terminal.unavailable":
    "Esta sesión ya no está disponible. Podés abrir otra.",
  "terminal.readonly": "La verificación es de solo lectura.",
  "settings.roles.title": "Roles",
  "settings.roles.provider": "Proveedor",
  "settings.roles.model": "Modelo",
  "settings.roles.permission": "Permiso",
  "settings.roles.read": "Lectura",
  "settings.roles.write": "Escritura",
  "settings.roles.save": "Guardar roles",
  "settings.roles.saved": "Ajustes de roles guardados.",
  "settings.roles.invalid": "Kern rechazó esa combinación. No se cambió nada.",
  "settings.locale": "Idioma",
  "settings.locale.es": "Español",
  "settings.locale.en": "Inglés",
  "settings.shortcuts.open": "Atajos de teclado",
  "feature.focus.loading": "Abriendo la feature…",
  "feature.focus.missing": "No se encontró la feature.",
} as const;
