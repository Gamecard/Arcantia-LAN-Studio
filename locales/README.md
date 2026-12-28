# Arcantia Custom Locales (`locales/`)

Arcantia enthält ab Werk vollständige Übersetzungen für **Deutsch (`de`)**, **Englisch (`en`)**, **Französisch (`fr`)**, **Spanisch (`es`)**, **Portugiesisch (`pt`)** und **Italienisch (`it`)**.

Über diesen Ordner (oder den Benutzer-Konfigurationsordner `~/.config/arcantia/locales/` unter Linux bzw. `%APPDATA%\arcantia\config\locales\` unter Windows) können ohne Neukompilierung eigene Sprachen ergänzt oder bestehende Texte angepasst werden:

## 1. Studio-Launcher (`<lang>.json`)

Lege eine Datei wie `nl.json` (2–5 Kleinbuchstaben ISO-Sprachcode) ab, um eine Sprache im Dropdown des Launchers hinzuzufügen oder bestehende Schlüssel zu überschreiben:

```json
{
  "label": "NL · Nederlands",
  "strings": {
    "navPlay": "Spelen",
    "navServers": "Servers",
    "playBtn": "SPELEN",
    "steps": ["Starten", "Mod geladen", "Verbonden", "Wereld laadt", "In het spel"]
  }
}
```

Nicht angegebene Schlüssel fallen automatisch auf Englisch (`en`) zurück.

## 2. In-Game-HUD & Mod-Meldungen (`<lang>.toml`)

Lege eine flache Schlüssel-Wert-Datei wie `nl.toml` ab, um Texte des In-Game-HUDs und der Popups von `arcantia_mod.dll` zu übersetzen:

```toml
"Verbunden" = "Verbonden"
"Spieler online" = "Spelers online"
```

Beim Klick auf **SPIELEN** synchronisiert der Launcher vorhandene `<lang>.toml`-Dateien automatisch in den Laufzeit-Datenordner (inkl. Proton-Prefix unter Linux), sodass `arcantia_mod.dll` sie direkt beim Spielstart lädt.
