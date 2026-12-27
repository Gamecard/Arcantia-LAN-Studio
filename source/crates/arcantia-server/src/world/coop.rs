//! Koop-Interaktionen auf dem Server:
//! - Gold- & Item-Übergabe zwischen Spielern (`/geben` / `/give`)
//! - Freundschaftliche 1v1-Zauberduelle (`/duell` / `/duel`) trotz `NoPvp` (ohne echten Tod)

use std::collections::{BTreeMap, HashMap};

use arcantia_protocol::PlayerId;

use crate::content::ItemDef;

/// Gültigkeitsdauer einer Duell-Herausforderung in Sekunden.
pub const DUEL_INVITE_SECS: f64 = 30.0;
/// Maximale Start-Entfernung zwischen zwei Duellanten (60 m in cm).
pub const DUEL_START_MAX_DIST_CM: f32 = 6_000.0;
/// Entfernung, ab der ein laufendes Duell automatisch abgebrochen wird (140 m in cm).
pub const DUEL_ABORT_DIST_CM: f32 = 14_000.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GiveCommand {
    Help,
    Gold {
        target: String,
        amount: u64,
    },
    Item {
        target: String,
        item: String,
        quantity: u32,
    },
    Invalid(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DuelCommand {
    Help,
    Challenge(Option<String>),
    Accept,
    Decline,
    Forfeit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolveErr {
    NotFound,
    Ambiguous(Vec<String>),
}

/// Parst `/geben ...` oder `/give ...`. Gibt `None` zurück, wenn es kein Übergabe-Befehl ist.
pub fn parse_give_command(text: &str) -> Option<GiveCommand> {
    let trimmed = text.trim();
    let mut parts = trimmed.split_whitespace();
    let cmd = parts.next()?;
    if !cmd.eq_ignore_ascii_case("/geben") && !cmd.eq_ignore_ascii_case("/give") {
        return None;
    }
    let args: Vec<&str> = parts.collect();
    if args.is_empty()
        || (args.len() == 1
            && (args[0].eq_ignore_ascii_case("hilfe")
                || args[0].eq_ignore_ascii_case("help")
                || args[0] == "?"))
    {
        return Some(GiveCommand::Help);
    }
    if args.len() < 2 {
        return Some(GiveCommand::Invalid(
            "Verwendung: /geben <Spieler> <Menge> gold  oder  /geben <Spieler> <Item> [Menge]"
                .to_owned(),
        ));
    }
    let target = args[0].to_owned();

    // Variante A: /geben <Spieler> 250g  (oder 250G)
    if args.len() == 2
        && let Some(num) = args[1]
            .strip_suffix('g')
            .or_else(|| args[1].strip_suffix('G'))
        && !num.is_empty()
        && num.chars().all(|c| c.is_ascii_digit())
    {
        return match num.parse::<u64>() {
            Ok(amount) if amount > 0 => Some(GiveCommand::Gold { target, amount }),
            _ => Some(GiveCommand::Invalid(
                "Die Goldmenge muss größer als 0 sein.".to_owned(),
            )),
        };
    }

    // Variante B: /geben <Spieler> gold <Menge>
    if args.len() == 3 && is_gold_word(args[1]) {
        return match args[2].parse::<u64>() {
            Ok(amount) if amount > 0 => Some(GiveCommand::Gold { target, amount }),
            _ => Some(GiveCommand::Invalid(
                "Ungültige Goldmenge. Beispiel: /geben Anna 200 gold".to_owned(),
            )),
        };
    }

    // Variante C: /geben <Spieler> <Menge> gold
    if args.len() == 3 && is_gold_word(args[2]) {
        return match args[1].parse::<u64>() {
            Ok(amount) if amount > 0 => Some(GiveCommand::Gold { target, amount }),
            _ => Some(GiveCommand::Invalid(
                "Ungültige Goldmenge. Beispiel: /geben Anna 200 gold".to_owned(),
            )),
        };
    }

    // Variante D: /geben <Spieler> <Item...> [Menge]
    let (item_tokens, quantity) = if args.len() >= 3
        && args
            .last()
            .is_some_and(|last| last.chars().all(|c| c.is_ascii_digit()))
    {
        let qty = match args.last().unwrap().parse::<u32>() {
            Ok(q) if q > 0 => q,
            _ => {
                return Some(GiveCommand::Invalid(
                    "Die Item-Menge muss größer als 0 sein.".to_owned(),
                ));
            }
        };
        (&args[1..args.len() - 1], qty)
    } else {
        (&args[1..], 1u32)
    };
    let item = item_tokens.join(" ");
    if item.is_empty() {
        return Some(GiveCommand::Invalid(
            "Bitte gib ein Item oder Gold an. Beispiel: /geben Anna pocao_wiggenweld 2".to_owned(),
        ));
    }
    Some(GiveCommand::Item {
        target,
        item,
        quantity,
    })
}

fn is_gold_word(word: &str) -> bool {
    word.eq_ignore_ascii_case("gold")
        || word.eq_ignore_ascii_case("g")
        || word.eq_ignore_ascii_case("galleonen")
        || word.eq_ignore_ascii_case("ouro")
}

/// Parst `/duell ...` oder `/duel ...`. Gibt `None` zurück, wenn es kein Duell-Befehl ist.
pub fn parse_duel_command(text: &str) -> Option<DuelCommand> {
    let trimmed = text.trim();
    let mut parts = trimmed.split_whitespace();
    let cmd = parts.next()?;
    if !cmd.eq_ignore_ascii_case("/duell") && !cmd.eq_ignore_ascii_case("/duel") {
        return None;
    }
    let Some(arg) = parts.next() else {
        return Some(DuelCommand::Challenge(None));
    };
    let lower = arg.to_ascii_lowercase();
    match lower.as_str() {
        "annehmen" | "ja" | "accept" | "ok" => Some(DuelCommand::Accept),
        "ablehnen" | "nein" | "decline" | "no" => Some(DuelCommand::Decline),
        "aufgeben" | "stop" | "stopp" | "ende" | "cancel" | "forfeit" => Some(DuelCommand::Forfeit),
        "hilfe" | "help" | "?" => Some(DuelCommand::Help),
        _ => Some(DuelCommand::Challenge(Some(arg.to_owned()))),
    }
}

/// Löst einen Spielernamen (exakt oder eindeutiger Präfix, case-insensitiv) auf.
pub fn resolve_player_name<'a>(
    query: &str,
    candidates: impl Iterator<Item = (PlayerId, &'a str)>,
) -> Result<PlayerId, ResolveErr> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return Err(ResolveErr::NotFound);
    }
    let list: Vec<(PlayerId, &str)> = candidates.collect();
    if let Some((id, _)) = list.iter().find(|(_, n)| n.to_ascii_lowercase() == q) {
        return Ok(*id);
    }
    let matches: Vec<(PlayerId, &str)> = list
        .into_iter()
        .filter(|(_, n)| n.to_ascii_lowercase().starts_with(&q))
        .collect();
    match matches.len() {
        0 => Err(ResolveErr::NotFound),
        1 => Ok(matches[0].0),
        _ => Err(ResolveErr::Ambiguous(
            matches.into_iter().map(|(_, n)| n.to_owned()).collect(),
        )),
    }
}

/// Löst eine Item-ID oder einen Item-Namen (exakt oder eindeutiger Teilstring) auf.
pub fn resolve_item<'a>(
    query: &str,
    items: &'a BTreeMap<String, ItemDef>,
) -> Result<&'a ItemDef, ResolveErr> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return Err(ResolveErr::NotFound);
    }
    if let Some(def) = items.values().find(|d| d.id.to_ascii_lowercase() == q) {
        return Ok(def);
    }
    if let Some(def) = items.values().find(|d| d.name.to_ascii_lowercase() == q) {
        return Ok(def);
    }
    let matches: Vec<&ItemDef> = items
        .values()
        .filter(|d| {
            d.id.to_ascii_lowercase().contains(&q) || d.name.to_ascii_lowercase().contains(&q)
        })
        .collect();
    match matches.len() {
        0 => Err(ResolveErr::NotFound),
        1 => Ok(matches[0]),
        _ => Err(ResolveErr::Ambiguous(
            matches.into_iter().map(|d| d.name.clone()).collect(),
        )),
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct DuelInvite {
    challenger: PlayerId,
    expires_at: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DuelErr {
    SelfTarget,
    ChallengerBusy,
    TargetBusy,
    NoPendingInvite,
}

/// Verwaltet offene Duell-Einladungen und laufende 1v1-Zauberduelle.
#[derive(Debug, Default)]
pub struct Duels {
    /// Ziel-Spieler -> ausstehende Einladung.
    invites: HashMap<PlayerId, DuelInvite>,
    /// Aktive Duelle symmetrisch gespeichert (`a -> b` und `b -> a`).
    active: HashMap<PlayerId, PlayerId>,
}

impl Duels {
    pub fn are_dueling(&self, a: PlayerId, b: PlayerId) -> bool {
        self.active.get(&a) == Some(&b)
    }

    pub fn opponent(&self, player: PlayerId) -> Option<PlayerId> {
        self.active.get(&player).copied()
    }

    /// Alle aktiven Duell-Paare einmalig (`a < b`).
    pub fn active_pairs(&self) -> Vec<(PlayerId, PlayerId)> {
        self.active
            .iter()
            .filter_map(|(&a, &b)| (a < b).then_some((a, b)))
            .collect()
    }

    pub fn invite(
        &mut self,
        challenger: PlayerId,
        target: PlayerId,
        now: f64,
    ) -> Result<(), DuelErr> {
        if challenger == target {
            return Err(DuelErr::SelfTarget);
        }
        if self.active.contains_key(&challenger) {
            return Err(DuelErr::ChallengerBusy);
        }
        if self.active.contains_key(&target) {
            return Err(DuelErr::TargetBusy);
        }
        // Frühere eigene Einladungen an andere Spieler ersetzen.
        self.invites.retain(|_, inv| inv.challenger != challenger);
        self.invites.insert(
            target,
            DuelInvite {
                challenger,
                expires_at: now + DUEL_INVITE_SECS,
            },
        );
        Ok(())
    }

    pub fn accept(&mut self, target: PlayerId, now: f64) -> Result<PlayerId, DuelErr> {
        let Some(inv) = self.invites.get(&target).copied() else {
            return Err(DuelErr::NoPendingInvite);
        };
        if now > inv.expires_at {
            self.invites.remove(&target);
            return Err(DuelErr::NoPendingInvite);
        }
        if self.active.contains_key(&inv.challenger) {
            self.invites.remove(&target);
            return Err(DuelErr::ChallengerBusy);
        }
        if self.active.contains_key(&target) {
            self.invites.remove(&target);
            return Err(DuelErr::TargetBusy);
        }
        self.invites.remove(&target);
        // Auch eventuelle Gegen-Einladung entfernen.
        self.invites.remove(&inv.challenger);
        self.active.insert(inv.challenger, target);
        self.active.insert(target, inv.challenger);
        Ok(inv.challenger)
    }

    pub fn decline(&mut self, target: PlayerId) -> Option<PlayerId> {
        self.invites.remove(&target).map(|inv| inv.challenger)
    }

    pub fn end_for(&mut self, player: PlayerId) -> Option<PlayerId> {
        let opp = self.active.remove(&player)?;
        self.active.remove(&opp);
        Some(opp)
    }

    /// Entfernt einen getrennten Spieler aus allen laufenden Duellen und Einladungen.
    /// Gibt `(aktiver_gegner, abgebrochene_einladungen_anderer_spieler)` zurück.
    pub fn remove_player(&mut self, player: PlayerId) -> (Option<PlayerId>, Vec<PlayerId>) {
        let opp = self.end_for(player);
        let mut notify = Vec::new();
        if let Some(inv) = self.invites.remove(&player) {
            notify.push(inv.challenger);
        }
        self.invites.retain(|&target, inv| {
            if inv.challenger == player {
                notify.push(target);
                false
            } else {
                true
            }
        });
        (opp, notify)
    }

    /// Räumt abgelaufene Einladungen auf und gibt `(challenger, target)` zurück.
    pub fn expire_invites(&mut self, now: f64) -> Vec<(PlayerId, PlayerId)> {
        let mut expired = Vec::new();
        self.invites.retain(|&target, inv| {
            if now >= inv.expires_at {
                expired.push((inv.challenger, target));
                false
            } else {
                true
            }
        });
        expired
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_give_gold_and_item_variants() {
        assert_eq!(parse_give_command("/geben"), Some(GiveCommand::Help));
        assert_eq!(
            parse_give_command("/geben Luna 250 gold"),
            Some(GiveCommand::Gold {
                target: "Luna".into(),
                amount: 250
            })
        );
        assert_eq!(
            parse_give_command("/geben Luna 250g"),
            Some(GiveCommand::Gold {
                target: "Luna".into(),
                amount: 250
            })
        );
        assert_eq!(
            parse_give_command("/give Luna gold 50"),
            Some(GiveCommand::Gold {
                target: "Luna".into(),
                amount: 50
            })
        );
        assert_eq!(
            parse_give_command("/geben Luna pocao_wiggenweld 3"),
            Some(GiveCommand::Item {
                target: "Luna".into(),
                item: "pocao_wiggenweld".into(),
                quantity: 3
            })
        );
        assert_eq!(
            parse_give_command("/geben Luna Mega-Power-Trank"),
            Some(GiveCommand::Item {
                target: "Luna".into(),
                item: "Mega-Power-Trank".into(),
                quantity: 1
            })
        );
        assert_eq!(parse_give_command("hallo welt"), None);
    }

    #[test]
    fn parses_duel_commands() {
        assert_eq!(parse_duel_command("/duell"), Some(DuelCommand::Challenge(None)));
        assert_eq!(
            parse_duel_command("/duell Luna"),
            Some(DuelCommand::Challenge(Some("Luna".into())))
        );
        assert_eq!(parse_duel_command("/duell ja"), Some(DuelCommand::Accept));
        assert_eq!(parse_duel_command("/duell annehmen"), Some(DuelCommand::Accept));
        assert_eq!(parse_duel_command("/duell nein"), Some(DuelCommand::Decline));
        assert_eq!(parse_duel_command("/duell aufgeben"), Some(DuelCommand::Forfeit));
        assert_eq!(parse_duel_command("/quest"), None);
    }

    #[test]
    fn duel_lifecycle_and_expiry() {
        let mut d = Duels::default();
        assert_eq!(d.invite(1, 1, 0.0), Err(DuelErr::SelfTarget));
        assert_eq!(d.invite(1, 2, 10.0), Ok(()));
        assert!(!d.are_dueling(1, 2));
        assert_eq!(d.accept(2, 15.0), Ok(1));
        assert!(d.are_dueling(1, 2));
        assert!(d.are_dueling(2, 1));
        assert_eq!(d.invite(1, 3, 20.0), Err(DuelErr::ChallengerBusy));
        assert_eq!(d.end_for(2), Some(1));
        assert!(!d.are_dueling(1, 2));

        assert_eq!(d.invite(1, 2, 50.0), Ok(()));
        assert_eq!(d.expire_invites(80.5), vec![(1, 2)]);
        assert_eq!(d.accept(2, 81.0), Err(DuelErr::NoPendingInvite));
    }
}
