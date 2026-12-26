# Arcantia LAN Studio – Einrichtung im lokalen Netzwerk (Linux & Windows)

Kurzanleitung für das gemeinsame Spielen von *Hogwarts Legacy* im lokalen Netzwerk (LAN) mit **Arcantia LAN Studio**.

---

## 1. Voraussetzungen

- Installiertes Originalspiel **Hogwarts Legacy** (Steam / Epic, Build `1.0.2206568`).
- Alle Mitspieler befinden sich im selben lokalen Netzwerk (oder VPN/VLAN); der Host gibt Port **`7777/tcp`** und **`7777/udp`** im lokalen Netz frei.

---

## 2. Einrichtung auf Linux (Steam / Proton — Host oder Client)

Damit Steam und die Arcantia-Mod im selben Proton-Container starten:

1. Öffne **Steam** → Rechtsklick auf **Hogwarts Legacy** → **Eigenschaften…** → **Allgemein** → **Startoptionen**.
2. Trage den Pfad zu `steam-wrapper.sh` aus deinem Arcantia-Ordner ein:
   ```text
   /pfad/zu/Arcantia/steam-wrapper.sh %command%
   ```
3. Schließe das Fenster.

> **Hinweis:** Normales Singleplayer-Spielen direkt über Steam funktioniert weiterhin unverändert. `arcantia-inject.exe` lädt `arcantia_mod.dll` nur dann, wenn das Spiel zuvor über den **Arcantia Launcher** mit einem aktiven Sitzungs-Ticket (`session.json`) gestartet wurde.

### LAN-Server & Spiel auf Linux starten
1. Starte **`Arcantia-Launcher`** (aus dem neuesten Release oder lokal gebaut unter `bin/Arcantia-Launcher`).
2. *(Nur auf dem Host-PC)*: Öffne links **LAN-Server** → klicke auf **Server starten** (alternativ per Terminal über `./start-server.sh`). Der Launcher zeigt die erkannte **LAN-Adresse** (z. B. `192.168.x.x:7777`) und den **TLS-Fingerprint** direkt zum Kopieren an.
3. Wähle den Server aus, registriere beim ersten Start einen lokalen Account, erstelle deinen Charakter (Haus & Zauberer/Hexe) und klicke auf **SPIELEN**.

---

## 3. Einrichtung auf Windows (Client-PC)

1. Lade **`Arcantia-Client-Windows.zip`** aus den GitHub-Releases herunter.
2. Entpacke **alle 4 enthaltenen Dateien gemeinsam** in einen beliebigen Ordner (z. B. `C:\Arcantia`):
   - `Arcantia-Launcher.exe`
   - `WebView2Loader.dll`
   - `arcantia_mod.dll`
   - `LIESMICH.txt`
3. Starte **`Arcantia-Launcher.exe`** per Doppelklick.
4. Trage unter **Server** die LAN-Adresse des Hosts ein (`<LAN-IP-des-Hosts>:7777`), bestätige beim ersten Verbinden den angezeigten TLS-Fingerprint, erstelle deinen Account + Charakter und klicke auf **SPIELEN**.

---

## 4. Nützliche Chat-Befehle im Spiel

Drücke im Spiel **`Enter`**, um den Chat zu öffnen (beim Tippen von `/` erscheint automatisch eine Vorschlagsliste mit **`Tab`**-Autovervollständigung):

- `/story` — Zeigt den aktiven Story-Koop-Status, den Gruppenleiter und die aktuelle Haupt-/Nebenmission
- `/story an` / `/story aus` — Schaltet live zwischen gemeinsamer **Vanilla-Hauptstory** und **Freiem Koop-Modus** um
- `/story leader <Spieler>` — Übergibt die Story-Gruppenleitung an einen Mitspieler
- `/story sync` — Synchronisiert den Missionsstand sofort neu
- `/story sammeln` — Holt die Gruppe im Story-Modus zum Gruppenleiter (z. B. vor/in Dungeons)
- `/zusammen` — Teleportiert direkt zum Koop-Partner
- `/geben <Spieler> <Menge> gold` (bzw. `<Item>`) — Übergibt Gold oder Gegenstände
- `/duell <Spieler>` — Startet ein freundschaftliches 1v1-Zauberduell

---

## 5. Wichtige Hinweise & Wartung

- **Server-Backup:** Der Ordner `server/data/` wird beim ersten Serverstart automatisch angelegt und enthält die lokale Datenbank, `keys/master.key` sowie das selbstsignierte TLS-Zertifikat — bei Server-Updates nicht löschen.
- **Updates:** Sowohl der Windows- als auch der Linux-Launcher prüfen auf Wunsch direkt über GitHub Releases auf neue Versionen und aktualisieren Launcher, Mod-DLL und Server automatisch.
- **Client-Logs:**
  - Windows: `%LOCALAPPDATA%\arcantia\data\logs\mod.log`
  - Linux (Proton): `~/.local/share/Steam/steamapps/compatdata/990080/pfx/drive_c/users/steamuser/AppData/Local/arcantia/data/logs/mod.log`
