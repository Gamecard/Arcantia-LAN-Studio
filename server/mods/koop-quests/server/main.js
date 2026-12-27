"use strict";

// Gemeinsame 6-Kapitel-Koop-Story (DE / EN / FR / ES / PT / IT + automatischer EN/DE-Fallback):
// Alle Ausgaben nutzen den Mehrsprachen-Trenner ` :: `, sodass jeder Client auf demselben Server
// automatisch seine im Launcher gewählte Sprache sieht.

const STORAGE_KEY = "koop_story_v1";
const SEP = " :: ";

function ml(map) {
  const parts = [map.de];
  for (const code of ["en", "fr", "es", "pt", "it"]) {
    if (map[code] && map[code] !== map.de) {
      parts.push(`${code}: ${map[code]}`);
    }
  }
  return parts.join(SEP);
}

function bi(de, en) {
  return `${de}${SEP}${en}`;
}

function langOf(raw, wanted) {
  const s = String(raw || "");
  if (!s.includes(SEP)) return s.trim();
  const parts = s.split(SEP).map((p) => p.trim()).filter(Boolean);
  let baseDe = parts[0] || "";
  let enVal = null;
  for (let i = 0; i < parts.length; i++) {
    const p = parts[i];
    const m = /^([a-z]{2}):\s*(.+)$/.exec(p);
    if (m) {
      if (m[1] === wanted) return m[2].trim();
      if (m[1] === "en" && !enVal) enVal = m[2].trim();
      if (m[1] === "de") baseDe = m[2].trim();
    } else if (i === 1 && !enVal) {
      enVal = p;
      if (wanted === "en") return p;
    }
  }
  if (wanted === "de") return baseDe;
  return enVal || baseDe;
}

const CHAPTERS = [
  {
    id: "kapitel_1_hogsmeade",
    title: {
      de: "Kapitel 1: Aufbruch nach Hogsmeade",
      en: "Chapter 1: Departure to Hogsmeade",
      fr: "Chapitre 1 : Départ pour Pré-au-Lard",
      es: "Capítulo 1: Rumbo a Hogsmeade",
      pt: "Capítulo 1: Rumo a Hogsmeade",
      it: "Capitolo 1: Partenza per Hogsmeade",
    },
    story: {
      de: "Reist gemeinsam nach Hogsmeade (Teleporter am Treffplatz oder /tpquest).",
      en: "Travel to Hogsmeade together (Meeting Square portal or /tpquest).",
      fr: "Voyagez ensemble vers Pré-au-Lard (portail ou /tpquest).",
      es: "Viajad juntos a Hogsmeade (portal o /tpquest).",
      pt: "Viajem juntos para Hogsmeade (portal ou /tpquest).",
      it: "Viaggiate insieme verso Hogsmeade (portale o /tpquest).",
    },
    goal: (s) => ({
      de: `Betretet Hogsmeade (${s.progress}/1)`,
      en: `Enter Hogsmeade (${s.progress}/1)`,
      fr: `Entrez dans Pré-au-Lard (${s.progress}/1)`,
      es: `Entrad en Hogsmeade (${s.progress}/1)`,
      pt: `Entrem em Hogsmeade (${s.progress}/1)`,
      it: `Entrate a Hogsmeade (${s.progress}/1)`,
    }),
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
    title: {
      de: "Kapitel 2: Die vergessene Vorratstruhe",
      en: "Chapter 2: The Forgotten Supply Chest",
      fr: "Chapitre 2 : Le coffre oublié",
      es: "Capítulo 2: El cofre olvidado",
      pt: "Capítulo 2: O baú esquecido",
      it: "Capitolo 2: Il forziere dimenticato",
    },
    story: {
      de: "Findet und öffnet die Versteckte Truhe von Hogsmeade (nahe Meister-Alchemistin Ilda).",
      en: "Find and open the Hidden Chest of Hogsmeade (near Master Alchemist Ilda).",
      fr: "Trouvez et ouvrez le Coffre caché de Pré-au-Lard (près d'Ilda).",
      es: "Encontrad y abrid el Cofre oculto de Hogsmeade (cerca de Ilda).",
      pt: "Encontrem e abram o Baú escondido de Hogsmeade (perto de Ilda).",
      it: "Trovate e aprite il Forziere nascosto di Hogsmeade (vicino a Ilda).",
    },
    goal: (s) => ({
      de: `Öffnet die Versteckte Truhe von Hogsmeade (${s.progress}/1)`,
      en: `Open the Hidden Chest of Hogsmeade (${s.progress}/1)`,
      fr: `Ouvrez le Coffre caché (${s.progress}/1)`,
      es: `Abrid el Cofre oculto (${s.progress}/1)`,
      pt: `Abram o Baú escondido (${s.progress}/1)`,
      it: `Aprite il Forziere nascosto (${s.progress}/1)`,
    }),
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
    title: {
      de: "Kapitel 3: Wölfe vor den Toren",
      en: "Chapter 3: Wolves at the Gates",
      fr: "Chapitre 3 : Les loups aux portes",
      es: "Capítulo 3: Lobos a las puertas",
      pt: "Capítulo 3: Lobos nos portões",
      it: "Capitolo 3: Lupi alle porte",
    },
    story: {
      de: "Ein Rudel Schattenwölfe streift am Rand von Hogsmeade umher. Vertreibt sie gemeinsam!",
      en: "A pack of Shadow Wolves prowls the outskirts of Hogsmeade. Drive them back together!",
      fr: "Une meute de loups des ombres rôde près de Pré-au-Lard. Repoussez-les ensemble !",
      es: "Una manada de lobos sombríos merodea por Hogsmeade. ¡Expulsadlos juntos!",
      pt: "Uma alcateia de lobos das sombras ronda Hogsmeade. Expulsem-nos juntos!",
      it: "Un branco di lupi dell'ombra si aggira vicino a Hogsmeade. Respingeteli insieme!",
    },
    goal: (s) => ({
      de: `Besiegt Schattenwölfe (${s.progress}/3)`,
      en: `Defeat Shadow Wolves (${s.progress}/3)`,
      fr: `Vaincre les loups des ombres (${s.progress}/3)`,
      es: `Derrotad lobos sombríos (${s.progress}/3)`,
      pt: `Derrotem lobos das sombras (${s.progress}/3)`,
      it: `Sconfiggete i lupi dell'ombra (${s.progress}/3)`,
    }),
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
    title: {
      de: "Kapitel 4: Das Spinnennest",
      en: "Chapter 4: The Spider Nest",
      fr: "Chapitre 4 : Le nid d'araignées",
      es: "Capítulo 4: El nido de arañas",
      pt: "Capítulo 4: O ninho de aranhas",
      it: "Capitolo 4: Il nido di ragni",
    },
    story: {
      de: "Säubert das Spinnennest am Waldrand! Sobald 4 Schattenspinnen fallen, erscheint Brutmutter Arachna.",
      en: "Clear the Spider Nest at the forest edge! Once 4 Shadow Spiders fall, Broodmother Arachna appears.",
      fr: "Nettoyez le nid d'araignées ! Après 4 araignées vaincues, Arachna apparaît.",
      es: "¡Limpiad el nido de arañas! Al caer 4 arañas sombrías, aparecerá Arachna.",
      pt: "Limpem o ninho de aranhas! Após 4 aranhas caírem, Arachna aparecerá.",
      it: "Ripulite il nido di ragni! Sconfitti 4 ragni dell'ombra, apparirà Arachna.",
    },
    goal: (s) =>
      s.bossSpawned
        ? {
            de: "BOSS: Besiegt Brutmutter Arachna im Spinnennest!",
            en: "BOSS: Defeat Broodmother Arachna in the Spider Nest!",
            fr: "BOSS : Vaincre la mère couveuse Arachna !",
            es: "JEFE: ¡Derrotad a Arachna en el nido!",
            pt: "CHEFE: Derrotem Arachna no ninho!",
            it: "BOSS: Sconfiggete Arachna nel nido!",
          }
        : {
            de: `Besiegt Schattenspinnen (${s.progress}/4)`,
            en: `Defeat Shadow Spiders (${s.progress}/4)`,
            fr: `Vaincre les araignées des ombres (${s.progress}/4)`,
            es: `Derrotad arañas sombrías (${s.progress}/4)`,
            pt: `Derrotem aranhas sombrias (${s.progress}/4)`,
            it: `Sconfiggete i ragni dell'ombra (${s.progress}/4)`,
          },
    type: "kill_then_boss",
    entityDef: "aranha_sombria",
    required: 4,
    bossDef: "spinnenkoenigin",
    bossName: {
      de: "Brutmutter Arachna",
      en: "Broodmother Arachna",
      fr: "Mère couveuse Arachna",
      es: "Madre de la prole Arachna",
      pt: "Mãe da ninhada Arachna",
      it: "Madre della covata Arachna",
    },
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
    title: {
      de: "Kapitel 5: Kobold-Überfall an der Brücke",
      en: "Chapter 5: Goblin Ambush at the Bridge",
      fr: "Chapitre 5 : Embuscade gobeline au pont",
      es: "Capítulo 5: Emboscada duende en el puente",
      pt: "Capítulo 5: Emboscada duende na ponte",
      it: "Capitolo 5: Imboscata goblin al ponte",
    },
    story: {
      de: "Kobold-Späher belagern die Zufahrt zur Brücke. Schaltet 3 Späher aus und bezwingt Hauptmann Grimgar!",
      en: "Goblin Scouts besiege the bridge approach. Defeat 3 scouts and vanquish Captain Grimgar!",
      fr: "Des éclaireurs gobelins assiègent le pont. Éliminez 3 éclaireurs puis le capitaine Grimgar !",
      es: "Exploradores duendes asedian el puente. ¡Derrotad a 3 exploradores y al capitán Grimgar!",
      pt: "Duendes batedores cercam a ponte. Derrotem 3 batedores e o capitão Grimgar!",
      it: "Esploratori goblin assediano il ponte. Sconfiggete 3 esploratori e il capitano Grimgar!",
    },
    goal: (s) =>
      s.bossSpawned
        ? {
            de: "BOSS: Besiegt Kobold-Hauptmann Grimgar an der Brücke!",
            en: "BOSS: Defeat Goblin Captain Grimgar at the bridge!",
            fr: "BOSS : Vaincre le capitaine gobelin Grimgar !",
            es: "JEFE: ¡Derrotad al capitán duende Grimgar!",
            pt: "CHEFE: Derrotem o capitão duende Grimgar!",
            it: "BOSS: Sconfiggete il capitano goblin Grimgar!",
          }
        : {
            de: `Besiegt Kobold-Späher (${s.progress}/3)`,
            en: `Defeat Goblin Scouts (${s.progress}/3)`,
            fr: `Vaincre les éclaireurs gobelins (${s.progress}/3)`,
            es: `Derrotad exploradores duendes (${s.progress}/3)`,
            pt: `Derrotem duendes batedores (${s.progress}/3)`,
            it: `Sconfiggete gli esploratori goblin (${s.progress}/3)`,
          },
    type: "kill_then_boss",
    entityDef: "goblin_spaeher",
    required: 3,
    bossDef: "goblin_hauptmann",
    bossName: {
      de: "Kobold-Hauptmann Grimgar",
      en: "Goblin Captain Grimgar",
      fr: "Capitaine gobelin Grimgar",
      es: "Capitán duende Grimgar",
      pt: "Capitão duende Grimgar",
      it: "Capitano goblin Grimgar",
    },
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
    title: {
      de: "Kapitel 6 (Finale): Der Bergtroll der Brücke",
      en: "Chapter 6 (Finale): The Bridge Mountain Troll",
      fr: "Chapitre 6 (Finale) : Le troll du pont",
      es: "Capítulo 6 (Final): El trol del puente",
      pt: "Capítulo 6 (Final): O trasgo da ponte",
      it: "Capitolo 6 (Finale): Il troll del ponte",
    },
    story: {
      de: "Der gewaltige Bergtroll versperrt die Brücke. Besiegt ihn gemeinsam, um Hogsmeade zu retten!",
      en: "The massive Mountain Troll blocks the bridge. Defeat it together to save Hogsmeade!",
      fr: "L'immense troll des montagnes bloque le pont. Terrassez-le ensemble pour sauver Pré-au-Lard !",
      es: "El enorme trol de montaña bloquea el puente. ¡Derrotadlo juntos para salvar Hogsmeade!",
      pt: "O enorme trasgo da montanha bloqueia a ponte. Derrotem-no juntos para salvar Hogsmeade!",
      it: "L'enorme troll di montagna blocca il ponte. Sconfiggetelo insieme per salvare Hogsmeade!",
    },
    goal: (s) => ({
      de: `Besiegt den Bergtroll an der Brücke (${s.progress}/1)`,
      en: `Defeat the Mountain Troll at the bridge (${s.progress}/1)`,
      fr: `Vaincre le troll des montagnes (${s.progress}/1)`,
      es: `Derrotad al trol de montaña (${s.progress}/1)`,
      pt: `Derrotem o trasgo da montanha (${s.progress}/1)`,
      it: `Sconfiggete il troll di montagna (${s.progress}/1)`,
    }),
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
  const reason = ml({
    de: `Koop-Quest: ${chapter.title.de}`,
    en: `Co-op Quest: ${chapter.title.en}`,
    fr: `Quête Coop : ${chapter.title.fr}`,
    es: `Misión Coop: ${chapter.title.es}`,
    pt: `Missão Coop: ${chapter.title.pt}`,
    it: `Missione Coop: ${chapter.title.it}`,
  });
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
    const title = ml({
      de: "Koop-Story gemeistert!",
      en: "Co-op Story Mastered!",
      fr: "Histoire Coop maîtrisée !",
      es: "¡Historia Coop completada!",
      pt: "História Coop concluída!",
      it: "Storia Coop completata!",
    });
    const goal = ml({
      de: `Freie Jagd: ${state.bonusKills} Bonus-Kills (/quest neu)`,
      en: `Free Hunt: ${state.bonusKills} bonus kills (/quest reset)`,
      fr: `Chasse libre : ${state.bonusKills} bonus (/quest reset)`,
      es: `Caza libre: ${state.bonusKills} bonus (/quest reset)`,
      pt: `Caça livre: ${state.bonusKills} bônus (/quest reset)`,
      it: `Caccia libera: ${state.bonusKills} bonus (/quest reset)`,
    });
    return `[QUEST] ${title} || ${goal}`;
  }
  const title = ml(ch.title);
  const goal = ml(ch.goal(state));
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
      ml({
        de: `[Koop-Story] Alle 6 Kapitel abgeschlossen! (Durchläufe: ${state.runsCompleted}, Bonus-Jagden: ${state.bonusKills}) — /quest neu`,
        en: `[Co-op Story] All 6 chapters completed! (Runs: ${state.runsCompleted}, Bonus hunts: ${state.bonusKills}) — /quest reset`,
        fr: `[Coop] Les 6 chapitres sont terminés ! (Sessions : ${state.runsCompleted}, Bonus : ${state.bonusKills}) — /quest reset`,
        es: `[Coop] ¡Los 6 capítulos completados! (Rondas: ${state.runsCompleted}, Bonus: ${state.bonusKills}) — /quest reset`,
        pt: `[Coop] Todos os 6 capítulos concluídos! (Rodadas: ${state.runsCompleted}, Bônus: ${state.bonusKills}) — /quest reset`,
        it: `[Coop] Tutti i 6 capitoli completati! (Giri: ${state.runsCompleted}, Bonus: ${state.bonusKills}) — /quest reset`,
      })
    );
    return;
  }
  const g = ch.goal(state);
  targetPlayer.sendMessage(
    ml({
      de: `[Koop-Story] ${ch.title.de}`,
      en: `[Co-op Story] ${ch.title.en}`,
      fr: `[Histoire Coop] ${ch.title.fr}`,
      es: `[Historia Coop] ${ch.title.es}`,
      pt: `[História Coop] ${ch.title.pt}`,
      it: `[Storia Coop] ${ch.title.it}`,
    })
  );
  targetPlayer.sendMessage(
    ml({
      de: `Aufgabe: ${ch.story.de}`,
      en: `Objective: ${ch.story.en}`,
      fr: `Objectif : ${ch.story.fr}`,
      es: `Objetivo: ${ch.story.es}`,
      pt: `Objetivo: ${ch.story.pt}`,
      it: `Obiettivo: ${ch.story.it}`,
    })
  );
  targetPlayer.sendMessage(
    ml({
      de: `Ziel: ${g.de} | /tpquest | /zusammen`,
      en: `Goal: ${g.en} | /tpquest | /together`,
      fr: `But : ${g.fr} | /tpquest | /together`,
      es: `Meta: ${g.es} | /tpquest | /together`,
      pt: `Meta: ${g.pt} | /tpquest | /together`,
      it: `Scopo: ${g.it} | /tpquest | /together`,
    })
  );
}

function completeCurrentChapter(triggerDe, triggerEn) {
  const ch = currentChapter();
  if (!ch) return;

  grantRewardToAll(ch);
  const rewardStr = formatReward(ch.reward);
  const trigDe = triggerDe ? ` (${triggerDe})` : "";
  const trigEn = triggerEn ? ` (${triggerEn})` : "";
  arcantia.world.broadcast(
    ml({
      de: `[Koop-Story] ${ch.title.de} ABGESCHLOSSEN${trigDe}! Belohnung für alle: ${rewardStr}`,
      en: `[Co-op Story] ${ch.title.en} COMPLETED${trigEn}! Reward for everyone: ${rewardStr}`,
      fr: `[Histoire Coop] ${ch.title.fr} TERMINÉ${trigEn} ! Récompense : ${rewardStr}`,
      es: `[Historia Coop] ¡${ch.title.es} COMPLETADO${trigEn}! Recompensa: ${rewardStr}`,
      pt: `[História Coop] ${ch.title.pt} CONCLUÍDO${trigEn}! Recompensa: ${rewardStr}`,
      it: `[Storia Coop] ${ch.title.it} COMPLETATO${trigEn}! Ricompensa: ${rewardStr}`,
    })
  );

  state.chapter += 1;
  state.progress = 0;
  state.bossSpawned = false;

  const next = currentChapter();
  if (next) {
    saveState();
    arcantia.world.broadcast(
      ml({
        de: `[Koop-Story] NEU: ${next.title.de} — ${next.story.de}`,
        en: `[Co-op Story] NEW: ${next.title.en} — ${next.story.en}`,
        fr: `[Histoire Coop] NOUVEAU : ${next.title.fr} — ${next.story.fr}`,
        es: `[Historia Coop] NUEVO: ${next.title.es} — ${next.story.es}`,
        pt: `[História Coop] NOVO: ${next.title.pt} — ${next.story.pt}`,
        it: `[Storia Coop] NUOVO: ${next.title.it} — ${next.story.it}`,
      })
    );
  } else {
    state.runsCompleted += 1;
    saveState();
    arcantia.world.broadcast(
      ml({
        de: `[Koop-Story] GLÜCKWUNSCH! Ihr habt „Die Schatten über Hogsmeade“ gemeinsam gemeistert! Jeder weitere Monster-Kill gibt jetzt Koop-Bonusgold (/quest neu).`,
        en: `[Co-op Story] CONGRATULATIONS! You mastered "Shadows over Hogsmeade" together! Every monster kill now grants co-op bonus gold (/quest reset).`,
        fr: `[Histoire Coop] FÉLICITATIONS ! Vous avez terminé « Les Ombres sur Pré-au-Lard » ! Chaque monstre vaincu rapporte désormais un bonus d'or (/quest reset).`,
        es: `[Historia Coop] ¡FELICIDADES! ¡Habéis superado «Sombras sobre Hogsmeade»! Cada monstruo derrotado da oro extra (/quest reset).`,
        pt: `[História Coop] PARABÉNS! Vocês venceram «Sombras sobre Hogsmeade»! Cada monstro derrotado agora rende ouro bônus (/quest reset).`,
        it: `[Storia Coop] CONGRATULAZIONI! Avete completato «Ombre su Hogsmeade»! Ogni mostro sconfitto ora dà oro bonus (/quest reset).`,
      })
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
    ml({
      de: `[Koop-Story] ACHTUNG! ${ch.bossName.de} ist erschienen! Besiegt den Boss gemeinsam!`,
      en: `[Co-op Story] WARNING! ${ch.bossName.en} has appeared! Defeat the boss together!`,
      fr: `[Histoire Coop] ATTENTION ! ${ch.bossName.fr} est apparu ! Terrassez le boss ensemble !`,
      es: `[Historia Coop] ¡ATENCIÓN! ¡${ch.bossName.es} ha aparecido! ¡Derrotad al jefe juntos!`,
      pt: `[História Coop] ATENÇÃO! ${ch.bossName.pt} apareceu! Derrotem o chefe juntos!`,
      it: `[Storia Coop] ATTENZIONE! ${ch.bossName.it} è apparso! Sconfiggete il boss insieme!`,
    })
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

  if (!ch) {
    if (entity.kind === "creature" && killer) {
      state.bonusKills += 1;
      saveState();
      const bonus = entity.level >= 12 ? 100 : 25;
      const eDe = langOf(entity.name, "de");
      const eEn = langOf(entity.name, "en");
      const eFr = langOf(entity.name, "fr");
      const eEs = langOf(entity.name, "es");
      const ePt = langOf(entity.name, "pt");
      const eIt = langOf(entity.name, "it");
      const reason = ml({
        de: `Koop-Jagdbonus (${eDe})`,
        en: `Co-op Hunt Bonus (${eEn})`,
        fr: `Bonus de chasse (${eFr})`,
        es: `Bono de caza (${eEs})`,
        pt: `Bônus de caça (${ePt})`,
        it: `Bonus caccia (${eIt})`,
      });
      for (const p of arcantia.players.list()) {
        try {
          p.addGold(bonus, reason);
        } catch (_) {}
      }
      arcantia.world.broadcast(
        ml({
          de: `[Koop-Jagd] ${eDe} gemeinsam besiegt! +${bonus} Bonus-Gold für alle.`,
          en: `[Co-op Hunt] Defeated ${eEn} together! +${bonus} bonus gold for everyone.`,
          fr: `[Chasse Coop] ${eFr} vaincu ensemble ! +${bonus} Or bonus pour tous.`,
          es: `[Caza Coop] ¡${eEs} derrotado juntos! +${bonus} Oro extra para todos.`,
          pt: `[Caça Coop] ${ePt} derrotado juntos! +${bonus} Ouro bônus para todos.`,
          it: `[Caccia Coop] ${eIt} sconfitto insieme! +${bonus} Oro bonus per tutti.`,
        })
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
      const g = ch.goal(state);
      arcantia.world.broadcast(
        ml({
          de: `[Koop-Story] ${ch.title.de}: ${g.de}`,
          en: `[Co-op Story] ${ch.title.en}: ${g.en}`,
          fr: `[Histoire Coop] ${ch.title.fr} : ${g.fr}`,
          es: `[Historia Coop] ${ch.title.es}: ${g.es}`,
          pt: `[História Coop] ${ch.title.pt}: ${g.pt}`,
          it: `[Storia Coop] ${ch.title.it}: ${g.it}`,
        })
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
        const g = ch.goal(state);
        arcantia.world.broadcast(
          ml({
            de: `[Koop-Story] ${ch.title.de}: ${g.de}`,
            en: `[Co-op Story] ${ch.title.en}: ${g.en}`,
            fr: `[Histoire Coop] ${ch.title.fr} : ${g.fr}`,
            es: `[Historia Coop] ${ch.title.es}: ${g.es}`,
            pt: `[História Coop] ${ch.title.pt}: ${g.pt}`,
            it: `[Storia Coop] ${ch.title.it}: ${g.it}`,
          })
        );
        syncQuestHud(null);
      }
    } else if (state.bossSpawned && entity.def === ch.bossDef) {
      completeCurrentChapter(killerName, killerName);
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
    const c0 = CHAPTERS[0];
    arcantia.world.broadcast(
      ml({
        de: `[Koop-Story] ${player.nickname} hat die Questreihe neu gestartet! ${c0.title.de}: ${c0.story.de}`,
        en: `[Co-op Story] ${player.nickname} restarted the questline! ${c0.title.en}: ${c0.story.en}`,
        fr: `[Histoire Coop] ${player.nickname} a relancé la quête ! ${c0.title.fr} : ${c0.story.fr}`,
        es: `[Historia Coop] ¡${player.nickname} reinició la misión! ${c0.title.es}: ${c0.story.es}`,
        pt: `[História Coop] ${player.nickname} reiniciou a missão! ${c0.title.pt}: ${c0.story.pt}`,
        it: `[Storia Coop] ${player.nickname} ha riavviato la missione! ${c0.title.it}: ${c0.story.it}`,
      })
    );
    syncQuestHud(null);
    return;
  }
  if (sub === "weiter" || sub === "skip") {
    const ch = currentChapter();
    if (!ch) {
      player.sendMessage(
        bi(
          "[Koop-Story] Alle Kapitel sind bereits abgeschlossen (/quest neu).",
          "[Co-op Story] All chapters are already completed (/quest reset)."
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
          ml({
            de: `[Koop-Story] ${ch.bossName.de} wurde erneut gerufen!`,
            en: `[Co-op Story] ${ch.bossName.en} was summoned again!`,
            fr: `[Histoire Coop] ${ch.bossName.fr} a été invoqué à nouveau !`,
            es: `[Historia Coop] ¡${ch.bossName.es} fue invocado de nuevo!`,
            pt: `[História Coop] ${ch.bossName.pt} foi invocado novamente!`,
            it: `[Storia Coop] ${ch.bossName.it} è stato evocato di nuovo!`,
          })
        );
      } catch (e) {
        player.sendMessage(bi(`[Koop-Story] Boss-Spawn fehlgeschlagen: ${e}`, `[Co-op Story] Boss spawn failed: ${e}`));
      }
      return;
    }
    player.sendMessage(bi("[Koop-Story] Aktuell ist kein Kapitel-Boss aktiv.", "[Co-op Story] No chapter boss is active."));
    return;
  }
  showStatus(player);
}

arcantia.command("quest", { help: "Show active co-op chapter (/quest neu | /quest reset | /quest skip)" }, handleQuestCommand);
arcantia.command("q", { help: "Shortcut for /quest" }, handleQuestCommand);

arcantia.command("quests", { help: "Show all 6 co-op chapters" }, (player) => {
  player.sendMessage(
    ml({
      de: "=== Koop-Story: Die Schatten über Hogsmeade ===",
      en: "=== Co-op Story: Shadows over Hogsmeade ===",
      fr: "=== Histoire Coop : Les Ombres sur Pré-au-Lard ===",
      es: "=== Historia Coop: Sombras sobre Hogsmeade ===",
      pt: "=== História Coop: Sombras sobre Hogsmeade ===",
      it: "=== Storia Coop: Ombre su Hogsmeade ===",
    })
  );
  for (let i = 0; i < CHAPTERS.length; i++) {
    const c = CHAPTERS[i];
    const mark = i < state.chapter ? "[OK]" : i === state.chapter ? "[>>]" : "[  ]";
    const g = i === state.chapter ? c.goal(state) : null;
    player.sendMessage(
      ml({
        de: `${mark} ${c.title.de}${g ? ` — ${g.de}` : ""}`,
        en: `${mark} ${c.title.en}${g ? ` — ${g.en}` : ""}`,
        fr: `${mark} ${c.title.fr}${g ? ` — ${g.fr}` : ""}`,
        es: `${mark} ${c.title.es}${g ? ` — ${g.es}` : ""}`,
        pt: `${mark} ${c.title.pt}${g ? ` — ${g.pt}` : ""}`,
        it: `${mark} ${c.title.it}${g ? ` — ${g.it}` : ""}`,
      })
    );
  }
});

arcantia.command("tpquest", { help: "Teleport near current quest objective" }, (player) => {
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
    player.sendMessage(bi(`[Koop-Story] Teleportiert zu: ${dest.labelDe}`, `[Co-op Story] Teleported to: ${dest.labelEn}`));
  } else {
    player.sendMessage(bi("[Koop-Story] Teleport derzeit nicht möglich.", "[Co-op Story] Teleport currently unavailable."));
  }
});

function handleTogetherCommand(player, args) {
  const wanted = args[0] ? String(args[0]).toLowerCase() : null;
  const others = arcantia.players.list().filter((p) => p.id !== player.id && p.online);
  if (others.length === 0) {
    player.sendMessage(
      ml({
        de: "[Koop] Es ist gerade kein anderer Spieler online.",
        en: "[Co-op] No other player is online right now.",
        fr: "[Coop] Aucun autre joueur n'est en ligne.",
        es: "[Coop] No hay ningún otro jugador en línea.",
        pt: "[Coop] Nenhum outro jogador está online agora.",
        it: "[Coop] Nessun altro giocatore è online.",
      })
    );
    return;
  }
  const target = wanted ? others.find((p) => p.nickname.toLowerCase() === wanted) : others[0];
  if (!target) {
    player.sendMessage(bi(`[Koop] Spieler „${args[0]}“ nicht gefunden.`, `[Co-op] Player "${args[0]}" not found.`));
    return;
  }
  const pos = target.position;
  if (!pos) {
    player.sendMessage(bi(`[Koop] ${target.nickname} ist noch im Ladebildschirm.`, `[Co-op] ${target.nickname} is still loading.`));
    return;
  }
  const ok = player.teleport(pos.x + 150, pos.y, pos.z, 0);
  if (ok) {
    player.sendMessage(
      ml({
        de: `[Koop] Du wurdest zu ${target.nickname} teleportiert!`,
        en: `[Co-op] Teleported to ${target.nickname}!`,
        fr: `[Coop] Téléporté vers ${target.nickname} !`,
        es: `[Coop] ¡Teletransportado junto a ${target.nickname}!`,
        pt: `[Coop] Teleportado até ${target.nickname}!`,
        it: `[Coop] Teletrasportato da ${target.nickname}!`,
      })
    );
    target.sendMessage(
      ml({
        de: `[Koop] ${player.nickname} hat sich zu dir teleportiert!`,
        en: `[Co-op] ${player.nickname} teleported to you!`,
        fr: `[Coop] ${player.nickname} s'est téléporté vers vous !`,
        es: `[Coop] ¡${player.nickname} se teletransportó junto a ti!`,
        pt: `[Coop] ${player.nickname} se teleportou até você!`,
        it: `[Coop] ${player.nickname} si è teletrasportato da te!`,
      })
    );
  } else {
    player.sendMessage(bi("[Koop] Teleport fehlgeschlagen.", "[Co-op] Teleport failed."));
  }
}

arcantia.command("zusammen", { help: "Direkt zum Mitspieler teleportieren" }, handleTogetherCommand);
arcantia.command("together", { help: "Teleport straight to your co-op partner" }, handleTogetherCommand);

arcantia.log.info("Koop-Quest-Mod (DE/EN/FR/ES/PT/IT) geladen. Aktuelles Kapitel:", state.chapter + 1);
