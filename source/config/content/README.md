# Server-Inhalte / Server Content (`content/` — Multilingual: DE / EN / FR / ES / PT / IT + erweiterbar)

In diesem Ordner (`server/content/`) werden alle **Kreaturen**, **NPCs & Händler**, **Spawnpunkte**, **Gegenstände** und **Zauber** des Servers über einfache `.toml`-Dateien definiert.
*(This folder defines all server **creatures**, **NPCs & merchants**, **spawn points**, **items**, and **spells** in plain `.toml` files.)*

---

## Mehrsprachigkeit ohne Mehrarbeit & ohne Fehlerrisiko
## Zero-Hassle Multilingual Support (`DE`, `EN`, `FR`, `ES`, `PT`, `IT` + any ISO language)

Jeder Spieler wählt im Launcher-Dropdown seine Sprache (**Deutsch**, **English**, **Français**, **Español**, **Português**, **Italiano** — oder eine eigene Community-Sprachdatei). Damit man **niemals doppelte Dateien** pflegen muss (wo sonst IDs, Werte oder Koordinaten auseinanderlaufen), wird jeder Eintrag **nur ein einziges Mal** definiert:

### 1. Optionale `*_<sprache>`-Felder in `.toml` (empfohlen / recommended)

Alle anerkannten 2-Buchstaben-ISO-Sprachcodes werden automatisch unterstützt:
`en`, `fr`, `es`, `pt`, `it`, `nl`, `sv`, `da`, `no`, `fi`, `pl`, `cs`, `hu`, `ro`, `tr`, `ru`, `uk`, `ja`, `ko`, `zh`.

| Basisfeld (Deutsch) | Optionale Übersetzungsfelder | Wo nutzbar / Where available |
|---|---|---|
| `name = "Bergtroll"` | `name_en`, `name_fr`, `name_es`, `name_pt`, `name_it`, `name_nl`, … | `[[creature]]`, `[[npc]]`, `[[item]]`, `[[spell]]`, `[[creature.abilities]]`, `mapa/*.toml` |
| `description = "..."` | `description_en`, `description_fr`, `description_es`, … | `[[item]]` |
| `dialogue = ["..."]` | `dialogue_en`, `dialogue_fr`, `dialogue_es`, … | `[[npc]]` (zeilenweise / line-by-line) |
| `text = "..."` | `text_en`, `text_fr`, `text_es`, … | `mapa/*.toml` (`type = "label"`) |

**Automatische Fallback-Kette (`Zielsprache → Englisch → Deutsch`):**
- **Fehlt eine Sprache** bei einem Eintrag (z. B. `name_nl` oder `description_fr` ist nicht gesetzt)? **Kein Fehler!** Der Client zeigt automatisch **Englisch (`*_en`)** und falls auch das fehlt **Deutsch (`name`)** an.
- **Heißt etwas überall gleich** (z. B. `Confringo`, `Expelliarmus`, `Bombarda`)? Einfach nur `name = "Confringo"` schreiben — fertig für alle Sprachen!
- **Hat `dialogue_fr` weniger Zeilen als `dialogue`?** Kein Fehler — fehlende Zeilen fallen einzeln auf Englisch bzw. Deutsch zurück.
- **Echte Tippfehler bei Feldnamen** (`helth = 100`, `nam_en = "..."`) erkennt der Server weiterhin sofort beim Start!

### 2. Einzeiliger Trenner `" :: "` (für `server.toml` & Server-Mods)

Überall (z. B. bei `motd` in `server.toml` oder in JS-Mods unter `mods/`) funktioniert auch die kompakte Inline-Schreibweise:

```toml
motd = "Willkommen in Hogwarts! :: en: Welcome to Hogwarts! :: fr: Bienvenue à Poudlard ! :: es: ¡Bienvenido a Hogwarts!"
```
*(Auch das zweisprachige Kurzformat `"Deutsch :: English"` funktioniert weiterhin überall.)*

### 3. Eigene neue Sprachen für Launcher & In-Game-HUD hinzufügen (ohne Neukompilierung!)

1. **Launcher-Dropdown erweitern:** Lege eine Datei `locales/<code >.json` (z. B. `locales/nl.json`) neben den Launcher:
   ```json
   {
     "label": "NL · Nederlands",
     "strings": {
       "navPlay": "Spelen",
       "playBtn": "SPELEN",
       "online": "Online"
     }
   }
   ```
   Alle nicht angegebenen Schlüssel fallen automatisch auf Englisch zurück; die Sprache erscheint sofort im Launcher-Dropdown!
2. **In-Game-HUD erweitern:** Lege optional `<arcantia_data_dir>/locales/<code>.toml` (z. B. `nl.toml`) an (`"Fast Travel" = "Snel reizen"`, `"Inventory" = "Inventaris"`).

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
| `name` / `name_<lang>` | Text | Pflicht / opt. | Anzeigename (je 1–64 Zeichen pro Sprache) |
| `kind` | `"damage"` / `"heal"` | `"damage"` | Schaden oder Heilung |
| `school` | Text | `"fisico"` | Magieschule (`fogo`, `gelo`, `fisico`, `forca`, `controle`, `fluch`, `veneno`, `cura`) — greift gegen `resistances` |
| `effect` | Text | Pflicht | Interne Zauberklasse im Spiel (siehe Liste unten) |
| `amount` | Zahl | Pflicht | Basis-Schaden oder Basis-Heilung |
| `range` | Zahl | Pflicht | Reichweite in cm (`> 0`) |
| `cooldown_secs` | Zahl | `0` | Server-Abklingzeit in Sekunden (`0..3600`) |
| `level_required` | Ganzzahl | `1` | Benötigte Charakterstufe |

**Verifizierte `effect`-Klassen in Hogwarts Legacy:**
`StupefySpellTool`, `BP_StupefyHeavySpell_C` (4. Basiszauber-Finisher), `ConfringoSpellTool`, `IncendioSpellTool`, `BP_ExpulsoSpell_C` (*Bombarda!*), `GlaciusSpellTool`, `DiffindoSpellTool`, `ExpelliarmusSpellTool`, `AccioSpellTool`, `LeviosoSpellTool`, `DepulsoSpellTool`, `DescendoSpellTool`, `FlipendoSpellTool`, `ArrestoMomentumSpellTool`, `TransformationSpellTool`, `OppugnoSpellTool` (Alte-Magie-Wurf), `BP_StealthTakedownSpell_C` (*Petrificus Totalus*), `ReparoSpellTool` (für Heilung), `CrucioSpellTool`, `ImperiusSpellTool`, `AvadaKedavraSpellTool`.

---

## 2. `[[creature]]` — Kreaturen & Bosse / Creatures & Bosses (`criaturas/`)

- `id`, `name` (+ optional `name_en`, `name_fr`, `name_es`, `name_pt`, `name_it`, …), `archetype`
- `level` (`1..100`), `health` (`> 0`), `attitude` (`"hostile"` / `"neutral"` / `"friendly"`), `scale` (`0.1..10.0`), `speed` (cm/s)
- `aggro_radius` (cm), `leash_radius` (`>= aggro_radius`), `respawn_secs`, `damage = { min, max }`
- `resistances = { fogo = 0.0, gelo = 0.75 }`, `experience`, `gold = { min, max }`
- `[[creature.abilities]]`: `id`, `name` (+ `name_<lang>`), `damage`, `range`, `cooldown_secs`, `school`
- `[[creature.loot]]`: `item`, `chance` (`0..1`), `min`, `max`

**Verifizierte Monster-`archetype`-Klassen:**
- **Trolle / Trolls:** `BP_Troll_Forest_C`, `BP_Troll_River_C`, `BP_Troll_Armored_C`, `BP_Troll_Armored_02_C`, `BP_Troll_Armored_03_C`
- **Wölfe / Wolves:** `BP_Wolf_C`, `BP_Wolf_Black_C`, `BP_Wolf_White_C`, `BP_AnimagusWolf_C`, `BP_DW_Wolf_C`
- **Spinnen / Spiders:** `BP_Spider_Venomous_C`, `BP_Spider_VenomousBaby_C`, `BP_Spider_VenomousTank_C`, `BP_Spider_Venomous_Sniper_C`, `BP_Spider_Venomous_Spitter_C`, `BP_Spider_Woodlouse_C`, `BP_Spider_Accromantula_C`
- **Kobolde / Goblins:** `BP_Goblin_Grunt_C`, `BP_Goblin_Assassin_C`, `BP_Goblin_Mage_C`, `BP_Goblin_Sniper_C`, `BP_Goblin_Chieftain_C`
- **Untote & Sumpf / Undead & Marsh:** `BP_Inferi1_C`, `BP_Dugbog_Marsh_Corrupted_C`, `BP_Dugbog_Lake_Corrupted_C`, `BP_Dugbog_Coastal_Corrupted_C`

---

## 3. `[[npc]]`, `[[item]]` & `[[spawn]]`

- **`[[npc]]` (`npcs/`):** `id`, `name` (+ `name_<lang>`), `archetype` (`"BP_Student_C:LeonaPeck"`, `"BP_Student_C:AugustusHill"`, `"BP_Student_C:ThaddeusTravers"`), `role` (`"merchant"` / `"quest_giver"` / `"trainer"` / `"guard"` / `"ambient"`), `dialogue` (+ `dialogue_<lang>`), `shop = [{ item, price, stock }]`, `invulnerable`.
- **`[[item]]` (`itens/`):** `id`, `name` (+ `name_<lang>`), `description` (+ `description_<lang>`), `max_stack`, `value`.
- **`[[spawn]]` (`spawns/`):** `id`, `entity`, `position = [x, y, z]`, `yaw`, `count`, `radius`, `respawn_secs`, `enabled`.
