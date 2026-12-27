-- 0016: Zauber-Slots und kompletter Hogwarts-Legacy-In-Memory-Spielstand in der Server-DB (v9).
--
-- Da Arcantia lokale Singleplayer-Spielstände blockiert (`SaveManager.AddBlockRequest`), speichert
-- der Server zentral sowohl die Zauber-Slot-Belegung (Gruppen 0..3, Slots 0..3) als auch den
-- komprimierten In-Memory-Spielstand (`UPersistentGameData` / SQLite-Snapshot) jedes Charakters.

CREATE TABLE character_spell_slots (
    account_id BIGINT UNSIGNED  NOT NULL,
    slot_group TINYINT UNSIGNED NOT NULL COMMENT 'Zauberset 0..7',
    slot_index TINYINT UNSIGNED NOT NULL COMMENT 'Slot 0..3',
    action_idx TINYINT UNSIGNED NOT NULL DEFAULT 0 COMMENT 'Action 0..3',
    spell_name VARCHAR(64)      NOT NULL COMMENT 'UE4-Zaubername im QuickActionManager',
    updated_at BIGINT           NOT NULL,
    PRIMARY KEY (account_id, slot_group, slot_index, action_idx),
    CONSTRAINT fk_spell_slots_character FOREIGN KEY (account_id)
        REFERENCES characters (account_id) ON DELETE CASCADE
) ENGINE = InnoDB DEFAULT CHARSET = ascii COLLATE = ascii_bin
  COMMENT = 'Gespeicherte Zauber-Slot-Belegung pro Charakter';

CREATE TABLE character_game_state (
    account_id BIGINT UNSIGNED NOT NULL,
    format_ver INT UNSIGNED    NOT NULL DEFAULT 1 COMMENT '1 = zlib-komprimiertes UPersistentGameData (.sav)',
    sha256     BINARY(32)      NOT NULL COMMENT 'SHA-256 ueber das komprimierte Blob',
    blob_size  INT UNSIGNED    NOT NULL COMMENT 'Komprimierte Groesse in Bytes',
    state_blob LONGBLOB        NOT NULL COMMENT 'Komprimierter Hogwarts-Legacy-In-Memory-Spielstand',
    updated_at BIGINT          NOT NULL,
    PRIMARY KEY (account_id),
    CONSTRAINT fk_game_state_character FOREIGN KEY (account_id)
        REFERENCES characters (account_id) ON DELETE CASCADE
) ENGINE = InnoDB
  COMMENT = 'Kompletter komprimierter Spielstand pro Charakter (Ausrüstung, Talente, Besen, Raum der Wünsche, Sammlungen)';
