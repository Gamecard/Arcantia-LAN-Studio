"use strict";

// Gemeinsame 6-Kapitel-Koop-Story (DE / EN):
// „Die Schatten über Hogsmeade“ :: "Shadows over Hogsmeade"
// Alle Ausgaben nutzen den einheitlichen Zweisprach-Trenner ` :: `, sodass deutsche und englische
// Clients auf demselben Server automatisch ihre eigene Sprache sehen.

const STORAGE_KEY = "koop_story_v1";
const SEP = " :: ";

function bi(de, en) {
  return `${de}${SEP}${en}`;
}

function deOf(raw) {
  const s = String(raw || "");
  const i = s.indexOf(SEP);
  return i >= 0 ? s.slice(0, i).trim() : s.trim();
}

function enOf(raw) {
  const s = String(raw || "");
  const i = s.indexOf(SEP);
  return i >= 0 ? s.slice(i + SEP.length).trim() : s.trim();
}

const CHAPTERS = [
  {
    id: "kapitel_1_hogsmeade",
    titleDe: "Kapitel 1: Aufbruch nach Hogsmeade",
    titleEn: "Chapter 1: Departure to Hogsmeade",
    storyDe: "Reist gemeinsam nach Hogsmeade (Teleporter am Treffplatz oder /tpquest).",
    storyEn: "Travel to Hogsmeade together (Meeting Square portal or /tpquest).",
    goalDe: (s) => `Betretet Hogsmeade (${s.progress}/1)`,
    goalEn: (s) => `Enter Hogsmeade (${s.progress}/1)`,
    type: "zone_or_waypoint",
    zoneId: "zone_hogsmeade",
    waypointId: "wp_hogsmeade",
    required: 1,
    tp: {
      x: 385297,
      y: -521400,
      z: -81896,
      yaw: 180,
      labelDe: "Hogsmeade-Dorfplatz",
      labelEn: "Hogsmeade Village Square",
    },
    reward: {
      gold: 150,
      items: [{ id: "pocao_wiggenweld", qty: 2 }],
    },
  },
  {
    id: "kapitel_2_truhe",
    titleDe: "Kapitel 2: Die vergessene Vorratstruhe",
    titleEn: "Chapter 2: The Forgotten Supply Chest",
    storyDe: "Findet und öffnet die Versteckte Truhe von Hogsmeade (nahe Meister-Alchemistin Ilda).",
    storyEn: "Find and open the Hidden Chest of Hogsmeade (near Master Alchemist Ilda).",
    goalDe: (s) => `Öffnet die Versteckte Truhe von Hogsmeade (${s.progress}/1)`,
    goalEn: (s) => `Open the Hidden Chest of Hogsmeade (${s.progress}/1)`,
    type: "chest",
    chestKey: "truhe_hogsmeade",
    required: 1,
    tp: {
      x: 385450,
      y: -521300,
      z: -81896,
      yaw: 0,
      labelDe: "Versteckte Truhe in Hogsmeade",
      labelEn: "Hidden Chest in Hogsmeade",
    },
    reward: {
      gold: 200,
      items: [{ id: "pocao_edurus", qty: 1 }],
    },
  },
  {
    id: "kapitel_3_woelfe",
    titleDe: "Kapitel 3: Wölfe vor den Toren",
    titleEn: "Chapter 3: Wolves at the Gates",
    storyDe: "Ein Rudel Schattenwölfe streift am Rand von Hogsmeade umher. Vertreibt sie gemeinsam!",
    storyEn: "A pack of Shadow Wolves prowls the outskirts of Hogsmeade. Drive them back together!",
    goalDe: (s) => `Besiegt Schattenwölfe (${s.progress}/3)`,
    goalEn: (s) => `Defeat Shadow Wolves (${s.progress}/3)`,
    type: "kill",
    entityDef: "schattenwolf",
    required: 3,
    tp: {
      x: 386600,
      y: -520400,
      z: -81900,
      yaw: 20,
      labelDe: "Wolfsgebiet bei Hogsmeade",
      labelEn: "Wolf Grounds near Hogsmeade",
    },
    reward: {
      gold: 300,
      items: [{ id: "pocao_wiggenweld", qty: 2 }],
    },
  },
  {
    id: "kapitel_4_spinnennest",
    titleDe: "Kapitel 4: Das Spinnennest",
    titleEn: "Chapter 4: The Spider Nest",
    storyDe: "Säubert das Spinnennest am Waldrand! Sobald 4 Schattenspinnen fallen, erscheint Brutmutter Arachna.",
    storyEn: "Clear the Spider Nest at the forest edge! Once 4 Shadow Spiders fall, Broodmother Arachna appears.",
    goalDe: (s) =>
      s.bossSpawned
        ? "BOSS: Besiegt Brutmutter Arachna im Spinnennest!"
        : `Besiegt Schattenspinnen (${s.progress}/4)`,
    goalEn: (s) =>
      s.bossSpawned
        ? "BOSS: Defeat Broodmother Arachna in the Spider Nest!"
        : `Defeat Shadow Spiders (${s.progress}/4)`,
    type: "kill_then_boss",
    entityDef: "aranha_sombria",
    required: 4,
    bossDef: "spinnenkoenigin",
    bossNameDe: "Brutmutter Arachna",
    bossNameEn: "Broodmother Arachna",
    bossPos: { x: 388500, y: -518500, z: -81900 },
    tp: {
      x: 387600,
      y: -519100,
      z: -81900,
      yaw: 40,
      labelDe: "Waldrand vor dem Spinnennest",
      labelEn: "Forest Edge before the Spider Nest",
    },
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
    titleDe: "Kapitel 5: Kobold-Überfall an der Brücke",
    titleEn: "Chapter 5: Goblin Ambush at the Bridge",
    storyDe: "Kobold-Späher belagern die Zufahrt zur Brücke. Schaltet 3 Späher aus und bezwingt Hauptmann Grimgar!",
    storyEn: "Goblin Scouts besiege the bridge approach. Defeat 3 scouts and vanquish Captain Grimgar!",
    goalDe: (s) =>
      s.bossSpawned
        ? "BOSS: Besiegt Kobold-Hauptmann Grimgar an der Brücke!"
        : `Besiegt Kobold-Späher (${s.progress}/3)`,
    goalEn: (s) =>
      s.bossSpawned
        ? "BOSS: Defeat Goblin Captain Grimgar at the bridge!"
        : `Defeat Goblin Scouts (${s.progress}/3)`,
    type: "kill_then_boss",
    entityDef: "goblin_spaeher",
    required: 3,
    bossDef: "goblin_hauptmann",
    bossNameDe: "Kobold-Hauptmann Grimgar",
    bossNameEn: "Goblin Captain Grimgar",
    bossPos: { x: 386900, y: -523200, z: -81900 },
    tp: {
      x: 386300,
      y: -522800,
      z: -81900,
      yaw: -30,
      labelDe: "Kobold-Lager vor der Brücke",
      labelEn: "Goblin Camp before the Bridge",
    },
    reward: {
      gold: 650,
      items: [{ id: "schluessel_hogsmeade", qty: 1 }],
    },
  },
  {
    id: "kapitel_6_troll",
    titleDe: "Kapitel 6 (Finale): Der Bergtroll der Brücke",
    titleEn: "Chapter 6 (Finale): The Bridge Mountain Troll",
    storyDe: "Der gewaltige Bergtroll versperrt die Brücke. Besiegt ihn gemeinsam, um Hogsmeade zu retten!",
    storyEn: "The massive Mountain Troll blocks the bridge. Defeat it together to save Hogsmeade!",
    goalDe: (s) => `Besiegt den Bergtroll an der Brücke (${s.progress}/1)`,
    goalEn: (s) => `Defeat the Mountain Troll at the bridge (${s.progress}/1)`,
    type: "kill",
    entityDef: "troll_da_montanha",
    required: 1,
    tp: {
      x: 386100,
      y: -523800,
      z: -81900,
      yaw: -60,
      labelDe: "Vor der Trollbrücke",
      labelEn: "Before the Troll Bridge",
    },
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
  const reason = bi(`Koop-Quest: ${chapter.titleDe}`, `Co-op Quest: ${chapter.titleEn}`);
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
    const title = bi("Koop-Story gemeistert!", "Co-op Story Mastered!");
    const goal = bi(
      `Freie Jagd: ${state.bonusKills} Bonus-Kills (/quest neu)`,
      `Free Hunt: ${state.bonusKills} bonus kills (/quest reset)`
    );
    return `[QUEST] ${title} || ${goal}`;
  }
  const title = bi(ch.titleDe, ch.titleEn);
  const goal = bi(ch.goalDe(state), ch.goalEn(state));
  return `[QUEST] ${title} || ${goal}`;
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
      bi(
        `[Koop-Story] Alle 6 Kapitel abgeschlossen! (Durchläufe: ${state.runsCompleted}, Bonus-Jagden: ${state.bonusKills}) — Tippe /quest neu für einen neuen Durchlauf.`,
        `[Co-op Story] All 6 chapters completed! (Runs: ${state.runsCompleted}, Bonus hunts: ${state.bonusKills}) — Type /quest reset for a new run.`
      )
    );
    return;
  }
  targetPlayer.sendMessage(bi(`[Koop-Story] ${ch.titleDe}`, `[Co-op Story] ${ch.titleEn}`));
  targetPlayer.sendMessage(bi(`Aufgabe: ${ch.storyDe}`, `Objective: ${ch.storyEn}`));
  targetPlayer.sendMessage(
    bi(
      `Ziel: ${ch.goalDe(state)} | Schnellreise: /tpquest | Zum Partner: /zusammen`,
      `Goal: ${ch.goalEn(state)} | Fast travel: /tpquest | To partner: /together`
    )
  );
}

function completeCurrentChapter(triggerDe, triggerEn) {
  const ch = currentChapter();
  if (!ch) return;

  grantRewardToAll(ch);
  const rewardStr = formatReward(ch.reward);
  arcantia.world.broadcast(
    bi(
      `[Koop-Story] ${ch.titleDe} ABGESCHLOSSEN${triggerDe ? ` (${triggerDe})` : ""}! Belohnung für alle: ${rewardStr}`,
      `[Co-op Story] ${ch.titleEn} COMPLETED${triggerEn ? ` (${triggerEn})` : ""}! Reward for everyone: ${rewardStr}`
    )
  );

  state.chapter += 1;
  state.progress = 0;
  state.bossSpawned = false;

  const next = currentChapter();
  if (next) {
    saveState();
    arcantia.world.broadcast(
      bi(
        `[Koop-Story] NEU: ${next.titleDe} — ${next.storyDe}`,
        `[Co-op Story] NEW: ${next.titleEn} — ${next.storyEn}`
      )
    );
  } else {
    state.runsCompleted += 1;
    saveState();
    arcantia.world.broadcast(
      bi(
        `[Koop-Story] GLÜCKWUNSCH! Ihr habt „Die Schatten über Hogsmeade“ gemeinsam gemeistert! Jeder weitere Monster-Kill gibt jetzt Koop-Bonusgold (oder /quest neu für einen neuen Durchlauf).`,
        `[Co-op Story] CONGRATULATIONS! You mastered "Shadows over Hogsmeade" together! Every monster kill now grants co-op bonus gold (or /quest reset for a new run).`
      )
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
    bi(
      `[Koop-Story] ACHTUNG! ${ch.bossNameDe} ist erschienen! Besiegt den Boss gemeinsam!`,
      `[Co-op Story] WARNING! ${ch.bossNameEn} has appeared! Defeat the boss together!`
    )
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
    completeCurrentChapter(player.nickname, player.nickname);
  }
});

arcantia.on("waypointDiscovered", (player, waypoint) => {
  const ch = currentChapter();
  if (!ch || ch.type !== "zone_or_waypoint") return;
  if (waypoint && waypoint.id === ch.waypointId) {
    state.progress = 1;
    completeCurrentChapter(player.nickname, player.nickname);
  }
});

arcantia.on("chestOpened", (player, object) => {
  const ch = currentChapter();
  if (!ch || ch.type !== "chest") return;
  if (object && object.key === ch.chestKey) {
    state.progress = 1;
    completeCurrentChapter(player.nickname, player.nickname);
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
      const eDe = deOf(entity.name);
      const eEn = enOf(entity.name);
      const reason = bi(`Koop-Jagdbonus (${eDe})`, `Co-op Hunt Bonus (${eEn})`);
      for (const p of arcantia.players.list()) {
        try {
          p.addGold(bonus, reason);
        } catch (_) {}
      }
      arcantia.world.broadcast(
        bi(
          `[Koop-Jagd] ${eDe} gemeinsam besiegt! +${bonus} Bonus-Gold für alle.`,
          `[Co-op Hunt] Defeated ${eEn} together! +${bonus} bonus gold for everyone.`
        )
      );
      syncQuestHud(null);
    }
    return;
  }

  if (ch.type === "kill" && entity.def === ch.entityDef) {
    state.progress += 1;
    if (state.progress >= ch.required) {
      completeCurrentChapter(killerName, killerName);
    } else {
      saveState();
      arcantia.world.broadcast(
        bi(
          `[Koop-Story] ${ch.titleDe}: ${ch.goalDe(state)}`,
          `[Co-op Story] ${ch.titleEn}: ${ch.goalEn(state)}`
        )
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
          bi(
            `[Koop-Story] ${ch.titleDe}: ${ch.goalDe(state)}`,
            `[Co-op Story] ${ch.titleEn}: ${ch.goalEn(state)}`
          )
        );
        syncQuestHud(null);
      }
    } else if (state.bossSpawned && entity.def === ch.bossDef) {
      completeCurrentChapter(killerName, killerName);
    }
  }
});

// --- Chat-Befehle (DE + EN Aliase) ---

function handleQuestCommand(player, args) {
  const sub = (args[0] || "").toLowerCase();
  if (sub === "neu" || sub === "reset") {
    state.chapter = 0;
    state.progress = 0;
    state.bossSpawned = false;
    saveState();
    arcantia.world.broadcast(
      bi(
        `[Koop-Story] ${player.nickname} hat die Questreihe neu gestartet! ${CHAPTERS[0].titleDe}: ${CHAPTERS[0].storyDe}`,
        `[Co-op Story] ${player.nickname} restarted the questline! ${CHAPTERS[0].titleEn}: ${CHAPTERS[0].storyEn}`
      )
    );
    syncQuestHud(null);
    return;
  }
  if (sub === "weiter" || sub === "skip") {
    const ch = currentChapter();
    if (!ch) {
      player.sendMessage(
        bi(
          "[Koop-Story] Alle Kapitel sind bereits abgeschlossen (/quest neu zum Neustart).",
          "[Co-op Story] All chapters are already completed (/quest reset to restart)."
        )
      );
      return;
    }
    completeCurrentChapter(`${player.nickname}, übersprungen`, `${player.nickname}, skipped`);
    return;
  }
  if (sub === "boss") {
    const ch = currentChapter();
    if (ch && ch.type === "kill_then_boss" && state.bossSpawned) {
      try {
        arcantia.world.spawnEntity(ch.bossDef, ch.bossPos, { yaw: 0, respawn: false });
        arcantia.world.broadcast(
          bi(
            `[Koop-Story] ${ch.bossNameDe} wurde erneut gerufen!`,
            `[Co-op Story] ${ch.bossNameEn} was summoned again!`
          )
        );
      } catch (e) {
        player.sendMessage(
          bi(
            `[Koop-Story] Boss-Spawn fehlgeschlagen: ${e}`,
            `[Co-op Story] Boss spawn failed: ${e}`
          )
        );
      }
      return;
    }
    player.sendMessage(
      bi(
        "[Koop-Story] Aktuell ist kein Kapitel-Boss aktiv.",
        "[Co-op Story] No chapter boss is currently active."
      )
    );
    return;
  }
  showStatus(player);
}

arcantia.command(
  "quest",
  { help: "Aktuelles Koop-Kapitel anzeigen (/quest neu | /quest reset | /quest weiter | /quest skip)" },
  handleQuestCommand
);
arcantia.command("q", { help: "Kurzform für /quest (Shortcut for /quest)" }, handleQuestCommand);

arcantia.command("quests", { help: "Alle 6 Koop-Kapitel anzeigen / Show all 6 co-op chapters" }, (player) => {
  player.sendMessage(
    bi(
      "=== Koop-Story: Die Schatten über Hogsmeade ===",
      "=== Co-op Story: Shadows over Hogsmeade ==="
    )
  );
  for (let i = 0; i < CHAPTERS.length; i++) {
    const c = CHAPTERS[i];
    const mark = i < state.chapter ? "[OK]" : i === state.chapter ? "[>>]" : "[  ]";
    const extraDe = i === state.chapter ? ` — ${c.goalDe(state)}` : "";
    const extraEn = i === state.chapter ? ` — ${c.goalEn(state)}` : "";
    player.sendMessage(bi(`${mark} ${c.titleDe}${extraDe}`, `${mark} ${c.titleEn}${extraEn}`));
  }
});

arcantia.command(
  "tpquest",
  { help: "Zum aktuellen Quest-Ziel teleportieren / Teleport near current quest objective" },
  (player) => {
    const ch = currentChapter();
    const dest = ch
      ? ch.tp
      : {
          x: 385297,
          y: -521400,
          z: -81896,
          yaw: 180,
          labelDe: "Hogsmeade-Dorfplatz",
          labelEn: "Hogsmeade Village Square",
        };
    const ok = player.teleport(dest.x, dest.y, dest.z, dest.yaw);
    if (ok) {
      player.sendMessage(
        bi(`[Koop-Story] Teleportiert zu: ${dest.labelDe}`, `[Co-op Story] Teleported to: ${dest.labelEn}`)
      );
    } else {
      player.sendMessage(
        bi("[Koop-Story] Teleport derzeit nicht möglich.", "[Co-op Story] Teleport currently unavailable.")
      );
    }
  }
);

function handleTogetherCommand(player, args) {
  const wanted = args[0] ? String(args[0]).toLowerCase() : null;
  const others = arcantia.players.list().filter((p) => p.id !== player.id && p.online);
  if (others.length === 0) {
    player.sendMessage(
      bi("[Koop] Es ist gerade kein anderer Spieler online.", "[Co-op] No other player is online right now.")
    );
    return;
  }
  const target = wanted
    ? others.find((p) => p.nickname.toLowerCase() === wanted)
    : others[0];
  if (!target) {
    player.sendMessage(
      bi(`[Koop] Spieler „${args[0]}“ nicht gefunden.`, `[Co-op] Player "${args[0]}" not found.`)
    );
    return;
  }
  const pos = target.position;
  if (!pos) {
    player.sendMessage(
      bi(
        `[Koop] ${target.nickname} ist noch im Ladebildschirm.`,
        `[Co-op] ${target.nickname} is still on a loading screen.`
      )
    );
    return;
  }
  const ok = player.teleport(pos.x + 150, pos.y, pos.z, 0);
  if (ok) {
    player.sendMessage(
      bi(
        `[Koop] Du wurdest zu ${target.nickname} teleportiert!`,
        `[Co-op] Teleported to ${target.nickname}!`
      )
    );
    target.sendMessage(
      bi(
        `[Koop] ${player.nickname} hat sich zu dir teleportiert!`,
        `[Co-op] ${player.nickname} teleported to you!`
      )
    );
  } else {
    player.sendMessage(bi("[Koop] Teleport fehlgeschlagen.", "[Co-op] Teleport failed."));
  }
}

arcantia.command("zusammen", { help: "Direkt zum Mitspieler teleportieren" }, handleTogetherCommand);
arcantia.command("together", { help: "Teleport straight to your co-op partner" }, handleTogetherCommand);

arcantia.log.info("Koop-Quest-Mod (DE/EN) geladen. Aktuelles Kapitel:", state.chapter + 1);
