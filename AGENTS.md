# AGENTS.md — Architektur- & Entwicklungsleitfaden (Arcantia LAN Studio)

Technische Referenz für Mitwirkende und KI-Coding-Assistenten bei der Arbeit am Repository **Arcantia LAN Studio** (dedizierter LAN-/Koop-Multiplayer für *Hogwarts Legacy* auf Unreal Engine 4.27, interner Modulname `Phoenix`, Ziel-Build `1.0.2206568`).

---

## 1. Projektstruktur & Crate-Grenzen (Stand `v1.5.1`, `PROTOCOL_VERSION = 11`)

Alle Pfade verstehen sich relativ zum Repository-Wurzelverzeichnis (`<repo-root>`):

| Komponente | Quellpfad | Erzeugtes Ziel / Paket |
|---|---|---|
| Rust-Workspace (Mod, Server, Protokoll, Netz, SDK) | `source/` | `source/builds/target/` |
| Mod-DLL (Win64, geladen unter Windows & Linux/Proton) | `source/crates/arcantia-mod` | `client/arcantia_mod.dll` |
| Dedizierter LAN-Server (QUIC/UDP + TLS-Konten TCP `7777`, Managed MySQL) | `source/crates/arcantia-server` | `server/arcantia-server` |
| Studio-Launcher (Tauri 2 + Rust, Linux & Win64, inkl. GitHub-Auto-Updater) | `studio-launcher/` | `bin/Arcantia-Launcher`, `Arcantia-Launcher.exe` |
| Windows-Client-Komplettpaket | `fuer-windows-pc/` | `fuer-windows-pc/Arcantia-Client-Windows.zip` (`Arcantia-Launcher.exe`, `WebView2Loader.dll`, `arcantia_mod.dll`, `LIESMICH.txt`) |
| Server-Inhalte, Karte & Sandbox-Koop-Quests | `server/{content,mapa,mods}` | — |
| Lokalisierungsdateien (Launcher & In-Game-HUD) | `locales/` | — |

**Verbindliche Crate-Grenzen (keine Zyklen einführen):**
- `arcantia-protocol`: Reines Daten- und Validierungs-Crate ohne I/O, ohne Tokio und ohne Spiel-Speicherzugriffe. Jede inkompatible Wire-Format-Änderung erfordert das Erhöhen von `PROTOCOL_VERSION` (aktuell `11`) und die Dokumentation in `source/docs/protocol.md`. Neue Enum-Varianten in `ClientMessage` / `ServerMessage` werden für `postcard` immer **am Ende** angehängt.
- `arcantia-server`: Darf **niemals** von `arcantia-sdk` abhängen.
- `studio-launcher`: Produktiver Tauri-2-Desktop-Launcher unter `studio-launcher/` (ersetzt das ältere `source/crates/arcantia-launcher`).

---

## 2. UE4-Shipping-Regeln für *Hogwarts Legacy* (`1.0.2206568`)

1. **Kalibrierte SDK-Offsets zuerst aus `generated.rs` verwenden:**
   - Immer zuerst `source/crates/arcantia-sdk/src/generated.rs` heranziehen (kalibriert auf Build `1.0.2206568`, z. B. `ABiped_Player::IN_STEALTH_MODE = 0x3b30`, `ABiped_Player::IN_CINEMATIC = 0x3b39`, `ADoor::OPEN = 0x324`, `Phoenix.Door.OpenDoor` mit 5 Parametern inkl. `AllowStreamingDoorsToKeepOpen`).
   - `source/sdk/headers/` dient ausschließlich als Referenz für Blueprint- und Klassennamen (*Bombarda* heißt intern `BP_ExpulsoSpell_C` / Lock `Spell_Expulso`, *Petrificus Totalus* heißt `BP_StealthTakedownSpell_C`).
2. **Kein synchrones `LoadClassAsset_Blocking` während des Spielens:**
   - `LoadClassAsset_Blocking` erzwingt `FlushAsyncLoading()` und führt während aktivem Sublevel-Streaming oder `FastTravelManager.IsFastTravelling()` zum Absturz.
   - Fehlende Zauber-Blueprints immer **asynchron** über `Phoenix.WandTool.LoadSpellByName(InActor, Spell, Async = true, HighPriority = true)` anfordern (`calls::preload_spell_async_now`).
3. **Keine linearen `GObjects`-Scans auf der Game-Thread:**
   - `Engine::first_instance` nutzt gecachte Instanzen; `SpellFx` baut beim Welteintritt einen O(1)-Index für VFX und `ASpellTool`-CDOs auf.
4. **Puppet-Animationen, Cast-Übergang & Besen-Erkennung:**
   - `USkeletalMeshComponent.AnimationData` (`+0x6f8`) wird im Shipping-Build von `PlayAnimation` nicht aktualisiert — daher den internen Rust-Animations-Cache nutzen.
   - `bInitializeAnimationWithRefPose` (`+0x6f0`, Bit 0) auf `0` setzen und Clips auf der laufenden `SingleNode`-Instanz über `SetAnimation` + `SetPosition(0.0)` + `Play` wechseln.
   - Zu Fuß meldet die Engine beim Ausweichen/Klettern kurz `EMovementMode = MOVE_Flying (5)`: `state_flags::FLYING` und `Clip::BroomFly` nur bei aktivem `ON_MOUNT && !creature_mount` setzen.
   - Monster-Clips mit geteiltem `Biped_Skeleton` (z. B. Trolle) strikt nach Archetype-Präfix (`Trl_`, `SPD_`, `GOB_`, `DUG_`, `INF_`, `WLF_`) trennen.
5. **UObject-Lebenszyklus & KI-freie Puppets/Reittiere:**
   - Gecachte `UObject*`-Zeiger nach GC/Sublevel-Streaming immer mit `engine.is_live(ptr)` **plus** `FName`-Identität `(comparison_index, number)` und `engine.is_a(...)` validieren und bei `on_fast_travel` leeren.
   - Auf jedem gespawnten `ANPC_Character` (Spieler-Puppets, Kreaturen, 3D-Reittiere) direkt nach dem Spawn und vor `K2_DestroyActor` zwingend `stop_npc_ai_now` + `clear_abl_cached_ptr_now` ausführen (`UNPC_Component`, `BehaviorTreeComponent`, `DisablePerception`, `SetActorTickEnabled(false)`). Niemals `AFlyingBroom::AIMountBroom` auf KI-losen Puppets aufrufen.
6. **`cdo()`-Namen & Spieler-Stimme:**
   - `cdo(engine, "Phoenix.AvaAudioGameplayStatics")` immer **ohne** `"Class "`-Präfix aufrufen.
   - Geschlecht vor `PhoenixOpenLevel("Overland")` über `SetPlayerGenderRig` setzen; Wwise-Stimme über `AvaAudioGameplayStatics.SetPlayerGenderVoice(0 = Male, 1 = Female)` synchronisieren.
7. **Vanilla-Story-Koop (Stufen 1–3, `story_mode = "vanilla_story"`):**
   - `MissionManager::PlayMissionDevOnlyBP` und `MissionBPLibrary::PlayMissionDevOnly` sind im Shipping-Build leere `retq`-Stubs — niemals aufrufen. Missionen werden über Voraussetzungs-`Locks`/`Stats` (`MissionManager::HandleStatChanged`) sowie beim Login über den selektiven SQLite-Story-Merge (`story_merge.rs`) aktiviert.
   - Für `GetMissionLogDataBP` (`FMissionLogData` = `0xa8` Bytes) persistente `CallFrame`s wiederverwenden, damit UE4s `operator=` vorherige Puffer leckfrei freigibt.
   - **Story-Gegner-Kämpfe:** Feindliche `Phoenix.Enemy_Character` auf dem Gruppenleiter (ohne Begleiter `IsCompanion() && !IsDuelOpponent()`) werden als angreifbare Kreaturen mit echten `ObjectStateInfo`-Vitals gespiegelt; Mitspieler-Schaden wird per `ApplyHostNpcDamage` am echten UE4-Gegner angewendet (`AdjustHealth` + `ANPC_Character::Kill` bei `<= 0` HP).
   - **`Hermes`- & `SceneRig`-/Dungeon-Sync:** `hermes.rs` (`WATCH_SLOTS = 24` in `hooks.rs`) und `scenerig.rs` nutzen RAII-Echo-Schutz (`RemoteHermesGuard` / `RemoteSceneRigGuard`), Spam-Filter und Rate-Limits. Während `state_flags::IN_CINEMATIC` aktiv ist, werden Remote-Puppets ausgeblendet und Dungeon-Nachzüge bis zum Ende laufender Zwischensequenzen zurückgestellt.

---

## 3. Server-Persistenz & Mehrsprachen-System

- **MySQL-8-Persistenz:** Speichert Aussehen, Outfit/Transmog, 4×4 Zaubersets, Gruppen-Storystand (`0017_story_koop.sql`) sowie den komprimierten In-Memory-Spielstand (`GameDBSave`/`GameDBLoad`), ohne lokale Einzelspieler-Spielstände zu verändern. In `sqlx`-Queries kein `COALESCE(col, 1)` direkt als `u32` decodieren (`Option<u32>`/`.unwrap_or(...)` nutzen).
- **Mehrsprachen-TOMLs (`DE`, `EN`, `FR`, `ES`, `PT`, `IT` + `locales/`):**
  - Dateien in `server/content/` und `server/mapa/` unterstützen optionale `*_<lang>`-Felder (`name_en`, `name_fr`, …) via `parse_bilingual_toml` sowie das Inline-Format `"Deutsch :: en: English ..."`. Fallback-Kette: `Zielsprache → Englisch → Deutsch`.
  - `source/config/content/` enthält feste Test-Fixtures für Unit-Tests und bleibt unverändert.

---

## 4. Build, Tests & Paket-Verifikation

### A. Tests ausführen
```bash
cd source
cargo test -p arcantia-protocol -p arcantia-mod -p arcantia-server
```

### B. Release-Binaries bauen
Vor einem Versionssprung die Version in `studio-launcher/src-tauri/Cargo.toml` und `studio-launcher/src-tauri/tauri.conf.json` synchron halten:
```bash
# Mod-DLL (Win64) & dedizierter Server (Linux)
cd source
cargo build --release --target x86_64-pc-windows-gnu -p arcantia-mod
cargo build --release -p arcantia-server

# Studio-Launcher (Linux & Win64)
cd ../studio-launcher/src-tauri
cargo build --release
cargo build --release --target x86_64-pc-windows-gnu
```

### C. Verifikation der Windows-Binaries
Windows-Binaries (`arcantia_mod.dll`, `Arcantia-Launcher.exe`) dürfen **keine** dynamischen MinGW-Runtime-DLLs (`libgcc`, `libstdc++`, `libwinpthread`) importieren, damit sie auf jedem Windows-PC ohne Zusatzinstallation starten:
```bash
! (x86_64-w64-mingw32-objdump -p client/arcantia_mod.dll Arcantia-Launcher.exe | grep -iE "libgcc|libstdc|libwinpthread")
```

### D. Release-Assets für den integrierten Auto-Updater
Ein GitHub-Release stellt für den Launcher-Updater folgende 4 Artefakte bereit:
1. `Arcantia-Client-Windows.zip` (`Arcantia-Launcher.exe`, `WebView2Loader.dll`, `arcantia_mod.dll`, `LIESMICH.txt`)
2. `Arcantia-Launcher` (Linux-Binary)
3. `arcantia-server` (Linux-Server-Binary)
4. `arcantia_mod.dll` (Win64-Mod-DLL)
