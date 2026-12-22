-- Created only by the offline migration. The old text columns are copied
-- byte-for-byte, including the split action history, pending turn and last
-- idempotent reply. Neither table participates in normal game reads.
CREATE TABLE IF NOT EXISTS profile_migration_runs (
    id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    scene_seed TEXT NOT NULL,
    applied_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    profiles BIGINT NOT NULL,
    converted BIGINT NOT NULL DEFAULT 0,
    restored_at TIMESTAMPTZ
);
CREATE UNIQUE INDEX IF NOT EXISTS profile_migration_active
    ON profile_migration_runs ((TRUE)) WHERE restored_at IS NULL;

CREATE TABLE IF NOT EXISTS profile_migration_backup (
    run_id BIGINT NOT NULL REFERENCES profile_migration_runs(id),
    account_id TEXT NOT NULL,
    revision BIGINT NOT NULL,
    state TEXT NOT NULL,
    raid_history TEXT,
    raid_history_revision BIGINT,
    raid_progress TEXT,
    raid_progress_floor BIGINT,
    view_state TEXT,
    base_level BIGINT NOT NULL,
    base_honor BIGINT NOT NULL,
    truce_until BIGINT NOT NULL,
    scene_seed TEXT NOT NULL,
    command_id TEXT,
    request_hash BYTEA,
    reply TEXT,
    PRIMARY KEY (run_id, account_id)
);
REVOKE ALL ON profile_migration_runs, profile_migration_backup FROM PUBLIC;
