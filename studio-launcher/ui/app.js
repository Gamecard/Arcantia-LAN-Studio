const invoke = window.__TAURI__.core.invoke;

const STRINGS = {
  de: {
    brandSub: "HOGWARTS MULTIPLAYER",
    navPlay: "Spielen",
    navServers: "Server",
    navHost: "LAN-Server",
    refresh: "Aktualisieren",
    logout: "Abmelden",
    certChangedTitle: "Server-Zertifikat hat sich geändert",
    trustCert: "Neuem Zertifikat vertrauen",
    signIn: "Anmelden",
    createAccount: "Account erstellen",
    signInHint: "Melde dich mit deinem lokalen Account auf diesem Server an.",
    registerHint: "Account wird lokal auf eurem Server gespeichert. Danach wählst du dein Haus.",
    username: "Benutzername",
    password: "Passwort",
    confirmPassword: "Passwort bestätigen",
    inviteCode: "Einladungscode",
    authFootnote: "Verschlüsselt per TLS 1.3 · Kein openhl.app · Kein externes Konto nötig",
    createCharTitle: "Wähle dein Haus",
    createCharSub: "Aussehen, Gesicht und Haare gestaltest du anschließend direkt im Spiel.",
    traitGryf: "Mut & Entschlossenheit",
    traitSlyth: "Ehrgeiz & List",
    traitRaven: "Weisheit & Scharfsinn",
    traitHuff: "Treue & Fleiß",
    wizard: "Zauberer",
    witch: "Hexe",
    createCharBtn: "Charakter erstellen",
    readyLabel: "BEREIT FÜR HOGWARTS",
    gameInstall: "Spielinstallation",
    serverAddr: "Server-Adresse",
    ratesLabel: "Server-Rates",
    playBtn: "SPIELEN",
    serversTitle: "Serverliste",
    serversSub: "Wähle deinen LAN-Server oder füge eine neue Adresse hinzu.",
    addServer: "+ Server hinzufügen",
    serverName: "Servername",
    save: "Speichern",
    hostTitle: "LAN-Server steuern",
    hostSub: "Hoste deine eigene Hogwarts-Welt direkt auf diesem PC (Port 7777 TCP & UDP).",
    startServer: "Server starten",
    stopServer: "Server beenden",
    status: "Status",
    lanAddress: "LAN-Adresse zum Weitergeben",
    copy: "Kopieren",
    tlsFingerprint: "TLS-Fingerprint (SHA-256)",
    serverLog: "Live Server-Log",
    serverAutoClose: "Beendet MySQL automatisch sauber beim Schließen",
    online: "Online",
    offline: "Server offline",
    checking: "Prüfe Server…",
    players: "Spieler",
    noPvp: "Kein PvP",
    pvp: "PvP",
    pvpEnforced: "PvP Enforced",
    gameOk: "Hogwarts Legacy bereit",
    gameMissing: "Nicht gefunden",
    lookSaved: "Aussehen gespeichert",
    lookNew: "Editor öffnet im Spiel",
    passMismatch: "Passwörter stimmen nicht überein.",
    pickHouse: "Bitte wähle zuerst ein Haus.",
    hostRunning: "Läuft (Port 7777)",
    hostStarting: "Startet (MySQL & Welt)…",
    hostStopped: "Gestoppt",
    copied: "In Zwischenablage kopiert!",
    steps: ["Startet", "Mod geladen", "Verbunden", "Welt lädt", "Im Spiel"],
    remove: "Entfernen",
    selected: "Aktiv",
    hostQuickOn: "LAN-Server läuft",
    hostQuickOff: "LAN-Server aus",
    stop: "Stoppen",
    start: "Starten",
    certOld: "Alt",
    certNew: "Neu",
    rememberPassword: "Passwort speichern",
    adminPlayersTitle: "Spieler & Charakter-Stats (Live)",
    adminStartFirst: "Starte den LAN-Server, um Spieler-Stats (Gold, XP & Stufe) live zu bearbeiten.",
    adminNoPlayers: "Noch keine Accounts auf diesem Server registriert.",
    adminLevel: "Stufe",
    adminXp: "XP",
    adminGold: "Gold",
    adminOnline: "Online im Spiel",
    adminOffline: "Offline",
    adminSavedLive: "Stats live im Spiel & in MySQL aktualisiert!",
    adminSavedDb: "Stats in MySQL gespeichert (beim nächsten Login aktiv).",
    adminDelChar: "Char löschen",
    adminDelCharConfirm: "Char wirklich löschen?",
    adminDelCharDone: "Charakter gelöscht! Account kann jetzt einen neuen Charakter erstellen.",
    adminDelAccTip: "Account + Charakter komplett löschen",
    adminDelAccConfirm: "Account löschen?",
    adminDelAccDone: "Account & Charakter komplett aus der Datenbank gelöscht.",
    updateCheck: "Updates prüfen",
    updateChecking: "Prüfe GitHub…",
    updateAvailable: "Update verfügbar",
    updateOpen: "Ansehen & aktualisieren",
    updateModalKicker: "GITHUB UPDATER",
    updateLater: "Später",
    updateInstall: "Jetzt aktualisieren & neu starten",
    updateInstalling: "Aktualisiere…",
    updateUpToDate: "Arcantia ist auf dem neuesten Stand",
    updateNoNotes: "Keine Änderungsnotizen vorhanden.",
    updateBadgeNew: "NEU",
    gameDirTitle: "Spielordner konfigurieren",
    gameDirSub: "Steam-Bibliotheken (libraryfolders.vdf), Proton und Epic werden automatisch erkannt. Liegt das Spiel an einem anderen Ort, kannst du den Ordner hier festlegen.",
    gameDirBrowse: "Durchsuchen…",
    gameDirAuto: "Auto-Erkennung",
    gameDirCancel: "Abbrechen",
    gameDirSaved: "Spielordner gespeichert!",
    gameDirPlaceholder: "Pfad zum Ordner 'Hogwarts Legacy'",
  },
  en: {
    brandSub: "HOGWARTS MULTIPLAYER",
    navPlay: "Play",
    navServers: "Servers",
    navHost: "LAN Server",
    refresh: "Refresh",
    logout: "Sign out",
    certChangedTitle: "Server certificate has changed",
    trustCert: "Trust new certificate",
    signIn: "Sign In",
    createAccount: "Create Account",
    signInHint: "Sign in with your local account on this server.",
    registerHint: "Your account is stored locally on your server. Next, choose your house.",
    username: "Username",
    password: "Password",
    confirmPassword: "Confirm password",
    inviteCode: "Invite code",
    authFootnote: "Encrypted via TLS 1.3 · No openhl.app · No external account required",
    createCharTitle: "Choose your House",
    createCharSub: "You will customize your face, hair, and look in-game on first join.",
    traitGryf: "Courage & Bravery",
    traitSlyth: "Ambition & Cunning",
    traitRaven: "Wisdom & Wit",
    traitHuff: "Loyalty & Dedication",
    wizard: "Wizard",
    witch: "Witch",
    createCharBtn: "Create Character",
    readyLabel: "READY FOR HOGWARTS",
    gameInstall: "Game Install",
    serverAddr: "Server Address",
    ratesLabel: "Server Rates",
    playBtn: "PLAY",
    serversTitle: "Server List",
    serversSub: "Select your LAN server or add a new address.",
    addServer: "+ Add Server",
    serverName: "Server Name",
    save: "Save",
    hostTitle: "LAN Server Control",
    hostSub: "Host your own Hogwarts world directly on this PC (Port 7777 TCP & UDP).",
    startServer: "Start Server",
    stopServer: "Stop Server",
    status: "Status",
    lanAddress: "LAN Address to share",
    copy: "Copy",
    tlsFingerprint: "TLS Fingerprint (SHA-256)",
    serverLog: "Live Server Log",
    serverAutoClose: "Cleanly stops MySQL when closing launcher",
    online: "Online",
    offline: "Server offline",
    checking: "Checking server…",
    players: "players",
    noPvp: "No PvP",
    pvp: "PvP",
    pvpEnforced: "PvP Enforced",
    gameOk: "Hogwarts Legacy ready",
    gameMissing: "Not found",
    lookSaved: "Appearance saved",
    lookNew: "Creator opens in-game",
    passMismatch: "Passwords do not match.",
    pickHouse: "Please pick a house first.",
    hostRunning: "Running (Port 7777)",
    hostStarting: "Starting (MySQL & world)…",
    hostStopped: "Stopped",
    copied: "Copied to clipboard!",
    steps: ["Launching", "Mod loaded", "Connected", "World", "In Game"],
    remove: "Remove",
    selected: "Active",
    hostQuickOn: "LAN Server online",
    hostQuickOff: "LAN Server off",
    stop: "Stop",
    start: "Start",
    certOld: "Old",
    certNew: "New",
    rememberPassword: "Remember password",
    adminPlayersTitle: "Players & Character Stats (Live)",
    adminStartFirst: "Start the LAN server to edit player stats (Gold, XP & Level) live.",
    adminNoPlayers: "No accounts registered on this server yet.",
    adminLevel: "Level",
    adminXp: "XP",
    adminGold: "Gold",
    adminOnline: "Online in-game",
    adminOffline: "Offline",
    adminSavedLive: "Stats updated live in-game & in MySQL!",
    adminSavedDb: "Stats saved to MySQL (active on next login).",
    adminDelChar: "Delete Char",
    adminDelCharConfirm: "Confirm delete char?",
    adminDelCharDone: "Character deleted! Account can now create a new character.",
    adminDelAccTip: "Delete entire account & character",
    adminDelAccConfirm: "Delete account?",
    adminDelAccDone: "Account & character permanently deleted from database.",
    updateCheck: "Check updates",
    updateChecking: "Checking GitHub…",
    updateAvailable: "Update available",
    updateOpen: "Review & update",
    updateModalKicker: "GITHUB UPDATER",
    updateLater: "Later",
    updateInstall: "Update & restart now",
    updateInstalling: "Updating…",
    updateUpToDate: "Arcantia is up to date",
    updateNoNotes: "No release notes provided.",
    updateBadgeNew: "NEW",
    gameDirTitle: "Configure Game Folder",
    gameDirSub: "Steam libraries (libraryfolders.vdf), Proton, and Epic are detected automatically. If your game is installed elsewhere, choose the folder here.",
    gameDirBrowse: "Browse…",
    gameDirAuto: "Auto-detect",
    gameDirCancel: "Cancel",
    gameDirSaved: "Game folder saved!",
    gameDirPlaceholder: "Path to 'Hogwarts Legacy' folder",
  },
  fr: {
    brandSub: "HOGWARTS MULTIJOUEUR",
    navPlay: "Jouer",
    navServers: "Serveurs",
    navHost: "Serveur LAN",
    refresh: "Actualiser",
    logout: "Déconnexion",
    certChangedTitle: "Le certificat du serveur a changé",
    trustCert: "Faire confiance au nouveau certificat",
    signIn: "Connexion",
    createAccount: "Créer un compte",
    signInHint: "Connectez-vous avec votre compte local sur ce serveur.",
    registerHint: "Votre compte est enregistré sur votre serveur. Choisissez ensuite votre maison.",
    username: "Nom d'utilisateur",
    password: "Mot de passe",
    confirmPassword: "Confirmer le mot de passe",
    inviteCode: "Code d'invitation",
    authFootnote: "Chiffré via TLS 1.3 · Aucun compte externe requis",
    createCharTitle: "Choisissez votre Maison",
    createCharSub: "Vous personnaliserez votre visage et vos cheveux en jeu lors de la première entrée.",
    traitGryf: "Courage & Bravoure",
    traitSlyth: "Ambition & Ruse",
    traitRaven: "Sagesse & Esprit",
    traitHuff: "Loyauté & Dévouement",
    wizard: "Sorcier",
    witch: "Sorcière",
    createCharBtn: "Créer le personnage",
    readyLabel: "PRÊT POUR POUDLARD",
    gameInstall: "Installation du jeu",
    serverAddr: "Adresse du serveur",
    ratesLabel: "Taux du serveur",
    playBtn: "JOUER",
    serversTitle: "Liste des serveurs",
    serversSub: "Sélectionnez votre serveur LAN ou ajoutez une adresse.",
    addServer: "+ Ajouter un serveur",
    serverName: "Nom du serveur",
    save: "Enregistrer",
    hostTitle: "Contrôle du serveur LAN",
    hostSub: "Hébergez votre propre monde Poudlard sur ce PC (Port 7777 TCP & UDP).",
    startServer: "Démarrer le serveur",
    stopServer: "Arrêter le serveur",
    status: "Statut",
    lanAddress: "Adresse LAN à partager",
    copy: "Copier",
    tlsFingerprint: "Empreinte TLS (SHA-256)",
    serverLog: "Journal du serveur en direct",
    serverAutoClose: "Arrête proprement MySQL à la fermeture",
    online: "En ligne",
    offline: "Serveur hors ligne",
    checking: "Vérification…",
    players: "joueurs",
    noPvp: "Sans JcJ",
    pvp: "JcJ",
    pvpEnforced: "JcJ intégral",
    gameOk: "Hogwarts Legacy prêt",
    gameMissing: "Introuvable",
    lookSaved: "Apparence enregistrée",
    lookNew: "Éditeur ouvert en jeu",
    passMismatch: "Les mots de passe ne correspondent pas.",
    pickHouse: "Veuillez d'abord choisir une maison.",
    hostRunning: "Actif (Port 7777)",
    hostStarting: "Démarrage (MySQL & monde)…",
    hostStopped: "Arrêté",
    copied: "Copié dans le presse-papiers !",
    steps: ["Lancement", "Mod chargé", "Connecté", "Monde", "En jeu"],
    remove: "Supprimer",
    selected: "Actif",
    hostQuickOn: "Serveur LAN actif",
    hostQuickOff: "Serveur LAN arrêté",
    stop: "Arrêter",
    start: "Démarrer",
    certOld: "Ancien",
    certNew: "Nouveau",
    rememberPassword: "Mémoriser le mot de passe",
    adminPlayersTitle: "Joueurs & Statistiques (En direct)",
    adminStartFirst: "Démarrez le serveur LAN pour modifier l'or, l'XP et le niveau en direct.",
    adminNoPlayers: "Aucun compte enregistré sur ce serveur.",
    adminLevel: "Niveau",
    adminXp: "XP",
    adminGold: "Or",
    adminOnline: "En ligne en jeu",
    adminOffline: "Hors ligne",
    adminSavedLive: "Statistiques mises à jour en direct et dans MySQL !",
    adminSavedDb: "Statistiques enregistrées dans MySQL.",
    adminDelChar: "Suppr. perso",
    adminDelCharConfirm: "Confirmer la suppression ?",
    adminDelCharDone: "Personnage supprimé !",
    adminDelAccTip: "Supprimer le compte et le personnage",
    adminDelAccConfirm: "Supprimer le compte ?",
    adminDelAccDone: "Compte et personnage supprimés.",
    updateCheck: "Vérifier les mises à jour",
    updateChecking: "Vérification GitHub…",
    updateAvailable: "Mise à jour disponible",
    updateOpen: "Voir & mettre à jour",
    updateModalKicker: "MISE À JOUR GITHUB",
    updateLater: "Plus tard",
    updateInstall: "Mettre à jour et redémarrer",
    updateInstalling: "Mise à jour…",
    updateUpToDate: "Arcantia est à jour",
    updateNoNotes: "Aucune note de version.",
    updateBadgeNew: "NOUVEAU",
    gameDirTitle: "Configurer le dossier du jeu",
    gameDirSub: "Les bibliothèques Steam (libraryfolders.vdf), Proton et Epic sont détectées automatiquement. Vous pouvez aussi définir un dossier personnalisé ici.",
    gameDirBrowse: "Parcourir…",
    gameDirAuto: "Détection auto",
    gameDirCancel: "Annuler",
    gameDirSaved: "Dossier du jeu enregistré !",
    gameDirPlaceholder: "Chemin vers le dossier 'Hogwarts Legacy'",
  },
  es: {
    brandSub: "HOGWARTS MULTIJUGADOR",
    navPlay: "Jugar",
    navServers: "Servidores",
    navHost: "Servidor LAN",
    refresh: "Actualizar",
    logout: "Cerrar sesión",
    certChangedTitle: "El certificado del servidor ha cambiado",
    trustCert: "Confiar en el nuevo certificado",
    signIn: "Iniciar sesión",
    createAccount: "Crear cuenta",
    signInHint: "Inicia sesión con tu cuenta local en este servidor.",
    registerHint: "Tu cuenta se guarda localmente en el servidor. Luego elegirás tu casa.",
    username: "Usuario",
    password: "Contraseña",
    confirmPassword: "Confirmar contraseña",
    inviteCode: "Código de invitación",
    authFootnote: "Cifrado con TLS 1.3 · Sin cuentas externas",
    createCharTitle: "Elige tu Casa",
    createCharSub: "Personalizarás tu rostro y cabello dentro del juego al entrar.",
    traitGryf: "Valor y Coraje",
    traitSlyth: "Ambición y Astucia",
    traitRaven: "Sabiduría e Ingenio",
    traitHuff: "Lealtad y Dedicación",
    wizard: "Mago",
    witch: "Bruja",
    createCharBtn: "Crear personaje",
    readyLabel: "LISTO PARA HOGWARTS",
    gameInstall: "Instalación del juego",
    serverAddr: "Dirección del servidor",
    ratesLabel: "Tasas del servidor",
    playBtn: "JUGAR",
    serversTitle: "Lista de servidores",
    serversSub: "Selecciona tu servidor LAN o añade una nueva dirección.",
    addServer: "+ Añadir servidor",
    serverName: "Nombre del servidor",
    save: "Guardar",
    hostTitle: "Control del servidor LAN",
    hostSub: "Aloja tu propio mundo de Hogwarts en este PC (Puerto 7777 TCP y UDP).",
    startServer: "Iniciar servidor",
    stopServer: "Detener servidor",
    status: "Estado",
    lanAddress: "Dirección LAN para compartir",
    copy: "Copiar",
    tlsFingerprint: "Huella TLS (SHA-256)",
    serverLog: "Registro del servidor en vivo",
    serverAutoClose: "Cierra MySQL limpiamente al salir",
    online: "En línea",
    offline: "Servidor desconectado",
    checking: "Comprobando servidor…",
    players: "jugadores",
    noPvp: "Sin JcJ",
    pvp: "JcJ",
    pvpEnforced: "JcJ con XP",
    gameOk: "Hogwarts Legacy listo",
    gameMissing: "No encontrado",
    lookSaved: "Apariencia guardada",
    lookNew: "Editor en el juego",
    passMismatch: "Las contraseñas no coinciden.",
    pickHouse: "Elige una casa primero.",
    hostRunning: "Activo (Puerto 7777)",
    hostStarting: "Iniciando (MySQL y mundo)…",
    hostStopped: "Detenido",
    copied: "¡Copiado al portapapeles!",
    steps: ["Iniciando", "Mod cargado", "Conectado", "Mundo", "En el juego"],
    remove: "Eliminar",
    selected: "Activo",
    hostQuickOn: "Servidor LAN activo",
    hostQuickOff: "Servidor LAN apagado",
    stop: "Detener",
    start: "Iniciar",
    certOld: "Antiguo",
    certNew: "Nuevo",
    rememberPassword: "Recordar contraseña",
    adminPlayersTitle: "Jugadores y Estadísticas (En vivo)",
    adminStartFirst: "Inicia el servidor LAN para editar oro, XP y nivel en vivo.",
    adminNoPlayers: "Aún no hay cuentas registradas.",
    adminLevel: "Nivel",
    adminXp: "XP",
    adminGold: "Oro",
    adminOnline: "En línea",
    adminOffline: "Desconectado",
    adminSavedLive: "¡Estadísticas actualizadas en vivo y en MySQL!",
    adminSavedDb: "Estadísticas guardadas en MySQL.",
    adminDelChar: "Borrar pers.",
    adminDelCharConfirm: "¿Confirmar borrado?",
    adminDelCharDone: "¡Personaje eliminado!",
    adminDelAccTip: "Eliminar cuenta y personaje",
    adminDelAccConfirm: "¿Eliminar cuenta?",
    adminDelAccDone: "Cuenta y personaje eliminados.",
    updateCheck: "Buscar actualizaciones",
    updateChecking: "Comprobando GitHub…",
    updateAvailable: "Actualización disponible",
    updateOpen: "Ver y actualizar",
    updateModalKicker: "ACTUALIZADOR GITHUB",
    updateLater: "Más tarde",
    updateInstall: "Actualizar y reiniciar ahora",
    updateInstalling: "Actualizando…",
    updateUpToDate: "Arcantia está actualizado",
    updateNoNotes: "Sin notas de versión.",
    updateBadgeNew: "NUEVO",
    gameDirTitle: "Configurar carpeta del juego",
    gameDirSub: "Las bibliotecas de Steam (libraryfolders.vdf), Proton y Epic se detectan automáticamente. Si el juego está en otra ruta, selecciónala aquí.",
    gameDirBrowse: "Examinar…",
    gameDirAuto: "Detección auto",
    gameDirCancel: "Cancelar",
    gameDirSaved: "¡Carpeta del juego guardada!",
    gameDirPlaceholder: "Ruta a la carpeta 'Hogwarts Legacy'",
  },
  pt: {
    brandSub: "HOGWARTS MULTIJOGADOR",
    navPlay: "Jogar",
    navServers: "Servidores",
    navHost: "Servidor LAN",
    refresh: "Atualizar",
    logout: "Sair",
    certChangedTitle: "O certificado do servidor mudou",
    trustCert: "Confiar no novo certificado",
    signIn: "Entrar",
    createAccount: "Criar conta",
    signInHint: "Entre com sua conta local neste servidor.",
    registerHint: "Sua conta fica salva localmente no servidor. Em seguida, escolha sua casa.",
    username: "Usuário",
    password: "Senha",
    confirmPassword: "Confirmar senha",
    inviteCode: "Código de convite",
    authFootnote: "Criptografado via TLS 1.3 · Sem conta externa",
    createCharTitle: "Escolha sua Casa",
    createCharSub: "Você personalizará rosto e cabelo dentro do jogo ao entrar.",
    traitGryf: "Coragem e Bravura",
    traitSlyth: "Ambição e Astúcia",
    traitRaven: "Sabedoria e Engenho",
    traitHuff: "Lealdade e Dedicação",
    wizard: "Bruxo",
    witch: "Bruxa",
    createCharBtn: "Criar personagem",
    readyLabel: "PRONTO PARA HOGWARTS",
    gameInstall: "Instalação do jogo",
    serverAddr: "Endereço do servidor",
    ratesLabel: "Taxas do servidor",
    playBtn: "JOGAR",
    serversTitle: "Lista de servidores",
    serversSub: "Selecione seu servidor LAN ou adicione um endereço.",
    addServer: "+ Adicionar servidor",
    serverName: "Nome do servidor",
    save: "Salvar",
    hostTitle: "Controle do servidor LAN",
    hostSub: "Hospede seu próprio mundo de Hogwarts neste PC (Porta 7777 TCP e UDP).",
    startServer: "Iniciar servidor",
    stopServer: "Parar servidor",
    status: "Status",
    lanAddress: "Endereço LAN para compartilhar",
    copy: "Copiar",
    tlsFingerprint: "Impressão digital TLS (SHA-256)",
    serverLog: "Log do servidor ao vivo",
    serverAutoClose: "Encerra o MySQL com segurança ao fechar",
    online: "Online",
    offline: "Servidor offline",
    checking: "Verificando servidor…",
    players: "jogadores",
    noPvp: "Sem PvP",
    pvp: "PvP",
    pvpEnforced: "PvP com XP",
    gameOk: "Hogwarts Legacy pronto",
    gameMissing: "Não encontrado",
    lookSaved: "Aparência salva",
    lookNew: "Criador abre no jogo",
    passMismatch: "As senhas não coincidem.",
    pickHouse: "Escolha uma casa primeiro.",
    hostRunning: "Ativo (Porta 7777)",
    hostStarting: "Iniciando (MySQL e mundo)…",
    hostStopped: "Parado",
    copied: "Copiado para a área de transferência!",
    steps: ["Iniciando", "Mod carregado", "Conectado", "Mundo", "No jogo"],
    remove: "Remover",
    selected: "Ativo",
    hostQuickOn: "Servidor LAN ativo",
    hostQuickOff: "Servidor LAN desligado",
    stop: "Parar",
    start: "Iniciar",
    certOld: "Antigo",
    certNew: "Novo",
    rememberPassword: "Lembrar senha",
    adminPlayersTitle: "Jogadores e Atributos (Ao vivo)",
    adminStartFirst: "Inicie o servidor LAN para editar ouro, XP e nível ao vivo.",
    adminNoPlayers: "Nenhuma conta registrada ainda.",
    adminLevel: "Nível",
    adminXp: "XP",
    adminGold: "Ouro",
    adminOnline: "Online no jogo",
    adminOffline: "Offline",
    adminSavedLive: "Atributos atualizados ao vivo e no MySQL!",
    adminSavedDb: "Atributos salvos no MySQL.",
    adminDelChar: "Excluir pers.",
    adminDelCharConfirm: "Confirmar exclusão?",
    adminDelCharDone: "Personagem excluído!",
    adminDelAccTip: "Excluir conta e personagem",
    adminDelAccConfirm: "Excluir conta?",
    adminDelAccDone: "Conta e personagem excluídos.",
    updateCheck: "Verificar atualizações",
    updateChecking: "Verificando GitHub…",
    updateAvailable: "Atualização disponível",
    updateOpen: "Ver e atualizar",
    updateModalKicker: "ATUALIZADOR GITHUB",
    updateLater: "Depois",
    updateInstall: "Atualizar e reiniciar agora",
    updateInstalling: "Atualizando…",
    updateUpToDate: "Arcantia está atualizado",
    updateNoNotes: "Sem notas da versão.",
    updateBadgeNew: "NOVO",
    gameDirTitle: "Configurar pasta do jogo",
    gameDirSub: "Bibliotecas Steam (libraryfolders.vdf), Proton e Epic são detectadas automaticamente. Se o jogo estiver em outro local, escolha a pasta aqui.",
    gameDirBrowse: "Procurar…",
    gameDirAuto: "Detecção auto",
    gameDirCancel: "Cancelar",
    gameDirSaved: "Pasta do jogo salva!",
    gameDirPlaceholder: "Caminho para a pasta 'Hogwarts Legacy'",
  },
  it: {
    brandSub: "HOGWARTS MULTIGIOCATORE",
    navPlay: "Gioca",
    navServers: "Server",
    navHost: "Server LAN",
    refresh: "Aggiorna",
    logout: "Esci",
    certChangedTitle: "Il certificato del server è cambiato",
    trustCert: "Fidati del nuovo certificato",
    signIn: "Accedi",
    createAccount: "Crea account",
    signInHint: "Accedi con il tuo account locale su questo server.",
    registerHint: "L'account viene salvato localmente sul server. Poi sceglierai la tua Casa.",
    username: "Nome utente",
    password: "Password",
    confirmPassword: "Conferma password",
    inviteCode: "Codice invito",
    authFootnote: "Crittografato con TLS 1.3 · Nessun account esterno richiesto",
    createCharTitle: "Scegli la tua Casa",
    createCharSub: "Personalizzerai volto e capelli direttamente nel gioco al primo accesso.",
    traitGryf: "Coraggio e Audacia",
    traitSlyth: "Ambizione e Astuzia",
    traitRaven: "Saggezza e Ingegno",
    traitHuff: "Lealtà e Dedizione",
    wizard: "Mago",
    witch: "Strega",
    createCharBtn: "Crea personaggio",
    readyLabel: "PRONTO PER HOGWARTS",
    gameInstall: "Installazione gioco",
    serverAddr: "Indirizzo server",
    ratesLabel: "Moltiplicatori server",
    playBtn: "GIOCA",
    serversTitle: "Elenco server",
    serversSub: "Seleziona il tuo server LAN o aggiungi un indirizzo.",
    addServer: "+ Aggiungi server",
    serverName: "Nome server",
    save: "Salva",
    hostTitle: "Controllo Server LAN",
    hostSub: "Ospita il tuo mondo di Hogwarts su questo PC (Porta 7777 TCP e UDP).",
    startServer: "Avvia server",
    stopServer: "Ferma server",
    status: "Stato",
    lanAddress: "Indirizzo LAN da condividere",
    copy: "Copia",
    tlsFingerprint: "Impronta TLS (SHA-256)",
    serverLog: "Log server in tempo reale",
    serverAutoClose: "Chiude MySQL in modo pulito all'uscita",
    online: "Online",
    offline: "Server offline",
    checking: "Verifica server…",
    players: "giocatori",
    noPvp: "No PvP",
    pvp: "PvP",
    pvpEnforced: "PvP con XP",
    gameOk: "Hogwarts Legacy pronto",
    gameMissing: "Non trovato",
    lookSaved: "Aspetto salvato",
    lookNew: "Editor nel gioco",
    passMismatch: "Le password non coincidono.",
    pickHouse: "Scegli prima una Casa.",
    hostRunning: "Attivo (Porta 7777)",
    hostStarting: "Avvio (MySQL e mondo)…",
    hostStopped: "Fermo",
    copied: "Copiato negli appunti!",
    steps: ["Avvio", "Mod caricato", "Connesso", "Mondo", "In gioco"],
    remove: "Rimuovi",
    selected: "Attivo",
    hostQuickOn: "Server LAN attivo",
    hostQuickOff: "Server LAN spento",
    stop: "Ferma",
    start: "Avvia",
    certOld: "Vecchio",
    certNew: "Nuovo",
    rememberPassword: "Ricorda password",
    adminPlayersTitle: "Giocatori e Statistiche (Live)",
    adminStartFirst: "Avvia il server LAN per modificare oro, XP e livello in tempo reale.",
    adminNoPlayers: "Nessun account registrato su questo server.",
    adminLevel: "Livello",
    adminXp: "XP",
    adminGold: "Oro",
    adminOnline: "Online in gioco",
    adminOffline: "Offline",
    adminSavedLive: "Statistiche aggiornate in gioco e su MySQL!",
    adminSavedDb: "Statistiche salvate su MySQL.",
    adminDelChar: "Elimina pers.",
    adminDelCharConfirm: "Confermi eliminazione?",
    adminDelCharDone: "Personaggio eliminato!",
    adminDelAccTip: "Elimina account e personaggio",
    adminDelAccConfirm: "Eliminare account?",
    adminDelAccDone: "Account e personaggio eliminati.",
    updateCheck: "Controlla aggiornamenti",
    updateChecking: "Controllo GitHub…",
    updateAvailable: "Aggiornamento disponibile",
    updateOpen: "Vedi e aggiorna",
    updateModalKicker: "AGGIORNAMENTO GITHUB",
    updateLater: "Più tardi",
    updateInstall: "Aggiorna e riavvia ora",
    updateInstalling: "Aggiornamento…",
    updateUpToDate: "Arcantia è aggiornato",
    updateNoNotes: "Nessuna nota di rilascio.",
    updateBadgeNew: "NUOVO",
    gameDirTitle: "Configura cartella del gioco",
    gameDirSub: "Le librerie Steam (libraryfolders.vdf), Proton ed Epic vengono rilevate automaticamente. Se il gioco è in un altro percorso, selezionalo qui.",
    gameDirBrowse: "Sfoglia…",
    gameDirAuto: "Rileva auto",
    gameDirCancel: "Annulla",
    gameDirSaved: "Cartella del gioco salvata!",
    gameDirPlaceholder: "Percorso della cartella 'Hogwarts Legacy'",
  },
};

const HOUSE_COLORS = {
  Gryffindor: "linear-gradient(135deg, #a61c28, #d4a13c)",
  Slytherin: "linear-gradient(135deg, #1b6b45, #9eb5ad)",
  Ravenclaw: "linear-gradient(135deg, #1c4c8c, #c08a4b)",
  Hufflepuff: "linear-gradient(135deg, #d8a627, #3d3524)",
};

let state = {
  lang: "de",
  config: null,
  session: null,
  canHost: false,
  lanIp: "127.0.0.1",
  gameFound: false,
  os: "Linux",
  protocolVersion: 11,
  appVersion: "1.5.2",
  updateInfo: null,
  updating: false,
  authMode: "login",
  selectedHouse: "Gryffindor",
  selectedGender: "Male",
  probes: {},
  hostStatus: null,
  adminPlayers: [],
  launching: false,
  modWasActive: false,
};

let resumeBackdropAnimation = () => {};

const $ = (id) => document.getElementById(id);
const SUPPORTED_ISO_TAGS = new Set([
  "de", "en", "fr", "es", "pt", "it", "nl", "sv", "da", "no", "fi", "pl", "cs", "hu", "ro", "tr", "ru", "uk", "ja", "ko", "zh",
]);
const t = (key) => {
  const dict = STRINGS[state.lang];
  if (dict && dict[key] !== undefined) return dict[key];
  if (state.lang !== "de" && STRINGS.en && STRINGS.en[key] !== undefined) return STRINGS.en[key];
  return STRINGS.de[key] || key;
};

function localizeMultilingual(raw) {
  if (!raw || typeof raw !== "string" || !raw.includes(" :: ")) return raw || "";
  const wanted = state.lang || "de";
  let baseDe = null;
  let enFallback = null;
  let exact = null;
  const parts = raw.split(" :: ");
  for (let i = 0; i < parts.length; i++) {
    const p = parts[i].trim();
    if (!p) continue;
    const colon = p.indexOf(":");
    if (colon > 0) {
      const tag = p.slice(0, colon);
      if (SUPPORTED_ISO_TAGS.has(tag)) {
        const body = p.slice(colon + 1).trim();
        if (!body) continue;
        if (tag === wanted && !exact) exact = body;
        if (tag === "en" && !enFallback) enFallback = body;
        if (tag === "de" && !baseDe) baseDe = body;
        continue;
      }
    }
    if (i === 0) {
      baseDe = p;
      if (wanted === "de" && !exact) exact = p;
    } else if (i === 1 && !enFallback) {
      enFallback = p;
      if (wanted === "en" && !exact) exact = p;
    }
  }
  if (exact) return exact;
  if (wanted !== "de" && enFallback) return enFallback;
  return baseDe || enFallback || raw;
}

let toastTimer = null;
function showToast(msg, isError = false) {
  const el = $("toast");
  el.textContent = msg;
  el.classList.toggle("error", isError);
  el.classList.remove("hidden");
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => el.classList.add("hidden"), 4200);
}

function applyI18n() {
  document.documentElement.lang = state.lang || "de";
  document.querySelectorAll("[data-i18n]").forEach((el) => {
    const key = el.getAttribute("data-i18n");
    el.textContent = t(key);
  });
  const logoutBtn = $("btn-logout-mini");
  if (logoutBtn) logoutBtn.title = t("logout");
  const refreshBtn = $("btn-refresh-hero");
  if (refreshBtn) refreshBtn.title = t("refresh");
  const sel = $("lang-select");
  if (sel && sel.value !== state.lang) {
    sel.value = state.lang;
  }
  renderAll();
  if (state.adminPlayers.length) {
    renderAdminPlayers();
  }
}

function switchView(view) {
  document.querySelectorAll(".view").forEach((v) => v.classList.remove("active"));
  document.querySelectorAll(".nav-item").forEach((n) => n.classList.remove("active"));
  $(`view-${view}`).classList.add("active");
  $(`nav-${view}`).classList.add("active");
  document.body.classList.toggle("mode-host", view === "host");
  if (view === "host" && state.hostStatus && state.hostStatus.ready) {
    loadAdminPlayers();
  }
}

function syncAuthInputs() {
  const cur = currentServer();
  if (!cur) return;
  $("input-username").value = cur.username || "";
  const remember = cur.remember_password !== false;
  $("input-remember").checked = remember;
  $("input-password").value = remember && cur.password ? cur.password : "";
}

function currentServer() {
  if (!state.config || !state.config.servers.length) return null;
  return state.config.servers[state.config.selected] || state.config.servers[0];
}

function pvpLabel(mode) {
  if (mode === "pvp") return t("pvp");
  if (mode === "pvp_enforced") return t("pvpEnforced");
  return t("noPvp");
}

function renderAll() {
  if (!state.config) return;
  const idx = state.config.selected;
  const srv = currentServer();
  const probe = state.probes[idx];

  $("nav-server-count").textContent = state.config.servers.length;
  $("version-tag").textContent = `v${state.appVersion} · ${state.os} · Proto ${state.protocolVersion}`;
  $("nav-host").classList.toggle("hidden", !state.canHost);
  $("quick-host-pill").classList.toggle("hidden", !state.canHost);
  renderUpdateUi();

  const gameDirTip = state.config.game_dir
    ? `${t("gameDirTitle")}: ${state.config.game_dir}`
    : `${t("gameDirTitle")} (${t("gameMissing")})`;
  $("btn-game-dir-sidebar").title = gameDirTip;
  $("btn-game-dir-sidebar").classList.toggle("missing", !state.gameFound);

  // Hero Header
  const rawServerName = (probe && probe.status === "online" && probe.server_name) || (srv ? srv.name : "Arcantia");
  $("hero-server-name").textContent = localizeMultilingual(rawServerName);
  const dot = $("hero-status-dot");
  dot.className = "pulse-dot";
  if (!probe) {
    dot.classList.add("warn");
    $("hero-status-text").textContent = t("checking");
    $("hero-pvp").textContent = "—";
    $("hero-motd").textContent = "";
  } else if (probe.status === "online") {
    dot.classList.add("on");
    $("hero-status-text").textContent = `${t("online")} · ${probe.players_online}/${probe.max_players} ${t("players")} · ${probe.ping_ms} ms`;
    $("hero-pvp").textContent = pvpLabel(probe.pvp_mode);
    $("hero-motd").textContent = localizeMultilingual(probe.motd || "");
  } else if (probe.status === "mismatch") {
    dot.classList.add("warn");
    $("hero-status-text").textContent = t("certChangedTitle");
    $("hero-pvp").textContent = "TLS";
    $("hero-motd").textContent = "";
  } else {
    dot.classList.add("err");
    $("hero-status-text").textContent = t("offline");
    $("hero-pvp").textContent = srv ? srv.address : "—";
    $("hero-motd").textContent = "";
  }

  // Mismatch banner
  if (probe && probe.status === "mismatch") {
    $("mismatch-banner").classList.remove("hidden");
    $("mismatch-details").textContent = `${t("certOld")}: ${probe.expected_fp}\n${t("certNew")}: ${probe.actual_fp}`;
  } else {
    $("mismatch-banner").classList.add("hidden");
  }

  // Center Stage: Auth vs Creator vs Ready
  const loggedHere = state.session && state.session.server_index === idx;
  const hasChar = loggedHere && state.session.character;

  $("panel-auth").classList.toggle("hidden", !!loggedHere);
  $("panel-creator").classList.toggle("hidden", !(loggedHere && !hasChar));
  $("panel-ready").classList.toggle("hidden", !hasChar);

  // Sidebar User Chip
  if (loggedHere) {
    $("sidebar-user").classList.remove("hidden");
    $("sidebar-username").textContent = state.session.username;
    $("sidebar-avatar").textContent = state.session.username.slice(0, 1).toUpperCase();
    $("sidebar-house").textContent = hasChar ? state.session.character.house : t("createCharTitle");
  } else {
    $("sidebar-user").classList.add("hidden");
  }

  // Auth mode
  const regOpen = !probe || probe.status !== "online" || probe.registration_open;
  const inviteReq = probe && probe.status === "online" && probe.invite_required;
  if (!regOpen && state.authMode === "register") state.authMode = "login";
  document.querySelectorAll("#auth-tabs .seg-btn").forEach((b) => {
    b.classList.toggle("active", b.dataset.auth === state.authMode);
    if (b.dataset.auth === "register") b.disabled = !regOpen;
  });
  $("field-confirm").classList.toggle("hidden", state.authMode !== "register");
  $("field-invite").classList.toggle("hidden", !(state.authMode === "register" && inviteReq));
  $("auth-hint").textContent = state.authMode === "register" ? t("registerHint") : t("signInHint");
  $("btn-auth-label").textContent = state.authMode === "register" ? t("createAccount") : t("signIn");

  // Character Ready card
  if (hasChar) {
    const c = state.session.character;
    $("char-name").textContent = c.name;
    $("char-house-tag").textContent = c.house;
    $("char-gender-tag").textContent = c.gender === "Female" ? t("witch") : t("wizard");
    $("char-look-tag").textContent = c.has_look ? t("lookSaved") : t("lookNew");
    $("char-emblem").textContent = c.house.slice(0, 1).toUpperCase();
    $("char-emblem").style.background = HOUSE_COLORS[c.house] || HOUSE_COLORS.Gryffindor;
    $("meta-game-status").textContent = state.gameFound ? t("gameOk") : t("gameMissing");
    $("meta-game-status").classList.toggle("missing", !state.gameFound);
    $("meta-game-card").title = gameDirTip;
    $("meta-server-addr").textContent = srv ? srv.address : "—";
    $("meta-rates").textContent = (probe && probe.rates) || "1x";
  }

  // Play Button enabled? (während des Starts gegen Doppelklicks sperren)
  const canPlay = !!(hasChar && probe && probe.status === "online" && probe.compatible && !state.launching);
  $("btn-play").disabled = !canPlay;

  // Render Servers List
  renderServerList();
  renderHostPanel();
}

function renderServerList() {
  const container = $("server-list");
  container.innerHTML = "";
  state.config.servers.forEach((srv, i) => {
    const probe = state.probes[i];
    const row = document.createElement("div");
    row.className = "server-row" + (i === state.config.selected ? " selected" : "");
    const statusText = !probe
      ? t("checking")
      : probe.status === "online"
      ? `${t("online")} · ${probe.players_online}/${probe.max_players} · ${probe.ping_ms} ms`
      : t("offline");
    const dotCls = !probe ? "warn" : probe.status === "online" ? "on" : "off";

    row.innerHTML = `
      <div>
        <div class="srv-title">${escapeHtml(srv.name)}</div>
        <div class="srv-addr">${escapeHtml(srv.address)}</div>
      </div>
      <div class="srv-right">
        <span class="pulse-dot ${dotCls}"></span>
        <span>${escapeHtml(statusText)}</span>
        ${state.config.servers.length > 1 ? `<button class="ghost-btn small btn-del" data-del="${i}">${escapeHtml(t("remove"))}</button>` : ""}
      </div>
    `;
    row.addEventListener("click", async (e) => {
      if (e.target.closest(".btn-del")) return;
      state.config = await invoke("select_server", { index: i });
      state.session = null;
      syncAuthInputs();
      switchView("play");
      renderAll();
      await probeOne(i);
    });
    const delBtn = row.querySelector(".btn-del");
    if (delBtn) {
      delBtn.addEventListener("click", async (e) => {
        e.stopPropagation();
        try {
          state.config = await invoke("remove_server", { index: i });
          state.session = null;
          state.probes = {};
          renderAll();
          probeAll();
        } catch (err) {
          showToast(String(err), true);
        }
      });
    }
    container.appendChild(row);
  });
}

function renderHostPanel() {
  const hs = state.hostStatus;
  if (!hs) return;
  const dotCls = hs.running ? (hs.ready ? "on" : "warn") : "off";
  const label = hs.running ? (hs.ready ? t("hostRunning") : t("hostStarting")) : t("hostStopped");

  $("nav-host-dot").className = `status-dot ${dotCls}`;
  $("host-dot").className = `pulse-dot ${dotCls}`;
  $("host-status-label").textContent = label;
  $("host-address").textContent = hs.address;
  $("host-fp").textContent = hs.fingerprint || "—";

  $("btn-host-start").classList.toggle("hidden", hs.running);
  $("btn-host-stop").classList.toggle("hidden", !hs.running);

  $("quick-host-dot").className = `pulse-dot ${dotCls}`;
  $("quick-host-text").textContent = hs.running ? t("hostQuickOn") : t("hostQuickOff");
  $("btn-quick-host").textContent = hs.running ? t("stop") : t("start");

  const logEl = $("host-logs");
  const atBottom = logEl.scrollHeight - logEl.scrollTop - logEl.clientHeight < 40;
  logEl.textContent = hs.logs.join("\n");
  if (atBottom) logEl.scrollTop = logEl.scrollHeight;

  if (!hs.running || !hs.ready) {
    $("admin-players-empty").textContent = t("adminStartFirst");
    $("admin-players-empty").classList.remove("hidden");
    $("admin-players-list").classList.add("hidden");
  }
}

async function loadAdminPlayers() {
  if (!state.canHost || !state.hostStatus || !state.hostStatus.ready) {
    $("admin-players-empty").textContent = t("adminStartFirst");
    $("admin-players-empty").classList.remove("hidden");
    $("admin-players-list").classList.add("hidden");
    return;
  }
  try {
    state.adminPlayers = await invoke("admin_list_players");
    renderAdminPlayers();
  } catch (err) {
    $("admin-players-empty").textContent = String(err);
    $("admin-players-empty").classList.remove("hidden");
    $("admin-players-list").classList.add("hidden");
  }
}

function renderAdminPlayers() {
  const listEl = $("admin-players-list");
  const emptyEl = $("admin-players-empty");
  if (!state.adminPlayers.length) {
    emptyEl.textContent = t("adminNoPlayers");
    emptyEl.classList.remove("hidden");
    listEl.classList.add("hidden");
    return;
  }
  emptyEl.classList.add("hidden");
  listEl.classList.remove("hidden");
  listEl.innerHTML = "";

  state.adminPlayers.forEach((p) => {
    const row = document.createElement("div");
    row.className = "admin-player-row";
    const statusLabel = p.online ? t("adminOnline") : t("adminOffline");
    row.innerHTML = `
      <div class="admin-player-id">
        <div class="admin-player-name">
          <span class="pulse-dot ${p.online ? "on" : "off"}"></span>
          <span>${escapeHtml(p.username)}</span>
        </div>
        <div class="admin-player-sub">${escapeHtml(p.house)} · ${escapeHtml(statusLabel)}</div>
      </div>
      <label class="admin-field">
        <span>${escapeHtml(t("adminLevel"))}</span>
        <input type="number" min="1" max="1000" value="${escapeHtml(p.level)}" class="inp-lvl" />
      </label>
      <label class="admin-field">
        <span>${escapeHtml(t("adminXp"))}</span>
        <input type="number" min="0" value="${escapeHtml(p.experience)}" class="inp-xp" />
      </label>
      <label class="admin-field">
        <span>${escapeHtml(t("adminGold"))}</span>
        <input type="number" min="0" value="${escapeHtml(p.gold)}" class="inp-gold" />
      </label>
      <div class="admin-actions">
        <button type="button" class="quick-chip btn-add-gold" title="+500 Gold">+500G</button>
        <button type="button" class="quick-chip btn-add-xp" title="+500 XP">+500XP</button>
        <button type="button" class="btn-gold small btn-save-stats">${escapeHtml(t("save"))}</button>
        <button type="button" class="btn-del-char" title="${escapeHtml(t("adminDelChar"))}">${escapeHtml(t("adminDelChar"))}</button>
        <button type="button" class="btn-del-acc" title="${escapeHtml(t("adminDelAccTip"))}">✕</button>
      </div>
    `;
    const lvlInp = row.querySelector(".inp-lvl");
    const xpInp = row.querySelector(".inp-xp");
    const goldInp = row.querySelector(".inp-gold");

    row.querySelector(".btn-add-gold").addEventListener("click", () => {
      goldInp.value = Math.max(0, parseInt(goldInp.value || "0", 10) + 500);
    });
    row.querySelector(".btn-add-xp").addEventListener("click", () => {
      xpInp.value = Math.max(0, parseInt(xpInp.value || "0", 10) + 500);
    });
    row.querySelector(".btn-save-stats").addEventListener("click", async (ev) => {
      const btn = ev.currentTarget;
      btn.disabled = true;
      try {
        const res = await invoke("admin_update_player_stats", {
          accountId: p.account_id,
          level: Math.max(1, parseInt(lvlInp.value || "1", 10) || 1),
          experience: Math.max(0, parseInt(xpInp.value || "0", 10) || 0),
          gold: Math.max(0, parseInt(goldInp.value || "0", 10) || 0),
        });
        showToast(res.live ? t("adminSavedLive") : t("adminSavedDb"));
        await loadAdminPlayers();
      } catch (err) {
        showToast(String(err), true);
      } finally {
        btn.disabled = false;
      }
    });

    const wireDelete = (btn, deleteAccount, idleText, armedText, doneText) => {
      let disarmTimer = null;
      btn.addEventListener("click", async () => {
        if (!btn.classList.contains("armed")) {
          btn.classList.add("armed");
          btn.textContent = armedText;
          clearTimeout(disarmTimer);
          disarmTimer = setTimeout(() => {
            btn.classList.remove("armed");
            btn.textContent = idleText;
          }, 4000);
          return;
        }
        clearTimeout(disarmTimer);
        btn.disabled = true;
        try {
          await invoke("admin_delete_player", {
            accountId: p.account_id,
            deleteAccount,
          });
          if (state.session && state.session.username.toLowerCase() === p.username.toLowerCase()) {
            await invoke("logout");
            state.session = null;
            renderAll();
          }
          showToast(doneText);
          await loadAdminPlayers();
        } catch (err) {
          showToast(String(err), true);
          btn.classList.remove("armed");
          btn.textContent = idleText;
          btn.disabled = false;
        }
      });
    };
    wireDelete(
      row.querySelector(".btn-del-char"),
      false,
      t("adminDelChar"),
      t("adminDelCharConfirm"),
      t("adminDelCharDone"),
    );
    wireDelete(
      row.querySelector(".btn-del-acc"),
      true,
      "✕",
      t("adminDelAccConfirm"),
      t("adminDelAccDone"),
    );
    listEl.appendChild(row);
  });
}

function escapeHtml(s) {
  return String(s).replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
}

async function probeOne(index) {
  try {
    const res = await invoke("probe_server", { index });
    state.probes[index] = res;
    if (res.status === "online" && res.server_name) {
      const init = await invoke("get_init_state");
      state.config = init.config;
    }
    renderAll();
  } catch (e) {
    state.probes[index] = { status: "offline", error: String(e) };
    renderAll();
  }
}

async function probeAll() {
  if (!state.config) return;
  await Promise.all(state.config.servers.map((_, i) => probeOne(i)));
}

async function pollHost() {
  if (!state.canHost || document.hidden) return;
  try {
    const prevReady = state.hostStatus && state.hostStatus.ready;
    state.hostStatus = await invoke("server_status");
    renderHostPanel();
    if (!prevReady && state.hostStatus.ready) {
      probeOne(state.config.selected);
      loadAdminPlayers();
    }
  } catch (_) {}
}

async function pollModStatus() {
  if (!state.launching) return;
  try {
    const st = await invoke("get_mod_status");
    if (st.active) {
      state.modWasActive = true;
    }
    const isFinished = st.stage === "Finished";
    const box = $("launch-progress");
    box.classList.remove("hidden");
    const row = $("steps-row");
    row.innerHTML = "";
    const rawSteps = t("steps");
    const labels = Array.isArray(rawSteps) ? rawSteps : STRINGS.de.steps;
    labels.forEach((lbl, i) => {
      const num = i + 1;
      const div = document.createElement("div");
      if (isFinished) {
        div.className = "step-pill done";
      } else if (st.is_error) {
        div.className = "step-pill" + (st.step >= num ? " done" : "");
      } else {
        div.className = "step-pill" + (st.step >= num ? " done" : st.step + 1 === num ? " active" : "");
      }
      div.textContent = String(lbl);
      row.appendChild(div);
    });
    if (st.message || st.stage !== "waiting") {
      $("launch-msg").textContent = st.message || "";
    }
    if (st.is_error) {
      showToast(st.message, true);
      state.launching = false;
      state.modWasActive = false;
      renderAll();
      resumeBackdropAnimation();
    } else if (isFinished || (state.modWasActive && !st.active)) {
      state.launching = false;
      state.modWasActive = false;
      renderAll();
      resumeBackdropAnimation();
    }
  } catch (_) {}
}

function sanitizeCustomLocaleStrings(rawStrings) {
  const clean = {};
  if (!rawStrings || typeof rawStrings !== "object" || Array.isArray(rawStrings)) {
    return clean;
  }
  for (const [key, val] of Object.entries(rawStrings)) {
    if (key === "steps") {
      if (Array.isArray(val) && val.length > 0 && val.every((item) => typeof item === "string")) {
        clean.steps = val.slice(0, 5);
      }
    } else if (typeof val === "string") {
      clean[key] = val;
    }
  }
  return clean;
}

async function init() {
  const data = await invoke("get_init_state");
  state.config = data.config;
  if (data.custom_locales && typeof data.custom_locales === "object") {
    const sel = $("lang-select");
    for (const [code, entry] of Object.entries(data.custom_locales)) {
      if (entry && entry.strings && typeof entry.strings === "object" && !Array.isArray(entry.strings)) {
        const safeStrings = sanitizeCustomLocaleStrings(entry.strings);
        STRINGS[code] = Object.assign({}, STRINGS.en, STRINGS[code] || {}, safeStrings);
        if (sel && !Array.from(sel.options).some((opt) => opt.value === code)) {
          const opt = document.createElement("option");
          opt.value = code;
          opt.textContent =
            typeof entry.label === "string" && entry.label.trim()
              ? entry.label.trim()
              : `${code.toUpperCase()} · ${code}`;
          sel.appendChild(opt);
        }
      }
    }
  }
  const savedLang = (data.config.lang || "de").toLowerCase();
  state.lang = STRINGS[savedLang] ? savedLang : "de";
  state.session = data.session;
  state.canHost = data.can_host;
  state.lanIp = data.lan_ip;
  state.gameFound = data.game_found;
  state.os = data.os;
  state.protocolVersion = data.protocol_version;
  state.appVersion = data.app_version || "1.5.2";

  syncAuthInputs();

  // Default Gryffindor tile selected
  document.querySelector('.house-tile[data-house="Gryffindor"]').classList.add("selected");

  applyI18n();
  setupUpdateListener();
  checkForUpdates(true);
  await pollHost();
  await probeAll();

  setInterval(pollHost, 2000);
  setInterval(pollModStatus, 1200);
  setInterval(() => probeOne(state.config.selected), 15000);
}

function renderUpdateUi() {
  const btn = $("btn-update-sidebar");
  const label = $("update-sidebar-label");
  const badge = $("update-sidebar-badge");
  const banner = $("update-banner");
  const info = state.updateInfo;
  if (info && info.has_update) {
    btn.classList.add("has-update");
    label.textContent = `${t("updateAvailable")} (${info.tag})`;
    badge.textContent = t("updateBadgeNew");
    badge.classList.remove("hidden");
    $("update-banner-title").textContent = `${t("updateAvailable")}: ${info.tag}`;
    $("update-banner-sub").textContent = info.release_name || info.tag;
    banner.classList.remove("hidden");
  } else {
    btn.classList.remove("has-update");
    label.textContent = t("updateCheck");
    badge.classList.add("hidden");
    banner.classList.add("hidden");
  }
}

function openUpdateModal() {
  const info = state.updateInfo;
  if (!info) return;
  $("update-modal-title").textContent = info.release_name || `${t("updateAvailable")} ${info.tag}`;
  $("update-version-pill").textContent = `v${info.current_version} → ${info.tag}`;
  $("update-notes").textContent = info.notes || t("updateNoNotes");
  const filesRow = $("update-files-row");
  filesRow.innerHTML = "";
  (info.assets_summary || []).forEach((name) => {
    const tag = document.createElement("span");
    tag.className = "tag soft";
    tag.textContent = name;
    filesRow.appendChild(tag);
  });
  $("update-error").classList.add("hidden");
  if (!state.updating) {
    $("update-progress-wrap").classList.add("hidden");
    $("btn-update-install").disabled = false;
    $("btn-update-install").textContent = t("updateInstall");
    $("btn-update-close").disabled = false;
  }
  $("update-modal").classList.remove("hidden");
}

function setupUpdateListener() {
  if (!window.__TAURI__ || !window.__TAURI__.event) return;
  window.__TAURI__.event.listen("update-progress", (event) => {
    const p = event.payload || {};
    $("update-progress-wrap").classList.remove("hidden");
    $("update-progress-fill").style.width = `${Math.max(0, Math.min(100, p.percent || 0))}%`;
    $("update-progress-text").textContent = p.message || "";
  });
}

async function checkForUpdates(silent = false) {
  const btn = $("btn-update-sidebar");
  const label = $("update-sidebar-label");
  if (!silent) {
    btn.disabled = true;
    label.textContent = t("updateChecking");
  }
  try {
    const info = await invoke("check_for_updates");
    state.updateInfo = info;
    renderUpdateUi();
    if (!silent) {
      if (info.has_update) {
        openUpdateModal();
      } else {
        showToast(`${t("updateUpToDate")} (v${info.current_version} · GitHub ${info.tag})`);
      }
    }
  } catch (err) {
    if (!silent) {
      showToast(String(err), true);
    }
    renderUpdateUi();
  } finally {
    btn.disabled = false;
  }
}

async function runInstallUpdate() {
  if (state.updating) return;
  state.updating = true;
  $("update-error").classList.add("hidden");
  $("update-progress-wrap").classList.remove("hidden");
  $("update-progress-fill").style.width = "6%";
  $("update-progress-text").textContent = t("updateInstalling");
  $("btn-update-install").disabled = true;
  $("btn-update-install").textContent = t("updateInstalling");
  $("btn-update-close").disabled = true;
  try {
    const res = await invoke("install_update");
    $("update-progress-fill").style.width = "100%";
    $("update-progress-text").textContent = res.message;
    showToast(res.message);
    if (!res.restarting) {
      state.updating = false;
      $("btn-update-close").disabled = false;
    }
  } catch (err) {
    state.updating = false;
    $("update-error").textContent = String(err);
    $("update-error").classList.remove("hidden");
    $("btn-update-install").disabled = false;
    $("btn-update-install").textContent = t("updateInstall");
    $("btn-update-close").disabled = false;
  }
}

// ---------- Event Listeners ----------
document.querySelectorAll(".nav-item").forEach((btn) => {
  btn.addEventListener("click", () => switchView(btn.dataset.view));
});

const langSelect = $("lang-select");
if (langSelect) {
  langSelect.addEventListener("change", async () => {
    state.lang = langSelect.value || "de";
    await invoke("set_language", { lang: state.lang });
    applyI18n();
    pollHost();
  });
}

$("btn-refresh-hero").addEventListener("click", () => probeOne(state.config.selected));

$("btn-trust-cert").addEventListener("click", async () => {
  const idx = state.config.selected;
  const probe = state.probes[idx];
  if (!probe || !probe.actual_fp) return;
  state.config = await invoke("trust_fingerprint", { index: idx, fingerprint: probe.actual_fp });
  await probeOne(idx);
});

document.querySelectorAll("#auth-tabs .seg-btn").forEach((btn) => {
  btn.addEventListener("click", () => {
    state.authMode = btn.dataset.auth;
    $("auth-error").classList.add("hidden");
    renderAll();
  });
});

$("auth-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  const errEl = $("auth-error");
  errEl.classList.add("hidden");
  const username = $("input-username").value.trim();
  const password = $("input-password").value;
  const confirm = $("input-confirm").value;
  const invite = $("input-invite").value.trim();
  const remember = $("input-remember").checked;

  if (state.authMode === "register" && password !== confirm) {
    errEl.textContent = t("passMismatch");
    errEl.classList.remove("hidden");
    return;
  }

  const submitBtn = $("btn-auth-submit");
  submitBtn.disabled = true;
  try {
    const idx = state.config.selected;
    if (state.authMode === "register") {
      state.session = await invoke("register", {
        index: idx,
        username,
        password,
        inviteCode: invite || null,
        remember,
      });
    } else {
      state.session = await invoke("login", { index: idx, username, password, remember });
    }
    const initData = await invoke("get_init_state");
    state.config = initData.config;
    if (!remember) {
      $("input-password").value = "";
    }
    $("input-confirm").value = "";
    renderAll();
  } catch (err) {
    errEl.textContent = String(err);
    errEl.classList.remove("hidden");
  } finally {
    submitBtn.disabled = false;
  }
});

document.querySelectorAll(".house-tile").forEach((tile) => {
  tile.addEventListener("click", () => {
    document.querySelectorAll(".house-tile").forEach((x) => x.classList.remove("selected"));
    tile.classList.add("selected");
    state.selectedHouse = tile.dataset.house;
  });
});

document.querySelectorAll(".gender-btn").forEach((btn) => {
  btn.addEventListener("click", () => {
    document.querySelectorAll(".gender-btn").forEach((x) => x.classList.remove("active"));
    btn.classList.add("active");
    state.selectedGender = btn.dataset.gender;
  });
});

$("btn-create-char").addEventListener("click", async () => {
  const errEl = $("creator-error");
  errEl.classList.add("hidden");
  if (!state.selectedHouse) {
    errEl.textContent = t("pickHouse");
    errEl.classList.remove("hidden");
    return;
  }
  const btn = $("btn-create-char");
  btn.disabled = true;
  try {
    state.session = await invoke("create_character", {
      house: state.selectedHouse,
      gender: state.selectedGender,
    });
    renderAll();
  } catch (err) {
    errEl.textContent = String(err);
    errEl.classList.remove("hidden");
  } finally {
    btn.disabled = false;
  }
});

$("btn-logout-mini").addEventListener("click", async () => {
  await invoke("logout");
  state.session = null;
  state.launching = false;
  state.modWasActive = false;
  $("launch-progress").classList.add("hidden");
  syncAuthInputs();
  renderAll();
  resumeBackdropAnimation();
});

$("btn-play").addEventListener("click", async () => {
  if (state.launching) return;
  state.launching = true;
  state.modWasActive = false;
  $("btn-play").disabled = true;
  try {
    const msg = await invoke("launch_game");
    $("launch-progress").classList.remove("hidden");
    $("launch-msg").textContent = msg;
    showToast(msg);
    pollModStatus();
  } catch (err) {
    state.launching = false;
    state.modWasActive = false;
    renderAll();
    resumeBackdropAnimation();
    showToast(String(err), true);
  }
});

$("btn-toggle-add").addEventListener("click", () => {
  $("add-server-form").classList.toggle("hidden");
});

$("add-server-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  try {
    state.config = await invoke("add_server", {
      name: $("new-srv-name").value,
      address: $("new-srv-addr").value,
    });
    $("new-srv-name").value = "";
    $("new-srv-addr").value = "";
    $("add-server-form").classList.add("hidden");
    state.session = null;
    renderAll();
    probeAll();
  } catch (err) {
    showToast(String(err), true);
  }
});

async function toggleHost(start) {
  try {
    if (start) {
      await invoke("server_start");
      showToast(t("hostStarting"));
    } else {
      await invoke("server_stop");
      showToast(t("hostStopped"));
    }
    setTimeout(pollHost, 600);
  } catch (err) {
    showToast(String(err), true);
  }
}

$("btn-host-start").addEventListener("click", () => toggleHost(true));
$("btn-host-stop").addEventListener("click", () => toggleHost(false));
$("btn-quick-host").addEventListener("click", () => {
  const running = state.hostStatus && state.hostStatus.running;
  toggleHost(!running);
});

$("btn-copy-addr").addEventListener("click", async () => {
  await navigator.clipboard.writeText($("host-address").textContent);
  showToast(t("copied"));
});
$("btn-copy-fp").addEventListener("click", async () => {
  await navigator.clipboard.writeText($("host-fp").textContent);
  showToast(t("copied"));
});
$("btn-admin-refresh").addEventListener("click", () => loadAdminPlayers());

$("btn-update-sidebar").addEventListener("click", () => {
  if (state.updateInfo && state.updateInfo.has_update) {
    openUpdateModal();
  } else {
    checkForUpdates(false);
  }
});
$("btn-open-update").addEventListener("click", () => openUpdateModal());
$("btn-update-close").addEventListener("click", () => {
  if (!state.updating) $("update-modal").classList.add("hidden");
});
$("btn-update-install").addEventListener("click", () => runInstallUpdate());

function openGameDirModal() {
  $("input-game-dir").value = (state.config && state.config.game_dir) || "";
  $("input-game-dir").placeholder = t("gameDirPlaceholder");
  $("game-dir-status-pill").textContent = state.gameFound ? t("gameOk") : t("gameMissing");
  $("game-dir-error").classList.add("hidden");
  $("game-dir-modal").classList.remove("hidden");
  setTimeout(() => $("input-game-dir").focus(), 30);
}

$("btn-game-dir-sidebar").addEventListener("click", openGameDirModal);
$("meta-game-card").addEventListener("click", openGameDirModal);
$("meta-game-card").addEventListener("keydown", (e) => {
  if (e.key === "Enter" || e.key === " ") {
    e.preventDefault();
    openGameDirModal();
  }
});
$("btn-game-dir-close").addEventListener("click", () => {
  $("game-dir-modal").classList.add("hidden");
});
$("btn-browse-game-dir").addEventListener("click", async () => {
  $("game-dir-error").classList.add("hidden");
  try {
    const picked = await invoke("browse_game_dir");
    if (picked) {
      $("input-game-dir").value = picked;
    }
  } catch (err) {
    $("game-dir-error").textContent = String(err);
    $("game-dir-error").classList.remove("hidden");
  }
});
$("btn-detect-game-dir").addEventListener("click", async () => {
  $("game-dir-error").classList.add("hidden");
  try {
    const res = await invoke("auto_detect_game_dir");
    state.config = res.config;
    state.gameFound = res.game_found;
    $("input-game-dir").value = state.config.game_dir || "";
    $("game-dir-status-pill").textContent = state.gameFound ? t("gameOk") : t("gameMissing");
    renderAll();
    showToast(`${t("gameDirSaved")} (${state.config.game_dir})`);
  } catch (err) {
    $("game-dir-error").textContent = String(err);
    $("game-dir-error").classList.remove("hidden");
  }
});
$("btn-save-game-dir").addEventListener("click", async () => {
  $("game-dir-error").classList.add("hidden");
  try {
    const res = await invoke("set_game_dir", { path: $("input-game-dir").value });
    state.config = res.config;
    state.gameFound = res.game_found;
    $("game-dir-modal").classList.add("hidden");
    renderAll();
    showToast(t("gameDirSaved"));
  } catch (err) {
    $("game-dir-error").textContent = String(err);
    $("game-dir-error").classList.remove("hidden");
  }
});
$("input-game-dir").addEventListener("keydown", (e) => {
  if (e.key === "Enter") {
    e.preventDefault();
    $("btn-save-game-dir").click();
  }
});

// ---------- Ressourcen-schonende 24-FPS-Hintergrundanimation (0 backdrop-filter, 0.35x Canvas) ----------
function initAnimatedBackdrop() {
  const canvas = $("backdrop-canvas");
  if (!canvas) return;
  const ctx = canvas.getContext("2d", { alpha: true });
  if (!ctx) return;

  const SIDEBAR_W = 256;
  const RENDER_SCALE = 0.35; // Weiche Licht-/Nebel-Effekte brauchen keine scharfe 4K-Auflösung
  const FOCUS_MS = 42; // ~24 FPS Kino-Takt im Fokus (statt 240 FPS!)
  const UNFOCUS_MS = 84; // ~12 FPS wenn Launcher im Tiling-Layout nur nebenbei sichtbar ist
  const IMG_ASPECT = 2.5;
  const CSS_BG_SCALE = 1.03;

  let portalDisc = null;
  const heroImg = new Image();
  heroImg.onload = () => {
    const sz = 160;
    const c = document.createElement("canvas");
    c.width = sz;
    c.height = sz;
    const pctx = c.getContext("2d");
    const srcCx = heroImg.naturalWidth * 0.590;
    const srcCy = heroImg.naturalHeight * 0.538;
    const srcRx = heroImg.naturalWidth * 0.064;
    const srcRy = heroImg.naturalHeight * 0.212;
    pctx.drawImage(heroImg, srcCx - srcRx, srcCy - srcRy, srcRx * 2, srcRy * 2, 0, 0, sz, sz);
    pctx.globalCompositeOperation = "destination-in";
    const r = sz / 2;
    const mask = pctx.createRadialGradient(r, r, r * 0.14, r, r, r);
    mask.addColorStop(0, "rgba(0, 0, 0, 0.62)");
    mask.addColorStop(0.65, "rgba(0, 0, 0, 0.38)");
    mask.addColorStop(1, "rgba(0, 0, 0, 0)");
    pctx.fillStyle = mask;
    pctx.fillRect(0, 0, sz, sz);
    portalDisc = c;
  };
  heroImg.src = "assets/hero.jpg";

  function makeRadialSprite(size, stops) {
    const c = document.createElement("canvas");
    c.width = size;
    c.height = size;
    const gctx = c.getContext("2d");
    const r = size / 2;
    const grad = gctx.createRadialGradient(r, r, 0, r, r, r);
    for (const [pos, col] of stops) grad.addColorStop(pos, col);
    gctx.fillStyle = grad;
    gctx.fillRect(0, 0, size, size);
    return c;
  }

  const glowGold = makeRadialSprite(64, [
    [0, "rgba(255, 236, 175, 1)"],
    [0.28, "rgba(245, 190, 88, 0.68)"],
    [0.64, "rgba(218, 138, 38, 0.18)"],
    [1, "rgba(218, 138, 38, 0)"],
  ]);
  const glowViolet = makeRadialSprite(64, [
    [0, "rgba(232, 200, 255, 0.92)"],
    [0.32, "rgba(168, 108, 255, 0.52)"],
    [1, "rgba(80, 40, 180, 0)"],
  ]);
  const mistPuff = makeRadialSprite(96, [
    [0, "rgba(186, 198, 232, 0.20)"],
    [0.5, "rgba(148, 162, 204, 0.09)"],
    [1, "rgba(120, 135, 180, 0)"],
  ]);

  let vw = window.innerWidth;
  let vh = window.innerHeight;
  let cw = 1;
  let ch = 1;
  function resize() {
    vw = Math.max(1, window.innerWidth);
    vh = Math.max(1, window.innerHeight);
    cw = Math.max(1, vw - SIDEBAR_W);
    ch = vh;
    canvas.width = Math.max(1, Math.round(cw * RENDER_SCALE));
    canvas.height = Math.max(1, Math.round(ch * RENDER_SCALE));
  }
  resize();
  window.addEventListener("resize", resize);

  const heroLanterns = [
    { u: 0.4130, v: 0.6615, r: 0.046, phase: 0.2, amp: 0.34 },
    { u: 0.4990, v: 0.6289, r: 0.042, phase: 3.1, amp: 0.40 },
    { u: 0.6839, v: 0.6250, r: 0.042, phase: 4.4, amp: 0.40 },
    { u: 0.7839, v: 0.6654, r: 0.046, phase: 5.3, amp: 0.34 },
    { u: 0.3786, v: 0.3320, r: 0.056, phase: 0.9, amp: 0.16 },
  ];

  const serverLeyLines = [
    { p0: [0.452, 0.268], p1: [0.285, 0.432], p2: [0.1225, 0.4766], speed: 0.26, offset: 0.0 },
    { p0: [0.548, 0.268], p1: [0.722, 0.458], p2: [0.8931, 0.4812], speed: 0.23, offset: 0.37 },
    { p0: [0.544, 0.302], p1: [0.675, 0.568], p2: [0.8112, 0.6359], speed: 0.29, offset: 0.71 },
  ];

  const mistBanks = Array.from({ length: 4 }, (_, i) => ({
    u: (i / 4) * 1.15 + 0.1,
    v: 0.60 + (i % 2) * 0.12,
    rx: 0.21 + (i % 2) * 0.05,
    ry: 0.06,
    speed: 0.012 + (i % 2) * 0.004,
    alpha: 0.36,
  }));

  function spawnEmber(initial = false) {
    const fromPortal = Math.random() < 0.72;
    const angle = Math.random() * Math.PI * 2;
    const rad = Math.sqrt(Math.random());
    return {
      u: fromPortal ? 0.590 + Math.cos(angle) * 0.068 * rad : 0.34 + Math.random() * 0.56,
      v: fromPortal ? 0.545 + Math.sin(angle) * 0.205 * rad : 0.54 + Math.random() * 0.36,
      vu: (Math.random() - 0.5) * 0.012,
      vv: -(0.016 + Math.random() * 0.025),
      life: initial ? Math.random() : 0,
      ttl: 3.6 + Math.random() * 3.4,
      size: 0.0042 + Math.random() * 0.0068,
      violet: fromPortal && Math.random() < 0.4,
      wobble: Math.random() * Math.PI * 2,
    };
  }
  const embers = Array.from({ length: 26 }, () => spawnEmber(true));

  function computeCoverRect() {
    const winAspect = vw / vh;
    const baseW = winAspect > IMG_ASPECT ? vw : vh * IMG_ASPECT;
    const baseH = winAspect > IMG_ASPECT ? vw / IMG_ASPECT : vh;
    const drawW = baseW * CSS_BG_SCALE;
    const drawH = baseH * CSS_BG_SCALE;
    return {
      x: (vw - drawW) * 0.5 - SIDEBAR_W,
      y: (vh - drawH) * 0.5,
      w: drawW,
      h: drawH,
    };
  }

  function flicker(t, phase) {
    return 0.68 + 0.20 * Math.sin(t * 5.4 + phase) + 0.12 * Math.sin(t * 11.2 + phase * 1.7);
  }

  function drawSprite(sprite, cx, cy, rx, ry, alpha) {
    if (alpha <= 0.004 || cx + rx < 0 || cx - rx > cw) return;
    ctx.globalAlpha = Math.min(1, alpha);
    ctx.drawImage(sprite, cx - rx, cy - ry, rx * 2, ry * 2);
  }

  function renderHeroOverlay(rect, t) {
    const { x, y, w, h } = rect;
    const ux = (u) => x + u * w;
    const vy = (v) => y + v * h;
    const pcx = ux(0.590);
    const pcy = vy(0.538);
    const prx = w * 0.064;
    const pry = h * 0.212;

    if (portalDisc) {
      for (let layer = 0; layer < 2; layer++) {
        const dir = layer === 0 ? 1 : -0.75;
        const sc = layer === 0 ? 1.0 : 0.72;
        ctx.save();
        ctx.translate(pcx, pcy);
        ctx.scale(sc, (pry / Math.max(1, prx)) * sc);
        ctx.rotate(t * (0.28 + layer * 0.16) * dir);
        ctx.globalAlpha = layer === 0 ? 0.62 : 0.48;
        ctx.drawImage(portalDisc, -prx, -prx, prx * 2, prx * 2);
        ctx.restore();
      }
    }

    ctx.save();
    ctx.globalCompositeOperation = "lighter";
    const pulse = 0.74 + 0.26 * Math.sin(t * 1.85);
    drawSprite(glowViolet, pcx, pcy, prx * 1.3, pry * 1.0, 0.28 * pulse);
    drawSprite(glowGold, ux(0.590), vy(0.742), w * 0.09, h * 0.08, 0.26 + 0.13 * Math.sin(t * 2.3));
    const starPulse = 0.76 + 0.24 * Math.sin(t * 2.6);
    drawSprite(glowGold, ux(0.5823), vy(0.1888), w * 0.044 * starPulse, w * 0.044 * starPulse, 0.50);
    for (const l of heroLanterns) {
      const fl = flicker(t, l.phase);
      const r = w * l.r * (0.88 + 0.15 * fl);
      drawSprite(glowGold, ux(l.u), vy(l.v), r, r, l.amp * fl);
    }
    ctx.restore();
  }

  function renderServerOverlay(rect, t) {
    const { x, y, w, h } = rect;
    const ux = (u) => x + u * w;
    const vy = (v) => y + v * h;
    ctx.save();
    ctx.globalCompositeOperation = "lighter";
    const pulse = 0.78 + 0.22 * Math.sin(t * 2.2);
    drawSprite(glowGold, ux(0.4981), vy(0.1781), w * 0.068 * pulse, w * 0.068 * pulse, 0.52);
    for (const line of serverLeyLines) {
      for (let p = 0; p < 2; p++) {
        const prog = (t * line.speed + line.offset + p * 0.5) % 1;
        const inv = 1 - prog;
        const u = inv * inv * line.p0[0] + 2 * inv * prog * line.p1[0] + prog * prog * line.p2[0];
        const v = inv * inv * line.p0[1] + 2 * inv * prog * line.p1[1] + prog * prog * line.p2[1];
        drawSprite(glowGold, ux(u), vy(v), w * 0.018, w * 0.018, 0.70 * Math.sin(prog * Math.PI));
      }
      const bFl = flicker(t, line.offset * 6.2);
      drawSprite(glowGold, ux(line.p2[0]), vy(line.p2[1]), w * 0.026 * bFl, w * 0.026 * bFl, 0.44 * bFl);
    }
    ctx.restore();
  }

  function renderAtmosphere(rect, t, dt) {
    const { x, y, w, h } = rect;
    const ux = (u) => x + u * w;
    const vy = (v) => y + v * h;
    for (const m of mistBanks) {
      m.u += m.speed * dt;
      if (m.u - m.rx > 1.16) m.u = 0.08 - m.rx;
      drawSprite(mistPuff, ux(m.u), vy(m.v), w * m.rx, h * m.ry, m.alpha);
    }
    ctx.save();
    ctx.globalCompositeOperation = "lighter";
    for (let i = 0; i < embers.length; i++) {
      const e = embers[i];
      e.life += dt / e.ttl;
      if (e.life >= 1) {
        embers[i] = spawnEmber(false);
        continue;
      }
      e.u += (e.vu + Math.sin(t * 1.9 + e.wobble) * 0.006) * dt;
      e.v += e.vv * dt;
      const env = Math.sin(e.life * Math.PI);
      const r = w * e.size * (0.7 + 0.5 * env);
      drawSprite(e.violet ? glowViolet : glowGold, ux(e.u), vy(e.v), r, r, 0.80 * env);
    }
    ctx.restore();
  }

  let timerId = null;
  let rafId = null;
  let running = false;
  let focused = document.hasFocus ? document.hasFocus() : true;
  let lastTs = performance.now();

  function shouldAnimate() {
    return !document.hidden && !state.launching;
  }

  function scheduleNext() {
    if (!running) return;
    timerId = setTimeout(() => {
      timerId = null;
      if (!running) return;
      rafId = requestAnimationFrame(drawFrame);
    }, focused ? FOCUS_MS : UNFOCUS_MS);
  }

  function drawFrame(now) {
    rafId = null;
    if (!shouldAnimate()) {
      stopLoop();
      return;
    }
    const dt = Math.min(0.12, Math.max(0.01, (now - lastTs) / 1000));
    lastTs = now;
    const t = now / 1000;

    ctx.setTransform(RENDER_SCALE, 0, 0, RENDER_SCALE, 0, 0);
    ctx.clearRect(0, 0, cw, ch);

    const rect = computeCoverRect();
    if (document.body.classList.contains("mode-host")) {
      renderServerOverlay(rect, t);
    } else {
      renderHeroOverlay(rect, t);
    }
    renderAtmosphere(rect, t, dt);

    scheduleNext();
  }

  function startLoop() {
    if (running || !shouldAnimate()) return;
    running = true;
    lastTs = performance.now();
    rafId = requestAnimationFrame(drawFrame);
  }

  function stopLoop() {
    running = false;
    if (timerId !== null) {
      clearTimeout(timerId);
      timerId = null;
    }
    if (rafId !== null) {
      cancelAnimationFrame(rafId);
      rafId = null;
    }
  }

  window.addEventListener("focus", () => {
    focused = true;
    startLoop();
  });
  window.addEventListener("blur", () => {
    focused = false;
  });
  document.addEventListener("visibilitychange", () => {
    if (shouldAnimate()) startLoop();
    else stopLoop();
    if (!document.hidden) pollHost();
  });

  resumeBackdropAnimation = () => {
    startLoop();
  };

  startLoop();
}

initAnimatedBackdrop();
init();
