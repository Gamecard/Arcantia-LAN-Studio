# Arcantia LAN Studio

Native Rust/Tauri LAN Launcher & gepatchte [Arcantia](https://github.com/LeoTKBR/arcantia)-Multiplayer-Edition für *Hogwarts Legacy* (Linux-Host via Steam/Proton & Windows-Client im lokalen Netzwerk).

> Basiert auf **Arcantia** von [LeoTKBR/arcantia](https://github.com/LeoTKBR/arcantia) (Dual-Lizenz: MIT / Apache-2.0 — siehe `source/LICENSE-MIT` und `source/LICENSE-APACHE`).

## Highlights & Verbesserungen

- **Nativer Rust/Tauri Studio-Launcher (Linux & Windows)** (`studio-launcher/`)
  - Vollständig zweisprachig (**Deutsch & Englisch**) inkl. dynamischer Übersetzung aller Server-Logs & Fehlermeldungen
  - Integrierte LAN-Server-Steuerung (Start/Stopp, LAN-Adresse, TLS-Fingerprint, Live-Log)
  - **Passwort speichern** pro Server (unter Linux automatisch mit `0600`-Rechten)
  - **Spieler- & Charakter-Stats-Editor (Live):** Gold, XP und Stufe aller Accounts direkt live im laufenden Spiel & dauerhaft in MySQL ändern; Charaktere zurücksetzen oder Accounts löschen (rein lokale Admin-API auf `127.0.0.1:7779`)
- **Gepatchte `arcantia_mod.dll` & `arcantia-server` (Protokoll v7)** (`source/`)
  - **Monster-Animationen gefixt:** Eigener Animations-Cache (`PLAYING`) gegen ständiges Neustarten im 1. Frame in der Shipping-Version + getrennte Clip-Zuordnung pro Monster-Archetype (z. B. `BP_Troll_Forest_C` nutzt `Trl_*` statt `Hu_BM_*`)
  - **Spieler-Stimme gefixt:** Setzt `Phoenix.AvaAudioGameplayStatics.SetPlayerGenderVoice` beim Laden des Charakters, damit weibliche Charaktere nach einem Neustart ihre weibliche Stimme behalten
  - **Automatische Zauber-Slot-Speicherung:** Merkt sich alle 4 Zaubersets × 4 Slots pro Server & Charakter lokal (`spell_slots.json`) und stellt sie beim nächsten Beitritt wieder her
  - **HUD-Flacker-Fix:** Thread-lokaler Frame-Cache in `overlay.rs` gegen Leer-Frames bei 120–240 Hz
  - **`Esc` / Einstellungsmenü-Fix:** Setzt `SetInFrontendLevel(false)`, `SetInPreGameplayState(false)` und `SetTempPauseLock(false)` zurück; zusätzlich öffnet `F9` das Handbuch-/Einstellungsmenü direkt
  - **Hogsmeade-Crash-Fix & Host-gespiegelter LAN-NPC-Sync (Proto v7):** Bis zu 32 laufende Welt-NPCs vom Host-PC werden live an Mitspieler im LAN gespiegelt
  - **Nativer Steam/Proton-Wrapper (`steam-wrapper.sh`)** ohne `cmd.exe`/`.bat`-Fenster

## Projektstruktur

- `studio-launcher/` – Tauri-Desktop-Launcher (Rust + HTML/CSS/JS) & Windows-DLL-Injector
- `source/` – Arcantia Rust-Workspace (`arcantia-mod`, `arcantia-server`, `arcantia-protocol`, `arcantia-sdk`, `arcantia-launcher`)
- `server/content/` & `server/mapa/` – Deutsch übersetzte Beispiel-Inhalte (Kreaturen, NPCs, Items, Zauber, Spawns)
- `LAN-ANLEITUNG.md` – Einrichtung für Linux-Host & Windows-Client im LAN

## Lizenz

MIT OR Apache-2.0 (wie das Upstream-Projekt [LeoTKBR/arcantia](https://github.com/LeoTKBR/arcantia)).
