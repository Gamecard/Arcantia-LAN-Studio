//! Selektiver SQLite-GameDB-Story-Merger für den Vanilla-Story-Koop-Modus (v10).
//!
//! `UPersistentData::GameDBSave` exportiert in Hogwarts Legacy den In-Memory-Spielstand als
//! SQLite-3-Datenbank (direkt oder eingebettet als `RawDatabaseImage` in einem unkomprimierten
//! `GVAS`-Container), den der Client zlib-komprimiert an den Server überträgt.
//!
//! Tritt ein Mitspieler im `VanillaStory`-Modus einer laufenden Gruppe bei, übernimmt dieses
//! Modul **ausschließlich** die Story-Fortschrittstabellen (`MissionDynamic` ohne fremde
//! hausspezifische Missionen sowie freigeschaltete, nicht-persönliche Zeilen aus `LocksDynamic`
//! und `StatsDynamic`) aus dem Spielstand des Gruppenleiters in den Spielstand des Mitspielers.
//! Charakter-Aussehen (`Avatar*`), Name/Haus/Geschlecht (`MiscDataDynamic`), gelernte Zauber
//! (`Spell_*`), Talente (`Talent*`), eigenes Inventar (`Inventory*`), Ausrüstung (`Gear*`) und
//! eigene Zauberslots (`QuickActionDynamic`) des Mitspielers bleiben zu 100 % erhalten.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use flate2::Compression;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use sha2::{Digest, Sha256};
use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection};
use sqlx::{Connection, Row};
use tracing::warn;

use super::StoredGameState;

const SQLITE_MAGIC: &[u8; 16] = b"SQLite format 3\0";
const HOGWARTS_HOUSES: [&str; 4] = ["gryffindor", "slytherin", "ravenclaw", "hufflepuff"];

/// Extrahierte Position eines SQLite-3-Images innerhalb eines rohen `.sav`-Puffers.
#[derive(Debug)]
struct SqliteSlice<'a> {
    /// Bytes vor dem SQLite-Image (leer bei reinem SQLite; GVAS-Header inkl. `u32`-Länge bei GVAS).
    prefix: &'a [u8],
    /// `true`, wenn die letzten 4 Bytes von `prefix` die `u32 LE`-Länge des SQLite-Images tragen.
    prefix_has_u32_len: bool,
    /// Optionaler Byte-Offset innerhalb von `prefix` auf `FPropertyTag::Size` (`ElementCount + 4`).
    tag_size_offset: Option<usize>,
    /// Das eigentliche SQLite-3-Datenbank-Image.
    sqlite: &'a [u8],
    /// Bytes hinter dem SQLite-Image (z. B. GVAS-Footer / `SaveDirectory` / `None`-Terminator).
    suffix: &'a [u8],
}

fn find_gvas_tag_size_offset(raw: &[u8], idx: usize, declared_len: u32) -> Option<usize> {
    const INNER_TYPES: [&[u8]; 3] = [
        b"ByteProperty\0",
        b"Int8Property\0",
        b"UInt8Property\0",
    ];
    let elem_off = idx.checked_sub(4)?;
    let search_start = idx.saturating_sub(64);
    let expected_tag_size = declared_len.saturating_add(4);

    for off in (search_start..elem_off).rev() {
        let Some(header) = raw.get(off..off + 12) else {
            continue;
        };
        let size = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
        let array_idx = i32::from_le_bytes([header[4], header[5], header[6], header[7]]);
        let type_len = i32::from_le_bytes([header[8], header[9], header[10], header[11]]);
        if size != expected_tag_size || array_idx != 0 || type_len <= 0 {
            continue;
        }
        let type_len_usize = type_len as usize;
        let Some(type_bytes) = raw.get(off + 12..off + 12 + type_len_usize) else {
            continue;
        };
        if off + 12 + type_len_usize <= elem_off && INNER_TYPES.contains(&type_bytes) {
            return Some(off);
        }
    }
    None
}

impl<'a> SqliteSlice<'a> {
    fn locate(raw: &'a [u8]) -> Option<Self> {
        let idx = raw
            .windows(SQLITE_MAGIC.len())
            .position(|w| w == SQLITE_MAGIC)?;
        if idx == 0 {
            return Some(Self {
                prefix: &[],
                prefix_has_u32_len: false,
                tag_size_offset: None,
                sqlite: raw,
                suffix: &[],
            });
        }
        if idx < 4 {
            return None;
        }
        let declared_u32 = u32::from_le_bytes(raw[idx - 4..idx].try_into().ok()?);
        let declared_len = declared_u32 as usize;
        let remaining = raw.len() - idx;
        if !(4096..=remaining).contains(&declared_len) {
            return None;
        }
        let tag_size_offset = find_gvas_tag_size_offset(raw, idx, declared_u32);
        if raw.starts_with(b"GVAS") && tag_size_offset.is_none() {
            return None;
        }
        Some(Self {
            prefix: &raw[..idx],
            prefix_has_u32_len: true,
            tag_size_offset,
            sqlite: &raw[idx..idx + declared_len],
            suffix: &raw[idx + declared_len..],
        })
    }

    fn rebuild(&self, new_sqlite: &[u8]) -> Vec<u8> {
        let mut out =
            Vec::with_capacity(self.prefix.len() + new_sqlite.len() + self.suffix.len());
        out.extend_from_slice(self.prefix);
        if self.prefix_has_u32_len && out.len() >= 4 {
            let new_len = u32::try_from(new_sqlite.len()).unwrap_or(u32::MAX);
            let elem_off = out.len() - 4;
            out[elem_off..elem_off + 4].copy_from_slice(&new_len.to_le_bytes());
            if let Some(off) = self.tag_size_offset
                && off + 4 <= elem_off
            {
                let new_tag_size = new_len.saturating_add(4);
                out[off..off + 4].copy_from_slice(&new_tag_size.to_le_bytes());
            }
        }
        out.extend_from_slice(new_sqlite);
        out.extend_from_slice(self.suffix);
        out
    }
}

/// RAII-Wächter, der temporäre SQLite-Dateien (inkl. `-wal` und `-shm`) beim Drop sicher löscht.
struct TempSqliteFile {
    path: PathBuf,
}

impl TempSqliteFile {
    fn create(tag: &str, bytes: &[u8]) -> Result<Self> {
        let mut rand_bytes = [0u8; 16];
        getrandom::fill(&mut rand_bytes)
            .map_err(|e| anyhow::anyhow!("getrandom für Temp-SQLite fehlgeschlagen: {e}"))?;
        let suffix = hex::encode(rand_bytes);
        let pid = std::process::id();
        let file_name = format!("_arcantia_story_{tag}_{pid}_{suffix}.sqlite");
        let path = std::env::temp_dir().join(file_name);

        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts
            .open(&path)
            .with_context(|| format!("Konnte Temp-SQLite {} nicht sicher anlegen", path.display()))?;
        let guard = Self { path };
        file.write_all(bytes)
            .with_context(|| format!("Konnte Temp-SQLite {} nicht schreiben", guard.path.display()))?;
        file.flush()
            .with_context(|| format!("Konnte Temp-SQLite {} nicht flushen", guard.path.display()))?;
        Ok(guard)
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempSqliteFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        let wal = PathBuf::from(format!("{}-wal", self.path.display()));
        let shm = PathBuf::from(format!("{}-shm", self.path.display()));
        let _ = std::fs::remove_file(wal);
        let _ = std::fs::remove_file(shm);
    }
}

fn zlib_decompress(compressed: &[u8], max_bytes: usize) -> Result<Vec<u8>> {
    let mut dec = ZlibDecoder::new(compressed);
    let mut out = Vec::new();
    let mut buf = [0u8; 32 * 1024];
    loop {
        let n = dec.read(&mut buf).context("zlib-Dekompression fehlgeschlagen")?;
        if n == 0 {
            break;
        }
        if out.len().saturating_add(n) > max_bytes {
            anyhow::bail!("dekomprimierter Spielstand überschreitet {max_bytes} Bytes");
        }
        out.extend_from_slice(&buf[..n]);
    }
    Ok(out)
}

fn zlib_compress(raw: &[u8]) -> Result<StoredGameState> {
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
    enc.write_all(raw).context("zlib-Kompression fehlgeschlagen")?;
    let data = enc.finish().context("zlib-Finish fehlgeschlagen")?;
    let sha256: [u8; 32] = Sha256::digest(&data).into();
    Ok(StoredGameState { data, sha256 })
}

fn is_valid_sql_ident(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// Prüft, ob ein Lock-/Stat-Schlüssel charakter-/hausspezifisch oder Teil der persönlichen
/// Zauber-/Talent-/Ausrüstungs-/Inventardaten ist und beim Merge NICHT überschrieben werden darf.
fn is_personal_key_sql(col: &str) -> String {
    format!(
        "LOWER(\"{col}\") NOT LIKE '%avatar%' \
         AND LOWER(\"{col}\") NOT LIKE '%commonroom%' \
         AND LOWER(\"{col}\") NOT LIKE '%house%' \
         AND LOWER(\"{col}\") NOT LIKE '%gender%' \
         AND LOWER(\"{col}\") NOT LIKE 'spell\\_%' ESCAPE '\\' \
         AND LOWER(\"{col}\") NOT LIKE 'talent%' \
         AND LOWER(\"{col}\") NOT LIKE 'gear%' \
         AND LOWER(\"{col}\") NOT LIKE 'inventory%'"
    )
}

/// Baut eine `WHERE`-Bedingung für `MissionDynamic`, die hausspezifische Missionen fremder
/// Häuser (`%Gryffindor%`, `%Slytherin%`, `%Ravenclaw%`, `%Hufflepuff%`) ausklammert.
/// Stimmen Haus des Gruppenleiters und des Mitspielers nachweislich überein (`shared_house`),
/// werden nur die jeweils anderen drei Häuser ausgefiltert; andernfalls alle vier Häuser.
fn non_foreign_house_mission_sql(col: &str, shared_house: Option<&str>) -> String {
    let mut clauses = Vec::with_capacity(HOGWARTS_HOUSES.len());
    for house in HOGWARTS_HOUSES {
        if shared_house == Some(house) {
            continue;
        }
        clauses.push(format!("LOWER(\"{col}\") NOT LIKE '%{house}%'"));
    }
    clauses.join(" AND ")
}

async fn table_exists(conn: &mut SqliteConnection, schema: &str, table: &str) -> Result<bool> {
    let sql = format!(
        "SELECT 1 FROM {schema}.sqlite_master WHERE type = 'table' AND name = ? LIMIT 1"
    );
    let row = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(table)
        .fetch_optional(&mut *conn)
        .await?;
    Ok(row.is_some())
}

async fn find_column_ci(
    conn: &mut SqliteConnection,
    schema: &str,
    table: &str,
    wanted: &str,
) -> Result<Option<String>> {
    let sql = format!("PRAGMA {schema}.table_info(\"{table}\")");
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
        .fetch_all(&mut *conn)
        .await?;
    for r in rows {
        let name: String = r.try_get("name")?;
        if name.eq_ignore_ascii_case(wanted) && is_valid_sql_ident(&name) {
            return Ok(Some(name));
        }
    }
    Ok(None)
}

async fn detect_player_house(
    conn: &mut SqliteConnection,
    schema: &str,
) -> Result<Option<&'static str>> {
    if !table_exists(conn, schema, "MiscDataDynamic").await? {
        return Ok(None);
    }
    let Some(key_col) = find_column_ci(conn, schema, "MiscDataDynamic", "DataKey").await? else {
        return Ok(None);
    };
    let Some(val_col) = find_column_ci(conn, schema, "MiscDataDynamic", "DataValue").await? else {
        return Ok(None);
    };
    let sql = format!(
        "SELECT \"{val_col}\" FROM {schema}.\"MiscDataDynamic\" WHERE LOWER(\"{key_col}\") LIKE '%house%' LIMIT 4"
    );
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
        .fetch_all(&mut *conn)
        .await?;
    for r in rows {
        let val = r
            .try_get::<String, _>(0)
            .unwrap_or_default()
            .to_ascii_lowercase();
        for house in HOGWARTS_HOUSES {
            if val.contains(house) {
                return Ok(Some(house));
            }
        }
    }
    Ok(None)
}

async fn first_text_column(conn: &mut SqliteConnection, table: &str) -> Result<Option<String>> {
    let sql = format!("PRAGMA main.table_info(\"{table}\")");
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
        .fetch_all(&mut *conn)
        .await?;
    for r in &rows {
        let name: String = r.try_get("name")?;
        let col_type: String = r.try_get("type").unwrap_or_default();
        let pk: i32 = r.try_get("pk").unwrap_or(0);
        let upper = col_type.to_ascii_uppercase();
        if pk > 0
            && (col_type.is_empty()
                || upper.contains("TEXT")
                || upper.contains("CHAR")
                || upper.contains("VARCHAR"))
        {
            return Ok(Some(name));
        }
    }
    for r in &rows {
        let name: String = r.try_get("name")?;
        let col_type: String = r.try_get("type").unwrap_or_default();
        let upper = col_type.to_ascii_uppercase();
        let lower_name = name.to_ascii_lowercase();
        if upper.contains("TEXT")
            || upper.contains("CHAR")
            || lower_name.contains("id")
            || lower_name.contains("key")
        {
            return Ok(Some(name));
        }
    }
    Ok(None)
}

async fn merge_attached_tables(conn: &mut SqliteConnection) -> Result<bool> {
    let mut changed_any = false;

    let member_house = detect_player_house(conn, "main").await?;
    let leader_house = detect_player_house(conn, "leader").await?;
    let shared_house = match (member_house, leader_house) {
        (Some(a), Some(b)) if a == b => Some(a),
        _ => None,
    };

    // 1. MissionDynamic: Kampagnen- & Nebenmissionsstand des Gruppenleiters übernehmen,
    //    aber hausspezifische Missionen des Mitspielers schützen und fremde Hausmissionen filtern.
    if table_exists(conn, "main", "MissionDynamic").await?
        && table_exists(conn, "leader", "MissionDynamic").await?
    {
        match first_text_column(conn, "MissionDynamic")
            .await?
            .filter(|c| is_valid_sql_ident(c))
        {
            Some(mission_col) => {
                let house_filter = non_foreign_house_mission_sql(&mission_col, shared_house);
                let del_sql =
                    format!("DELETE FROM main.\"MissionDynamic\" WHERE {house_filter}");
                sqlx::query(sqlx::AssertSqlSafe(del_sql))
                    .execute(&mut *conn)
                    .await?;
                let ins_sql = format!(
                    "INSERT OR REPLACE INTO main.\"MissionDynamic\" \
                     SELECT * FROM leader.\"MissionDynamic\" WHERE {house_filter}"
                );
                sqlx::query(sqlx::AssertSqlSafe(ins_sql))
                    .execute(&mut *conn)
                    .await?;
                changed_any = true;
            }
            None => {
                warn!(
                    table = "MissionDynamic",
                    "Story-Merge überspringt MissionDynamic ohne sichere Text-Schlüsselspalte"
                );
            }
        }
    }

    // 2. LocksDynamic & StatsDynamic: persönliche/Haus-/Zauber-/Talent-/Gear-/Inventar-Keys schützen;
    //    in LocksDynamic nur freigeschaltete Einträge (`LockState = 0`) übernehmen.
    for table in ["LocksDynamic", "StatsDynamic"] {
        if table_exists(conn, "main", table).await? && table_exists(conn, "leader", table).await? {
            let Some(key_col) = first_text_column(conn, table)
                .await?
                .filter(|c| is_valid_sql_ident(c))
            else {
                warn!(
                    table,
                    "Story-Merge überspringt Tabelle ohne sichere Text-Schlüsselspalte"
                );
                continue;
            };
            let mut filter = is_personal_key_sql(&key_col);
            if table == "LocksDynamic"
                && let Some(lock_state_col) =
                    find_column_ci(conn, "leader", "LocksDynamic", "LockState").await?
            {
                filter.push_str(&format!(" AND \"{lock_state_col}\" = 0"));
            }
            let sql = format!(
                "INSERT OR REPLACE INTO main.\"{table}\" \
                 SELECT * FROM leader.\"{table}\" WHERE {filter}"
            );
            sqlx::query(sqlx::AssertSqlSafe(sql))
                .execute(&mut *conn)
                .await?;
            changed_any = true;
        }
    }

    Ok(changed_any)
}

/// Überträgt die Story-Tabellen (`MissionDynamic`, `LocksDynamic`, `StatsDynamic`) aus dem
/// komprimierten Spielstand des Gruppenleiters (`leader`) in den komprimierten Spielstand eines
/// Mitspielers (`member`).
///
/// Gibt `Ok(None)` zurück, falls eines der Blobs kein unkomprimiertes SQLite-3-Image enthält
/// (z. B. synthetische Test-Blobs), sodass bestehende Aufrufer nahtlos auf `member` zurückfallen.
pub async fn merge_compressed_story_tables(
    leader: &StoredGameState,
    member: &StoredGameState,
) -> Result<Option<StoredGameState>> {
    const MAX_RAW_DB_BYTES: usize = 32 * 1024 * 1024;

    if leader.sha256 == member.sha256 {
        return Ok(None);
    }
    let Ok(leader_raw) = zlib_decompress(&leader.data, MAX_RAW_DB_BYTES) else {
        return Ok(None);
    };
    let Ok(member_raw) = zlib_decompress(&member.data, MAX_RAW_DB_BYTES) else {
        return Ok(None);
    };
    let Some(leader_slice) = SqliteSlice::locate(&leader_raw) else {
        return Ok(None);
    };
    let Some(member_slice) = SqliteSlice::locate(&member_raw) else {
        return Ok(None);
    };

    let leader_tmp = TempSqliteFile::create("leader", leader_slice.sqlite)?;
    let member_tmp = TempSqliteFile::create("member", member_slice.sqlite)?;

    let opts = SqliteConnectOptions::new()
        .filename(member_tmp.path())
        .create_if_missing(false);
    let mut conn = SqliteConnection::connect_with(&opts)
        .await
        .context("Konnte Member-SQLite-DB nicht öffnen")?;

    let leader_path_str = leader_tmp
        .path()
        .to_str()
        .context("Ungültiger Temp-Pfad für Leader-SQLite")?
        .replace('\'', "''");
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "ATTACH DATABASE '{leader_path_str}' AS leader"
    )))
    .execute(&mut conn)
    .await
    .context("ATTACH DATABASE leader fehlgeschlagen")?;

    sqlx::query("BEGIN IMMEDIATE")
        .execute(&mut conn)
        .await
        .context("BEGIN IMMEDIATE für Story-Merge fehlgeschlagen")?;

    let changed_any = match merge_attached_tables(&mut conn).await {
        Ok(changed) => {
            if let Err(e) = sqlx::query("COMMIT").execute(&mut conn).await {
                let _ = sqlx::query("ROLLBACK").execute(&mut conn).await;
                let _ = sqlx::query("DETACH DATABASE leader").execute(&mut conn).await;
                let _ = conn.close().await;
                return Err(e).context("COMMIT für Story-Merge fehlgeschlagen");
            }
            changed
        }
        Err(e) => {
            let _ = sqlx::query("ROLLBACK").execute(&mut conn).await;
            let _ = sqlx::query("DETACH DATABASE leader").execute(&mut conn).await;
            let _ = conn.close().await;
            return Err(e);
        }
    };

    let _ = sqlx::query("DETACH DATABASE leader")
        .execute(&mut conn)
        .await;
    let _ = sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
        .execute(&mut conn)
        .await;
    conn.close().await?;

    if !changed_any {
        return Ok(None);
    }

    let merged_sqlite = std::fs::read(member_tmp.path())
        .context("Konnte gemergte Member-SQLite-DB nicht lesen")?;
    let rebuilt = member_slice.rebuild(&merged_sqlite);
    let compressed = zlib_compress(&rebuilt)?;
    if compressed.data.len() > arcantia_protocol::GAME_STATE_MAX_BYTES {
        warn!(
            compressed_bytes = compressed.data.len(),
            limit = arcantia_protocol::GAME_STATE_MAX_BYTES,
            "Gemergter Spielstand überschreitet GAME_STATE_MAX_BYTES — verwerfe Merge"
        );
        return Ok(None);
    }
    Ok(Some(compressed))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    async fn build_sample_sqlite(
        missions: &[(&str, &str, i32)],
        locks: &[(&str, i32)],
        stats: &[(&str, i32)],
        avatar_preset: &str,
        house: &str,
    ) -> Vec<u8> {
        let tmp = TempSqliteFile::create("sample", &[]).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(tmp.path()).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "TempSqliteFile muss 0600-Berechtigungen haben");
        }
        let opts = SqliteConnectOptions::new()
            .filename(tmp.path())
            .create_if_missing(true);
        let mut conn = SqliteConnection::connect_with(&opts).await.unwrap();
        for ddl in [
            "CREATE TABLE MissionDynamic (MissionID TEXT PRIMARY KEY, StepName TEXT NOT NULL, Status INTEGER NOT NULL)",
            "CREATE TABLE LocksDynamic (LockID TEXT PRIMARY KEY, LockState INTEGER NOT NULL)",
            "CREATE TABLE StatsDynamic (StatID TEXT PRIMARY KEY, Value INTEGER NOT NULL)",
            "CREATE TABLE AvatarFullBodyPresetsDynamic (Slot TEXT PRIMARY KEY, Preset TEXT NOT NULL)",
            "CREATE TABLE MiscDataDynamic (DataKey TEXT PRIMARY KEY, DataValue TEXT NOT NULL)",
        ] {
            sqlx::query(ddl).execute(&mut conn).await.unwrap();
        }
        for (id, step, st) in missions {
            sqlx::query("INSERT INTO MissionDynamic VALUES (?, ?, ?)")
                .bind(id)
                .bind(step)
                .bind(st)
                .execute(&mut conn)
                .await
                .unwrap();
        }
        for (id, st) in locks {
            sqlx::query("INSERT INTO LocksDynamic VALUES (?, ?)")
                .bind(id)
                .bind(st)
                .execute(&mut conn)
                .await
                .unwrap();
        }
        for (id, val) in stats {
            sqlx::query("INSERT INTO StatsDynamic VALUES (?, ?)")
                .bind(id)
                .bind(val)
                .execute(&mut conn)
                .await
                .unwrap();
        }
        sqlx::query("INSERT INTO AvatarFullBodyPresetsDynamic VALUES ('Hair', ?)")
            .bind(avatar_preset)
            .execute(&mut conn)
            .await
            .unwrap();
        sqlx::query("INSERT INTO MiscDataDynamic VALUES ('HouseID', ?)")
            .bind(house)
            .execute(&mut conn)
            .await
            .unwrap();
        conn.close().await.unwrap();
        std::fs::read(tmp.path()).unwrap()
    }

    /// Baut ein echtes UE4-GVAS-Binärlayout für `RawDatabaseImage` (`ArrayProperty` -> `ByteProperty`).
    /// Liefert `(raw_gvas_bytes, tag_size_offset, element_count_offset)`.
    fn wrap_real_gvas(sq: &[u8], footer: &[u8]) -> (Vec<u8>, usize, usize) {
        let old_len = sq.len() as u32;
        let mut v = Vec::new();
        v.extend_from_slice(b"GVAS\x02\x00\x00\x00\x0c\x02\x00\x00");
        v.extend_from_slice(&(17i32).to_le_bytes());
        v.extend_from_slice(b"RawDatabaseImage\0");
        v.extend_from_slice(&(14i32).to_le_bytes());
        v.extend_from_slice(b"ArrayProperty\0");
        let tag_size_off = v.len();
        v.extend_from_slice(&(old_len + 4).to_le_bytes());
        v.extend_from_slice(&0i32.to_le_bytes());
        v.extend_from_slice(&13i32.to_le_bytes());
        v.extend_from_slice(b"ByteProperty\0");
        v.push(0u8);
        let elem_count_off = v.len();
        v.extend_from_slice(&old_len.to_le_bytes());
        v.extend_from_slice(sq);
        v.extend_from_slice(footer);
        (v, tag_size_off, elem_count_off)
    }

    #[tokio::test]
    async fn merges_missions_locks_and_stats_while_preserving_member_avatar_and_house() {
        let leader_sqlite = build_sample_sqlite(
            &[
                ("WEK_01", "Complete", 4),
                ("COM_01", "WalkToHogsmeade", 2),
                ("M_Jackdaw_Gryffindor", "MeetNearlyHeadlessNick", 2),
            ],
            &[
                ("M_COM_01_Unlocked", 0),
                ("FT_HW_GryffindorCommonRoom", 0),
                ("Story_Vault_Door", 1),
                ("Spell_Confringo", 0),
                ("Talent_Core_01", 0),
                ("Gear_Robe_Legendary", 0),
                ("Inventory_Slot_Expand_1", 0),
            ],
            &[
                ("M_WEK_01_FieldGuideGiven", 1),
                ("EnemiesDefeated", 12),
                ("Spell_Mastery", 5),
                ("TalentPointsSpent", 9),
                ("GearUpgrades", 3),
                ("InventoryCapacity", 40),
            ],
            "Hair_Leader_Male_01",
            "HOUSE_GRYFFINDOR",
        )
        .await;
        let member_sqlite = build_sample_sqlite(
            &[
                ("WEK_01", "WakeUp", 2),
                ("M_Jackdaw_Slytherin", "TalkToScrope", 2),
            ],
            &[
                ("FT_HW_SlytherinCommonRoom", 0),
                ("Spell_Lumos", 0),
                ("Story_Vault_Door", 0),
            ],
            &[("M_WEK_01_FieldGuideGiven", 0), ("InventoryCapacity", 20)],
            "Hair_Member_Female_07",
            "HOUSE_SLYTHERIN",
        )
        .await;

        // Synthetischer Nicht-GVAS-Test-Header (`tag_size_offset == None` erlaubt).
        let wrap_synth = |sq: &[u8]| {
            let mut v = b"SYNTH_HEADER_PAD_".to_vec();
            v.extend_from_slice(&(sq.len() as u32).to_le_bytes());
            v.extend_from_slice(sq);
            v.extend_from_slice(b"_SYNTH_FOOTER");
            zlib_compress(&v).unwrap()
        };

        let leader_blob = wrap_synth(&leader_sqlite);
        let member_blob = wrap_synth(&member_sqlite);

        let merged = merge_compressed_story_tables(&leader_blob, &member_blob)
            .await
            .unwrap()
            .expect("SQLite-Story-Merge sollte greifen");

        let raw_merged = zlib_decompress(&merged.data, 16 * 1024 * 1024).unwrap();
        assert!(raw_merged.starts_with(b"SYNTH_HEADER_PAD_"));
        assert!(raw_merged.ends_with(b"_SYNTH_FOOTER"));
        let slice = SqliteSlice::locate(&raw_merged).unwrap();
        let verify_tmp = TempSqliteFile::create("verify", slice.sqlite).unwrap();
        let mut conn = SqliteConnection::connect_with(
            &SqliteConnectOptions::new().filename(verify_tmp.path()),
        )
        .await
        .unwrap();

        let missions: Vec<(String, String, i32)> = sqlx::query_as(
            "SELECT MissionID, StepName, Status FROM MissionDynamic ORDER BY MissionID",
        )
        .fetch_all(&mut conn)
        .await
        .unwrap();
        assert_eq!(
            missions,
            vec![
                ("COM_01".into(), "WalkToHogsmeade".into(), 2),
                ("M_Jackdaw_Slytherin".into(), "TalkToScrope".into(), 2),
                ("WEK_01".into(), "Complete".into(), 4),
            ],
            "eigene Hausmission bleibt erhalten, fremde Gryffindor-Mission wird herausgefiltert"
        );

        let hair: (String,) = sqlx::query_as(
            "SELECT Preset FROM AvatarFullBodyPresetsDynamic WHERE Slot = 'Hair'",
        )
        .fetch_one(&mut conn)
        .await
        .unwrap();
        assert_eq!(
            hair.0, "Hair_Member_Female_07",
            "Aussehen des Mitspielers bleibt erhalten"
        );

        let house: (String,) =
            sqlx::query_as("SELECT DataValue FROM MiscDataDynamic WHERE DataKey = 'HouseID'")
                .fetch_one(&mut conn)
                .await
                .unwrap();
        assert_eq!(
            house.0, "HOUSE_SLYTHERIN",
            "Haus des Mitspielers bleibt erhalten"
        );

        let locks: Vec<(String, i32)> =
            sqlx::query_as("SELECT LockID, LockState FROM LocksDynamic ORDER BY LockID")
                .fetch_all(&mut conn)
                .await
                .unwrap();
        assert!(locks.contains(&("M_COM_01_Unlocked".into(), 0)));
        assert!(locks.contains(&("Spell_Lumos".into(), 0)));
        assert!(locks.contains(&("FT_HW_SlytherinCommonRoom".into(), 0)));
        assert!(
            locks.contains(&("Story_Vault_Door".into(), 0)),
            "gesperrte Zeile (LockState = 1) des Leaders darf freigeschalteten Mitspieler-Lock nicht wieder zusperren"
        );
        for forbidden in [
            "FT_HW_GryffindorCommonRoom",
            "Spell_Confringo",
            "Talent_Core_01",
            "Gear_Robe_Legendary",
            "Inventory_Slot_Expand_1",
        ] {
            assert!(
                !locks.iter().any(|(k, _)| k == forbidden),
                "persönlicher/fremder Lock {forbidden} darf nicht übernommen werden"
            );
        }

        let fg: (i32,) = sqlx::query_as(
            "SELECT Value FROM StatsDynamic WHERE StatID = 'M_WEK_01_FieldGuideGiven'",
        )
        .fetch_one(&mut conn)
        .await
        .unwrap();
        assert_eq!(fg.0, 1);

        let inv_cap: (i32,) = sqlx::query_as(
            "SELECT Value FROM StatsDynamic WHERE StatID = 'InventoryCapacity'",
        )
        .fetch_one(&mut conn)
        .await
        .unwrap();
        assert_eq!(
            inv_cap.0, 20,
            "persönlicher Inventory-Stat des Mitspielers darf nicht überschrieben werden"
        );
        conn.close().await.unwrap();
    }

    #[tokio::test]
    async fn updates_both_gvas_length_fields_when_sqlite_grows_and_rejects_broken_gvas() {
        let mut big_missions = Vec::new();
        let mut big_locks = Vec::new();
        let mut big_stats = Vec::new();
        for i in 0..300 {
            big_missions.push((
                format!("M_STORY_{i:04}_LONG_IDENTIFIER_PADDING"),
                format!("Step_Number_{i:04}_With_Extra_Payload_Text"),
                2,
            ));
            big_locks.push((format!("M_LOCK_{i:04}_PROGRESSION_GATE_OPENED"), 0));
            big_stats.push((format!("M_STAT_{i:04}_STORY_COUNTER"), i));
        }
        let m_refs: Vec<(&str, &str, i32)> = big_missions
            .iter()
            .map(|(a, b, c)| (a.as_str(), b.as_str(), *c))
            .collect();
        let l_refs: Vec<(&str, i32)> = big_locks.iter().map(|(a, b)| (a.as_str(), *b)).collect();
        let s_refs: Vec<(&str, i32)> = big_stats.iter().map(|(a, b)| (a.as_str(), *b)).collect();

        let leader_sqlite = build_sample_sqlite(
            &m_refs,
            &l_refs,
            &s_refs,
            "Hair_Leader_01",
            "HOUSE_RAVENCLAW",
        )
        .await;
        let member_sqlite = build_sample_sqlite(
            &[("WEK_01", "Intro", 1)],
            &[("Spell_Lumos", 0)],
            &[],
            "Hair_Member_02",
            "HOUSE_RAVENCLAW",
        )
        .await;
        assert!(
            leader_sqlite.len() > member_sqlite.len(),
            "Leader-SQLite muss größer als Member-SQLite sein"
        );

        let footer = b"\x0e\x00\x00\x00SaveDirectory\0\x05\x00\x00\x00None\0";
        let (leader_gvas, _, _) = wrap_real_gvas(&leader_sqlite, footer);
        let (member_gvas, tag_off, elem_off) = wrap_real_gvas(&member_sqlite, footer);
        let old_len = member_sqlite.len() as u32;

        // 1. GVAS ohne FPropertyTag muss abgelehnt werden (`None`).
        let mut fake_gvas = b"GVAS_MISSING_PROPERTY_TAG_".to_vec();
        fake_gvas.extend_from_slice(&old_len.to_le_bytes());
        fake_gvas.extend_from_slice(&member_sqlite);
        fake_gvas.extend_from_slice(footer);
        assert!(SqliteSlice::locate(&fake_gvas).is_none());

        // 2. Ungültiges declared_len (> remaining) darf niemals den Footer abschneiden (`None`).
        let mut bad_len_gvas = member_gvas.clone();
        let bogus_len = (member_sqlite.len() as u32) + 99_999;
        bad_len_gvas[elem_off..elem_off + 4].copy_from_slice(&bogus_len.to_le_bytes());
        assert!(SqliteSlice::locate(&bad_len_gvas).is_none());

        // 3. Echter GVAS-Merge: SQLite wächst, beide Längenfelder + Footer stimmen exakt!
        let leader_comp = zlib_compress(&leader_gvas).unwrap();
        let member_comp = zlib_compress(&member_gvas).unwrap();
        let merged = merge_compressed_story_tables(&leader_comp, &member_comp)
            .await
            .unwrap()
            .expect("Echter GVAS-Story-Merge muss erfolgreich sein");

        let rebuilt = zlib_decompress(&merged.data, 32 * 1024 * 1024).unwrap();
        let new_elem_len =
            u32::from_le_bytes(rebuilt[elem_off..elem_off + 4].try_into().unwrap());
        let new_tag_size =
            u32::from_le_bytes(rebuilt[tag_off..tag_off + 4].try_into().unwrap());
        assert!(
            new_elem_len > old_len,
            "Gemergte SQLite-DB sollte gewachsen sein ({old_len} -> {new_elem_len})"
        );
        assert_eq!(
            new_tag_size,
            new_elem_len + 4,
            "FPropertyTag::Size muss exakt ElementCount + 4 sein"
        );
        let sqlite_start = elem_off + 4;
        let sqlite_end = sqlite_start + (new_elem_len as usize);
        assert_eq!(&rebuilt[sqlite_start..sqlite_start + 16], SQLITE_MAGIC);
        assert_eq!(
            &rebuilt[sqlite_end..],
            footer,
            "GVAS-Footer muss hinter der gewachsenen SQLite-DB exakt erhalten bleiben"
        );
    }
}
