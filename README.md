# Arcantia LAN Studio

Nativer Rust/Tauri-2-Desktop-Launcher & erweiterte Koop-/LAN-Multiplayer-Edition von [Arcantia](https://github.com/LeoTKBR/arcantia) für *Hogwarts Legacy* (Linux-Host via Steam/Proton & Windows-/Linux-Clients im lokalen Netzwerk).

> Basiert auf **Arcantia** von [LeoTKBR/arcantia](https://github.com/LeoTKBR/arcantia) (Dual-Lizenz: MIT / Apache-2.0 — siehe `source/LICENSE-MIT` und `source/LICENSE-APACHE`).

## Highlights (Stand `v1.5.2`, Protokoll `v11`)

- **Vanilla-Story-Koop (Stufen 1–3) & Freier Koop-Modus (`/story`)**
  - **Gemeinsame Haupt- & Nebenstory:** Gruppenleiter-Missions-Synchronisation (`MissionManager`, Voraussetzungs-Locks, Story-Stats, Fokus-Quest & goldener Wegweiser) + selektiver SQLite-GameDB-Story-Merger für später beitretende Mitspieler unter Erhalt des eigenen Charakters, Hauses und Outfits.
  - **Gemeinsame Story-Kämpfe & Rätsel:** Gespiegelte `Enemy_Character`-Story-Gegner mit echten Lebenspunkten, Lebensbalken und Schadens-Weiterleitung an den Gruppenleiter (`EncounterTracker`-kompatibel + Koop-XP/Gold) sowie `Hermes`-Rätsel-/Schalter-Synchronisation.
  - **Cutscene- & Dungeon-Koordination:** Automatisches Ausblenden von Puppets während Zwischensequenzen (`IN_CINEMATIC`), Welt-`SceneRig`-Synchronisation und automatischer Gruppen-Nachzug in Story-Dungeons (inkl. `/story sammeln`).
- **Vollständige Server-DB-Persistenz & Live-Synchronisation**
  - Speichert Aussehen, Geschlecht & Wwise-Stimme, Kleidung/Transmog/Kapuze, alle 4×4 Zaubersets sowie den komprimierten In-Memory-Spielstand zentral in der Server-Datenbank, ohne lokale Einzelspieler-Spielstände zu überschreiben.
  - 60-Hz-Bewegungs- & Zauber-Sync (O(1)-VFX-Index, asynchrones Zauber-Preloading), Welt-Türen & Alohomora-Schlösser, Besenflug, 3D-Reittiere (`Hippogreif`, `Thestral`, `Graphorn`), Ausweichen/`ShadowBlink`, Schleichen, `/geben` & `/duell`.
  - In-Game-Chat mit Slash-Befehlsvorschlägen & `Tab`-Autovervollständigung.
- **Nativer Studio-Launcher (Tauri 2, Linux & Windows)** (`studio-launcher/`)
  - Mehrsprachig (**DE, EN, FR, ES, PT, IT** + erweiterbar über `locales/`).
  - Integrierte 1-Klick-LAN-Server-Steuerung, Account- & Charakterverwaltung, Live-Stats-Editor (`127.0.0.1:7779`), TOFU-TLS-Pinning und automatischer GitHub-Release-Updater.

## Projektstruktur

- `studio-launcher/` – Tauri-2-Desktop-Launcher (Rust + HTML/CSS/JS) & Windows-DLL-Injector
- `source/` – Rust-Workspace (`arcantia-mod`, `arcantia-server`, `arcantia-protocol`, `arcantia-net`, `arcantia-sdk`)
- `server/content/`, `server/mapa/` & `server/mods/` – Mehrsprachige Welt-Inhalte, Karte & Koop-Questreihe
- `locales/` – Sprachpakete für Launcher & HUD
- `LAN-ANLEITUNG.md` – Einrichtungsanleitung für Linux-Host & Windows-Clients im LAN
- `AGENTS.md` – Technische Architektur- & Build-Referenz

## Lizenz

MIT OR Apache-2.0 (wie das Upstream-Projekt [LeoTKBR/arcantia](https://github.com/LeoTKBR/arcantia)).
