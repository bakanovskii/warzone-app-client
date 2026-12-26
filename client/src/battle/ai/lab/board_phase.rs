// Extended BoardTeacher wire format. Only a worker advertising this exact
// version receives these fields. The original observation and order are intact.
const PHASE_TEACHER_SCHEMA: &str = "raid-attack-phase-v1";

#[derive(Serialize)]
struct PhaseTeacherInput<'a> {
    #[serde(flatten)]
    input: &'a BoardTeacherInput,
    schema: &'static str,
    side: SelfPlaySide,
    phase: &'static str,
    // These are one-based slots in input.units, never persistent user IDs.
    // The active shooter is separate from the remaining queue. A trapped
    // vehicle can regain a legal exit after another vehicle moves.
    active: usize,
    queue: Vec<usize>,
    energy: i32,
    cost: Vec<u8>,
    vehicle_skills: bool,
    maneuver_after_shot: bool,
    // Minimum fire distance, current travel limit, Hyena, piercing tank.
    mechanics: Vec<[i32; 4]>,
}

fn phase_teacher_input<'a>(
    config: &Config,
    battle: &Battle,
    side: SelfPlaySide,
    input: &'a BoardTeacherInput,
) -> Result<PhaseTeacherInput<'a>, String> {
    if battle.phase != "battle"
        || battle.result.is_some()
        || !battle.queue.is_empty()
        || battle.pvp.as_ref().is_some_and(|p| !p.messages.is_empty())
        || input.units.len() != battle.units.len()
        || input.globals[0] != f32::from(side == SelfPlaySide::Attack)
    {
        return Err("Expected a settled battle decision for the phase teacher".into());
    }
    battle.validate_maneuver(config)?;
    let slot = |uid: &str| {
        battle
            .index(uid)
            .map(|i| i + 1)
            .ok_or("Unknown maneuver slot")
    };
    let active = battle.maneuvering().map(slot).transpose()?.unwrap_or(0);
    let queue = battle
        .maneuver_queue
        .iter()
        .map(|uid| slot(uid))
        .collect::<Result<Vec<_>, _>>()?;
    let attack = side == SelfPlaySide::Attack;
    if active != 0 && !attack {
        return Err("Defence cannot act during a maneuver".into());
    }
    let mut cost = Vec::with_capacity(input.actions.len());
    // Use the supplied menu. In particular value-only queries can be empty
    // and older positions do not necessarily allow every action kind.
    for &[kind, actor, ..] in &input.actions {
        if active != 0 && !(kind == 0 || kind == 2 && actor as usize == active)
            || kind == 1 && (!attack || !battle.pvp_can_finish())
        {
            return Err("Command unavailable in this decision phase".into());
        }
        cost.push(u8::from(attack && active == 0 && kind != 1));
    }
    let mechanics = battle
        .units
        .iter()
        .map(|u| {
            [
                u.min_distance(),
                battle.travel_limit(u),
                i32::from(crate::balance::hyena(u.id)),
                i32::from(battle.vehicle_skills && u.id == TANK),
            ]
        })
        .collect();
    Ok(PhaseTeacherInput {
        input,
        schema: PHASE_TEACHER_SCHEMA,
        side,
        phase: if active == 0 { "regular" } else { "maneuver" },
        active,
        queue,
        energy: battle.energy,
        cost,
        vehicle_skills: battle.vehicle_skills,
        maneuver_after_shot: battle.maneuver_after_shot,
        mechanics,
    })
}
