const invoke = window.__TAURI__.core.invoke;

const STRINGS = {
  de: {
    brandSub: "HOGWARTS MULTIPLAYER",
    navPlay: "Spielen",
    navServers: "Server",
    navHost: "LAN-Server",
    refresh: "Aktualisieren",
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
  },
  en: {
    brandSub: "HOGWARTS MULTIPLAYER",
    navPlay: "Play",
    navServers: "Servers",
    navHost: "LAN Server",
    refresh: "Refresh",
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
  lanIp: "192.168.1.100",
  gameFound: false,
  os: "Linux",
  protocolVersion: 9,
  appVersion: "1.3.1",
  updateInfo: null,
  updating: false,
  authMode: "login",
  selectedHouse: "Gryffindor",
  selectedGender: "Male",
  probes: {},
  hostStatus: null,
  adminPlayers: [],
  launching: false,
};

const $ = (id) => document.getElementById(id);
const t = (key) => (STRINGS[state.lang] || STRINGS.de)[key] || key;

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
  document.querySelectorAll("[data-i18n]").forEach((el) => {
    const key = el.getAttribute("data-i18n");
    el.textContent = t(key);
  });
  document.querySelectorAll(".lang-btn").forEach((b) => {
    b.classList.toggle("active", b.dataset.lang === state.lang);
  });
  renderAll();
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

  // Hero Header
  $("hero-server-name").textContent = (probe && probe.status === "online" && probe.server_name) || (srv ? srv.name : "Arcantia");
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
    $("hero-motd").textContent = probe.motd || "";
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
    $("meta-server-addr").textContent = srv ? srv.address : "—";
    $("meta-rates").textContent = (probe && probe.rates) || "1x";
  }

  // Play Button enabled?
  const canPlay = !!(hasChar && probe && probe.status === "online" && probe.compatible);
  $("btn-play").disabled = !canPlay;

  // Render Servers List
  renderServerList();
  renderHostPanel();
  if (state.adminPlayers.length) renderAdminPlayers();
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
        ${state.config.servers.length > 1 ? `<button class="ghost-btn small btn-del" data-del="${i}">${t("remove")}</button>` : ""}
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
        <span>${t("adminLevel")}</span>
        <input type="number" min="1" max="40" value="${p.level}" class="inp-lvl" />
      </label>
      <label class="admin-field">
        <span>${t("adminXp")}</span>
        <input type="number" min="0" value="${p.experience}" class="inp-xp" />
      </label>
      <label class="admin-field">
        <span>${t("adminGold")}</span>
        <input type="number" min="0" value="${p.gold}" class="inp-gold" />
      </label>
      <div class="admin-actions">
        <button type="button" class="quick-chip btn-add-gold" title="+500 Gold">+500G</button>
        <button type="button" class="quick-chip btn-add-xp" title="+500 XP">+500XP</button>
        <button type="button" class="btn-gold small btn-save-stats">${t("save")}</button>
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
  if (!state.canHost) return;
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
    const box = $("launch-progress");
    box.classList.remove("hidden");
    const row = $("steps-row");
    row.innerHTML = "";
    const labels = t("steps");
    labels.forEach((lbl, i) => {
      const num = i + 1;
      const div = document.createElement("div");
      div.className = "step-pill" + (st.step >= num ? " done" : st.step + 1 === num ? " active" : "");
      div.textContent = lbl;
      row.appendChild(div);
    });
    $("launch-msg").textContent = st.message || "";
    if (st.is_error) {
      showToast(st.message, true);
      state.launching = false;
    }
  } catch (_) {}
}

async function init() {
  const data = await invoke("get_init_state");
  state.config = data.config;
  state.lang = data.config.lang === "en" ? "en" : "de";
  state.session = data.session;
  state.canHost = data.can_host;
  state.lanIp = data.lan_ip;
  state.gameFound = data.game_found;
  state.os = data.os;
  state.protocolVersion = data.protocol_version;
  state.appVersion = data.app_version || "1.3.1";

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

document.querySelectorAll(".lang-btn").forEach((btn) => {
  btn.addEventListener("click", async () => {
    state.lang = btn.dataset.lang;
    await invoke("set_language", { lang: state.lang });
    applyI18n();
    pollHost();
  });
});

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
  $("launch-progress").classList.add("hidden");
  syncAuthInputs();
  renderAll();
});

$("btn-play").addEventListener("click", async () => {
  try {
    const msg = await invoke("launch_game");
    state.launching = true;
    $("launch-progress").classList.remove("hidden");
    $("launch-msg").textContent = msg;
    showToast(msg);
    pollModStatus();
  } catch (err) {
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

init();
