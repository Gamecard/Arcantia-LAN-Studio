-- 0015: getragene Kleidung / Outfits / Transmog jedes Charakters (Protokoll v8).
--
-- Da der Mod lokale Spielstände im Multiplayer blockiert (`SaveManager.AddBlockRequest`),
-- ist der Server die Quelle der Wahrheit für angelegte Kleidung inkl. Transmog, Kapuze
-- und ausgeblendeter Slots (`piece_name = ''`).

CREATE TABLE character_outfit (
    account_id BIGINT UNSIGNED NOT NULL,
    slot_name  VARCHAR(64)     NOT NULL COMMENT 'FName aus GetAllOutfitItemTypes',
    piece_name VARCHAR(128)    NOT NULL COMMENT 'FName aus GetAddOnMeshPieceName (leer = ausgeblendet/leer)',
    updated_at BIGINT          NOT NULL,
    PRIMARY KEY (account_id, slot_name),
    CONSTRAINT fk_outfit_character FOREIGN KEY (account_id)
        REFERENCES characters (account_id) ON DELETE CASCADE
) ENGINE = InnoDB DEFAULT CHARSET = ascii COLLATE = ascii_bin
  COMMENT = 'Gespeicherte Kleidung / Outfits / Transmog pro Charakter';
