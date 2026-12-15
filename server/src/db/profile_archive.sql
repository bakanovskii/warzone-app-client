-- Only the operator tool and servers with archiving enabled create this table.
-- Keep it outside game_profiles so ordinary reads never fetch historical data.
CREATE TABLE IF NOT EXISTS profile_action_archive (
    account_id TEXT NOT NULL REFERENCES accounts(id),
    revision BIGINT NOT NULL,
    previous_revision BIGINT,
    through_sequence BIGINT NOT NULL CHECK (through_sequence > 0),
    scene_seed TEXT NOT NULL,
    actions TEXT NOT NULL,
    checkpoint_hash TEXT NOT NULL,
    original_state TEXT,
    restored BOOLEAN NOT NULL DEFAULT FALSE,
    PRIMARY KEY (account_id, revision),
    CHECK ((previous_revision IS NULL) = (original_state IS NOT NULL)),
    CHECK (previous_revision < revision),
    FOREIGN KEY (account_id, previous_revision) REFERENCES profile_action_archive(account_id, revision)
);
