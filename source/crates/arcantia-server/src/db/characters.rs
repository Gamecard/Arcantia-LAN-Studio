//! Personagem: criação, visual (uma única vez) e carregamento completo.

use super::*;
use crate::world::progression::Progress;

impl Store {
    pub async fn create_character(
        &self,
        account_id: AccountId,
        appearance: &Appearance,
        now: u64,
    ) -> StoreResult<()> {
        match self {
            Self::MySql(pool) => {
                let r = sqlx::query(
                    "INSERT INTO characters (account_id, house, gender, created_at, updated_at) \
                     VALUES (?, ?, ?, ?, ?)",
                )
                .bind(account_id)
                .bind(house_code(appearance.house))
                .bind(gender_code(appearance.gender))
                .bind(ts(now))
                .bind(ts(now))
                .execute(pool)
                .await;
                match r {
                    Ok(_) => Ok(()),
                    Err(sqlx::Error::Database(e)) if e.is_unique_violation() => {
                        Err(StoreError::CharacterExists)
                    }
                    Err(e) => Err(e.into()),
                }
            }
            Self::Memory(db) => {
                let mut db = lock(db);
                if db.characters.contains_key(&account_id) {
                    return Err(StoreError::CharacterExists);
                }
                db.characters.insert(
                    account_id,
                    StoredCharacter {
                        appearance: appearance.clone(),
                        look: None,
                    },
                );
                Ok(())
            }
        }
    }

    pub async fn character(&self, account_id: AccountId) -> StoreResult<Option<StoredCharacter>> {
        match self {
            Self::MySql(pool) => {
                let Some(row) = sqlx::query(
                    "SELECT house, gender, look_completed_at FROM characters WHERE account_id = ?",
                )
                .bind(account_id)
                .fetch_optional(pool)
                .await?
                else {
                    return Ok(None);
                };
                let appearance = Appearance {
                    house: house_from(row.try_get("house")?),
                    gender: gender_from(row.try_get("gender")?),
                };
                let completed: Option<i64> = row.try_get("look_completed_at")?;
                let look = if completed.is_some() {
                    let rows = sqlx::query(
                        "SELECT slot, preset_name FROM character_presets \
                         WHERE account_id = ? ORDER BY slot",
                    )
                    .bind(account_id)
                    .fetch_all(pool)
                    .await?;
                    let mut presets = Vec::with_capacity(rows.len());
                    for r in rows {
                        let slot: u8 = r.try_get("slot")?;
                        if let Some(slot) = AvatarSlot::from_game_index(slot) {
                            presets.push(AvatarPreset {
                                slot,
                                name: r.try_get("preset_name")?,
                            });
                        }
                    }
                    Some(CharacterLook { presets })
                } else {
                    None
                };
                Ok(Some(StoredCharacter { appearance, look }))
            }
            Self::Memory(db) => Ok(lock(db).characters.get(&account_id).cloned()),
        }
    }

    /// Grava o visual criado no jogo. Só funciona uma vez: retorna `false` se o personagem
    /// já tinha visual (o cliente não pode trocar o visual depois de criado).
    pub async fn save_look(
        &self,
        account_id: AccountId,
        gender: Gender,
        look: &CharacterLook,
        now: u64,
    ) -> StoreResult<bool> {
        match self {
            Self::MySql(pool) => {
                let mut tx = pool.begin().await?;
                let row = sqlx::query(
                    "SELECT look_completed_at FROM characters WHERE account_id = ? FOR UPDATE",
                )
                .bind(account_id)
                .fetch_optional(&mut *tx)
                .await?;
                let Some(row) = row else {
                    return Err(StoreError::NoCharacter);
                };
                let completed: Option<i64> = row.try_get("look_completed_at")?;
                if completed.is_some() {
                    return Ok(false);
                }
                for p in &look.presets {
                    sqlx::query(
                        "INSERT INTO character_presets (account_id, slot, preset_name) VALUES (?, ?, ?)",
                    )
                    .bind(account_id)
                    .bind(p.slot.game_index())
                    .bind(&p.name)
                    .execute(&mut *tx)
                    .await?;
                }
                sqlx::query(
                    "UPDATE characters SET gender = ?, look_completed_at = ?, updated_at = ? \
                     WHERE account_id = ?",
                )
                .bind(gender_code(gender))
                .bind(ts(now))
                .bind(ts(now))
                .bind(account_id)
                .execute(&mut *tx)
                .await?;
                tx.commit().await?;
                Ok(true)
            }
            Self::Memory(db) => {
                let mut db = lock(db);
                let c = db
                    .characters
                    .get_mut(&account_id)
                    .ok_or(StoreError::NoCharacter)?;
                if c.look.is_some() {
                    return Ok(false);
                }
                c.appearance.gender = gender;
                c.look = Some(look.clone());
                Ok(true)
            }
        }
    }

    /// Personagem completo (com posição) para o `Welcome`/login.
    pub async fn load_full_character(&self, account: &Account) -> StoreResult<Option<Character>> {
        let Some(stored) = self.character(account.id).await? else {
            return Ok(None);
        };
        Ok(Some(Character {
            name: account.username.clone(),
            appearance: stored.appearance,
            look: stored.look,
            spawn: self.load_transform(account.id).await?,
        }))
    }

    /// Listet alle Accounts inkl. Charakter, Stufe, XP & Gold für die lokale LAN-Admin-Verwaltung.
    pub async fn list_admin_players(
        &self,
        starting_gold: u64,
    ) -> StoreResult<Vec<AdminPlayerRow>> {
        match self {
            Self::MySql(pool) => {
                let rows = sqlx::query(
                    "SELECT a.id AS account_id, a.username AS username, \
                            c.house AS house, \
                            p.level AS level, \
                            p.experience AS experience, \
                            w.gold AS gold \
                     FROM accounts a \
                     LEFT JOIN characters c ON c.account_id = a.id \
                     LEFT JOIN character_progress p ON p.account_id = a.id \
                     LEFT JOIN character_wallet w ON w.account_id = a.id \
                     ORDER BY a.id ASC",
                )
                .fetch_all(pool)
                .await?;
                let mut out = Vec::with_capacity(rows.len());
                for r in rows {
                    let house_code_opt: Option<u8> = r.try_get("house")?;
                    let house = match house_code_opt.map(house_from) {
                        Some(House::Gryffindor) => "Gryffindor",
                        Some(House::Slytherin) => "Slytherin",
                        Some(House::Ravenclaw) => "Ravenclaw",
                        Some(House::Hufflepuff) => "Hufflepuff",
                        _ => "—",
                    };
                    let level: Option<u32> = r.try_get("level")?;
                    let experience: Option<u64> = r.try_get("experience")?;
                    let gold: Option<u64> = r.try_get("gold")?;
                    out.push(AdminPlayerRow {
                        account_id: r.try_get("account_id")?,
                        username: r.try_get("username")?,
                        house: house.to_owned(),
                        level: level.unwrap_or(1),
                        experience: experience.unwrap_or(0),
                        gold: gold.unwrap_or(starting_gold),
                        online: false,
                    });
                }
                Ok(out)
            }
            Self::Memory(db) => {
                let db = lock(db);
                let mut out: Vec<AdminPlayerRow> = db
                    .accounts
                    .values()
                    .map(|a| {
                        let id = a.account.id;
                        let house = match db.characters.get(&id).map(|c| c.appearance.house) {
                            Some(House::Gryffindor) => "Gryffindor",
                            Some(House::Slytherin) => "Slytherin",
                            Some(House::Ravenclaw) => "Ravenclaw",
                            Some(House::Hufflepuff) => "Hufflepuff",
                            _ => "—",
                        };
                        let prog = db.progress.get(&id).copied().unwrap_or(Progress {
                            experience: 0,
                            level: 1,
                            pvp_kills: 0,
                            pvp_deaths: 0,
                        });
                        let gold = db
                            .inventories
                            .get(&id)
                            .map_or(starting_gold, |inv| inv.gold);
                        AdminPlayerRow {
                            account_id: id,
                            username: a.account.username.clone(),
                            house: house.to_owned(),
                            level: prog.level,
                            experience: prog.experience,
                            gold,
                            online: false,
                        }
                    })
                    .collect();
                out.sort_by_key(|r| r.account_id);
                Ok(out)
            }
        }
    }

    /// Aktualisiert Stufe, XP & Gold eines Spielers direkt in der Datenbank (LAN-Admin).
    pub async fn admin_update_stats(
        &self,
        account_id: AccountId,
        level: u32,
        experience: u64,
        gold: u64,
        now: u64,
    ) -> StoreResult<()> {
        let lvl = level.max(1);
        match self {
            Self::MySql(pool) => {
                sqlx::query(
                    "INSERT INTO character_progress \
                     (account_id, experience, level, pvp_kills, pvp_deaths, updated_at) \
                     VALUES (?, ?, ?, 0, 0, ?) AS new \
                     ON DUPLICATE KEY UPDATE experience = new.experience, level = new.level, \
                     updated_at = new.updated_at",
                )
                .bind(account_id)
                .bind(experience)
                .bind(lvl)
                .bind(ts(now))
                .execute(pool)
                .await?;
                sqlx::query(
                    "INSERT INTO character_wallet (account_id, gold, updated_at) \
                     VALUES (?, ?, ?) AS new \
                     ON DUPLICATE KEY UPDATE gold = new.gold, updated_at = new.updated_at",
                )
                .bind(account_id)
                .bind(gold)
                .bind(ts(now))
                .execute(pool)
                .await?;
                Ok(())
            }
            Self::Memory(db) => {
                let mut db = lock(db);
                let p = db.progress.entry(account_id).or_insert(Progress {
                    experience: 0,
                    level: 1,
                    pvp_kills: 0,
                    pvp_deaths: 0,
                });
                p.level = lvl;
                p.experience = experience;
                let inv = db.inventories.entry(account_id).or_default();
                inv.gold = gold;
                Ok(())
            }
        }
    }

    /// Löscht nur den Charakter eines Accounts (Aussehen, Fortschritt, Inventar, Saves per CASCADE).
    /// Der Account (Benutzername & Passwort) bleibt bestehen, sodass ein neuer Charakter erstellt werden kann.
    pub async fn admin_delete_character(&self, account_id: AccountId) -> StoreResult<()> {
        match self {
            Self::MySql(pool) => {
                sqlx::query("DELETE FROM characters WHERE account_id = ?")
                    .bind(account_id)
                    .execute(pool)
                    .await?;
                Ok(())
            }
            Self::Memory(db) => {
                let mut db = lock(db);
                db.characters.remove(&account_id);
                db.progress.remove(&account_id);
                db.inventories.remove(&account_id);
                db.waypoints.remove(&account_id);
                Ok(())
            }
        }
    }

    /// Löscht den kompletten Account samt Charakter, Sessions und Fortschritt (ON DELETE CASCADE).
    pub async fn admin_delete_account(&self, account_id: AccountId) -> StoreResult<()> {
        match self {
            Self::MySql(pool) => {
                sqlx::query("DELETE FROM accounts WHERE id = ?")
                    .bind(account_id)
                    .execute(pool)
                    .await?;
                Ok(())
            }
            Self::Memory(db) => {
                let mut db = lock(db);
                db.accounts.remove(&account_id);
                db.characters.remove(&account_id);
                db.progress.remove(&account_id);
                db.inventories.remove(&account_id);
                db.waypoints.remove(&account_id);
                Ok(())
            }
        }
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct AdminPlayerRow {
    pub account_id: AccountId,
    pub username: String,
    pub house: String,
    pub level: u32,
    pub experience: u64,
    pub gold: u64,
    pub online: bool,
}
