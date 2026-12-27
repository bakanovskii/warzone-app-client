CREATE TABLE IF NOT EXISTS accounts (
    id TEXT PRIMARY KEY,
    identity TEXT NOT NULL UNIQUE,
    base_code TEXT NOT NULL UNIQUE,
    base TEXT
);
CREATE TABLE IF NOT EXISTS sessions (
    digest BYTEA PRIMARY KEY,
    account_id TEXT NOT NULL REFERENCES accounts(id),
    expires BIGINT NOT NULL
);
-- Keep old unclassified sessions valid. The authentication layer selects
-- supported providers. A retired provider's bindings stay on the original base.
ALTER TABLE sessions ADD COLUMN IF NOT EXISTS provider TEXT CHECK (provider <> '');
CREATE TABLE IF NOT EXISTS external_identities (
    provider TEXT NOT NULL CHECK (provider <> ''),
    provider_user_id BIGINT NOT NULL CHECK (provider_user_id>0),
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    PRIMARY KEY (provider,provider_user_id),
    UNIQUE (account_id,provider)
);
INSERT INTO external_identities(provider,provider_user_id,account_id)
    SELECT 'tg',substr(a.identity,4)::bigint,a.id FROM accounts a
    WHERE a.identity ~ '^tg:[1-9][0-9]{0,17}$' AND NOT EXISTS (
        SELECT 1 FROM external_identities x WHERE x.provider='tg' AND x.account_id=a.id
    );
CREATE TABLE IF NOT EXISTS telegram_challenges (
    start TEXT PRIMARY KEY,
    browser BYTEA NOT NULL UNIQUE,
    expires BIGINT NOT NULL,
    link_account TEXT REFERENCES accounts(id),
    telegram_id BIGINT,
    attempts BIGINT NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS game_profiles (
    account_id TEXT PRIMARY KEY REFERENCES accounts(id),
    revision BIGINT NOT NULL,
    state TEXT NOT NULL
);
-- A private copy of the owner's formation during an outgoing battle. Wallets
-- and rewards are always resolved separately. Existing saves need no backfill.
ALTER TABLE game_profiles ADD COLUMN IF NOT EXISTS defence_snapshot TEXT;
-- Rewriting large journals with pglz is expensive even for a small action.
-- Compression changes only future TOAST writes; existing saves stay readable.
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_attribute
               WHERE attrelid='game_profiles'::regclass AND attname='state'
                 AND attcompression<>'l') THEN
        EXECUTE 'ALTER TABLE game_profiles ALTER COLUMN state SET COMPRESSION lz4';
    END IF;
EXCEPTION WHEN feature_not_supported THEN
    -- Custom PostgreSQL builds may omit LZ4 support.
    NULL;
END $$;
-- Existing profiles have no reliable creation date. Never enroll them as
-- newcomers on their first visit after deploying activity measurement.
ALTER TABLE game_profiles ADD COLUMN IF NOT EXISTS profile_created_on DATE;
ALTER TABLE game_profiles ADD COLUMN IF NOT EXISTS base_level BIGINT;
ALTER TABLE game_profiles ADD COLUMN IF NOT EXISTS base_honor BIGINT;
-- Unix seconds, matching the game clock. Pre-MID profiles have no truce.
ALTER TABLE game_profiles ADD COLUMN IF NOT EXISTS truce_until BIGINT NOT NULL DEFAULT 0;
ALTER TABLE game_profiles ADD COLUMN IF NOT EXISTS scene_seed TEXT;
ALTER TABLE game_profiles ADD COLUMN IF NOT EXISTS raid_history TEXT;
ALTER TABLE game_profiles ADD COLUMN IF NOT EXISTS raid_history_revision BIGINT;
ALTER TABLE game_profiles ADD COLUMN IF NOT EXISTS view_state TEXT;
ALTER TABLE game_profiles ADD COLUMN IF NOT EXISTS raid_progress TEXT;
ALTER TABLE game_profiles ADD COLUMN IF NOT EXISTS raid_progress_floor BIGINT;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_attribute
               WHERE attrelid='game_profiles'::regclass AND attname='raid_history'
                 AND attcompression<>'l') THEN
        EXECUTE 'ALTER TABLE game_profiles ALTER COLUMN raid_history SET COMPRESSION lz4';
    END IF;
EXCEPTION WHEN feature_not_supported THEN
    NULL;
END $$;
-- Decode existing saves once, outside request handling. MATERIALIZED keeps the
-- three projections from each save from becoming three full JSON decodes.
WITH lookup AS MATERIALIZED (
    SELECT account_id,state::jsonb AS data FROM game_profiles
    WHERE base_level IS NULL OR base_honor IS NULL OR scene_seed IS NULL
)
UPDATE game_profiles g SET
    base_level=(lookup.data->'resources'->>'level')::bigint,
    base_honor=coalesce((lookup.data->'systems'->'preferences'->>'honor')::bigint,0),
    scene_seed=lookup.data->>'seed_sha256'
FROM lookup WHERE g.account_id=lookup.account_id;
ALTER TABLE game_profiles ALTER COLUMN base_level SET NOT NULL;
ALTER TABLE game_profiles ALTER COLUMN base_honor SET NOT NULL;
ALTER TABLE game_profiles ALTER COLUMN scene_seed SET NOT NULL;
CREATE INDEX IF NOT EXISTS game_profiles_matchmaking
    ON game_profiles(scene_seed,base_level,base_honor,account_id) WHERE base_level>=5;
CREATE TABLE IF NOT EXISTS profile_action_receipts (
    account_id TEXT PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
    command_id TEXT NOT NULL,
    request_hash BYTEA NOT NULL,
    reply TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS active_raids (
    attacker TEXT PRIMARY KEY REFERENCES accounts(id),
    defender TEXT NOT NULL REFERENCES accounts(id),
    mission TEXT NOT NULL,
    CHECK(attacker <> defender)
);
ALTER TABLE active_raids ADD COLUMN IF NOT EXISTS protected_until_ms BIGINT NOT NULL DEFAULT -1;
CREATE TABLE IF NOT EXISTS opponent_visits (
    attacker TEXT NOT NULL REFERENCES accounts(id),
    defender TEXT NOT NULL REFERENCES accounts(id),
    last_seen BIGINT NOT NULL,
    PRIMARY KEY(attacker,defender)
);
CREATE TABLE IF NOT EXISTS pvp_search_progress (
    account_id TEXT PRIMARY KEY REFERENCES accounts(id),
    previews BIGINT NOT NULL CHECK(previews>=0)
);
CREATE TABLE IF NOT EXISTS player_presence (
    account_id TEXT PRIMARY KEY REFERENCES accounts(id),
    expires_ms BIGINT NOT NULL
);
-- One row per active account and Moscow day, independent of expiring presence.
CREATE TABLE IF NOT EXISTS player_active_days (
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    active_day DATE NOT NULL,
    PRIMARY KEY (account_id,active_day)
);
CREATE INDEX IF NOT EXISTS active_days_by_day ON player_active_days(active_day,account_id);
-- One row per assigned mission. All dates use the Moscow calendar.
-- Banked missions can wait several days for the player to clear the queue.
CREATE TABLE IF NOT EXISTS daily_mission_activity (
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    mission_day DATE NOT NULL,
    issued_on DATE NOT NULL,
    queued BOOLEAN NOT NULL,
    active_on DATE,
    played_on DATE,
    opened_on DATE,
    completed_on DATE,
    claimed_on DATE,
    auto_claimed BOOLEAN,
    PRIMARY KEY (account_id, mission_day),
    CHECK ((claimed_on IS NULL) = (auto_claimed IS NULL))
);
CREATE INDEX IF NOT EXISTS daily_mission_issued ON daily_mission_activity(issued_on);
CREATE INDEX IF NOT EXISTS daily_mission_active ON daily_mission_activity(active_on,account_id);
CREATE TABLE IF NOT EXISTS player_activity_start (
    singleton BOOLEAN PRIMARY KEY DEFAULT TRUE CHECK (singleton),
    started_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE TABLE IF NOT EXISTS raid_cooldowns (
    attacker TEXT NOT NULL REFERENCES accounts(id),
    defender TEXT NOT NULL REFERENCES accounts(id),
    started_ms BIGINT NOT NULL,
    PRIMARY KEY (attacker,defender)
);
CREATE INDEX IF NOT EXISTS raid_cooldowns_defender ON raid_cooldowns(defender,started_ms DESC);
CREATE TABLE IF NOT EXISTS raid_results (
    id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY,
    attacker TEXT NOT NULL REFERENCES accounts(id),
    defender TEXT NOT NULL REFERENCES accounts(id),
    attacker_name TEXT NOT NULL,
    finished BIGINT NOT NULL,
    won BOOLEAN NOT NULL,
    honor BIGINT NOT NULL,
    coins BIGINT NOT NULL,
    fuel BIGINT NOT NULL,
    iron BIGINT NOT NULL
);
CREATE INDEX IF NOT EXISTS raid_results_defender ON raid_results(defender,finished DESC);

CREATE TABLE IF NOT EXISTS defence_views (
    account_id TEXT PRIMARY KEY REFERENCES accounts(id),
    seen_through BIGINT NOT NULL
);
CREATE TABLE IF NOT EXISTS raid_details (
    result_id BIGINT PRIMARY KEY REFERENCES raid_results(id),
    attacker_level BIGINT NOT NULL,
    attacker_honor BIGINT NOT NULL,
    stars BIGINT NOT NULL
);
CREATE TABLE IF NOT EXISTS raid_revenges (
    result_id BIGINT PRIMARY KEY REFERENCES raid_results(id)
);
ALTER TABLE raid_details ADD COLUMN IF NOT EXISTS attacker_league BIGINT;
CREATE INDEX IF NOT EXISTS raid_results_defender_unread ON raid_results(defender,id);
CREATE TABLE IF NOT EXISTS account_nicknames (
    account_id TEXT PRIMARY KEY REFERENCES accounts(id),
    nickname TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS active_revenges (
    account_id TEXT PRIMARY KEY REFERENCES accounts(id),
    result_id BIGINT NOT NULL REFERENCES raid_results(id)
);
ALTER TABLE raid_results ADD COLUMN IF NOT EXISTS revenge_of BIGINT REFERENCES raid_results(id);
ALTER TABLE active_raids ADD COLUMN IF NOT EXISTS revenge_of BIGINT REFERENCES raid_results(id);
-- The opponent is a frozen battle projection, never the owner's full profile.
ALTER TABLE active_raids ADD COLUMN IF NOT EXISTS counter_snapshot TEXT;
ALTER TABLE raid_results ADD COLUMN IF NOT EXISTS counter_snapshot TEXT;
ALTER TABLE raid_results ADD COLUMN IF NOT EXISTS recovery BOOLEAN NOT NULL DEFAULT FALSE;
ALTER TABLE raid_results ADD COLUMN IF NOT EXISTS shielded BOOLEAN NOT NULL DEFAULT FALSE;
CREATE UNIQUE INDEX IF NOT EXISTS raid_single_recovery ON raid_results(revenge_of) WHERE recovery;
ALTER TABLE raid_results ADD COLUMN IF NOT EXISTS revenge_until_ms BIGINT;
CREATE INDEX IF NOT EXISTS raid_snapshot_deadline ON raid_results(revenge_until_ms) WHERE counter_snapshot IS NOT NULL;
-- Older servers (including rollback) offered exactly 16 hours. Include open
-- previews even if the old cleanup already removed the snapshot.
UPDATE raid_results SET revenge_until_ms = least(finished, 9223372036854775807 - 57600000) + 57600000
WHERE revenge_until_ms IS NULL AND id IN (
    SELECT id FROM raid_results WHERE counter_snapshot IS NOT NULL AND revenge_until_ms IS NULL
    UNION ALL SELECT result_id FROM active_revenges
);
CREATE INDEX IF NOT EXISTS active_raids_defender ON active_raids(defender,protected_until_ms);
UPDATE active_raids a SET revenge_of=v.result_id FROM active_revenges v
WHERE a.attacker=v.account_id AND a.revenge_of IS NULL;
CREATE TABLE IF NOT EXISTS league_season (
    singleton BIGINT PRIMARY KEY CHECK(singleton=1),
    ends BIGINT NOT NULL
);
CREATE TABLE IF NOT EXISTS league_prizes (
    account_id TEXT NOT NULL REFERENCES accounts(id),
    season_end BIGINT NOT NULL,
    banknotes BIGINT NOT NULL,
    zombie BOOLEAN NOT NULL,
    scout BOOLEAN NOT NULL,
    PRIMARY KEY (account_id,season_end)
);

CREATE TABLE IF NOT EXISTS league_week_scores (
    season_end BIGINT NOT NULL,
    account_id TEXT NOT NULL REFERENCES accounts(id),
    points BIGINT NOT NULL CHECK(points>=0),
    PRIMARY KEY (season_end,account_id)
);
ALTER TABLE league_prizes ADD COLUMN IF NOT EXISTS skalov BOOLEAN NOT NULL DEFAULT FALSE;
ALTER TABLE league_prizes ADD COLUMN IF NOT EXISTS mercenary BOOLEAN NOT NULL DEFAULT FALSE;
ALTER TABLE league_prizes ADD COLUMN IF NOT EXISTS small_cans BIGINT NOT NULL DEFAULT 0 CHECK (small_cans >= 0);
ALTER TABLE league_prizes ADD COLUMN IF NOT EXISTS full_cans BIGINT NOT NULL DEFAULT 0 CHECK (full_cans >= 0);
CREATE TABLE IF NOT EXISTS league_week_rules (
    season_end BIGINT PRIMARY KEY,
    version BIGINT NOT NULL,
    schedule TEXT NOT NULL
);
-- Keep the payout thresholds with the already pinned reward schedule.
-- NULL identifies a week created by a pre-YAML server, including rollback.
ALTER TABLE league_week_rules ADD COLUMN IF NOT EXISTS min_honor BIGINT[];
ALTER TABLE league_week_rules ADD COLUMN IF NOT EXISTS top_rank BIGINT;
-- Weeks opened before this column existed promised 25 extra banknotes.
ALTER TABLE league_week_rules ADD COLUMN IF NOT EXISTS duplicate_skalov_cash BIGINT NOT NULL DEFAULT 25
    CHECK (duplicate_skalov_cash >= 0 AND duplicate_skalov_cash < 2147483647);
CREATE TABLE IF NOT EXISTS league_award_history (
    season_end BIGINT NOT NULL REFERENCES league_week_rules(season_end),
    account_id TEXT NOT NULL REFERENCES accounts(id),
    league BIGINT NOT NULL,
    rank BIGINT NOT NULL,
    points BIGINT NOT NULL,
    reward TEXT NOT NULL,
    PRIMARY KEY (season_end,account_id)
);

-- Acknowledgement removes only the notice. This receipt outlives sessions,
-- server restarts and all subsequent visits to the campaign link.
CREATE TABLE IF NOT EXISTS new_year_2027_gifts (
    account_id TEXT PRIMARY KEY REFERENCES accounts(id),
    requested_at BIGINT NOT NULL,
    paid_at BIGINT
);
-- A NULL hash identifies a reservation made by the original server. Its 100
-- banknotes are historical terms, including any inserts during a rollback.
ALTER TABLE new_year_2027_gifts ADD COLUMN IF NOT EXISTS event_hash TEXT;
ALTER TABLE new_year_2027_gifts ADD COLUMN IF NOT EXISTS banknotes BIGINT NOT NULL
    DEFAULT 100 CHECK (banknotes > 0 AND banknotes < 2147483647);
CREATE TABLE IF NOT EXISTS league_notices (
    id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY,
    account_id TEXT NOT NULL REFERENCES accounts(id),
    league BIGINT NOT NULL,
    rank BIGINT NOT NULL,
    reward TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS league_notices_account ON league_notices(account_id,id);
ALTER TABLE league_notices ADD COLUMN IF NOT EXISTS land_plots BIGINT NOT NULL DEFAULT 0;

-- Startup may initialize an empty store. Only the offline installer upgrades it.
CREATE TABLE IF NOT EXISTS profile_pack_installation (
    singleton BOOLEAN PRIMARY KEY CHECK(singleton),
    scene_seed TEXT NOT NULL
);
-- An older installation only recorded the scene. Its first rules-aware
-- install must check profiles even when the asset pack has not changed.
ALTER TABLE profile_pack_installation
    ADD COLUMN IF NOT EXISTS balance_hash TEXT,
    ADD COLUMN IF NOT EXISTS contract_hash TEXT;
-- Generated NPC bases have no Telegram identity or login credentials. Their
-- persistent wallets and fractional production share the normal profile store.
CREATE TABLE IF NOT EXISTS pvp_bots (
    account_id TEXT PRIMARY KEY REFERENCES accounts(id),
    level BIGINT NOT NULL CHECK(level BETWEEN 5 AND 40),
    slot BIGINT NOT NULL CONSTRAINT pvp_bots_slot_v3 CHECK(slot BETWEEN 0 AND 19),
    generator_version BIGINT NOT NULL,
    generation_seed TEXT NOT NULL,
    style TEXT NOT NULL,
    resource_caps TEXT NOT NULL,
    production_per_hour TEXT NOT NULL,
    production_remainders TEXT NOT NULL DEFAULT '[0,0,0]',
    updated_ms BIGINT NOT NULL,
    enabled BOOLEAN NOT NULL DEFAULT TRUE,
    UNIQUE(level,slot)
);
-- Upgrade existing eight- and sixteen-slot pools without replacing any profiles.
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid='pvp_bots'::regclass
               AND conname IN ('pvp_bots_slot_check','pvp_bots_slot_v2')) THEN
        ALTER TABLE pvp_bots DROP CONSTRAINT IF EXISTS pvp_bots_slot_check,
            DROP CONSTRAINT IF EXISTS pvp_bots_slot_v2,
            ADD CONSTRAINT pvp_bots_slot_v3 CHECK(slot BETWEEN 0 AND 19);
    END IF;
END $$;
ALTER TABLE pvp_bots ADD COLUMN IF NOT EXISTS geometry_revision BIGINT NOT NULL DEFAULT 0;
-- A placement seed alone cannot attest to the reviewed garrison or budget.
-- Leave earlier imports unmarked until an explicit, validated refresh.
ALTER TABLE pvp_bots ADD COLUMN IF NOT EXISTS import_identity TEXT;
CREATE INDEX IF NOT EXISTS pvp_bots_enabled_level ON pvp_bots(level,account_id) WHERE enabled;
-- Reserve the offered loot when a bot is selected. This also covers players
-- who disconnect after earning loot; subsequent raids cannot spend it again.
CREATE TABLE IF NOT EXISTS pvp_bot_escrows (
    attacker TEXT PRIMARY KEY REFERENCES accounts(id),
    defender TEXT NOT NULL REFERENCES pvp_bots(account_id),
    amounts TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS pvp_bot_escrows_defender ON pvp_bot_escrows(defender);

CREATE TABLE IF NOT EXISTS friendships (
    id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY,
    requester TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    recipient TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    status SMALLINT NOT NULL DEFAULT 0 CHECK (status BETWEEN 0 AND 2),
    changed BIGINT NOT NULL,
    CHECK (requester <> recipient)
);
CREATE UNIQUE INDEX IF NOT EXISTS friendships_pair
    ON friendships (LEAST(requester, recipient), GREATEST(requester, recipient));
CREATE INDEX IF NOT EXISTS friendships_requester ON friendships(requester);
CREATE INDEX IF NOT EXISTS friendships_recipient ON friendships(recipient);

CREATE TABLE IF NOT EXISTS friend_notifications (
    id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY,
    request_id BIGINT REFERENCES friendships(id) ON DELETE CASCADE,
    chat BIGINT NOT NULL,
    text TEXT NOT NULL,
    next_attempt BIGINT NOT NULL,
    attempts INT NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS friend_notifications_ready ON friend_notifications(next_attempt, id);
