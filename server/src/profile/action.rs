//! Phases of one profile transaction. Only the final response commits writes.
//! The caller owns retry decisions and schedules previews after the commit.
use super::*;
use postgres::Transaction;

pub(super) fn lock_profiles(
    tx: &mut Transaction<'_>,
    account: &str,
    started: Instant,
    can_isolate: bool,
) -> Result<(Option<String>, bool)> {
    // A raid may change the defending profile when it finishes. Take both
    // account locks in a stable order, including when players raid each other.
    let defender = raid::current_defender(tx, account)?;
    let isolated_turn = can_isolate && defender.is_some();
    if let Some(defender) = defender.as_deref().filter(|_| !isolated_turn) {
        let mut accounts = [account, defender];
        accounts.sort_unstable();
        for id in accounts {
            crate::db::lock_for_request(tx, id, started)?;
        }
    } else {
        crate::db::lock_for_request(tx, account, started)?;
    }
    if raid::current_defender(tx, account)? != defender {
        return Err(Error::retry());
    }
    Ok((defender, isolated_turn))
}

impl PreparedCombat {
    /// An optimistic turn belongs to exactly one profile and raid snapshot.
    pub(super) fn take_profile(
        &mut self,
        tx: &mut Transaction<'_>,
        account: &str,
        revision: u64,
    ) -> Result<StoredProfile> {
        let row = tx
            .query_opt(
                "SELECT p.xmin::text::bigint,a.xmin::text::bigint
             FROM game_profiles p JOIN active_raids a ON a.attacker=p.account_id
             WHERE p.account_id=$1 AND p.revision=$2",
                params![account, i64::try_from(revision).map_err(Error::internal)?],
            )?
            .ok_or_else(Error::retry)?;
        if (row.try_get::<_, i64>(0)?, row.try_get::<_, i64>(1)?) != self.versions {
            return Err(Error::retry());
        }
        self.profile.take().ok_or_else(Error::retry)
    }
}

pub(super) fn validates_transition(operation: &Operation) -> bool {
    // These mutators validate the transition from the server-owned state.
    // ClaimDaily checks the entire paid profile inside daily::claim. ReadDaily
    // only writes a receipt and still needs the fallback check below.
    matches!(
        operation,
        Operation::Mission(_)
            | Operation::Gather(..)
            | Operation::CollectWithLoss(_)
            | Operation::Production(_)
            | Operation::Workshop(_)
            | Operation::Research(_)
            | Operation::Speedup(_)
            | Operation::PlaceTrained(..)
            | Operation::StartWithShortfall(_)
            | Operation::Layout(_)
            | Operation::ToggleAudio(_)
            | Operation::Repair(_)
            | Operation::RecoverUnit(_)
            | Operation::RecoverUnitWithShortfall(..)
            | Operation::RecoverFromTraining(_)
            | Operation::DiscardWound(_)
            | Operation::ClearObstacle(_)
            | Operation::FinishConstruction(_)
            | Operation::BuyBuilding(..)
            | Operation::BuyDecoration(..)
            | Operation::CancelProcess(_)
            | Operation::BuyLand(..)
            | Operation::Upgrade(_)
            | Operation::BuyUpgrade(..)
            | Operation::UnlockRecipe(..)
            | Operation::UnlockShop(_)
            | Operation::BuyMaterial(_)
            | Operation::BuyResearch(..)
            | Operation::UnlockResearch(..)
            | Operation::ClaimQuest(_)
            | Operation::ClaimDaily(_)
            | Operation::ClaimAchievement(..)
            | Operation::BuySpecial(_)
            | Operation::Truce { .. }
            | Operation::UseEnergyCan(_)
            | Operation::Bank(_)
            | Operation::Demolish(_)
            | Operation::SetBuildingTimersHidden(_)
            | Operation::SetUnitTimersHidden(_)
            | Operation::Language(_)
            | Operation::BeginQuestStory(_)
            | Operation::AdvanceQuestStory
            | Operation::PickupBonus(_)
            | Operation::Settle(_)
    )
}

pub(super) struct ProfileAction<'a> {
    pub app: &'a App,
    pub account: &'a str,
    pub request: &'a Request,
    pub command_receipt: Option<&'a CommandReceipt<'a>>,
    pub revision: u64,
    pub now_ms: i64,
}

impl ProfileAction<'_> {
    /// Both profile views and no-op commands may deliver rewards. Their
    /// revision, delta and retry receipt must all describe that same delivery.
    pub(super) fn commit_status(
        &self,
        mut tx: Transaction<'_>,
        scene: &Scene,
        mut current: GameState,
        timing: &mut ActionTiming,
    ) -> Result<ActionResult> {
        let Self {
            app,
            account,
            request,
            command_receipt,
            mut revision,
            now_ms,
        } = *self;
        let before_actions = current.revision;
        let acknowledging_award = matches!(request.operation, Operation::AcknowledgeAward(_));
        let season_end = seasons::active(&mut tx)?;
        let view_started = Instant::now();
        if let Operation::AcknowledgeAward(id) = request.operation {
            tx.execute(
                "DELETE FROM league_notices WHERE id=$1 AND account_id=$2",
                params![id, account],
            )?;
        }
        let ViewData {
            defences,
            standings,
            friends,
            visit,
            replay,
        } = view_data(
            app,
            &mut tx,
            account,
            &request.operation,
            season_end,
            now_ms,
            timing,
        )?;
        let delta_base = request.delta.map(|_| (revision, current.clone()));
        let changed = visit.is_none()
            && replay.is_none()
            && deliver_rewards(app, &mut tx, scene, account, &mut current, now_ms / 1000)?;
        if changed {
            current.validate(scene).map_err(Error::internal)?;
            revision += 1;
            (timing.save_json, timing.pg_write) =
                write_state(&mut tx, account, revision, &current)?;
        }
        let state = raid::with_status(&mut tx, account, current, season_end)?;
        let award = notice_at_base(&mut tx, account, &state)?;
        timing.finalize = view_started.elapsed();
        ActionResult::commit(
            tx,
            account,
            command_receipt,
            timing,
            before_actions,
            PendingUpdate {
                update: Update {
                    revision,
                    state,
                    now_ms,
                    changed: changed || acknowledging_award,
                    message: String::new(),
                    visuals: vec![],
                    raid: None,
                    defences,
                    standings,
                    friends,
                    visit,
                    replay,
                    award,
                },
                base: delta_base,
                mission: None,
                passive_status: true,
            },
        )
    }

    pub(super) fn opponent(
        &self,
        tx: &mut Transaction<'_>,
        scene: &Scene,
        current: &GameState,
        previous: Option<(String, Mission)>,
        skip: Option<&str>,
        timing: &mut ActionTiming,
    ) -> Result<Opponent> {
        let Self {
            app,
            account,
            request,
            revision,
            now_ms,
            ..
        } = *self;
        let mut reservation = None;
        let active = if let Operation::Revenge(result) = request.operation {
            Some(raid::revenge(tx, account, current, result, now_ms)?)
        } else if skip.is_some() || matches!(request.operation, Operation::FindOpponent) {
            if let Some(prepared) = app
                .raid_previews
                .take(tx, account, revision, skip, now_ms)?
            {
                timing.preview_hit = true;
                Some(prepared)
            } else {
                let found = raid::find_timed(
                    scene,
                    &app.seed,
                    tx,
                    raid::Search {
                        account,
                        player: current.into(),
                        skip,
                        now: now_ms,
                    },
                    &app.raid_defences,
                    &mut timing.search,
                )?;
                reservation = found.bot;
                Some((found.target, found.mission))
            }
        } else {
            previous
        };
        Ok(Opponent {
            active,
            reservation,
        })
    }

    pub(super) fn settle_raid(
        &self,
        tx: &mut Transaction<'_>,
        scene: &Scene,
        current: &GameState,
        state: &mut GameState,
        defender: &str,
        mission: &Mission,
    ) -> Result<Settlement> {
        let Self {
            app,
            account,
            now_ms,
            ..
        } = *self;
        let actor = daily::Player::new(account, app.test);
        let recovery = mission.opponent.as_ref().and_then(|op| op.recovery);
        let end = seasons::for_points(tx, clock() / 1000)?;
        let mut message = None;
        let result = if let Some(refund) = recovery {
            let result = raid::settle_recovery(tx, account, defender, state, refund, now_ms)?;
            if state.mission.as_ref().unwrap().battle.result.as_deref() == Some("win") {
                let [gold, fuel, iron] = refund;
                message = Some(if state.language_id() == 1 {
                    format!(
                        api_text!(ru, revenge.refund),
                        gold = gold,
                        fuel = fuel,
                        iron = iron
                    )
                } else {
                    format!(
                        api_text!(en, revenge.refund),
                        gold = gold,
                        fuel = fuel,
                        iron = iron
                    )
                });
            }
            result
        } else {
            raid::settle(
                tx,
                scene,
                state,
                mission,
                raid::Settlement {
                    attacker: account,
                    defender,
                    now_ms,
                    season_end_seconds: end,
                },
            )?
        };
        tx.execute(
            "UPDATE active_raids SET protected_until_ms=0 WHERE attacker=$1",
            params![account],
        )?;
        let honor = |profile: &GameState| crate::db::ProfileLookup::from(profile).honor;
        raid::replay::finish(tx, account, result, honor(state) - honor(current))?;
        let started = Instant::now();
        daily::finish(tx, scene, actor, state, mission, result, now_ms / 1000)?;
        Ok(Settlement {
            season_end: end,
            refund: message,
            daily_finish: started.elapsed(),
        })
    }

    pub(super) fn persist(
        &self,
        tx: &mut Transaction<'_>,
        current: &GameState,
        state: &mut GameState,
        history: Option<journal::Boundary>,
        progress_floor: Option<usize>,
        ongoing_turn: bool,
    ) -> Result<journal::Checkpoint> {
        let Self {
            request,
            account,
            revision,
            ..
        } = *self;
        // Keep the normal reward, raid and status paths for setup and dialogue.
        // Only the storage format can be shared with a combat turn. The journal
        // falls back to a checkpoint on base edits, old receipt edits or a long tail.
        let campaign_progress = matches!(
            request.operation,
            Operation::StartMission(_)
                | Operation::Mission(Command::Open(_) | Command::AdvanceDialogue | Command::Start)
        ) && state
            .mission
            .as_ref()
            .is_some_and(|m| m.battle.mission != RAID && m.battle.result.is_none());
        let saved_progress = if ongoing_turn || campaign_progress {
            journal::write_progress(tx, account, revision + 1, current, state, progress_floor)?
        } else {
            None
        };
        let checkpoint = if let Some(written) = saved_progress {
            journal::Checkpoint {
                timing: written,
                history,
            }
        } else {
            journal::write(tx, account, revision + 1, current, state, history)?
        };
        Ok(checkpoint)
    }
}
pub(super) struct Opponent {
    pub active: Option<(String, Mission)>,
    pub reservation: Option<Box<crate::bots::ReservationSource>>,
}
pub(super) struct Settlement {
    pub season_end: i64,
    pub refund: Option<String>,
    pub daily_finish: Duration,
}
