"use strict";

// Gemeinsame 6-Kapitel-Koop-Story: „Die Schatten über Hogsmeade“
// Fortschritt gilt für alle Spieler auf dem LAN-Server gemeinsam und wird persistent gespeichert.

const STORAGE_KEY = "koop_story_v1";

const CHAPTERS = [
  {
    id: "kapitel_1_hogsmeade",
    title: "Kapitel 1: Aufbruch nach Hogsmeade",
    story: "Reist gemeinsam nach Hogsmeade (Teleporter am Treffplatz oder /tpquest).",
    goalText: (s) => `Betretet Hogsmeade (${s.progress}/1)`,
    type: "zone_or_waypoint",
    zoneId: "zone_hogsmeade",
    waypointId: "wp_hogsmeade",
    required: 1,
    tp: { x: 385297, y: -521400, z: -81896, yaw: 180, label: "Hogsmeade-Dorfplatz" },
    reward: {
      gold: 150,
      items: [{ id: "pocao_wiggenweld", qty: 2 }],
    },
  },
  {
    id: "kapitel_2_truhe",
    title: "Kapitel 2: Die vergessene Vorratstruhe",
    story: "Findet und öffnet die Versteckte Truhe von Hogsmeade (nahe Meister-Alchemistin Ilda).",
    goalText: (s) => `Öffnet die Versteckte Truhe von Hogsmeade (${s.progress}/1)`,
    type: "chest",
    chestKey: "truhe_hogsmeade",
    required: 1,
    tp: { x: 385450, y: -521300, z: -81896, yaw: 0, label: "Versteckte Truhe in Hogsmeade" },
    reward: {
      gold: 200,
      items: [{ id: "pocao_edurus", qty: 1 }],
    },
  },
  {
    id: "kapitel_3_woelfe",
    title: "Kapitel 3: Wölfe vor den Toren",
    story: "Ein Rudel Schattenwölfe streift am Rand von Hogsmeade umher. Vertreibt sie gemeinsam!",
    goalText: (s) => `Besiegt Schattenwölfe (${s.progress}/3)`,
    type: "kill",
    entityDef: "schattenwolf",
    required: 3,
    tp: { x: 386600, y: -520400, z: -81900, yaw: 20, label: "Wolfsgebiet bei Hogsmeade" },
    reward: {
      gold: 300,
      items: [{ id: "pocao_wiggenweld", qty: 2 }],
    },
  },
  {
    id: "kapitel_4_spinnennest",
    title: "Kapitel 4: Das Spinnennest",
    story: "Säubert das Spinnennest am Waldrand! Sobald 4 Schattenspinnen fallen, erscheint Brutmutter Arachna.",
    goalText: (s) =>
      s.bossSpawned
        ? "BOSS: Besiegt Brutmutter Arachna im Spinnennest!"
        : `Besiegt Schattenspinnen (${s.progress}/4)`,
    type: "kill_then_boss",
    entityDef: "aranha_sombria",
    required: 4,
    bossDef: "spinnenkoenigin",
    bossName: "Brutmutter Arachna",
    bossPos: { x: 388500, y: -518500, z: -81900 },
    tp: { x: 387600, y: -519100, z: -81900, yaw: 40, label: "Waldrand vor dem Spinnennest" },
    reward: {
      gold: 500,
      items: [
        { id: "relikt_spinnenauge", qty: 1 },
        { id: "pocao_edurus", qty: 2 },
      ],
    },
  },
  {
    id: "kapitel_5_kobolde",
    title: "Kapitel 5: Kobold-Überfall an der Brücke",
    story: "Kobold-Späher belagern die Zufahrt zur Brücke. Schaltet 3 Späher aus und bezwingt Hauptmann Grimgar!",
    goalText: (s) =>
      s.bossSpawned
        ? "BOSS: Besiegt Kobold-Hauptmann Grimgar an der Brücke!"
        : `Besiegt Kobold-Späher (${s.progress}/3)`,
    type: "kill_then_boss",
    entityDef: "goblin_spaeher",
    required: 3,
    bossDef: "goblin_hauptmann",
    bossName: "Kobold-Hauptmann Grimgar",
    bossPos: { x: 386900, y: -523200, z: -81900 },
    tp: { x: 386300, y: -522800, z: -81900, yaw: -30, label: "Kobold-Lager vor der Brücke" },
    reward: {
      gold: 650,
      items: [{ id: "schluessel_hogsmeade", qty: 1 }],
    },
  },
  {
    id: "kapitel_6_troll",
    title: "Kapitel 6 (Finale): Der Bergtroll der Brücke",
    story: "Der gewaltige Bergtroll versperrt die Brücke. Besiegt ihn gemeinsam, um Hogsmeade zu retten!",
    goalText: (s) => `Besiegt den Bergtroll an der Brücke (${s.progress}/1)`,
    type: "kill",
    entityDef: "troll_da_montanha",
    required: 1,
    tp: { x: 386100, y: -523800, z: -81900, yaw: -60, label: "Vor der Trollbrücke" },
    reward: {
      gold: 1200,
      items: [
        { id: "troll_amulett", qty: 1 },
        { id: "meister_elixier", qty: 2 },
      ],
    },
  },
];

function defaultState() {
  return {
    chapter: 0,
    progress: 0,
    bossSpawned: false,
    runsCompleted: 0,
    bonusKills: 0,
  };
}

function loadState() {
  const saved = arcantia.storage.get(STORAGE_KEY, null);
  if (!saved || typeof saved !== "object") return defaultState();
  return {
    chapter: Number.isInteger(saved.chapter) ? Math.max(0, saved.chapter) : 0,
    progress: Number.isInteger(saved.progress) ? Math.max(0, saved.progress) : 0,
    bossSpawned: Boolean(saved.bossSpawned),
    runsCompleted: Number.isInteger(saved.runsCompleted) ? Math.max(0, saved.runsCompleted) : 0,
    bonusKills: Number.isInteger(saved.bonusKills) ? Math.max(0, saved.bonusKills) : 0,
  };
}

let state = loadState();

function saveState() {
  arcantia.storage.set(STORAGE_KEY, state);
}

function currentChapter() {
  return state.chapter < CHAPTERS.length ? CHAPTERS[state.chapter] : null;
}

function formatReward(reward) {
  const parts = [];
  if (reward.gold > 0) parts.push(`${reward.gold} Gold`);
  for (const it of reward.items || []) {
    parts.push(`${it.qty}x ${it.id}`);
  }
  return parts.join(" + ");
}

function grantRewardToAll(chapter) {
  const players = arcantia.players.list();
  const reason = `Koop-Quest: ${chapter.title}`;
  for (const p of players) {
    if (chapter.reward.gold > 0) {
      try {
        p.addGold(chapter.reward.gold, reason);
      } catch (e) {
        arcantia.log.warn("addGold fehlgeschlagen:", p.nickname, e);
      }
    }
    for (const item of chapter.reward.items || []) {
      try {
        p.giveItem(item.id, item.qty, reason);
      } catch (e) {
        arcantia.log.warn("giveItem fehlgeschlagen:", p.nickname, item.id, e);
      }
    }
  }
}

function questHudLine() {
  const ch = currentChapter();
  if (!ch) {
    return `[QUEST] Koop-Story gemeistert! || Freie Jagd: ${state.bonusKills} Bonus-Kills (/quest neu)`;
  }
  return `[QUEST] ${ch.title} || ${ch.goalText(state)}`;
}

function syncQuestHud(targetPlayer) {
  const line = questHudLine();
  if (targetPlayer) {
    targetPlayer.sendMessage(line);
  } else {
    arcantia.world.broadcast(line);
  }
}

function showStatus(targetPlayer) {
  const ch = currentChapter();
  syncQuestHud(targetPlayer);
  if (!ch) {
    targetPlayer.sendMessage(
      `[Koop-Story] Alle 6 Kapitel abgeschlossen! (Durchläufe: ${state.runsCompleted}, Bonus-Jagden: ${state.bonusKills}) — Tippe /quest neu für einen neuen Durchlauf.`
    );
    return;
  }
  targetPlayer.sendMessage(`[Koop-Story] ${ch.title}`);
  targetPlayer.sendMessage(`Aufgabe: ${ch.story}`);
  targetPlayer.sendMessage(`Ziel: ${ch.goalText(state)} | Schnellreise: /tpquest | Zum Partner: /zusammen`);
}

function completeCurrentChapter(triggerName) {
  const ch = currentChapter();
  if (!ch) return;

  grantRewardToAll(ch);
  arcantia.world.broadcast(
    `[Koop-Story] ${ch.title} ABGESCHLOSSEN${triggerName ? ` (${triggerName})` : ""}! Belohnung für alle: ${formatReward(ch.reward)}`
  );

  state.chapter += 1;
  state.progress = 0;
  state.bossSpawned = false;

  const next = currentChapter();
  if (next) {
    saveState();
    arcantia.world.broadcast(`[Koop-Story] NEU: ${next.title} — ${next.story}`);
  } else {
    state.runsCompleted += 1;
    saveState();
    arcantia.world.broadcast(
      `[Koop-Story] GLÜCKWUNSCH! Ihr habt „Die Schatten über Hogsmeade“ gemeinsam gemeistert! Jeder weitere Monster-Kill gibt jetzt Koop-Bonusgold (oder /quest neu für einen neuen Durchlauf).`
    );
  }
  syncQuestHud(null);
}

function spawnChapterBoss(ch) {
  if (state.bossSpawned || !ch.bossDef || !ch.bossPos) return;
  state.bossSpawned = true;
  saveState();
  try {
    arcantia.world.spawnEntity(ch.bossDef, ch.bossPos, { yaw: 0, respawn: false });
  } catch (e) {
    arcantia.log.error("Boss-Spawn fehlgeschlagen:", ch.bossDef, e);
  }
  arcantia.world.broadcast(
    `[Koop-Story] ACHTUNG! ${ch.bossName} ist erschienen! Besiegt den Boss gemeinsam!`
  );
  syncQuestHud(null);
}

// --- Events ---

arcantia.on("playerJoin", (player) => {
  const delay = Number(arcantia.config.welcome_delay_ms) || 2500;
  setTimeout(() => {
    const live = arcantia.players.get(player.id);
    if (!live || !live.online) return;
    showStatus(live);
  }, delay);
});

arcantia.on("zoneEntered", (player, zone) => {
  const ch = currentChapter();
  if (!ch || ch.type !== "zone_or_waypoint") return;
  if (zone && zone.id === ch.zoneId) {
    state.progress = 1;
    completeCurrentChapter(player.nickname);
  }
});

arcantia.on("waypointDiscovered", (player, waypoint) => {
  const ch = currentChapter();
  if (!ch || ch.type !== "zone_or_waypoint") return;
  if (waypoint && waypoint.id === ch.waypointId) {
    state.progress = 1;
    completeCurrentChapter(player.nickname);
  }
});

arcantia.on("chestOpened", (player, object) => {
  const ch = currentChapter();
  if (!ch || ch.type !== "chest") return;
  if (object && object.key === ch.chestKey) {
    state.progress = 1;
    completeCurrentChapter(player.nickname);
  }
});

arcantia.on("entityDied", (entity, killer) => {
  if (!entity || !entity.def) return;
  const killerName = killer ? killer.nickname : null;
  const ch = currentChapter();

  // Freier Jagd-Modus nach Abschluss aller 6 Kapitel
  if (!ch) {
    if (entity.kind === "creature" && killer) {
      state.bonusKills += 1;
      saveState();
      const bonus = entity.level >= 12 ? 100 : 25;
      for (const p of arcantia.players.list()) {
        try {
          p.addGold(bonus, `Koop-Jagdbonus (${entity.name})`);
        } catch (_) {}
      }
      arcantia.world.broadcast(
        `[Koop-Jagd] ${entity.name} gemeinsam besiegt! +${bonus} Bonus-Gold für alle.`
      );
      syncQuestHud(null);
    }
    return;
  }

  if (ch.type === "kill" && entity.def === ch.entityDef) {
    state.progress += 1;
    if (state.progress >= ch.required) {
      completeCurrentChapter(killerName);
    } else {
      saveState();
      arcantia.world.broadcast(
        `[Koop-Story] ${ch.title}: ${ch.goalText(state)}`
      );
      syncQuestHud(null);
    }
    return;
  }

  if (ch.type === "kill_then_boss") {
    if (!state.bossSpawned && entity.def === ch.entityDef) {
      state.progress += 1;
      if (state.progress >= ch.required) {
        spawnChapterBoss(ch);
      } else {
        saveState();
        arcantia.world.broadcast(
          `[Koop-Story] ${ch.title}: ${ch.goalText(state)}`
        );
        syncQuestHud(null);
      }
    } else if (state.bossSpawned && entity.def === ch.bossDef) {
      completeCurrentChapter(killerName);
    }
  }
});

// --- Chat-Befehle ---

function handleQuestCommand(player, args) {
  const sub = (args[0] || "").toLowerCase();
  if (sub === "neu" || sub === "reset") {
    state.chapter = 0;
    state.progress = 0;
    state.bossSpawned = false;
    saveState();
    arcantia.world.broadcast(
      `[Koop-Story] ${player.nickname} hat die Questreihe neu gestartet! ${CHAPTERS[0].title}: ${CHAPTERS[0].story}`
    );
    syncQuestHud(null);
    return;
  }
  if (sub === "weiter" || sub === "skip") {
    const ch = currentChapter();
    if (!ch) {
      player.sendMessage("[Koop-Story] Alle Kapitel sind bereits abgeschlossen (/quest neu zum Neustart).");
      return;
    }
    completeCurrentChapter(`${player.nickname}, übersprungen`);
    return;
  }
  if (sub === "boss") {
    const ch = currentChapter();
    if (ch && ch.type === "kill_then_boss" && state.bossSpawned) {
      try {
        arcantia.world.spawnEntity(ch.bossDef, ch.bossPos, { yaw: 0, respawn: false });
        arcantia.world.broadcast(`[Koop-Story] ${ch.bossName} wurde erneut gerufen!`);
      } catch (e) {
        player.sendMessage(`[Koop-Story] Boss-Spawn fehlgeschlagen: ${e}`);
      }
      return;
    }
    player.sendMessage("[Koop-Story] Aktuell ist kein Kapitel-Boss aktiv.");
    return;
  }
  showStatus(player);
}

arcantia.command("quest", { help: "Aktuelles Koop-Kapitel anzeigen (/quest neu | /quest weiter)" }, handleQuestCommand);
arcantia.command("q", { help: "Kurzform für /quest" }, handleQuestCommand);

arcantia.command("quests", { help: "Alle 6 Koop-Kapitel anzeigen" }, (player) => {
  player.sendMessage("=== Koop-Story: Die Schatten über Hogsmeade ===");
  for (let i = 0; i < CHAPTERS.length; i++) {
    const c = CHAPTERS[i];
    const mark = i < state.chapter ? "[OK]" : i === state.chapter ? "[>>]" : "[  ]";
    const extra = i === state.chapter ? ` — ${c.goalText(state)}` : "";
    player.sendMessage(`${mark} ${c.title}${extra}`);
  }
});

arcantia.command("tpquest", { help: "In die Nähe des aktuellen Quest-Ziels teleportieren" }, (player) => {
  const ch = currentChapter();
  const dest = ch
    ? ch.tp
    : { x: 385297, y: -521400, z: -81896, yaw: 180, label: "Hogsmeade-Dorfplatz" };
  const ok = player.teleport(dest.x, dest.y, dest.z, dest.yaw);
  if (ok) {
    player.sendMessage(`[Koop-Story] Teleportiert zu: ${dest.label}`);
  } else {
    player.sendMessage("[Koop-Story] Teleport derzeit nicht möglich.");
  }
});

arcantia.command("zusammen", { help: "Direkt zu deinem Mitspieler teleportieren" }, (player, args) => {
  const wanted = args[0] ? String(args[0]).toLowerCase() : null;
  const others = arcantia.players.list().filter((p) => p.id !== player.id && p.online);
  if (others.length === 0) {
    player.sendMessage("[Koop] Es ist gerade kein anderer Spieler online.");
    return;
  }
  const target = wanted
    ? others.find((p) => p.nickname.toLowerCase() === wanted)
    : others[0];
  if (!target) {
    player.sendMessage(`[Koop] Spieler „${args[0]}“ nicht gefunden.`);
    return;
  }
  const pos = target.position;
  if (!pos) {
    player.sendMessage(`[Koop] ${target.nickname} ist noch im Ladebildschirm.`);
    return;
  }
  const ok = player.teleport(pos.x + 150, pos.y, pos.z, 0);
  if (ok) {
    player.sendMessage(`[Koop] Du wurdest zu ${target.nickname} teleportiert!`);
    target.sendMessage(`[Koop] ${player.nickname} hat sich zu dir teleportiert!`);
  } else {
    player.sendMessage("[Koop] Teleport fehlgeschlagen.");
  }
});

arcantia.log.info("Koop-Quest-Mod geladen. Aktuelles Kapitel:", state.chapter + 1);
