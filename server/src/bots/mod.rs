pub(crate) mod fixtures;
mod generator;
pub(crate) use generator::deployment_zones;

use self::generator::{Generated, Summary};
use crate::{
    Error, Result,
    db::{ProfileLookup, QueryRows},
    params,
};
use postgres::GenericClient;
use serde_json::json;
use std::{borrow::Cow, ffi::OsString, path::PathBuf};
use warzone_shared::{Scene, battle::Mission, production::State, pvp::RESOURCES};

const HOUR: i64 = 3_600_000;

/// Older generators placed the guest hero through the offline shop. Interpret
/// that receipt as a league grant only on a disposable bot projection. Never
/// save this copy or use it for wallets, player accounts or ongoing raids.
pub(crate) fn combat_profile(state: State) -> State {
    combat_projection(Cow::Owned(state)).into_owned()
}

pub(crate) fn combat_projection(mut state: Cow<'_, State>) -> Cow<'_, State> {
    use warzone_shared::online::SKALOV;
    let index = state.actions.iter().position(|a| {
        a.recipe == SKALOV
            && matches!(
                a.kind.as_str(),
                "shop_entity" | "shop_rare_unit" | "shop_rare_unit_v2"
            )
            && state
                .entities
                .get(&a.uid)
                .is_some_and(|e| e["type"] == SKALOV)
    });
    if let Some(index) = index {
        let receipt = &mut state.to_mut().actions[index];
        receipt.kind = warzone_shared::production::EventKind::LeagueZombieGrant.into();
        receipt.rules = None;
        receipt.gains.clear();
    }
    state
}

#[derive(Debug)]
pub(crate) struct Wallet {
    caps: [i64; 3],
    rates: [i64; 3],
    remainders: [i64; 3],
    updated: i64,
}
impl Wallet {
    pub(crate) fn from_row(row: &postgres::Row) -> Result<Self> {
        Ok(Self {
            caps: serde_json::from_str(row.try_get("resource_caps")?)?,
            rates: serde_json::from_str(row.try_get("production_per_hour")?)?,
            remainders: serde_json::from_str(row.try_get("production_remainders")?)?,
            updated: row.try_get("updated_ms")?,
        })
    }

    pub(crate) fn produce_balances(&mut self, balances: &mut [i64; 3], now: i64) -> Result<()> {
        if self
            .caps
            .iter()
            .chain(&self.rates)
            .any(|n| *n < 0 || *n >= i32::MAX as i64)
            || self.remainders.iter().any(|n| !(0..HOUR).contains(n))
        {
            return Err(Error::internal("Invalid bot wallet configuration"));
        }
        // 30 days is more than a full warehouse; bound products after long idle.
        let elapsed = now.saturating_sub(self.updated).clamp(0, 30 * 24 * HOUR);
        for (i, balance) in balances.iter_mut().enumerate() {
            let produced = elapsed
                .checked_mul(self.rates[i])
                .and_then(|n| n.checked_add(self.remainders[i]))
                .ok_or_else(|| Error::internal("Bot production overflow"))?;
            *balance = balance
                .checked_add(produced / HOUR)
                .ok_or_else(|| Error::internal("Bot wallet overflow"))?
                .min(self.caps[i]);
            self.remainders[i] = if *balance == self.caps[i] {
                0
            } else {
                produced % HOUR
            };
        }
        self.updated = self.updated.max(now);
        Ok(())
    }

    fn produce(&mut self, state: &mut State, now: i64) -> Result<()> {
        let mut balances = [0; 3];
        for (i, key) in RESOURCES.into_iter().enumerate() {
            balances[i] = *state
                .resources
                .get(key)
                .ok_or_else(|| Error::internal("Missing bot resource"))?;
        }
        self.produce_balances(&mut balances, now)?;
        for (key, balance) in RESOURCES.into_iter().zip(balances) {
            state.resources.insert(key.into(), balance);
        }
        state.sync_preferences();
        Ok(())
    }
}

fn wallet(db: &mut impl GenericClient, id: &str) -> Result<Option<Wallet>> {
    db.query_opt(
        "SELECT resource_caps,production_per_hour,production_remainders,updated_ms FROM pvp_bots WHERE account_id=$1 FOR UPDATE",
        params![id],
    )?
    .as_ref()
    .map(Wallet::from_row)
    .transpose()
}

/// Matchmaking already holds the attacker's lock. Lock one bot metadata row
/// without waiting, so simultaneous searches neither block nor oversubscribe.
pub fn candidate(db: &mut impl GenericClient, id: &str) -> Result<bool> {
    let enabled: Option<bool> = db.query_optional(
        "SELECT enabled FROM pvp_bots WHERE account_id=$1 FOR UPDATE SKIP LOCKED",
        params![id],
        |r| r.try_get(0),
    )?;
    Ok(enabled == Some(true))
}

pub fn lock_wallet(db: &mut impl GenericClient, id: &str) -> Result<()> {
    db.query_opt(
        "SELECT account_id FROM pvp_bots WHERE account_id=$1 FOR UPDATE",
        params![id],
    )?;
    Ok(())
}
fn store(
    db: &mut impl GenericClient,
    id: &str,
    revision: u64,
    state: &State,
    wallet: &Wallet,
) -> Result<()> {
    db.execute(
        "UPDATE pvp_bots SET updated_ms=$1,production_remainders=$2 WHERE account_id=$3",
        params![
            wallet.updated,
            serde_json::to_string(&wallet.remainders)?,
            id
        ],
    )?;
    crate::profile::write_state(db, id, revision + 1, state)?;
    Ok(())
}

/// Original profile from a cold search in the same transaction. The adjusted
/// combat projection and speculative previews must never be saved as wallets.
pub(crate) struct ReservationSource {
    pub account: String,
    pub version: i64,
    pub revision: i64,
    pub state: State,
}

fn wallet_profile(
    db: &mut impl GenericClient,
    id: &str,
    loaded: Option<Box<ReservationSource>>,
) -> Result<(u64, State)> {
    // candidate() serializes reservations on the bot row. Check the profile
    // as well, including writes that didn't advance its external revision.
    let (revision, state) = if let Some(source) = loaded {
        if source.account != id
            || db
                .query_opt(
                    "SELECT 1 FROM game_profiles WHERE account_id=$1 AND xmin::text::bigint=$2
                 AND revision=$3 FOR NO KEY UPDATE",
                    params![id, source.version, source.revision],
                )?
                .is_none()
        {
            return Err(Error::retry());
        }
        (source.revision, source.state)
    } else {
        let row = db.query_one(
            "SELECT revision,state,raid_history,raid_progress FROM game_profiles WHERE account_id=$1",
            params![id],
        )?;
        let state =
            crate::profile::journal::decode(row.try_get(1)?, row.try_get(2)?, row.try_get(3)?)?;
        (row.try_get(0)?, state)
    };
    Ok((u64::try_from(revision).map_err(Error::internal)?, state))
}

pub fn reserve(
    db: &mut impl GenericClient,
    attacker: &str,
    defender: &str,
    mission: &Mission,
    state: &State,
    now: i64,
    loaded: Option<Box<ReservationSource>>,
) -> Result<()> {
    let Some(mut wallet) = wallet(db, defender)? else {
        return Ok(());
    };
    // The same row lock was obtained by candidate(). The data below is the
    // exact validated loot assignment, including original integer rounding.
    let (revision, mut target) = wallet_profile(db, defender, loaded)?;
    wallet.produce(&mut target, now)?;
    let arena = state
        .mission
        .as_ref()
        .and_then(|s| s.battle.pvp.as_ref())
        .ok_or_else(|| Error::internal("Bot reservation without arena"))?;
    let mut amounts = [0i64; 3];
    for item in &arena.loot {
        for (amount, contents) in amounts.iter_mut().zip(item.contents) {
            *amount = amount
                .checked_add(i64::from(contents))
                .ok_or_else(|| Error::internal("Bot loot overflow"))?;
        }
    }
    let offered = mission
        .opponent
        .as_ref()
        .ok_or_else(|| Error::internal("Bot reservation without opponent"))?;
    // Use the amount frozen when this target was offered, including offers
    // made under an earlier balance. Unversioned offers retain the old cap.
    let divisor = i64::from(offered.loot_divisor.map_or(10, std::num::NonZeroU32::get));
    for (i, key) in RESOURCES.into_iter().enumerate() {
        if amounts[i] < 0
            || amounts[i] > i64::from(offered.resources[i]) / divisor
            || amounts[i] > target.resources[key]
        {
            return Err(Error::retry());
        }
        *target.resources.get_mut(key).unwrap() -= amounts[i];
    }
    target.sync_preferences();
    db.execute(
        "INSERT INTO pvp_bot_escrows(attacker,defender,amounts) VALUES($1,$2,$3)",
        params![attacker, defender, serde_json::to_string(&amounts)?],
    )?;
    store(db, defender, revision, &target, &wallet)
}

/// Return unclaimed reserved loot, preserving whatever was already earned by
/// the attacker. Both the ledger and wallet update commit with the battle.
pub fn refund(
    db: &mut impl GenericClient,
    attacker: &str,
    defender: &str,
    target: &mut State,
    stolen: [i32; 3],
    now: i64,
) -> Result<bool> {
    let Some(mut wallet) = wallet(db, defender)? else {
        return Ok(false);
    };
    let raw: Option<String> = db.query_optional(
        "DELETE FROM pvp_bot_escrows WHERE attacker=$1 AND defender=$2 RETURNING amounts",
        params![attacker, defender],
        |r| r.try_get(0),
    )?;
    let reserved: [i64; 3] =
        serde_json::from_str(&raw.ok_or_else(|| Error::internal("Missing bot loot escrow"))?)?;
    wallet.produce(target, now)?;
    for (i, key) in RESOURCES.into_iter().enumerate() {
        let spent = i64::from(stolen[i]);
        if spent < 0 || spent > reserved[i] {
            return Err(Error::internal("Bot loot exceeds escrow"));
        }
        let balance = target.resources.get_mut(key).unwrap();
        *balance = balance
            .checked_add(reserved[i] - spent)
            .ok_or_else(|| Error::internal("Bot refund overflow"))?
            .min(wallet.caps[i]);
    }
    target.sync_preferences();
    db.execute(
        "UPDATE pvp_bots SET updated_ms=$1,production_remainders=$2 WHERE account_id=$3",
        params![
            wallet.updated,
            serde_json::to_string(&wallet.remainders)?,
            defender
        ],
    )?;
    Ok(true)
}

pub fn release_preview(db: &mut impl GenericClient, attacker: &str, now: i64) -> Result<()> {
    let defender: Option<String> = db.query_optional(
        "SELECT defender FROM pvp_bot_escrows WHERE attacker=$1",
        params![attacker],
        |r| r.try_get(0),
    )?;
    let Some(id) = defender else {
        return Ok(());
    };
    lock_wallet(db, &id)?;
    let (revision, mut target) = wallet_profile(db, &id, None)?;
    refund(db, attacker, &id, &mut target, [0; 3], now)?;
    crate::profile::write_state(db, &id, revision + 1, &target)?;
    Ok(())
}

pub struct Cli {
    pub apply: bool,
    pub refresh: bool,
    pub levels: Vec<i64>,
    pub output: Option<PathBuf>,
    pub from: Option<PathBuf>,
    pub layouts: Option<PathBuf>,
}
impl Cli {
    pub fn parse(args: &[OsString]) -> anyhow::Result<Option<Self>> {
        if args.first().is_none_or(|a| a != "--generate-bots") {
            return Ok(None);
        }
        let mut cli = Self {
            apply: false,
            refresh: false,
            levels: (generator::MIN_LEVEL..=generator::MAX_LEVEL).collect(),
            output: None,
            from: None,
            layouts: None,
        };
        let mut args = args.iter().skip(1);
        while let Some(arg) = args.next() {
            match arg.to_str() {
                Some("--apply") => cli.apply = true,
                Some("--refresh") => cli.refresh = true,
                Some("--layouts") => {
                    cli.layouts = Some(PathBuf::from(
                        args.next()
                            .ok_or_else(|| anyhow::anyhow!("Missing --layouts file"))?,
                    ));
                }
                Some("--from") => {
                    cli.from =
                        Some(PathBuf::from(args.next().ok_or_else(|| {
                            anyhow::anyhow!("Missing --from directory")
                        })?))
                }
                Some("--levels") => {
                    cli.levels = args
                        .next()
                        .ok_or_else(|| anyhow::anyhow!("Missing --levels value"))?
                        .to_str()
                        .ok_or_else(|| anyhow::anyhow!("Invalid levels"))?
                        .split(',')
                        .map(str::parse)
                        .collect::<std::result::Result<Vec<i64>, _>>()?;
                    anyhow::ensure!(
                        !cli.levels.is_empty()
                            && cli
                                .levels
                                .iter()
                                .all(|l| (generator::MIN_LEVEL..=generator::MAX_LEVEL).contains(l)),
                        "Bot levels must be {}..{}",
                        generator::MIN_LEVEL,
                        generator::MAX_LEVEL
                    );
                    cli.levels.sort_unstable();
                    cli.levels.dedup();
                }
                Some("--output") => {
                    cli.output =
                        Some(PathBuf::from(args.next().ok_or_else(|| {
                            anyhow::anyhow!("Missing --output directory")
                        })?))
                }
                _ => anyhow::bail!(
                    "Usage: warzone-pvp --generate-bots [--levels 5,10,14,21,25,40] [--output DIR] [--from DIR | --layouts FILE] [--apply] [--refresh]"
                ),
            }
        }
        anyhow::ensure!(
            cli.from.is_none() || cli.layouts.is_none(),
            "Use either --from or --layouts"
        );
        anyhow::ensure!(
            !cli.apply || cli.from.is_some() || cli.layouts.is_some(),
            "Applying a complete pool requires --from or --layouts"
        );
        Ok(Some(cli))
    }
}

#[derive(Debug, PartialEq)]
enum Imported {
    Inserted,
    Refreshed,
    Unchanged,
    Deferred,
}

fn available_name(db: &mut impl GenericClient, s: &Summary) -> Result<String> {
    let mut name = s.name.clone();
    for suffix in 0..100 {
        let taken: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM account_nicknames WHERE lower(nickname)=lower($1) AND account_id<>$2)",
            params![name, s.id],
            |r| r.try_get(0),
        )?;
        if !taken {
            break;
        }
        name = format!(
            "{}{:02}",
            s.name
                .chars()
                .take(crate::identity::MAX_LENGTH - 2)
                .collect::<String>(),
            suffix
        );
        if suffix == 99 {
            return Err(Error::bad("Could not choose a unique bot nickname"));
        }
    }
    Ok(name)
}

// The file checksum covers the exact reviewed state, including dates
// in the simulated construction log. Compare what actually gets installed
// independently of those dates, including positions and individual upgrades.
#[derive(Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct ImportIdentity {
    digest: String,
    caps: [i64; 3],
    rates: [i64; 3],
}

fn review(scene: &Scene, g: &Generated) -> Result<ImportIdentity> {
    let mission = crate::raid::validate_bot(scene, &g.state)?;
    let mut summary = g.summary.clone();
    summary.fingerprint.clear();
    let digest = warzone_shared::save::digest(&serde_json::to_vec(&(&summary, mission))?);
    Ok(ImportIdentity {
        digest,
        caps: summary.caps,
        rates: summary.per_hour,
    })
}

fn import_reviewed(
    db: &mut impl GenericClient,
    g: &Generated,
    reviewed: &ImportIdentity,
    now: i64,
    refresh: bool,
) -> Result<Imported> {
    let s = &g.summary;
    let receipt = serde_json::to_string(reviewed)?;
    db.query_one("SELECT pg_advisory_xact_lock(57241804)", &[])?;
    let existing = db.query_opt(
        "SELECT generator_version,generation_seed,import_identity,resource_caps,
                production_per_hour,production_remainders,updated_ms
         FROM pvp_bots WHERE account_id=$1 FOR UPDATE",
        params![s.id],
    )?;
    if let Some(row) = existing {
        let version: i64 = row.try_get("generator_version")?;
        let seed: &str = row.try_get("generation_seed")?;
        let installed: Option<ImportIdentity> = row
            .try_get::<_, Option<&str>>("import_identity")?
            .map(serde_json::from_str)
            .transpose()?;
        if version == generator::VERSION && seed == s.seed && installed.as_ref() == Some(reviewed) {
            return Ok(Imported::Unchanged);
        }
        if version > generator::VERSION {
            return Err(Error::bad(
                "Refusing to downgrade the installed bot generator",
            ));
        }
        if !refresh {
            return Err(Error::bad(format!(
                "Bot {} already exists with different or unrecorded import terms. Review the bundle and use --refresh to replace it",
                s.id
            )));
        }
        let identity: String = db.query_row(
            "SELECT identity FROM accounts WHERE id=$1",
            params![s.id],
            |r| r.try_get(0),
        )?;
        if identity != format!("bot:{}", s.id) {
            return Err(Error::bad("Refusing to replace a non-bot identity"));
        }
        // Search locks this same bot row before assigning a raid, so a refresh
        // cannot race with a new snapshot or invalidate a reserved loot budget.
        let busy: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM active_raids WHERE defender=$1 OR attacker=$1)
                 OR EXISTS(SELECT 1 FROM pvp_bot_escrows WHERE defender=$1 OR attacker=$1)",
            params![s.id],
            |r| r.try_get(0),
        )?;
        if busy {
            return Ok(Imported::Deferred);
        }
        // Earlier generators could have different garrisons and hence gold
        // caps for the same slot. Base this one-time uplift on the installed
        // cap, independent of recent raids and temporary depletion.
        let mut caps = s.caps;
        let mut state = Cow::Borrowed(&g.state);
        if version < 15 {
            let [gold, _, _]: [i64; 3] = serde_json::from_str(row.try_get("resource_caps")?)?;
            if !(1..i32::MAX as i64).contains(&gold)
                || generator::increased_gold(gold) >= i32::MAX as i64
            {
                return Err(Error::bad("Invalid previous bot gold capacity"));
            }
            caps[0] = generator::increased_gold(gold);
            if caps[0] != s.resources[0] {
                state.to_mut().resources.insert("playMoney".into(), caps[0]);
                state.to_mut().sync_preferences();
            }
        } else {
            // The v15 -> v16 land migration keeps its historical wallet. For
            // later refreshes compare declared terms, since a one-time uplift
            // can leave the actual capacity different from the generated one.
            let (_, mut previous) = wallet_profile(db, &s.id, None)?;
            if previous.seed_sha256 != g.state.seed_sha256 {
                return Err(Error::bad(
                    "Install the bot's scene before refreshing its layout",
                ));
            }
            let mut wallet = Wallet::from_row(&row)?;
            let (prior_caps, prior_rates) = installed
                .as_ref()
                .map_or((wallet.caps, wallet.rates), |i| (i.caps, i.rates));
            if version == generator::VERSION && (prior_caps != s.caps || prior_rates != s.per_hour)
            {
                wallet.produce(&mut previous, now)?;
                for (i, resource) in RESOURCES.into_iter().enumerate() {
                    if prior_caps[i] != s.caps[i] {
                        wallet.caps[i] = s.caps[i];
                    }
                    if prior_rates[i] != s.per_hour[i] {
                        wallet.rates[i] = s.per_hour[i];
                    }
                    if previous.resources[resource] > wallet.caps[i] {
                        // Never destroy an existing balance on a capacity cut.
                        return Ok(Imported::Deferred);
                    }
                }
                db.execute("UPDATE pvp_bots SET resource_caps=$2,production_per_hour=$3,updated_ms=$4,production_remainders=$5 WHERE account_id=$1",
                    params![s.id,serde_json::to_string(&wallet.caps)?,serde_json::to_string(&wallet.rates)?,wallet.updated,serde_json::to_string(&wallet.remainders)?])?;
            }
            for resource in RESOURCES {
                let value = previous
                    .resources
                    .get(resource)
                    .ok_or_else(|| Error::bad("Missing bot wallet balance"))?;
                state.to_mut().resources.insert(resource.into(), *value);
            }
            if let (Some(prior), Some(current)) =
                (previous.systems.as_ref(), state.to_mut().systems.as_mut())
            {
                for key in ["honor", "pvpPassiveWins", "pvpPassiveLosts", "truceUntil"] {
                    if let Some(value) = prior.preferences.get(key) {
                        current.preferences.insert(key.into(), value.clone());
                    }
                }
            }
            state.to_mut().restore_defence_achievement();
            warzone_shared::online::update_league(state.to_mut());
            state.to_mut().sync_preferences();
        }
        let name = available_name(db, s)?;
        db.execute(
            "UPDATE accounts SET base=$2 WHERE id=$1",
            params![s.id, name],
        )?;
        db.execute("INSERT INTO account_nicknames(account_id,nickname) VALUES($1,$2) ON CONFLICT(account_id) DO UPDATE SET nickname=EXCLUDED.nickname",params![s.id,name])?;
        let lookup = ProfileLookup::from(state.as_ref());
        db.execute("UPDATE game_profiles SET revision=revision+1,state=$2,base_level=$3,base_honor=$4,scene_seed=$5,truce_until=$6,
                    view_state=NULL,defence_snapshot=NULL,raid_history=NULL,raid_history_revision=NULL,raid_progress=NULL,raid_progress_floor=NULL WHERE account_id=$1",
            params![s.id,serde_json::to_string(state.as_ref())?,lookup.level,lookup.honor,lookup.seed,lookup.truce_until])?;
        db.execute("UPDATE pvp_bots SET enabled=true,level=$2,slot=$3,generator_version=$4,generation_seed=$5,style=$6,geometry_revision=geometry_revision+1,import_identity=$7 WHERE account_id=$1",
            params![s.id,s.level,i64::from(s.slot),generator::VERSION,s.seed,s.style,receipt])?;
        if version < 15 {
            let rates = generator::production_rates(caps, s.slot);
            db.execute("UPDATE pvp_bots SET resource_caps=$2,production_per_hour=$3,updated_ms=$4,production_remainders='[0,0,0]' WHERE account_id=$1",
                params![s.id,serde_json::to_string(&caps)?,serde_json::to_string(&rates)?,now])?;
        }
        return Ok(Imported::Refreshed);
    }
    let name = available_name(db, s)?;
    let code = warzone_shared::save::digest(s.id.as_bytes());
    db.execute(
        "INSERT INTO accounts(id,identity,base_code,base) VALUES($1,$2,$3,$4)",
        params![s.id, format!("bot:{}", s.id), &code[..16], name],
    )?;
    db.execute(
        "INSERT INTO account_nicknames(account_id,nickname) VALUES($1,$2)",
        params![s.id, name],
    )?;
    let lookup = ProfileLookup::from(&g.state);
    db.execute("INSERT INTO game_profiles(account_id,revision,state,base_level,base_honor,scene_seed,truce_until) VALUES($1,1,$2,$3,$4,$5,$6)",params![s.id,serde_json::to_string(&g.state)?,lookup.level,lookup.honor,lookup.seed,lookup.truce_until])?;
    db.execute("INSERT INTO pvp_bots(account_id,level,slot,generator_version,generation_seed,style,resource_caps,production_per_hour,updated_ms,import_identity) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)",
        params![s.id,s.level,i64::from(s.slot),generator::VERSION,s.seed,s.style,serde_json::to_string(&s.caps)?,serde_json::to_string(&s.per_hour)?,now,receipt])?;
    Ok(Imported::Inserted)
}

// A reviewed refresh replaces complete levels only. Keep the extra v12
// identities and wallets for existing battles, escrow settlement and history.
fn retire_spares(db: &mut impl GenericClient, level: i64) -> Result<u64> {
    Ok(db.execute(
        "UPDATE pvp_bots b SET enabled=false FROM accounts a
         WHERE b.account_id=a.id AND a.identity='bot:' || b.account_id
           AND b.level=$1 AND b.slot >= $2 AND b.generator_version < $3 AND b.enabled
           AND b.account_id='pvp-bot-' || lpad(b.level::text,2,'0') || '-' || lpad(b.slot::text,2,'0')",
        params![level, i64::from(generator::PER_LEVEL), generator::VERSION],
    )?)
}

pub fn run(scene: Scene, seed: &str, cli: Cli) -> anyhow::Result<()> {
    let now = crate::now();
    let mut profiles = Vec::new();
    let mut names = std::collections::BTreeSet::new();
    if let Some(path) = &cli.output {
        std::fs::create_dir_all(path)?;
    }
    if let Some(path) = &cli.from {
        let report: serde_json::Value =
            serde_json::from_slice(&std::fs::read(path.join("manifest.json"))?)?;
        anyhow::ensure!(
            report["generator_version"] == generator::VERSION,
            "Unsupported bot generator version"
        );
        let summaries: Vec<Summary> = serde_json::from_value(report["bots"].clone())?;
        anyhow::ensure!(
            !summaries.is_empty()
                && summaries.len() <= generator::POOL_SIZE
                && report["count"].as_u64() == Some(summaries.len() as u64),
            "Invalid bot manifest size"
        );
        let mut slots = std::collections::BTreeSet::new();
        let mut digests = std::collections::BTreeSet::new();
        for summary in summaries
            .into_iter()
            .filter(|s| cli.levels.contains(&s.level))
        {
            anyhow::ensure!(
                (generator::MIN_LEVEL..=generator::MAX_LEVEL).contains(&summary.level)
                    && summary.slot < generator::PER_LEVEL
                    && summary.id == format!("pvp-bot-{:02}-{:02}", summary.level, summary.slot),
                "Invalid bot manifest identity"
            );
            anyhow::ensure!(
                slots.insert((summary.level, summary.slot))
                    && names.insert(summary.name.to_lowercase())
                    && summary
                        .layout_digest
                        .as_ref()
                        .is_none_or(|d| digests.insert(d.clone())),
                "Duplicate reviewed bot"
            );
            let source = path.join(format!("{}.json", summary.id));
            anyhow::ensure!(
                source.metadata()?.len() <= 16 * 1024 * 1024,
                "Reviewed bot exceeds size limit"
            );
            let mut generated = Generated {
                state: serde_json::from_slice(&std::fs::read(source)?)?,
                summary,
            };
            generator::validate_snapshot(&scene, seed, &generated)
                .map_err(|e| anyhow::anyhow!("{}: {e}", generated.summary.id))?;
            generated
                .state
                .migrate_profile(&scene)
                .map_err(anyhow::Error::msg)?;
            let identity = review(&scene, &generated).map_err(|e| anyhow::anyhow!("{}", e.1))?;
            profiles.push((generated, identity));
        }
        anyhow::ensure!(
            !profiles.is_empty(),
            "No reviewed bots match the requested levels"
        );
        for level in slots
            .iter()
            .map(|s| s.0)
            .collect::<std::collections::BTreeSet<_>>()
        {
            anyhow::ensure!(
                slots.iter().filter(|s| s.0 == level).count() == generator::PER_LEVEL as usize,
                "Each reviewed level must contain all {} slots",
                generator::PER_LEVEL
            );
        }
    } else {
        let (layouts, selected, slots) = if let Some(path) = &cli.layouts {
            let layouts: Vec<generator::Layout> = serde_json::from_slice(&std::fs::read(path)?)?;
            let selected = generator::assign(&layouts).map_err(anyhow::Error::msg)?;
            (layouts, selected, generator::PER_LEVEL)
        } else {
            (Vec::new(), Default::default(), generator::STANDARD_SLOTS)
        };
        for level in cli.levels {
            for slot in 0..slots {
                let layout = selected.get(&(level, slot)).map(|&i| &layouts[i]);
                let generated = generator::generate_layout(&scene, seed, level, slot, now, layout)
                    .map_err(|e| anyhow::anyhow!("Bot {level}/{slot}: {e}"))?;
                anyhow::ensure!(
                    names.insert(generated.summary.name.to_lowercase()),
                    "Duplicate generated nickname"
                );
                // Validate complete raid construction too, including legal landing.
                let identity = review(&scene, &generated)
                    .map_err(|e| anyhow::anyhow!("Bot {level}/{slot} raid: {}", e.1))?;
                generator::validate_snapshot(&scene, seed, &generated)
                    .map_err(anyhow::Error::msg)?;
                if let Some(path) = &cli.output {
                    std::fs::write(
                        path.join(format!("{}.json", generated.summary.id)),
                        serde_json::to_vec(&generated.state)?,
                    )?;
                }
                eprintln!(
                    "Generated {} {}, {}, army {}/{}, {} upgrades",
                    generated.summary.id,
                    generated.summary.name,
                    generated.summary.style,
                    generated.summary.population[0],
                    generated.summary.population[1],
                    generated.summary.upgrades
                );
                profiles.push((generated, identity));
            }
        }
    }
    let mut inserted = 0;
    let mut refreshed = 0;
    let mut retired = 0;
    let mut deferred = Vec::new();
    if cli.apply {
        let pool = crate::db::pool()?;
        let mut db = pool.get()?;
        let mut tx = db.transaction()?;
        tx.query_one("SELECT pg_advisory_xact_lock(57241801)", &[])?;
        tx.batch_execute(crate::db::SCHEMA)?;
        crate::profile::pack::require_ready(&mut tx, seed)?;
        tx.commit()?;
        profiles.sort_by_key(|(g, _)| (g.summary.level, g.summary.slot));
        for group in profiles.chunks_exact(generator::PER_LEVEL as usize) {
            let mut tx = db.transaction()?;
            for (g, identity) in group {
                match import_reviewed(&mut tx, g, identity, now * 1000, cli.refresh)
                    .map_err(|e| anyhow::anyhow!("{}", e.1))?
                {
                    Imported::Inserted => inserted += 1,
                    Imported::Refreshed => refreshed += 1,
                    Imported::Deferred => deferred.push(g.summary.id.clone()),
                    Imported::Unchanged => {}
                }
            }
            if cli.refresh {
                retired += retire_spares(&mut tx, group[0].0.summary.level)
                    .map_err(|e| anyhow::anyhow!("{}", e.1))?;
            }
            tx.commit()?;
        }
    }
    let summaries: Vec<&Summary> = profiles.iter().map(|(g, _)| &g.summary).collect();
    let report = json!({"generator_version":generator::VERSION,"scene_seed":seed,"generated_at":now,"count":profiles.len(),"inserted":inserted,"refreshed":refreshed,"retired":retired,"deferred":deferred,"applied":cli.apply,"bots":summaries});
    if let Some(path) = &cli.output {
        std::fs::write(
            path.join("manifest.json"),
            serde_json::to_vec_pretty(&report)?,
        )?;
    }
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    #[test]
    fn fractional_production_survives_frequent_requests_and_stops_at_capacity() {
        let scene =
            Scene::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/pack")).unwrap();
        let mut state = State::seed(&scene, "wallet".into()).unwrap();
        for r in RESOURCES {
            state.resources.insert(r.into(), 0);
        }
        let mut wallet = Wallet {
            caps: [100, 10, 5],
            rates: [1, 2, 1],
            remainders: [0; 3],
            updated: 0,
        };
        for minute in 1..=60 {
            wallet.produce(&mut state, minute * 60_000).unwrap();
        }
        assert_eq!(RESOURCES.map(|r| state.resources[r]), [1, 2, 1]);
        wallet.produce(&mut state, 30 * 24 * HOUR).unwrap();
        assert_eq!(RESOURCES.map(|r| state.resources[r]), [100, 10, 5]);
        assert_eq!(wallet.remainders, [0; 3]);
    }

    fn test_scene() -> &'static Scene {
        static SCENE: std::sync::OnceLock<Scene> = std::sync::OnceLock::new();
        SCENE.get_or_init(|| {
            Scene::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/pack")).unwrap()
        })
    }

    fn import(
        db: &mut impl GenericClient,
        g: &Generated,
        now: i64,
        refresh: bool,
    ) -> Result<Imported> {
        import_reviewed(db, g, &review(test_scene(), g)?, now, refresh)
    }

    fn insert(db: &mut impl GenericClient, g: &Generated, now: i64) -> Result<bool> {
        Ok(import(db, g, now, false)? == Imported::Inserted)
    }

    fn generated() -> (&'static Scene, Generated) {
        let scene = test_scene();
        (
            scene,
            generator::generate(scene, "bots-test", 5, 0, 1_800_000_000).unwrap(),
        )
    }
    fn attacker(db: &mut impl GenericClient, id: &str, state: &State) {
        db.execute(
            "INSERT INTO accounts(id,identity,base_code) VALUES($1,$1,$1)",
            params![id],
        )
        .unwrap();
        let lookup = ProfileLookup::from(state);
        db.execute("INSERT INTO game_profiles(account_id,revision,state,base_level,base_honor,scene_seed,truce_until) VALUES($1,1,$2,$3,$4,$5,$6)",
            params![id,serde_json::to_string(state).unwrap(),lookup.level,lookup.honor,lookup.seed,lookup.truce_until]).unwrap();
    }
    fn saved(db: &mut impl GenericClient, id: &str) -> (i64, String) {
        db.query_row(
            "SELECT revision,state FROM game_profiles WHERE account_id=$1",
            params![id],
            |r| Ok((r.try_get(0)?, r.try_get(1)?)),
        )
        .unwrap()
    }
    #[test]
    #[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
    fn expand_sixteen_slot_schema_without_replacing_existing_profiles() {
        let (_, g) = generated();
        let mut db = crate::db::test_database();
        assert!(insert(&mut db, &g, 1_800_000_000_000).unwrap());
        let before = saved(&mut db, &g.summary.id);
        db.batch_execute("ALTER TABLE pvp_bots DROP CONSTRAINT pvp_bots_slot_v3, ADD CONSTRAINT pvp_bots_slot_v2 CHECK(slot BETWEEN 0 AND 15)").unwrap();
        let schema = crate::db::SCHEMA.replace("CREATE TABLE", "CREATE TEMP TABLE");
        db.batch_execute(&schema).unwrap();
        db.batch_execute(&schema).unwrap();
        db.execute(
            "UPDATE pvp_bots SET slot=19 WHERE account_id=$1",
            params![g.summary.id],
        )
        .unwrap();
        assert!(
            db.execute(
                "UPDATE pvp_bots SET slot=20 WHERE account_id=$1",
                params![g.summary.id]
            )
            .is_err()
        );
        assert_eq!(before, saved(&mut db, &g.summary.id));
    }
    #[test]
    #[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
    fn refresh_reactivates_the_last_retired_slot_with_full_gold_only_once() {
        let (scene, _) = generated();
        let g = generator::generate(scene, "bots-test", 5, 15, 1_800_000_000).unwrap();
        let mut db = crate::db::test_database();
        let id = &g.summary.id;
        let now = 1_800_000_000_000;
        assert!(insert(&mut db, &g, now).unwrap());
        db.execute(
            "UPDATE pvp_bots SET generator_version=12,enabled=false,resource_caps='[20000,1800,90]' WHERE account_id=$1",
            params![id],
        )
        .unwrap();
        db.execute(
            "UPDATE account_nicknames SET nickname='old bot' WHERE account_id=$1",
            params![id],
        )
        .unwrap();
        let spend = |db: &mut postgres::Client| {
            db.execute(
                "UPDATE game_profiles SET state=jsonb_set(state::jsonb,'{resources,playMoney}','1')::text WHERE account_id=$1",
                params![id],
            )
            .unwrap();
        };
        spend(&mut db);
        assert_eq!(import(&mut db, &g, now, true).unwrap(), Imported::Refreshed);
        assert_eq!(retire_spares(&mut db, 5).unwrap(), 0);
        assert!(candidate(&mut db, id).unwrap());
        let state: State = serde_json::from_str(&saved(&mut db, id).1).unwrap();
        assert_eq!(state.resources["playMoney"], 25_000);
        let row=db.query_one("SELECT n.nickname,b.geometry_revision,g.view_state IS NULL FROM account_nicknames n JOIN pvp_bots b USING(account_id) JOIN game_profiles g USING(account_id) WHERE account_id=$1",params![id]).unwrap();
        assert_eq!(row.get::<_, String>(0), g.summary.name);
        assert_eq!(row.get::<_, i64>(1), 1);
        assert!(row.get::<_, bool>(2));
        let wallet = wallet(&mut db, id).unwrap().unwrap();
        assert_eq!(wallet.caps, [25_000, g.summary.caps[1], g.summary.caps[2]]);
        assert_eq!(wallet.rates, generator::production_rates(wallet.caps, 15));
        spend(&mut db);
        let after = saved(&mut db, id);
        assert_eq!(import(&mut db, &g, now, true).unwrap(), Imported::Unchanged);
        assert_eq!(saved(&mut db, id), after);
    }

    #[test]
    #[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
    fn land_refresh_preserves_installed_capacity_and_partial_wallet() {
        let (_, g) = generated();
        let mut db = crate::db::test_database();
        let id = &g.summary.id;
        let now = 1_800_000_000_000;
        assert!(insert(&mut db, &g, now).unwrap());
        db.execute("UPDATE pvp_bots SET generator_version=15,resource_caps='[20000,1800,90]',production_remainders='[232,40,9]' WHERE account_id=$1",params![id]).unwrap();
        db.execute("UPDATE game_profiles SET state=jsonb_set(state::jsonb,'{resources,playMoney}','17')::text WHERE account_id=$1",params![id]).unwrap();
        let old = wallet(&mut db, id).unwrap().unwrap();
        assert_eq!(
            import(&mut db, &g, now + 3_600_000, true).unwrap(),
            Imported::Refreshed
        );
        let new = wallet(&mut db, id).unwrap().unwrap();
        assert_eq!(new.updated, old.updated);
        assert_eq!(new.rates, old.rates);
        assert_eq!(new.caps, old.caps);
        assert_eq!(new.remainders, old.remainders);
        let state: State = serde_json::from_str(&saved(&mut db, id).1).unwrap();
        assert_eq!(state.resources["playMoney"], 17);
    }

    #[test]
    #[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
    fn same_seed_refresh_pins_the_reviewed_budget_without_replenishing_the_wallet() {
        let (scene, g) = generated();
        let mut db = crate::db::test_database();
        let id = &g.summary.id;
        let now = 1_800_000_000_000;
        let mut earlier = generator::generate(scene, "bots-test", 5, 0, now / 1000 - 3600).unwrap();
        assert_eq!(review(scene, &earlier).unwrap(), review(scene, &g).unwrap());
        earlier.summary.per_hour[0] = 4;
        assert_ne!(earlier.summary.per_hour, g.summary.per_hour);
        assert!(insert(&mut db, &earlier, now).unwrap());
        db.execute(
            "UPDATE pvp_bots SET production_remainders='[232,40,9]' WHERE account_id=$1",
            params![id],
        )
        .unwrap();
        db.execute(
            "UPDATE game_profiles SET state=jsonb_set(jsonb_set(jsonb_set(
                state::jsonb,'{resources,playMoney}','17'),
                '{systems,preferences,honor}','71'),
                '{systems,preferences,pvpPassiveWins}','3')::text WHERE account_id=$1",
            params![id],
        )
        .unwrap();
        let switch = now + HOUR / 2;
        assert!(import(&mut db, &g, switch, false).is_err());
        assert_eq!(
            import(&mut db, &g, switch, true).unwrap(),
            Imported::Refreshed
        );
        let saved_after = saved(&mut db, id);
        let state: State = serde_json::from_str(&saved_after.1).unwrap();
        assert_eq!(state.resources["playMoney"], 19);
        let systems = state.systems.unwrap();
        assert_eq!(systems.integer("honor"), 71);
        assert_eq!(systems.integer("pvpPassiveWins"), 3);
        let budget = wallet(&mut db, id).unwrap().unwrap();
        assert_eq!(budget.updated, switch);
        assert_eq!(budget.remainders[0], 232);
        assert_eq!(budget.rates, g.summary.per_hour);
        assert_eq!(
            import(&mut db, &g, switch + HOUR, true).unwrap(),
            Imported::Unchanged
        );
        assert_eq!(saved_after, saved(&mut db, id));
        assert_eq!(wallet(&mut db, id).unwrap().unwrap().updated, switch);

        earlier.summary.caps[0] = 15;
        assert_eq!(
            import(&mut db, &earlier, switch, true).unwrap(),
            Imported::Deferred
        );
        assert_eq!(saved_after, saved(&mut db, id));
        assert_eq!(wallet(&mut db, id).unwrap().unwrap().caps, budget.caps);
    }

    #[test]
    #[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
    fn refresh_accepts_a_migrated_map_and_upgrades_unmarked_imports_once() {
        let mut scene = test_scene().clone();
        let previous = warzone_shared::save::digest(b"previous");
        let new = warzone_shared::save::digest(b"next");
        scene.provenance["compatible_native_seeds"] = json!([previous]);
        let now = 1_800_000_000_000;
        let g = generator::generate(&scene, &previous, 5, 0, now / 1000).unwrap();
        let id = &g.summary.id;
        let mut db = crate::db::test_database();
        assert!(insert(&mut db, &g, now).unwrap());
        db.batch_execute("ALTER TABLE pg_temp.pvp_bots DROP COLUMN import_identity")
            .unwrap();
        let schema = crate::db::SCHEMA.replace("CREATE TABLE", "CREATE TEMP TABLE");
        db.batch_execute(&schema).unwrap();
        assert!(import(&mut db, &g, now, false).is_err());
        assert_eq!(import(&mut db, &g, now, true).unwrap(), Imported::Refreshed);
        db.batch_execute(&schema).unwrap();
        assert_eq!(import(&mut db, &g, now, true).unwrap(), Imported::Unchanged);

        let next = generator::generate(&scene, &new, 5, 0, now / 1000).unwrap();
        assert_ne!(next.summary.seed, g.summary.seed);
        generator::validate_snapshot(&scene, &new, &next).unwrap();
        assert!(import(&mut db, &next, now, true).is_err());
        // The pack installer updates the save's scene, but keeps the original
        // placement seed until an operator reviews a new set of layouts.
        let mut depleted = g.state.clone();
        for resource in RESOURCES {
            depleted.resources.insert(resource.into(), 1);
        }
        depleted.sync_preferences();
        db.execute(
            "UPDATE game_profiles SET state=$2 WHERE account_id=$1",
            params![id, serde_json::to_string(&depleted).unwrap()],
        )
        .unwrap();
        let mut tx = db.transaction().unwrap();
        tx.batch_execute("SET LOCAL search_path TO pg_temp")
            .unwrap();
        crate::profile::pack::install(&mut tx, &scene, b"previous", &new, now / 1000).unwrap();
        crate::profile::pack::require_ready(&mut tx, &new).unwrap();
        tx.commit().unwrap();
        assert!(import(&mut db, &next, now, false).is_err());
        assert_eq!(
            import(&mut db, &next, now, true).unwrap(),
            Imported::Refreshed
        );
        let after = saved(&mut db, id);
        let state: State = serde_json::from_str(&after.1).unwrap();
        assert_eq!(state.seed_sha256, new);
        assert_eq!(RESOURCES.map(|r| state.resources[r]), [1; 3]);
        assert_eq!(
            import(&mut db, &next, now + HOUR, true).unwrap(),
            Imported::Unchanged
        );
        assert_eq!(saved(&mut db, id), after);
    }

    #[test]
    #[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
    fn seeding_is_idempotent_preserves_players_and_bots_never_take_league_places() {
        let (scene, g) = generated();
        let mut db = crate::db::test_database();
        attacker(&mut db, "human", &g.state);
        let human = saved(&mut db, "human");
        assert!(insert(&mut db, &g, 1_800_000_000_000).unwrap());
        let bot = saved(&mut db, &g.summary.id);
        assert!(!insert(&mut db, &g, 1_900_000_000_000).unwrap());
        assert_eq!(saved(&mut db, &g.summary.id), bot);
        assert_eq!(saved(&mut db, "human"), human);
        assert_eq!(
            crate::seasons::score(&mut db, &g.summary.id, 2_000_000_000, 50_000).unwrap(),
            0
        );
        crate::seasons::score(&mut db, "human", 2_000_000_000, 100).unwrap();
        // Even a stale/injected old weekly score cannot give a bot a rank.
        db.execute(
            "INSERT INTO league_week_scores VALUES(2000000000,$1,999999)",
            params![g.summary.id],
        )
        .unwrap();
        crate::seasons::pin_schedule(&mut db, 2_000_000_000, 2).unwrap();
        let standings =
            crate::raid::standings(&mut db, "human", "bots-test", 2_000_000_000).unwrap();
        assert_eq!(standings.len(), 1);
        assert!(standings[0].own);
        crate::raid::validate_bot(scene, &g.state).unwrap();
    }
    #[test]
    #[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
    fn explicit_refresh_preserves_humans_and_defers_active_battles_and_escrows() {
        let (_, g) = generated();
        let mut db = crate::db::test_database();
        let now = 1_800_000_000_000;
        attacker(&mut db, "human", &g.state);
        let human = saved(&mut db, "human");
        insert(&mut db, &g, now).unwrap();
        db.execute(
            "UPDATE pvp_bots SET generator_version=1,generation_seed='old' WHERE account_id=$1",
            params![g.summary.id],
        )
        .unwrap();
        let old = saved(&mut db, &g.summary.id);
        assert!(import(&mut db, &g, now, false).is_err());
        db.execute("INSERT INTO active_raids(attacker,defender,mission) VALUES('human',$1,'immutable snapshot')",params![g.summary.id]).unwrap();
        assert_eq!(import(&mut db, &g, now, true).unwrap(), Imported::Deferred);
        assert_eq!(saved(&mut db, &g.summary.id), old);
        db.execute("DELETE FROM active_raids WHERE attacker='human'", &[])
            .unwrap();
        db.execute(
            "INSERT INTO pvp_bot_escrows VALUES('human',$1,'[1,0,0]')",
            params![g.summary.id],
        )
        .unwrap();
        assert_eq!(import(&mut db, &g, now, true).unwrap(), Imported::Deferred);
        db.execute("DELETE FROM pvp_bot_escrows WHERE attacker='human'", &[])
            .unwrap();
        {
            let mut tx = db.transaction().unwrap();
            assert_eq!(import(&mut tx, &g, now, true).unwrap(), Imported::Refreshed);
            tx.rollback().unwrap();
        }
        assert_eq!(saved(&mut db, &g.summary.id), old);
        assert_eq!(import(&mut db, &g, now, true).unwrap(), Imported::Refreshed);
        assert_eq!(saved(&mut db, &g.summary.id).0, old.0 + 1);
        assert_eq!(import(&mut db, &g, now, true).unwrap(), Imported::Unchanged);
        assert_eq!(saved(&mut db, "human"), human);
        db.execute(
            "UPDATE pvp_bots SET generator_version=1,generation_seed='old' WHERE account_id=$1",
            params![g.summary.id],
        )
        .unwrap();
        db.execute(
            "UPDATE accounts SET identity='tg:12345' WHERE id=$1",
            params![g.summary.id],
        )
        .unwrap();
        assert!(import(&mut db, &g, now, true).is_err());
    }
    #[test]
    #[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
    fn stale_bot_reservation_retries_without_touching_the_wallet() {
        let (scene, g) = generated();
        let mut db = crate::db::test_database();
        let now = 1_800_000_000_000;
        insert(&mut db, &g, now).unwrap();
        let id = &g.summary.id;
        let initial = saved(&mut db, id);
        let mut tx = db.transaction().unwrap();
        let found = crate::raid::find_timed(
            scene,
            "bots-test",
            &mut tx,
            crate::raid::Search {
                account: "visitor",
                player: (&g.state).into(),
                skip: None,
                now,
            },
            &Default::default(),
            &mut Default::default(),
        )
        .unwrap();
        assert!(found.bot.is_some());
        // Change xmin only. A matching external revision alone is insufficient.
        tx.execute(
            "UPDATE game_profiles SET state=state WHERE account_id=$1",
            params![id],
        )
        .unwrap();
        let err = wallet_profile(&mut tx, id, found.bot).unwrap_err();
        assert_eq!(err.0, Error::retry().0);
        tx.rollback().unwrap();
        assert_eq!(saved(&mut db, id), initial);
    }

    #[test]
    #[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
    fn bot_loot_escrows_conserve_resources_across_previews_partial_loot_and_rollback() {
        let (scene, g) = generated();
        let mut db = crate::db::test_database();
        let now = 1_800_000_000_000;
        insert(&mut db, &g, now).unwrap();
        // A truce keeps the humans out of each other's preview pool.
        let mut human = g.state.clone();
        human
            .systems
            .as_mut()
            .unwrap()
            .set("truceUntil".into(), now / 1000 + 3600);
        for id in ["a", "b", "c"] {
            attacker(&mut db, id, &human);
        }
        let initial = saved(&mut db, &g.summary.id);
        let mut reserved = Vec::new();
        let cache = crate::raid::DefenceCache::default();
        for id in ["a", "b"] {
            let mut tx = db.transaction().unwrap();
            let found = crate::raid::find_timed(
                scene,
                "bots-test",
                &mut tx,
                crate::raid::Search {
                    account: id,
                    player: (&human).into(),
                    skip: None,
                    now,
                },
                &cache,
                &mut Default::default(),
            )
            .unwrap();
            let (defender, mission) = (found.target, found.mission);
            assert_eq!(defender, g.summary.id);
            // Only the first search decoded a full profile. The second must
            // read the updated wallet despite hitting the same geometry.
            assert_eq!(found.bot.is_some(), id == "a");
            let mut ctx = scene.clone();
            crate::raid::prepare_rules(&mut ctx, Some(&mission)).unwrap();
            let opened = human
                .mission_apply_with_entropy(
                    &ctx,
                    &warzone_shared::mission::Command::Open(warzone_shared::online::RAID.into()),
                    now / 1000,
                    || Ok(53),
                )
                .unwrap()
                .0;
            reserve(&mut tx, id, &defender, &mission, &opened, now, found.bot).unwrap();
            reserved.push(
                opened
                    .mission
                    .unwrap()
                    .battle
                    .pvp
                    .unwrap()
                    .loot
                    .iter()
                    .fold([0i64; 3], |mut sum, l| {
                        for (total, contents) in sum.iter_mut().zip(l.contents) {
                            *total += i64::from(contents);
                        }
                        sum
                    }),
            );
            tx.commit().unwrap();
        }
        let after: State = serde_json::from_str(&saved(&mut db, &g.summary.id).1).unwrap();
        for (i, k) in RESOURCES.into_iter().enumerate() {
            assert_eq!(
                after.resources[k] + reserved[0][i] + reserved[1][i],
                g.state.resources[k]
            );
        }
        let before = saved(&mut db, &g.summary.id);
        {
            let mut tx = db.transaction().unwrap();
            release_preview(&mut tx, "a", now).unwrap();
        }
        assert_eq!(saved(&mut db, &g.summary.id), before);
        release_preview(&mut db, "a", now).unwrap();
        let (revision, raw) = saved(&mut db, &g.summary.id);
        let mut target: State = serde_json::from_str(&raw).unwrap();
        let stolen = reserved[1].map(|n| (n / 2) as i32);
        {
            let mut tx = db.transaction().unwrap();
            refund(&mut tx, "b", &g.summary.id, &mut target, stolen, now).unwrap();
            crate::profile::write_state(&mut tx, &g.summary.id, revision as u64 + 1, &target)
                .unwrap();
            tx.commit().unwrap();
        }
        for (i, k) in RESOURCES.into_iter().enumerate() {
            assert_eq!(
                target.resources[k] + i64::from(stolen[i]),
                g.state.resources[k]
            );
        }
        assert_ne!(saved(&mut db, &g.summary.id), initial);
        assert_eq!(
            db.query_row("SELECT count(*) FROM pvp_bot_escrows", &[], |r| r
                .try_get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
}
