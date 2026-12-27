// The arena processes many missions on the same thread. Prepare the new
// terrain before the native defender clones Config, and drop the previous
// mission's buffers. This is intentionally local to the offline controller.
fn install_raid_mission(config: &mut Config, name: &str, mission: Mission) {
    config.missions.insert(name.to_owned(), mission.into());
    config.lab_terrain.take();
    config.lab_boards = None;
    if config.lab_rollout && name == crate::online::RAID {
        Battle::raid_terrain(config, &config.missions[name]);
        config.lab_boards = Some(Default::default());
    }
}

type SearchBoards = std::sync::Arc<std::sync::Mutex<Vec<Battle>>>;

// A live child exclusively owns its board. Only discarded children return
// storage. Neither search statistics nor repetition state cross transitions.
#[derive(Clone)]
struct SearchBoard {
    board: Option<Battle>,
    storage: Option<SearchBoards>,
    recorded: std::cell::OnceCell<RaidPositionKey>,
}

impl From<Battle> for SearchBoard {
    fn from(board: Battle) -> Self {
        Self {
            board: Some(board),
            storage: None,
            recorded: Default::default(),
        }
    }
}

impl std::ops::Deref for SearchBoard {
    type Target = Battle;
    fn deref(&self) -> &Battle {
        self.board.as_ref().unwrap()
    }
}
impl std::ops::DerefMut for SearchBoard {
    fn deref_mut(&mut self) -> &mut Battle {
        self.recorded.take();
        self.board.as_mut().unwrap()
    }
}

impl Drop for SearchBoard {
    fn drop(&mut self) {
        if let Some(storage) = &self.storage
            && let Ok(mut free) = storage.try_lock()
            && free.len() < 64
            && self.units.capacity() <= 512
        {
            free.push(self.board.take().unwrap());
        }
    }
}

impl SearchBoard {
    fn copy(config: &Config, source: &Battle) -> Self {
        let Some(storage) = &config.lab_boards else {
            return source.clone().into();
        };
        let spare = storage.try_lock().ok().and_then(|mut free| free.pop());
        let board = match spare {
            None => source.clone(),
            Some(mut dest) => {
                Self::overwrite(&mut dest, source);
                dest
            }
        };
        Self {
            board: Some(board),
            storage: Some(storage.clone()),
            recorded: Default::default(),
        }
    }

    fn overwrite(dest: &mut Battle, source: &Battle) {
        // Exhaustive patterns force new fields into this copy. Derived Clone
        // alone would discard the backing allocations for every unit string.
        macro_rules! copy_fields {
            ($kind:ident, $dest:ident, $source:ident, [$($skip:ident),*], $($name:ident),+ $(,)?) => {{
                let $kind { $($skip: _,)* $($name),+ } = $source;
                $($dest.$name.clone_from($name);)+
            }};
        }
        copy_fields!(
            Battle,
            dest,
            source,
            [units],
            unit_balance_v2,
            unit_balance_v3,
            unit_balance_v4,
            unit_balance_v5,
            vehicle_skills,
            maneuver_after_shot,
            maneuver,
            maneuver_queue,
            artillery_blind,
            pvp,
            tutorial,
            camera_request,
            story,
            mission,
            phase,
            result,
            puzzle_result,
            energy,
            roster,
            triggers,
            log,
            queue,
            pending_deaths,
            route_shortest,
            visuals,
            campaign_reinforcements,
            lab_played,
            raid_defence_report,
        );
        dest.units.truncate(source.units.len());
        let existing = dest.units.len();
        for (out, unit) in dest.units.iter_mut().zip(&source.units) {
            copy_fields!(
                Unit,
                out,
                unit,
                [],
                uid,
                id,
                kind,
                x,
                y,
                direction,
                fraction,
                w,
                h,
                hp,
                hp_max,
                attack,
                distance,
                artillery_blind,
                speed,
                ability,
                heavy,
                enemy,
                own,
                mode,
                zone,
                target,
                appropriate,
                damaged,
                profile,
                pending,
                by_trigger,
            );
        }
        dest.units.extend_from_slice(&source.units[existing..]);
    }
}
