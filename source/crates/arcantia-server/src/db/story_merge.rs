//! Selektiver SQLite-GameDB-Story-Merger für den Vanilla-Story-Koop-Modus (v10).
//!
//! `UPersistentData::GameDBSave` exportiert in Hogwarts Legacy den In-Memory-Spielstand als
//! SQLite-3-Datenbank (direkt oder eingebettet als `RawDatabaseImage` in einem unkomprimierten
//! `GVAS`-Container), den der Client zlib-komprimiert an den Server überträgt.
//!
//! Tritt ein Mitspieler im `VanillaStory`-Modus einer laufenden Gruppe bei, übernimmt dieses
//! Modul **ausschließlich** die Story-Fortschrittstabellen (`MissionDynamic` sowie nicht-avatarbezogene
//! Zeilen aus `LocksDynamic` und `StatsDynamic`) aus dem Spielstand des Gruppenleiters in den
//! Spielstand des Mitspielers. Charakter-Aussehen (`Avatar*`), Name/Haus/Geschlecht (`MiscDataDynamic`),
//! eigenes Inventar (`InventoryDynamic`), Ausrüstung (`Gear*`) und eigene Zauberslots
//! (`QuickActionDynamic`) des Mitspielers bleiben zu 100 % erhalten.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context, Result};
use flate2::Compression;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use sha2::{Digest, Sha256};
use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection};
use sqlx::{Connection, Row};

use super::StoredGameState;

const SQLITE_MAGIC: &[u8; 16] = b"SQLite format 3\0";

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// Extrahierte Position eines SQLite-3-Images innerhalb eines rohen `.sav`-Puffers.
#[derive(Debug)]
struct SqliteSlice<'a> {
    /// Bytes vor dem SQLite-Image (leer bei reinem SQLite; GVAS-Header inkl. `u32`-Länge bei GVAS).
    prefix: &'a [u8],
    /// `true`, wenn die letzten 4 Bytes von `prefix` die `u32 LE`-Länge des SQLite-Images tragen.
    prefix_has_u32_len: bool,
    /// Das eigentliche SQLite-3-Datenbank-Image.
    sqlite: &'a [u8],
    /// Bytes hinter dem SQLite-Image (z. B. GVAS-Footer / `SaveDirectory` / `None`-Terminator).
    suffix: &'a [u8],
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
                sqlite: raw,
                suffix: &[],
            });
        }
        if idx >= 4 {
            let declared_len =
                u32::from_le_bytes(raw[idx - 4..idx].try_into().ok()?) as usize;
            let remaining = raw.len() - idx;
            if declared_len >= 4096 && declared_len <= remaining {
                return Some(Self {
                    prefix: &raw[..idx],
                    prefix_has_u32_len: true,
                    sqlite: &raw[idx..idx + declared_len],
                    suffix: &raw[idx + declared_len..],
                });
            }
        }
        Some(Self {
            prefix: &raw[..idx],
            prefix_has_u32_len: false,
            sqlite: &raw[idx..],
            suffix: &[],
        })
    }

    fn rebuild(&self, new_sqlite: &[u8]) -> Vec<u8> {
        let mut out =
            Vec::with_capacity(self.prefix.len() + new_sqlite.len() + self.suffix.len());
        if self.prefix_has_u32_len && self.prefix.len() >= 4 {
            let head = &self.prefix[..self.prefix.len() - 4];
            out.extend_from_slice(head);
            let new_len = u32::try_from(new_sqlite.len()).unwrap_or(u32::MAX);
            out.extend_from_slice(&new_len.to_le_bytes());
        } else {
            out.extend_from_slice(self.prefix);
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
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let file_name = format!("_arcantia_story_{tag}_{pid}_{seq}.sqlite");
        let path = std::env::temp_dir().join(file_name);
        std::fs::write(&path, bytes)
            .with_context(|| format!("Konnte Temp-SQLite {} nicht schreiben", path.display()))?;
        Ok(Self { path })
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

/// Prüft, ob ein Lock-/Stat-Schlüssel charakter-/hausspezifisch ist und beim Merge NICHT
/// überschrieben werden darf.
fn is_personal_key_sql(col: &str) -> String {
    format!(
        "LOWER(\"{col}\") NOT LIKE '%avatar%' \
         AND LOWER(\"{col}\") NOT LIKE '%commonroom%' \
         AND LOWER(\"{col}\") NOT LIKE '%house%' \
         AND LOWER(\"{col}\") NOT LIKE '%gender%'"
    )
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

async fn first_text_column(conn: &mut SqliteConnection, table: &str) -> Result<Option<String>> {
    let sql = format!("PRAGMA main.table_info(\"{table}\")");
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
        .fetch_all(&mut *conn)
        .await?;
    for r in &rows {
        let name: String = r.try_get("name")?;
        let col_type: String = r.try_get("type").unwrap_or_default();
        let pk: i32 = r.try_get("pk").unwrap_or(0);
        if pk > 0 && (col_type.is_empty() || col_type.to_ascii_uppercase().contains("TEXT") || col_type.to_ascii_uppercase().contains("CHAR") || col_type.to_ascii_uppercase().contains("VARCHAR")) {
            return Ok(Some(name));
        }
    }
    for r in &rows {
        let name: String = r.try_get("name")?;
        let col_type: String = r.try_get("type").unwrap_or_default();
        if col_type.to_ascii_uppercase().contains("TEXT")
            || col_type.to_ascii_uppercase().contains("CHAR")
            || name.to_ascii_lowercase().contains("id")
            || name.to_ascii_lowercase().contains("key")
        {
            return Ok(Some(name));
        }
    }
    Ok(None)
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

    let mut changed_any = false;

    // 1. MissionDynamic: vollständiger Kampagnen- & Nebenmissionsstand des Gruppenleiters.
    if table_exists(&mut conn, "main", "MissionDynamic").await?
        && table_exists(&mut conn, "leader", "MissionDynamic").await?
    {
        sqlx::query("DELETE FROM main.\"MissionDynamic\"")
            .execute(&mut conn)
            .await?;
        sqlx::query(
            "INSERT INTO main.\"MissionDynamic\" SELECT * FROM leader.\"MissionDynamic\"",
        )
        .execute(&mut conn)
        .await?;
        changed_any = true;
    }

    // 2. LocksDynamic & StatsDynamic: additiv/ersetzend übernehmen, persönliche/Haus-Keys schützen.
    for table in ["LocksDynamic", "StatsDynamic"] {
        if table_exists(&mut conn, "main", table).await?
            && table_exists(&mut conn, "leader", table).await?
        {
            let where_clause = match first_text_column(&mut conn, table).await? {
                Some(col) if col.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') => {
                    format!("WHERE {}", is_personal_key_sql(&col))
                }
                _ => String::new(),
            };
            let sql = format!(
                "INSERT OR REPLACE INTO main.\"{table}\" SELECT * FROM leader.\"{table}\" {where_clause}"
            );
            sqlx::query(sqlx::AssertSqlSafe(sql))
                .execute(&mut conn)
                .await?;
            changed_any = true;
        }
    }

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

    #[tokio::test]
    async fn merges_missions_locks_and_stats_while_preserving_member_avatar_and_house() {
        let leader_sqlite = build_sample_sqlite(
            &[("WEK_01", "Complete", 4), ("COM_01", "WalkToHogsmeade", 2)],
            &[
                ("M_COM_01_Unlocked", 0),
                ("FT_HW_GryffindorCommonRoom", 0),
            ],
            &[("M_WEK_01_FieldGuideGiven", 1), ("EnemiesDefeated", 12)],
            "Hair_Leader_Male_01",
            "HOUSE_GRYFFINDOR",
        )
        .await;
        let member_sqlite = build_sample_sqlite(
            &[("WEK_01", "WakeUp", 2)],
            &[("FT_HW_SlytherinCommonRoom", 0), ("Spell_Lumos", 0)],
            &[("M_WEK_01_FieldGuideGiven", 0)],
            "Hair_Member_Female_07",
            "HOUSE_SLYTHERIN",
        )
        .await;

        // Zusätzlich in einen simulierten GVAS-Container einbetten (`GVAS` + `u32 len` + SQLite + Footer).
        let wrap_gvas = |sq: &[u8]| {
            let mut v = b"GVAS_HEADER_PAD_".to_vec();
            v.extend_from_slice(&(sq.len() as u32).to_le_bytes());
            v.extend_from_slice(sq);
            v.extend_from_slice(b"_GVAS_FOOTER");
            zlib_compress(&v).unwrap()
        };

        let leader_blob = wrap_gvas(&leader_sqlite);
        let member_blob = wrap_gvas(&member_sqlite);

        let merged = merge_compressed_story_tables(&leader_blob, &member_blob)
            .await
            .unwrap()
            .expect("SQLite-Story-Merge sollte greifen");

        let raw_merged = zlib_decompress(&merged.data, 16 * 1024 * 1024).unwrap();
        assert!(raw_merged.starts_with(b"GVAS_HEADER_PAD_"));
        assert!(raw_merged.ends_with(b"_GVAS_FOOTER"));
        let slice = SqliteSlice::locate(&raw_merged).unwrap();
        let verify_tmp = TempSqliteFile::create("verify", slice.sqlite).unwrap();
        let mut conn = SqliteConnection::connect_with(
            &SqliteConnectOptions::new().filename(verify_tmp.path()),
        )
        .await
        .unwrap();

        let missions: Vec<(String, String, i32)> =
            sqlx::query_as("SELECT MissionID, StepName, Status FROM MissionDynamic ORDER BY MissionID")
                .fetch_all(&mut conn)
                .await
                .unwrap();
        assert_eq!(
            missions,
            vec![
                ("COM_01".into(), "WalkToHogsmeade".into(), 2),
                ("WEK_01".into(), "Complete".into(), 4),
            ]
        );

        let hair: (String,) = sqlx::query_as(
            "SELECT Preset FROM AvatarFullBodyPresetsDynamic WHERE Slot = 'Hair'",
        )
        .fetch_one(&mut conn)
        .await
        .unwrap();
        assert_eq!(hair.0, "Hair_Member_Female_07", "Aussehen des Mitspielers bleibt erhalten");

        let house: (String,) =
            sqlx::query_as("SELECT DataValue FROM MiscDataDynamic WHERE DataKey = 'HouseID'")
                .fetch_one(&mut conn)
                .await
                .unwrap();
        assert_eq!(house.0, "HOUSE_SLYTHERIN", "Haus des Mitspielers bleibt erhalten");

        let locks: Vec<(String,)> =
            sqlx::query_as("SELECT LockID FROM LocksDynamic ORDER BY LockID")
                .fetch_all(&mut conn)
                .await
                .unwrap();
        let lock_names: Vec<String> = locks.into_iter().map(|r| r.0).collect();
        assert!(lock_names.contains(&"M_COM_01_Unlocked".to_owned()));
        assert!(lock_names.contains(&"Spell_Lumos".to_owned()));
        assert!(lock_names.contains(&"FT_HW_SlytherinCommonRoom".to_owned()));
        assert!(
            !lock_names.contains(&"FT_HW_GryffindorCommonRoom".to_owned()),
            "fremder Haus-Gemeinschaftsraum wird nicht übergestülpt"
        );

        let fg: (i32,) = sqlx::query_as(
            "SELECT Value FROM StatsDynamic WHERE StatID = 'M_WEK_01_FieldGuideGiven'",
        )
        .fetch_one(&mut conn)
        .await
        .unwrap();
        assert_eq!(fg.0, 1);
        conn.close().await.unwrap();
    }
}
