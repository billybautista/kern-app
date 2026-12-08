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
  "shell.view.chat": "Chat",
  "shell.sidebar.workspaces": "Workspaces",
  "shell.sidebar.newWorkspace": "Nuevo workspace",
  "shell.sidebar.noWorkspaces": "Todavía no hay workspaces.",
  "shell.sidebar.workspaceSettings": "Ajustes del workspace",
  "shell.sidebar.chats": "Chats",
  "shell.sidebar.newChat": "Nuevo chat",
  "shell.sidebar.activeChats": "Activos",
  "shell.sidebar.archivedChats": "Archivados",
  "shell.sidebar.noActiveChats": "Todavía no hay chats activos.",
  "shell.sidebar.noArchivedChats": "No hay chats archivados.",
  "shell.sidebar.loadingChats": "Cargando chats…",
  "shell.sidebar.archiveChat": "Archivar",
  "shell.sidebar.archiveChatAria": "Archivar chat {title}",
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
  "commands.section.chat": "Chat",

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
  "commands.chat.new": "Nuevo chat",
  "commands.chat.archived": "Ver chats archivados",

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
  "workspace.repo.command.e2e": "Tests end-to-end (e2e)",
  "workspace.repo.portLabel": "Puerto",
  "workspace.repo.portPlaceholder": "Ej. 3000",
  "workspace.repo.portInvalid": "El puerto debe ser un número entre 1 y 65535.",
  "workspace.repo.envFiles": "Archivos de entorno detectados",
  "workspace.repo.envFilesNone": "Ninguno",

  // Composer
  "composer.modeAria": "Modo del composer",
  "composer.mode.chat": "Chat",
  "composer.mode.builder": "Builder",
  "composer.provider.label": "Proveedor",
  "composer.provider.empty": "Sin proveedores disponibles",
  "composer.model.label": "Modelo",
  "composer.model.default": "Modelo predeterminado",
  "composer.repo.label": "Repositorio",
  "composer.repo.none": "Sin repositorio",
  "composer.permission.label": "Permisos",
  "composer.permission.readOnly": "Solo lectura",
  "composer.permission.writeWorktree": "Escribir en worktree",
  "composer.permission.writeCheckout": "Escribir en checkout",
  "composer.permission.readOnlyHint":
    "Sin repositorio seleccionado solo se permite modo de solo lectura.",
  "composer.existingConfig.label": "Configuración del chat",
  "composer.existingConfig.startNew": "Nuevo chat con otra configuración",
  "composer.chat.inputAria": "Mensaje de chat",
  "composer.chat.placeholder":
    "Escribí un mensaje… (/ para comandos, @ para rutas, Enter envía, Shift+Enter nueva línea)",
  "composer.chat.steerPlaceholder":
    "Enviá una indicación mientras el agente trabaja…",
  "composer.chat.send": "Enviar",
  "composer.chat.steer": "Orientar",
  "composer.chat.sending": "Enviando…",
  "composer.builder.titleLabel": "Nombre de la feature",
  "composer.builder.titlePlaceholder":
    "Ej. Buscador de auditoría en tiempo real",
  "composer.builder.descriptionLabel": "Descripción",
  "composer.builder.descriptionPlaceholder":
    "Describí el problema, alcance y resultado esperado en Markdown…",
  "composer.builder.pendingNotice":
    "El borrador de Builder se conserva en memoria. El envío de features se conecta en el flujo Builder.",
  "composer.builder.submitButton": "Crear feature (próximamente)",
  "composer.attach.button": "Adjuntar archivo",
  "composer.attach.listAria": "Adjuntos del borrador",
  "composer.attach.pastedName": "pegado-{index}.txt",
  "composer.attach.includedAsText": "Se envía como texto",
  "composer.attach.binaryBlocked": "Requiere transporte binario",
  "composer.attach.binaryBlockingAlert":
    "No se puede enviar en Chat mientras haya adjuntos binarios ({names}). Quitalos para conservar y enviar el resto del borrador.",
  "composer.attach.removeAria": "Quitar adjunto {name}",
  "composer.attach.dropOverlay": "Soltá archivos o imágenes para adjuntarlos",
  "composer.slashMenu.aria": "Comandos disponibles",
  "composer.slashMenu.empty": "No hay comandos que coincidan.",
  "composer.mentionMenu.aria": "Mención de ruta de archivo",
  "composer.mentionMenu.unavailable":
    "La búsqueda de archivos aún no está disponible en kernd. Podés escribir una ruta relativa manualmente.",
  "composer.mentionMenu.insertPath": "Conservar ruta @{path}",
  "composer.mentionMenu.example": "Ej. @src/App.tsx",

  // Chat view
  "chat.header.untitled": "Nuevo chat",
  "chat.header.newChat": "Nuevo chat",
  "chat.header.archive": "Archivar chat",
  "chat.header.archiving": "Archivando…",
  "chat.header.interrupt": "Frenar",
  "chat.header.interrupting": "Frenando…",
  "chat.status.idle": "Listo",
  "chat.status.running": "Trabajando",
  "chat.status.archived": "Archivado",
  "chat.archived.readOnlyNotice":
    "Este chat está archivado. Su historial es de solo lectura.",
  "chat.empty.title": "Empezá una conversación",
  "chat.empty.subtitle":
    "Configurá proveedor, modelo y permisos abajo para iniciar un nuevo chat.",
  "chat.loading": "Cargando conversación…",
  "chat.history.aria": "Historial de mensajes",
  "chat.history.loadOlder": "Cargar mensajes anteriores",
  "chat.history.loadingOlder": "Cargando mensajes anteriores…",
  "chat.role.user": "Vos",
  "chat.role.assistant": "Agente",
  "chat.role.system": "Sistema",
  "chat.message.queued": "En cola",
  "chat.streaming.label": "Respuesta en curso",
  "chat.activity.heading": "Actividad del turno",
  "chat.tools.heading": "Herramientas usadas",
  "chat.tools.running": "En curso",
  "chat.tools.done": "Completada",
  "chat.tools.error": "Error",
  "chat.tools.input": "Entrada",
  "chat.tools.output": "Salida",
  "chat.files.heading": "Archivos tocados",
  "chat.files.created": "Creado",
  "chat.files.modified": "Modificado",
  "chat.files.deleted": "Eliminado",
  "chat.files.renamed": "Renombrado",
  "chat.permission.heading": "Permiso solicitado",
  "chat.permission.questionHeading": "Consulta del agente",
  "chat.permission.allow": "Aprobar",
  "chat.permission.deny": "Negar",
  "chat.permission.allowed": "Aprobado",
  "chat.permission.denied": "Negado",
  "chat.metrics.heading": "Uso y costo",
  "chat.metrics.inputTokens": "Entrada: {value}",
  "chat.metrics.outputTokens": "Salida: {value}",
  "chat.metrics.cacheReadTokens": "Caché lectura: {value}",
  "chat.metrics.cacheWriteTokens": "Caché escritura: {value}",
  "chat.metrics.costUsd": "Costo: {value}",
  "chat.metrics.notReported": "No informado",
  "chat.turnFailed.label": "El turno se detuvo o falló.",
  "chat.recovery.liveUnavailable":
    "Se recuperó el historial persistido tras reconectar. Los fragmentos y eventos de ejecución previos a la desconexión no están disponibles.",
  "chat.recovery.uncertainSend":
    "La conexión se interrumpió durante el envío. Revisá el estado recuperado antes de volver a enviar tu borrador.",
  "chat.markdown.remoteImageBlocked": "Imagen remota omitida ({alt})",

  // RPC errors (mapped by ErrorCode, never raw server messages)
  "errors.notFound": "No se encontró el recurso solicitado.",
  "errors.alreadyExists":
    "Ya existe un workspace con esos datos o esa carpeta.",
  "errors.invalidPath": "La carpeta elegida no existe o no es una ruta válida.",
  "errors.invalidParams": "Algunos datos ingresados no son válidos.",
  "errors.invalidState":
    "La operación no está disponible en el estado actual del chat.",
  "errors.chatBusy": "Ya hay un turno en ejecución en este chat.",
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
