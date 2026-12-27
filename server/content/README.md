# Server-Inhalte / Server Content (`content/` — Deutsch & English)

In diesem Ordner (`server/content/`) werden alle **Kreaturen**, **NPCs & Händler**, **Spawnpunkte**, **Gegenstände** und **Zauber** des Servers über einfache `.toml`-Dateien definiert.
*(This folder defines all server **creatures**, **NPCs & merchants**, **spawn points**, **items**, and **spells** in plain `.toml` files.)*

---

## Zweisprachigkeit ohne Mehrarbeit & ohne Fehlerrisiko (`DE` + `EN`)
## Zero-Hassle Bilingual Support (`DE` + `EN`)

Jeder Spieler wählt im Launcher seine Sprache (**Deutsch** oder **Englisch**). Damit man **niemals doppelte Dateien** pflegen muss (wo sonst IDs, Werte oder Koordinaten auseinanderlaufen), unterstützt der Server direkt in derselben `.toml`-Datei zwei komplett fehlertolerante Wege:

*(Every player picks **German** or **English** in the launcher. To avoid duplicating files or desyncing stats/IDs, you write everything once in a single `.toml` entry using either of two forgiving styles:)*

### 1. Optionale `*_en`-Felder (empfohlen / recommended)

| Standardfeld (Deutsch) | Optionales englisches Feld | Wo nutzbar / Where available |
|---|---|---|
| `name = "Bergtroll"` | `name_en = "Mountain Troll"` | `[[creature]]`, `[[npc]]`, `[[item]]`, `[[spell]]`, `[[creature.abilities]]`, sowie `mapa/*.toml` |
| `description = "..."` | `description_en = "..."` | `[[item]]` |
| `dialogue = ["..."]` | `dialogue_en = ["..."]` | `[[npc]]` (zeilenweise / line-by-line) |
| `text = "..."` | `text_en = "..."` | `mapa/*.toml` (`type = "label"`) |

**Kein Fehlerrisiko / Error-proof rules:**
- **Fehlt `*_en` oder ist es leer?** Kein Fehler — englische Clients zeigen automatisch den deutschen Standardtext (`name` / `dialogue`). *(Missing `*_en`? No error — falls back to the base text.)*
- **Heißt etwas in beiden Sprachen gleich** (z. B. `Confringo`, `Expelliarmus`, `Hogsmeade`)? Einfach nur `name = "Confringo"` schreiben! *(Identical in both languages? Just set `name` once!)*
- **Hat `dialogue_en` weniger Zeilen als `dialogue`?** Kein Fehler — fehlende Zeilen fallen einzeln auf Deutsch zurück.
- **Echte Tippfehler bei Feldnamen** (z. B. `helth = 100` oder `nam_en = "..."`) erkennt der Server weiterhin sofort beim Start mit Dateiname und Zeile!

### 2. Einzeiliger Trenner `" :: "` (überall nutzbar / inline shorthand)

Überall (auch in `server.toml` bei `motd` oder in Server-JS-Mods unter `mods/`) kann man Deutsch und Englisch direkt in einer Zeichenkette trennen:

```toml
name = "Bergtroll :: Mountain Troll"
motd = "Willkommen in Hogwarts! :: Welcome to Hogwarts!"
```

---

## Grundregeln / General Rules

- Der Server liest beim Start **alle** `.toml`-Dateien in `content/` und allen Unterordnern (`criaturas/`, `feiticos/`, `itens/`, `npcs/`, `spawns/`).
- **Einheiten / Units:** Entfernungen und Positionen in **Zentimetern** (`100 = 1 Meter`); Zeiten in **Sekunden**.
- **IDs (`id`):** Kleinbuchstaben `a-z`, Ziffern `0-9` und `_` (1–64 Zeichen). Kreaturen und NPCs teilen sich denselben ID-Raum.

---

## 1. `[[spell]]` — Zauber / Spells (`feiticos/`)

Maximal **64** Zauber. Jeder hier eingetragene Zauber wird beim Erreichen von `level_required` automatisch im Spiel freigeschaltet und verursacht echten Server-Schaden bzw. Heilung.

| Feld / Field | Typ | Standard | Bedeutung / Meaning |
|---|---|---|---|
| `id` | Text | Pflicht | Eindeutige ID (`a-z`, `0-9`, `_`) |
| `name` / `name_en` | Text | Pflicht / opt. | Anzeigename DE / EN (je 1–64 Zeichen) |
| `kind` | `"damage"` / `"heal"` | `"damage"` | Schaden oder Heilung |
| `school` | Text | `"fisico"` | Magieschule (`fogo`, `gelo`, `fisico`, `forca`, `controle`, `fluch`, `veneno`, `cura`) — greift gegen `resistances` |
| `effect` | Text | Pflicht | Interne Zauberklasse im Spiel (siehe Tabelle unten) |
| `amount` | Zahl | Pflicht | Basis-Schaden oder Basis-Heilung |
| `range` | Zahl | Pflicht | Reichweite in cm (`> 0`) |
| `cooldown_secs` | Zahl | `0` | Server-Abklingzeit in Sekunden (`0..3600`) |
| `level_required` | Ganzzahl | `1` | Benötigte Charakterstufe |

**Verifizierte `effect`-Klassen in Hogwarts Legacy:**
`StupefySpellTool`, `BP_StupefyHeavySpell_C` (4. Basiszauber-Finisher), `ConfringoSpellTool`, `IncendioSpellTool`, `BP_ExpulsoSpell_C` (*Bombarda!*), `GlaciusSpellTool`, `DiffindoSpellTool`, `ExpelliarmusSpellTool`, `AccioSpellTool`, `LeviosoSpellTool`, `DepulsoSpellTool`, `DescendoSpellTool`, `FlipendoSpellTool`, `ArrestoMomentumSpellTool`, `TransformationSpellTool`, `OppugnoSpellTool` (Alte-Magie-Wurf), `BP_StealthTakedownSpell_C` (*Petrificus Totalus*), `ReparoSpellTool` (für Heilung), `CrucioSpellTool`, `ImperiusSpellTool`, `AvadaKedavraSpellTool`.

---

## 2. `[[creature]]` — Kreaturen & Bosse / Creatures & Bosses (`criaturas/`)

| Feld / Field | Typ | Standard | Bedeutung / Meaning |
|---|---|---|---|
| `id` | Text | Pflicht | Eindeutige ID |
| `name` / `name_en` | Text | Pflicht / opt. | Anzeigename DE / EN |
| `archetype` | Text | Pflicht | UE4-Klasse des Modells im Spiel (z. B. `BP_Troll_Forest_C`) |
| `level` | Ganzzahl | `1` | Stufe (`1..100`) |
| `health` | Zahl | Pflicht | Lebenspunkte (`> 0`) |
| `attitude` | `"hostile"` / `"neutral"` / `"friendly"` | `"hostile"` | Angriffsverhalten |
| `scale` | Zahl | `1.0` | Modellgröße (`0.1..10.0`) |
| `speed` | Zahl | `300` | Geschwindigkeit in cm/s |
| `aggro_radius` | Zahl | `1500` | Sicht-/Aggro-Radius in cm |
| `leash_radius` | Zahl | `4000` | Rückkehrradius in cm (`>= aggro_radius`) |
| `respawn_secs` | Ganzzahl | `300` | Respawn-Zeit nach Niederlage in Sekunden |
| `damage` | `{ min, max }` | Pflicht | Basis-Nahkampfschaden |
| `resistances` | `{ schule = 0..1 }` | `{}` | `0.0` = kein Schutz, `1.0` = immun (z. B. Inferi immun gegen Eis, verwundbar gegen `fogo = 0.0`) |
| `experience` | Ganzzahl | `0` | Erfahrungspunkte beim Sieg |
| `gold` | `{ min, max }` | `{ 0, 0 }` | Gold-Beute |
| `[[creature.abilities]]` | Liste | `[]` | Spezialangriffe (`id`, `name`, `name_en`, `damage`, `range`, `cooldown_secs`, `school`) |
| `[[creature.loot]]` | Liste | `[]` | Beute (`item`, `chance` `0..1`, `min`, `max`) |

**Verifizierte Monster-`archetype`-Klassen:**
- **Trolle / Trolls:** `BP_Troll_Forest_C`, `BP_Troll_River_C`, `BP_Troll_Armored_C`, `BP_Troll_Armored_02_C`, `BP_Troll_Armored_03_C`
- **Wölfe / Wolves:** `BP_Wolf_C`, `BP_Wolf_Black_C`, `BP_Wolf_White_C`, `BP_AnimagusWolf_C`, `BP_DW_Wolf_C`
- **Spinnen / Spiders:** `BP_Spider_Venomous_C`, `BP_Spider_VenomousBaby_C`, `BP_Spider_VenomousTank_C`, `BP_Spider_Venomous_Sniper_C`, `BP_Spider_Venomous_Spitter_C`, `BP_Spider_Woodlouse_C`, `BP_Spider_Accromantula_C`
- **Kobolde / Goblins:** `BP_Goblin_Grunt_C`, `BP_Goblin_Assassin_C`, `BP_Goblin_Mage_C`, `BP_Goblin_Sniper_C`, `BP_Goblin_Chieftain_C`
- **Untote & Sumpf / Undead & Marsh:** `BP_Inferi1_C`, `BP_Dugbog_Marsh_Corrupted_C`, `BP_Dugbog_Lake_Corrupted_C`, `BP_Dugbog_Coastal_Corrupted_C`

---

## 3. `[[npc]]` — NPCs & Händler / NPCs & Merchants (`npcs/`)

- `id`, `name`, `name_en`, `archetype` (Format `"BP_Student_C:LeonaPeck"`, `"BP_Student_C:AugustusHill"`, `"BP_Student_C:ThaddeusTravers"`)
- `role`: `"ambient"` / `"merchant"` / `"quest_giver"` / `"trainer"` / `"guard"`
- `dialogue` (Liste deutscher Sätze) + optional `dialogue_en` (Liste englischer Sätze in derselben Reihenfolge)
- `shop`: Liste `{ item = "id", price = 120, stock = 10 }` (nur bei `role = "merchant"`; ohne `stock` = unendlicher Vorrat)
- `invulnerable`: `true` (Standard) oder `false`

---

## 4. `[[item]]` — Gegenstände / Items (`itens/`)

Maximal **256** Gegenstände im Katalog:
`id`, `name`, `name_en`, `description`, `description_en`, `max_stack` (`1..9999`, Standard `99`), `value` (Referenzwert in Gold).

---

## 5. `[[spawn]]` — Spawnpunkte / Spawn Points (`spawns/`)

`id`, `entity` (ID einer Kreatur oder eines NPCs), `position = [x, y, z]` (in cm), `yaw` (Blickrichtung in Grad), `count` (`1..50`), `radius` (Verteilungsradius in cm), `respawn_secs` (optional), `enabled` (`true`/`false`).

### Schnellbeispiel / Quick Example

```toml
[[creature]]
id = "geisterwolf"
name = "Geisterwolf"
name_en = "Spectral Wolf"
archetype = "BP_Wolf_White_C"
level = 8
health = 500.0
damage = { min = 14.0, max = 24.0 }
resistances = { gelo = 0.7 }
experience = 130
gold = { min = 12, max = 28 }

[[spawn]]
id = "geisterwolf_wald"
entity = "geisterwolf"
position = [388500.0, -518500.0, -81900.0]
count = 3
radius = 700.0
```
