-- 0017: Gemeinsamer Gruppen-Fortschritt für den Vanilla-Story-Koop-Modus (v10).
--
-- Speichert den aktiven Koop-Modus (`free_coop` / `vanilla_story`), den zuletzt aktiven
-- Gruppenleiter-Account, die fokussierte Mission sowie alle von der Gruppe erreichten
-- Vanilla-Missionen, Story-Locks und Story-Stats für Late-Joiner und Server-Neustarts.

CREATE TABLE party_story_state (
    id                TINYINT UNSIGNED NOT NULL DEFAULT 1,
    story_mode        VARCHAR(32)      NOT NULL DEFAULT 'free_coop',
    leader_account_id BIGINT UNSIGNED  NULL,
    tracked_mission   VARCHAR(64)      NULL,
    missions_json     MEDIUMTEXT       NOT NULL,
    locks_json        MEDIUMTEXT       NOT NULL,
    stats_json        MEDIUMTEXT       NOT NULL,
    updated_at        BIGINT           NOT NULL,
    PRIMARY KEY (id)
) ENGINE = InnoDB DEFAULT CHARSET = utf8mb4 COLLATE = utf8mb4_unicode_ci
  COMMENT = 'Persistenter Gruppen-Fortschritt fuer den Vanilla-Story-Koop-Modus';
