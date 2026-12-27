use arcantia_net::NetError;
use arcantia_protocol::accounts::AccountError;
use arcantia_protocol::handoff::ModStage;

pub fn is_en(lang: &str) -> bool {
    // Alle nicht-deutschen Sprachen (en, fr, es, pt, it, ...) nutzen im Backend Englisch statt Deutsch als Basis.
    !arcantia_protocol::normalize_lang(lang).eq_ignore_ascii_case("de")
}

pub fn tr<'a>(lang: &str, de: &'a str, en: &'a str) -> &'a str {
    if is_en(lang) { en } else { de }
}

pub fn format_net_error(err: &NetError, lang: &str) -> String {
    let en = is_en(lang);
    match err {
        NetError::Timeout => {
            if en {
                "Connection timed out — the server is not responding (check port 7777 TCP/UDP).".into()
            } else {
                "Zeitüberschreitung — der Server antwortet nicht (Port 7777 TCP/UDP prüfen).".into()
            }
        }
        NetError::FingerprintMismatch(_) => {
            if en {
                "Server certificate changed. Click 'Trust new certificate' above.".into()
            } else {
                "Das Server-Zertifikat hat sich geändert. Bitte oben auf „Neuem Zertifikat vertrauen“ klicken.".into()
            }
        }
        NetError::Address(raw) => format_address_error(raw, en),
        NetError::Io(io_err) => {
            use std::io::ErrorKind;
            match io_err.kind() {
                ErrorKind::ConnectionRefused => refused_hint(en),
                ErrorKind::TimedOut => {
                    if en {
                        "Connection timed out.".into()
                    } else {
                        "Zeitüberschreitung bei der Verbindung.".into()
                    }
                }
                ErrorKind::HostUnreachable | ErrorKind::NetworkUnreachable => {
                    if en {
                        "Host or network unreachable — check IP address and LAN connection.".into()
                    } else {
                        "Server oder Netzwerk nicht erreichbar — bitte IP-Adresse und LAN prüfen.".into()
                    }
                }
                _ => {
                    if en {
                        format!("Network error: {io_err}")
                    } else {
                        format!("Netzwerkfehler: {io_err}")
                    }
                }
            }
        }
        NetError::Certificate(msg) => {
            if msg.contains("não apresentou certificado") {
                if en {
                    "Server did not present a TLS certificate.".into()
                } else {
                    "Der Server hat kein TLS-Zertifikat vorgelegt.".into()
                }
            } else if en {
                format!("TLS certificate error: {msg}")
            } else {
                format!("TLS-Zertifikatsfehler: {msg}")
            }
        }
        NetError::Tls(e) => {
            if en {
                format!("TLS handshake failed: {e}")
            } else {
                format!("TLS-Verschlüsselung fehlgeschlagen: {e}")
            }
        }
        NetError::StreamClosed => {
            if en {
                "Connection closed unexpectedly by the server.".into()
            } else {
                "Verbindung wurde vom Server unerwartet beendet.".into()
            }
        }
        NetError::Rejected(reason) => {
            if en {
                format!("Server rejected the connection: {reason:?}")
            } else {
                format!("Der Server hat die Verbindung abgelehnt: {reason:?}")
            }
        }
        NetError::Codec(_) => {
            if en {
                "Protocol mismatch — launcher and server versions do not match.".into()
            } else {
                "Protokoll-Fehler — Launcher und Server nutzen unterschiedliche Versionen.".into()
            }
        }
        NetError::Connect(e) => {
            if en {
                format!("Could not connect to server: {e}")
            } else {
                format!("Verbindung zum Server fehlgeschlagen: {e}")
            }
        }
        NetError::Connection(e) => {
            if en {
                format!("Connection lost: {e}")
            } else {
                format!("Verbindung verloren: {e}")
            }
        }
        NetError::Write(e) => {
            if en {
                format!("Network send error: {e}")
            } else {
                format!("Sendefehler: {e}")
            }
        }
        NetError::Read(e) => {
            if en {
                format!("Network receive error: {e}")
            } else {
                format!("Empfangsfehler: {e}")
            }
        }
        NetError::Datagram(e) => {
            if en {
                format!("Failed to send packet: {e}")
            } else {
                format!("Paket konnte nicht gesendet werden: {e}")
            }
        }
        NetError::UnexpectedMessage(m) => {
            if en {
                format!("Unexpected server response: {m}")
            } else {
                format!("Unerwartete Antwort vom Server: {m}")
            }
        }
    }
}

fn refused_hint(en: bool) -> String {
    if en {
        "Server unreachable (connection refused). Please start the LAN server first and verify port 7777.".into()
    } else {
        "Server nicht erreichbar (Verbindung abgelehnt). Bitte zuerst den LAN-Server starten und prüfen, ob Port 7777 offen ist.".into()
    }
}

fn format_address_error(raw: &str, en: bool) -> String {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("connection refused")
        || lower.contains("verbindungsaufbau abgelehnt")
        || lower.contains("os error 111")
        || lower.contains("os error 10061")
    {
        return refused_hint(en);
    }
    if lower.contains("não é um portal de contas") {
        return if en {
            "The server at this address is not an Arcantia server.".into()
        } else {
            "Unter dieser Adresse läuft kein Arcantia-Server.".into()
        };
    }
    if lower.contains("timed out") || lower.contains("zeitüberschreitung") || lower.contains("os error 110") || lower.contains("os error 10060") {
        return if en {
            "Connection timed out — check IP address and firewall (port 7777 TCP/UDP).".into()
        } else {
            "Zeitüberschreitung — bitte IP-Adresse und Firewall (Port 7777 TCP/UDP) prüfen.".into()
        };
    }
    if lower.contains("host") && (lower.contains("unreachable") || lower.contains("nicht erreichbar")) {
        return if en {
            "Host unreachable — check that both PCs are in the same LAN.".into()
        } else {
            "Zielrechner nicht erreichbar — prüfe, ob beide PCs im selben LAN sind.".into()
        };
    }
    // Portugiesische Präfixe aus arcantia-net bereinigen
    let cleaned = raw
        .replace("portal de contas ", "")
        .replace("endereço inválido ou não resolvido: ", "")
        .replace("porta inválida", if en { "invalid port" } else { "ungültiger Port" })
        .replace("endereço vazio", if en { "empty address" } else { "leere Adresse" });
    if en {
        format!("Invalid or unreachable server address ({cleaned}).")
    } else {
        format!("Ungültige oder nicht erreichbare Server-Adresse ({cleaned}).")
    }
}

pub fn format_account_error(err: &AccountError, lang: &str) -> String {
    let en = is_en(lang);
    match err {
        AccountError::VersionMismatch { server, client } => {
            if en {
                format!("Incompatible version (server v{server}, launcher v{client}) — please update Arcantia.")
            } else {
                format!("Inkompatible Version (Server v{server}, Launcher v{client}) — bitte Arcantia aktualisieren.")
            }
        }
        AccountError::InvalidUsername(why) => {
            let reason = translate_validation_reason(why, en);
            if en {
                format!("Invalid username: {reason}")
            } else {
                format!("Ungültiger Benutzername: {reason}")
            }
        }
        AccountError::InvalidPassword(why) => {
            let reason = translate_validation_reason(why, en);
            if en {
                format!("Invalid password: {reason}")
            } else {
                format!("Ungültiges Passwort: {reason}")
            }
        }
        AccountError::UsernameTaken => {
            if en {
                "This username is already taken.".into()
            } else {
                "Dieser Benutzername ist bereits vergeben.".into()
            }
        }
        AccountError::InvalidCredentials => {
            if en {
                "Incorrect username or password.".into()
            } else {
                "Benutzername oder Passwort falsch.".into()
            }
        }
        AccountError::RegistrationClosed => {
            if en {
                "Registration is closed on this server.".into()
            } else {
                "Auf diesem Server sind keine neuen Registrierungen möglich.".into()
            }
        }
        AccountError::InvalidInviteCode => {
            if en {
                "Invalid invite code.".into()
            } else {
                "Ungültiger Einladungscode.".into()
            }
        }
        AccountError::TooManyAttempts { retry_after_secs } => {
            if en {
                format!("Too many attempts. Please wait {retry_after_secs}s and try again.")
            } else {
                format!("Zu viele Versuche. Bitte {retry_after_secs} s warten und erneut versuchen.")
            }
        }
        AccountError::Banned => {
            if en {
                "This account is banned on this server.".into()
            } else {
                "Dieser Account ist auf diesem Server gesperrt.".into()
            }
        }
        AccountError::Unavailable => {
            if en {
                "Server is currently unavailable. Please try again in a moment.".into()
            } else {
                "Server momentan nicht verfügbar. Bitte kurz warten und erneut versuchen.".into()
            }
        }
        AccountError::InvalidSession => {
            if en {
                "Session expired. Please sign in again.".into()
            } else {
                "Sitzung abgelaufen. Bitte erneut anmelden.".into()
            }
        }
        AccountError::CharacterExists => {
            if en {
                "This account already has a character.".into()
            } else {
                "Dieser Account besitzt bereits einen Charakter.".into()
            }
        }
        AccountError::InvalidCharacter(why) => {
            let reason = translate_validation_reason(why, en);
            if en {
                format!("Invalid character: {reason}")
            } else {
                format!("Ungültiger Charakter: {reason}")
            }
        }
        AccountError::AccountLocked { retry_after_secs } => {
            let mins = retry_after_secs.div_ceil(60);
            if en {
                format!("Account temporarily locked due to failed attempts. Please wait {mins} min.")
            } else {
                format!("Account nach zu vielen Fehlversuchen vorübergehend gesperrt. Bitte {mins} Min. warten.")
            }
        }
    }
}

fn translate_validation_reason(why: &str, en: bool) -> String {
    if why.contains("não pode começar nem terminar com espaço") {
        return if en {
            "cannot start or end with a space".into()
        } else {
            "darf nicht mit einem Leerzeichen beginnen oder enden".into()
        };
    }
    if why.contains("deve ter entre ") {
        let nums = why
            .trim_start_matches("deve ter entre ")
            .replace(" e ", if en { " and " } else { " und " })
            .replace(" caracteres", if en { " characters" } else { " Zeichen" });
        return if en {
            format!("must be between {nums}")
        } else {
            format!("muss zwischen {nums} lang sein")
        };
    }
    if why.contains("deve ter pelo menos ") {
        let rest = why
            .trim_start_matches("deve ter pelo menos ")
            .replace(" caracteres", if en { " characters" } else { " Zeichen" });
        return if en {
            format!("must be at least {rest}")
        } else {
            format!("muss mindestens {rest} lang sein")
        };
    }
    if why.contains("deve ter no máximo ") {
        let rest = why
            .trim_start_matches("deve ter no máximo ")
            .replace(" caracteres", if en { " characters" } else { " Zeichen" });
        return if en {
            format!("must be at most {rest}")
        } else {
            format!("darf höchstens {rest} lang sein")
        };
    }
    if let Some(rest) = why.strip_prefix("caractere não permitido: ") {
        return if en {
            format!("character not allowed: {rest}")
        } else {
            format!("Zeichen nicht erlaubt: {rest}")
        };
    }
    if why.contains("nome não permitido") {
        return if en {
            "name not allowed".into()
        } else {
            "Name nicht erlaubt".into()
        };
    }
    if why.contains("escolha uma casa") {
        return if en {
            "please choose a house".into()
        } else {
            "bitte wähle ein Haus".into()
        };
    }
    if why.contains("escolha o tipo de corpo") || why.contains("tipo de corpo não informado") {
        return if en {
            "please choose Wizard or Witch".into()
        } else {
            "bitte wähle Zauberer oder Hexe".into()
        };
    }
    why.to_owned()
}

pub fn translate_mod_message(stage: ModStage, raw: &str, lang: &str) -> String {
    let en = is_en(lang);
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    match stage {
        ModStage::Loaded => {
            if en { "Mod loaded in Hogwarts Legacy".into() } else { "Mod in Hogwarts Legacy geladen".into() }
        }
        ModStage::WaitingEngine => {
            if en { "Waiting for game engine…".into() } else { "Warte auf Spiel-Engine…".into() }
        }
        ModStage::Connecting => {
            if en { "Connecting to LAN server…".into() } else { "Verbinde mit LAN-Server…".into() }
        }
        ModStage::Connected => {
            if en { "Connected to server".into() } else { "Mit Server verbunden".into() }
        }
        ModStage::EnteringWorld => {
            if en { "Loading Hogwarts world…".into() } else { "Lade Hogwarts-Welt…".into() }
        }
        ModStage::CreatingCharacter => {
            if trimmed.contains("Salvando") {
                if en { "Saving character…".into() } else { "Speichere Charakter…".into() }
            } else if en {
                "Character creator active in-game".into()
            } else {
                "Charakter-Editor im Spiel aktiv".into()
            }
        }
        ModStage::Running => {
            if en { "Online on server".into() } else { "Aktiv auf dem Server".into() }
        }
        ModStage::Finished => {
            if en { "Session ended".into() } else { "Sitzung beendet".into() }
        }
        ModStage::Error => {
            if let Some(rest) = trimmed.strip_prefix("Desconectado: ") {
                if en {
                    format!("Disconnected: {rest}")
                } else {
                    format!("Verbindung getrennt: {rest}")
                }
            } else {
                trimmed
                    .replace("falha ao conectar", if en { "connection failed" } else { "Verbindung fehlgeschlagen" })
                    .replace("conexão perdida", if en { "connection lost" } else { "Verbindung verloren" })
                    .replace("tempo esgotado", if en { "timed out" } else { "Zeitüberschreitung" })
            }
        }
    }
}

/// Übersetzt eine Ausgabezeile von `arcantia-server` in Deutsch oder Englisch.
/// Gibt `None` zurück, um doppelten/irrelevanten Internet-UPnP-Spam im LAN-Modus auszublenden.
pub fn translate_server_log_line(raw: &str, lang: &str) -> Option<String> {
    let en = is_en(lang);
    let trimmed = raw.trim();

    // Eigene interne Marker-Zeilen (bereits von unserem Launcher erzeugt)
    if let Some(rest) = raw.strip_prefix("__LAUNCHER_START__") {
        let _ = rest;
        return Some(
            if en {
                "=== Starting Arcantia LAN Server (Port 7777 TCP & UDP) ==="
            } else {
                "=== Starte Arcantia LAN-Server (Port 7777 TCP & UDP) ==="
            }
            .into(),
        );
    }
    if raw == "__LAUNCHER_STOP__" {
        return Some(
            if en {
                ">>> Stopping server cleanly (saving players & shutting down MySQL)..."
            } else {
                ">>> Server wird sauber beendet (speichert Spieler & stoppt MySQL)..."
            }
            .into(),
        );
    }
    if let Some(st) = raw.strip_prefix("__LAUNCHER_EXIT__") {
        return Some(if en {
            format!("--- Server stopped ({st}) ---")
        } else {
            format!("--- Server beendet ({st}) ---")
        });
    }

    // Überflüssige öffentliche Router-/Port-Forwarding-Tipps im LAN-Modus ausblenden
    if trimmed.contains("A abertura automática está desligada")
        || trimmed.contains("Abra a página do roteador:")
        || trimmed.contains("O mais fácil é ligar o UPnP")
        || trimmed.contains("Ou crie um redirecionamento (port forwarding")
        || trimmed.contains("Já redirecionou? Há roteadores")
        || trimmed.contains("Sem mexer no roteador: use com seus amigos")
    {
        return None;
    }

    // WARN-Zeile zu fehlendem öffentlichen IP-Test -> eine klare LAN-Info
    if trimmed.contains("rede: Não foi possível descobrir o IP público") {
        let addr = trimmed
            .split("endereco=")
            .nth(1)
            .unwrap_or("192.168.1.100:7777")
            .trim();
        return Some(if en {
            format!("[LAN] Private LAN mode active — reachable on your local network at {addr}")
        } else {
            format!("[LAN] Privater LAN-Modus aktiv — im Heimnetz erreichbar unter {addr}")
        });
    }

    // Strukturierte tracing-Log-Zeilen (beginnen mit Zeitstempel 20..-..-..T..:..:..)
    if trimmed.len() > 26 && trimmed.as_bytes().get(4) == Some(&b'-') && trimmed.as_bytes().get(10) == Some(&b'T') {
        let time = &trimmed[11..19];
        if trimmed.contains("arcantia_server: iniciando") {
            return Some(if en {
                format!("[{time}] Starting Arcantia server (server.toml)...")
            } else {
                format!("[{time}] Starte Arcantia-Server (server.toml)...")
            });
        }
        if trimmed.contains("conteúdo carregado") {
            let stats = trimmed
                .split("conteúdo carregado")
                .nth(1)
                .unwrap_or("")
                .replace("criaturas=", if en { "creatures=" } else { "Kreaturen=" })
                .replace("npcs=", "NPCs=")
                .replace("spawns=", "Spawns=")
                .replace("itens=", if en { "items=" } else { "Items=" })
                .replace("feiticos=", if en { "spells=" } else { "Zauber=" })
                .replace("arquivos=", if en { "files=" } else { "Dateien=" });
            return Some(if en {
                format!("[{time}] Content loaded:{stats}")
            } else {
                format!("[{time}] Inhalte geladen:{stats}")
            });
        }
        if trimmed.contains("mapa do servidor carregado") {
            let stats = trimmed
                .split("mapa do servidor carregado")
                .nth(1)
                .unwrap_or("")
                .replace("arquivos=", if en { "files=" } else { "Dateien=" })
                .replace("objetos=", if en { "objects=" } else { "Objekte=" })
                .replace("teleportes=", if en { "teleports=" } else { "Teleporter=" })
                .replace("viagem=", if en { "waypoints=" } else { "Reisepunkte=" })
                .replace("zonas=", if en { "zones=" } else { "Zonen=" })
                .replace("spawns=", "Spawns=")
                .replace("regras_nativas=", if en { "native_rules=" } else { "Regeln=" });
            return Some(if en {
                format!("[{time}] Server map loaded:{stats}")
            } else {
                format!("[{time}] Server-Karte geladen:{stats}")
            });
        }
        if trimmed.contains("certificado TLS pronto") {
            return Some(if en {
                format!("[{time}] TLS 1.3 certificate ready (ECDSA P-256)")
            } else {
                format!("[{time}] TLS-1.3-Zertifikat bereit (ECDSA P-256)")
            });
        }
        if trimmed.contains("MySQL gerenciado pronto") {
            return Some(if en {
                format!("[{time}] Managed MySQL ready (127.0.0.1:3307)")
            } else {
                format!("[{time}] Portables MySQL bereit (nur lokal 127.0.0.1:3307)")
            });
        }
        if trimmed.contains("banco de dados pronto") {
            return Some(if en {
                format!("[{time}] Database ready (migrations applied)")
            } else {
                format!("[{time}] Datenbank bereit (Migrationen angewendet)")
            });
        }
        if trimmed.contains("criaturas e NPCs do conteúdo no mundo") {
            let rest = trimmed
                .split("no mundo")
                .nth(1)
                .unwrap_or("")
                .replace("entidades=", if en { "entities=" } else { "Entitäten=" })
                .replace("ia=", if en { "ai=" } else { "KI=" });
            return Some(if en {
                format!("[{time}] Creatures & NPCs spawned in world:{rest}")
            } else {
                format!("[{time}] Kreaturen & NPCs in der Welt platziert:{rest}")
            });
        }
        if trimmed.contains("mapa do servidor publicado") {
            return Some(if en {
                format!("[{time}] Server world map published and active")
            } else {
                format!("[{time}] Server-Weltkarte veröffentlicht und aktiv")
            });
        }
        if trimmed.contains("lokale Admin-API bereit") {
            return Some(if en {
                format!("[{time}] Local Admin API ready (127.0.0.1:7779 only)")
            } else {
                format!("[{time}] Lokale Admin-API bereit (nur 127.0.0.1:7779)")
            });
        }
        if trimmed.contains("jogador entrou") {
            let rest = trimmed.split("arcantia_server").nth(1).unwrap_or(trimmed);
            let nick = extract_field(rest, "nickname=").unwrap_or("?");
            return Some(if en {
                format!("[{time}] Player joined: {nick}")
            } else {
                format!("[{time}] Spieler beigetreten: {nick}")
            });
        }
        if trimmed.contains("jogador saiu") {
            let rest = trimmed.split("arcantia_server").nth(1).unwrap_or(trimmed);
            let nick = extract_field(rest, "nickname=").unwrap_or("?");
            return Some(if en {
                format!("[{time}] Player left: {nick}")
            } else {
                format!("[{time}] Spieler getrennt: {nick}")
            });
        }
        if trimmed.contains("visual do personagem gravado") {
            return Some(if en {
                format!("[{time}] Character appearance saved")
            } else {
                format!("[{time}] Charakter-Aussehen gespeichert")
            });
        }
        if trimmed.contains("clima mudou") {
            let w = extract_field(trimmed, "clima=").unwrap_or("");
            let w_tr = translate_weather(w, en);
            return Some(if en {
                format!("[{time}] Weather changed: {w_tr}")
            } else {
                format!("[{time}] Wetter geändert: {w_tr}")
            });
        }
        if trimmed.contains("subiu de nível") {
            return Some(if en {
                format!("[{time}] Player leveled up")
            } else {
                format!("[{time}] Spieler ist eine Stufe aufgestiegen")
            });
        }
        if trimmed.contains("baú saqueado") {
            return Some(if en {
                format!("[{time}] Chest looted")
            } else {
                format!("[{time}] Truhe geplündert")
            });
        }
        if trimmed.contains("ponto de viagem descoberto") {
            return Some(if en {
                format!("[{time}] Fast-travel point discovered")
            } else {
                format!("[{time}] Schnellreisepunkt entdeckt")
            });
        }
        if trimmed.contains("jogador derrotado") {
            return Some(if en {
                format!("[{time}] Player defeated")
            } else {
                format!("[{time}] Spieler besiegt")
            });
        }
        if trimmed.contains("jogador reapareceu") {
            return Some(if en {
                format!("[{time}] Player respawned")
            } else {
                format!("[{time}] Spieler wiedererschienen")
            });
        }
        if trimmed.contains("encerrando...") {
            return Some(if en {
                format!("[{time}] Shutting down server...")
            } else {
                format!("[{time}] Server wird heruntergefahren...")
            });
        }
        if trimmed.contains("MySQL encerrado") {
            return Some(if en {
                format!("[{time}] MySQL shut down cleanly")
            } else {
                format!("[{time}] MySQL sauber beendet")
            });
        }
        if trimmed.contains("servidor encerrado") {
            return Some(if en {
                format!("[{time}] Server shut down cleanly")
            } else {
                format!("[{time}] Server sauber beendet")
            });
        }
        if trimmed.contains("primeira execução: criando o banco de dados MySQL") {
            return Some(if en {
                format!("[{time}] First run: initializing MySQL database...")
            } else {
                format!("[{time}] Erststart: Initialisiere MySQL-Datenbank...")
            });
        }
        if trimmed.contains("banco de dados criado") {
            return Some(if en {
                format!("[{time}] Database created")
            } else {
                format!("[{time}] Datenbank erstellt")
            });
        }
    }

    // Banner-Zeilen des Servers übersetzen
    let mut s = raw.to_owned();
    if s.contains("✦") && s.contains("até ") && s.contains(" bruxos") {
        s = s
            .replace("até ", if en { "up to " } else { "bis zu " })
            .replace(" bruxos", if en { " wizards" } else { " Zauberer" });
        return Some(s);
    }
    if trimmed.starts_with("Portas") {
        s = s
            .replace("Portas      :", if en { "Ports       :" } else { "Ports       :" })
            .replace("(jogo, QUIC) e TCP", if en { "(game, QUIC) & TCP" } else { "(Spiel, QUIC) & TCP" })
            .replace("(contas, TLS 1.3); chaves pós-quânticas", if en { "(accounts, TLS 1.3); post-quantum keys" } else { "(Accounts, TLS 1.3); Post-Quanten-Schlüssel" });
        return Some(s);
    }
    if trimmed.starts_with("Divulgue") {
        s = s
            .replace("Divulgue    :", if en { "LAN Address :" } else { "LAN-Adresse :" })
            .replace("(só para quem está na mesma rede que você)", if en { "(local network only)" } else { "(nur für Spieler im selben Heimnetz)" });
        return Some(s);
    }
    if trimmed.starts_with("Rede") {
        return Some(if en {
            "  Network     : Private LAN mode (UPnP & public IP discovery disabled)".into()
        } else {
            "  Netzwerk    : Privater LAN-Modus (UPnP & öffentliche IP deaktiviert)".into()
        });
    }
    if trimmed.starts_with("Combate") {
        s = s
            .replace("Combate     :", if en { "Combat      :" } else { "Kampfmodus  :" })
            .replace("Sem PvP — Jogadores não podem atacar uns aos outros.", if en { "No PvP — Players cannot attack each other." } else { "Kein PvP — Spieler können sich nicht gegenseitig angreifen." })
            .replace("PvP aberto", if en { "Open PvP" } else { "Offenes PvP" });
        return Some(s);
    }
    if trimmed.starts_with("Rates") {
        s = s
            .replace("Saque ", if en { "Loot " } else { "Beute " })
            .replace("nível máximo ", if en { "max level " } else { "Maximalstufe " })
            .replace("(nível 1 = 0 a 100 XP)", if en { "(level 1 = 0 to 100 XP)" } else { "(Stufe 1 = 0 bis 100 XP)" });
        return Some(s);
    }
    if trimmed.starts_with("Chat") {
        s = s
            .replace("mensagens ao entrar", if en { "messages on join" } else { "Nachrichten beim Beitritt" })
            .replace("até ", if en { "up to " } else { "bis zu " })
            .replace(" a cada ", if en { " every " } else { " alle " })
            .replace(" por jogador", if en { " per player" } else { " pro Spieler" })
            .replace("guardado para sempre", if en { "saved permanently" } else { "dauerhaft gespeichert" });
        return Some(s);
    }
    if trimmed.starts_with("Mundo") {
        s = s
            .replace("Mundo       :", if en { "World       :" } else { "Welt        :" })
            .replace("visão de ", if en { "view distance " } else { "Sichtweite " })
            .replace("até ", if en { "up to " } else { "bis zu " })
            .replace(" jogadores e ", if en { " players and " } else { " Spieler und " })
            .replace(" criaturas/NPCs visíveis por pessoa", if en { " creatures/NPCs visible per player" } else { " Kreaturen/NPCs pro Spieler sichtbar" });
        return Some(s);
    }
    if trimmed.starts_with("Vida") {
        s = s
            .replace("Vida        :", if en { "Health      :" } else { "Leben       :" })
            .replace("/nível", if en { "/level" } else { "/Stufe" })
            .replace("regenera ", if en { "regens " } else { "regeneriert " })
            .replace(" fora de combate", if en { " out of combat" } else { " außerhalb des Kampfes" })
            .replace("reaparece em ", if en { "respawns in " } else { "Respawn nach " })
            .replace(" onde caiu", if en { " where defeated" } else { " am Ort" })
            .replace("proteção ", if en { "spawn protection " } else { "Schutz " });
        return Some(s);
    }
    if trimmed.starts_with("Relógio") {
        s = s
            .replace("Relógio     :", if en { "World Clock :" } else { "Spielzeit   :" })
            .replace("dia de ", if en { "day length " } else { "Tag dauert " })
            .replace(", começa às ", if en { ", starts at " } else { ", startet um " })
            .replace("clima ", if en { "weather " } else { "Wetter " })
            .replace("Céu limpo", if en { "Clear sky" } else { "Klarer Himmel" })
            .replace("Nublado", if en { "Cloudy" } else { "Bewölkt" })
            .replace("Chuva", if en { "Rain" } else { "Regen" })
            .replace("Tempestade", if en { "Storm" } else { "Sturm" })
            .replace("Neve", if en { "Snow" } else { "Schnee" })
            .replace("Neblina", if en { "Fog" } else { "Nebel" })
            .replace("(sorteio a cada ", if en { "(changes every " } else { "(Wechsel alle " });
        return Some(s);
    }
    if trimmed.starts_with("Saves") {
        s = s
            .replace("Saves       :", if en { "Auto-Save   :" } else { "Speichern   :" })
            .replace("login sim", if en { "on login" } else { "bei Login" })
            .replace("logout sim", if en { "on logout" } else { "bei Logout" })
            .replace("a cada ", if en { "every " } else { "alle " })
            .replace("histórico ", if en { "history " } else { "Verlauf " })
            .replace(" dias", if en { " days" } else { " Tage" });
        return Some(s);
    }
    if trimmed.starts_with("Conteúdo") {
        s = s
            .replace("Conteúdo    :", if en { "Content     :" } else { "Inhalte     :" })
            .replace(" criaturas", if en { " creatures" } else { " Kreaturen" })
            .replace(" no mundo", if en { " in world" } else { " in der Welt" })
            .replace(" itens", if en { " items" } else { " Items" })
            .replace(" feitiços", if en { " spells" } else { " Zauber" });
        return Some(s);
    }
    if trimmed.starts_with("Mods") {
        s = s.replace("nenhum", if en { "none" } else { "keine" });
        return Some(s);
    }
    if trimmed.starts_with("Ouro inicial") {
        s = s.replace("Ouro inicial:", if en { "Start Gold  :" } else { "Startgold   :" });
        return Some(s);
    }
    if trimmed.contains("o launcher grava no primeiro acesso") {
        return Some(if en {
            "                (saved automatically on first connect; share with your players)".into()
        } else {
            "                (wird beim ersten Verbinden automatisch gespeichert)".into()
        });
    }
    if trimmed.starts_with("Ctrl+C para encerrar") {
        return Some(if en {
            "  Ready! Use 'Stop Server' above to shut down cleanly (saves all players & MySQL).".into()
        } else {
            "  Bereit! Oben über „Server beenden“ sauber stoppen (speichert alle Spieler & MySQL).".into()
        });
    }

    // Generischer Fallback für unbekannte Zeilen: häufige portugiesische Fehlerwörter abfangen
    let fallback = s
        .replace("ERRO:", if en { "ERROR:" } else { "FEHLER:" })
        .replace("servidor", if en { "server" } else { "Server" })
        .replace("banco de dados", if en { "database" } else { "Datenbank" });
    Some(fallback)
}

fn extract_field<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let rest = line.split(key).nth(1)?;
    if let Some(quoted) = rest.strip_prefix('"') {
        quoted.split('"').next()
    } else {
        rest.split_whitespace().next()
    }
}

fn translate_weather(w: &str, en: bool) -> String {
    match w.trim_matches('"') {
        "Céu limpo" => if en { "Clear sky" } else { "Klarer Himmel" }.into(),
        "Nublado" => if en { "Cloudy" } else { "Bewölkt" }.into(),
        "Chuva" => if en { "Rain" } else { "Regen" }.into(),
        "Tempestade" => if en { "Storm" } else { "Sturm" }.into(),
        "Neve" => if en { "Snow" } else { "Schnee" }.into(),
        "Neblina" => if en { "Fog" } else { "Nebel" }.into(),
        other => other.to_owned(),
    }
}
