#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LabSuite {
    #[default]
    Legacy,
    Train,
    Validation,
    Pressure,
    Blind,
    Stress,
    Curriculum,
    Expanded,
    Matchups,
    Mixed,
    Varied,
    Arena,
    ArenaMixed,
    Dense,
    Garrison,
    FullGarrison,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LabScenario {
    #[default]
    Standard,
    Crossfire,
    Headquarters,
    Flank,
    Duel,
    Switchback,
    Breach,
    Salient,
    Screen,
    Strongpoint,
    Puzzle(LabPuzzleId),
}

impl std::str::FromStr for LabScenario {
    type Err = String;

    fn from_str(name: &str) -> Result<Self, Self::Err> {
        match name {
            "standard" => Ok(Self::Standard),
            "crossfire" => Ok(Self::Crossfire),
            "headquarters" => Ok(Self::Headquarters),
            "flank" => Ok(Self::Flank),
            "duel" => Ok(Self::Duel),
            "switchback" => Ok(Self::Switchback),
            "breach" => Ok(Self::Breach),
            "salient" => Ok(Self::Salient),
            "screen" => Ok(Self::Screen),
            "strongpoint" => Ok(Self::Strongpoint),
            name if let Some(i) = lab_puzzles().iter().position(|p| p.id == name) => Ok(Self::Puzzle(LabPuzzleId(i))),
            _ => Err(
                "Unknown scenario. See --ai-puzzle list or choose standard, crossfire, headquarters, flank, duel, switchback, breach, salient, screen or strongpoint for --ai-scenario".into(),
            ),
        }
    }
}

impl LabScenario {
    fn setup(self) -> (LabLayout, usize, Option<&'static str>) {
        match self {
            Self::Puzzle(i) => (LabLayout::Open, 0, Some(&lab_puzzles()[i.0].id)),
            Self::Standard => (LabLayout::Open, 0, None),
            Self::Crossfire => (LabLayout::TwoLanes, 0, Some("Перекрёстный огонь")),
            Self::Headquarters => (LabLayout::Courtyard, 2, Some("Давление на штаб")),
            Self::Flank => (LabLayout::Gate, 3, Some("Обход ворот")),
            Self::Duel => (LabLayout::Open, 0, Some("Дуэль")),
            Self::Switchback => (LabLayout::Switchback, 3, Some("Два поворота")),
            Self::Breach => (LabLayout::Breach, 3, Some("Прорыв")),
            Self::Salient => (LabLayout::Salient, 2, Some("Выступ")),
            Self::Screen => (LabLayout::Screen, 2, Some("Прикрытие")),
            Self::Strongpoint => (LabLayout::Strongpoint, 3, Some("Опорный пункт")),
        }
    }

    fn default_objective(self) -> Option<LabObjective> {
        match self {
            Self::Puzzle(i) => Some(lab_puzzles()[i.0].objective()),
            Self::Duel | Self::Screen => Some(LabObjective::Elimination),
            Self::Strongpoint => Some(LabObjective::Raid),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LabObjective {
    Headquarters,
    Raid,
    Elimination,
    Pvp,
}

impl std::str::FromStr for LabObjective {
    type Err = String;

    fn from_str(mode: &str) -> Result<Self, Self::Err> {
        match mode {
            "headquarters" => Ok(Self::Headquarters),
            "raid" => Ok(Self::Raid),
            "elimination" => Ok(Self::Elimination),
            "pvp" => Ok(Self::Pvp),
            _ => Err("Choose headquarters, raid, elimination or pvp".into()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum LabVictory {
    Headquarters,
    Garrison,
}

impl LabObjective {
    fn title(self) -> &'static str {
        match self {
            Self::Headquarters => "Захват штаба",
            Self::Raid => "Рейд",
            Self::Elimination => "Уничтожение",
            Self::Pvp => "Звёзды PvP",
        }
    }

    fn prepare(self, mission: &mut Mission) {
        if self == Self::Elimination {
            mission
                .entities
                .retain(|entity| (2000..3000).contains(&entity.id) || entity.id == 3002);
        }
    }

    fn finish(self, battle: &mut Battle) -> Result<Option<LabVictory>, String> {
        if self == Self::Pvp || battle.phase != "battle" || battle.own().is_empty() {
            return Ok(None);
        }
        if self != Self::Elimination
            && battle.pvp_score().is_some_and(|score| score.headquarters)
            && (battle.result.as_deref() == Some("win") || battle.finish_pvp()?)
        {
            return Ok(Some(LabVictory::Headquarters));
        }
        if battle.result.is_none() && self.garrison_defeated(battle) {
            battle.result = Some("win".into());
            return Ok(Some(LabVictory::Garrison));
        }
        Ok(None)
    }

    fn garrison_defeated(self, battle: &Battle) -> bool {
        if matches!(self, Self::Headquarters | Self::Pvp) {
            return false;
        }
        let (troops, turrets) = battle.attackers();
        troops.is_empty() && (self == Self::Elimination || turrets.is_empty())
    }
}

impl Battle {
    pub(super) fn finish_lab_objective(&mut self, objective: LabObjective) -> Result<(), String> {
        objective.finish(self).map(|_| ())
    }

    pub(super) fn lab_victory_without_star(&self, c: &Config) -> bool {
        self.mission == crate::online::RAID
            && self.phase == "battle"
            && !self.own().is_empty()
            && c.lab_objective
                .is_some_and(|objective| objective.garrison_defeated(self))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum LabLayout {
    Open,
    Gate,
    TwoLanes,
    Courtyard,
    Coast,
    Offset,
    Switchback,
    Wide,
    Breach,
    Salient,
    Screen,
    Strongpoint,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
enum LabAttacker {
    Legacy,
    HeadquartersRush,
    FrontlineRush,
    FocusFire,
    Skirmish,
    Analyst,
}

impl LabSuite {
    fn varied_armies(self) -> bool {
        matches!(
            self,
            Self::Stress
                | Self::Curriculum
                | Self::Expanded
                | Self::Matchups
                | Self::Mixed
                | Self::Varied
                | Self::Arena
                | Self::ArenaMixed
                | Self::Dense
                | Self::Garrison
                | Self::FullGarrison
        )
    }

    fn restricts_battlefield(self) -> bool {
        matches!(self, Self::Arena | Self::ArenaMixed)
    }

    fn scenario(self, number: usize) -> (LabLayout, LabAttacker, usize) {
        const ATTACKERS: [LabAttacker; 3] = [
            LabAttacker::HeadquartersRush,
            LabAttacker::FocusFire,
            LabAttacker::Skirmish,
        ];
        let layouts: &[_] = match self {
            Self::Legacy => return (LabLayout::Open, LabAttacker::Legacy, number),
            Self::Train | Self::Curriculum => {
                &[LabLayout::Open, LabLayout::Gate, LabLayout::TwoLanes]
            }
            Self::Expanded | Self::Matchups | Self::Varied | Self::Arena => &[
                LabLayout::Open,
                LabLayout::Gate,
                LabLayout::TwoLanes,
                LabLayout::Breach,
                LabLayout::Salient,
            ],
            Self::Validation => &[LabLayout::Courtyard, LabLayout::Coast],
            Self::Mixed | Self::ArenaMixed | Self::Dense | Self::Garrison | Self::FullGarrison => {
                &[
                    LabLayout::Courtyard,
                    LabLayout::Coast,
                    LabLayout::Switchback,
                    LabLayout::Wide,
                ]
            }
            Self::Pressure => {
                let layouts = [LabLayout::Courtyard, LabLayout::Coast, LabLayout::Offset];
                return (
                    layouts[number % layouts.len()],
                    LabAttacker::Analyst,
                    number / layouts.len(),
                );
            }
            Self::Blind => {
                let layouts = [LabLayout::Switchback, LabLayout::Wide];
                let attackers = [
                    LabAttacker::HeadquartersRush,
                    LabAttacker::FocusFire,
                    LabAttacker::Skirmish,
                    LabAttacker::Analyst,
                ];
                return (
                    layouts[number % layouts.len()],
                    attackers[number / layouts.len() % attackers.len()],
                    number / (layouts.len() * attackers.len()),
                );
            }
            Self::Stress => {
                let layouts = [LabLayout::Breach, LabLayout::Salient];
                let attackers = [
                    LabAttacker::FocusFire,
                    LabAttacker::Skirmish,
                    LabAttacker::Analyst,
                ];
                return (
                    layouts[number % layouts.len()],
                    attackers[number / layouts.len() % attackers.len()],
                    number / (layouts.len() * attackers.len()),
                );
            }
        };
        (
            layouts[number % layouts.len()],
            ATTACKERS[number / layouts.len() % ATTACKERS.len()],
            number / (layouts.len() * ATTACKERS.len()),
        )
    }
}

impl LabLayout {
    fn restrict(mission: &mut Mission, origin: [i32; 2], size: [i32; 2]) {
        mission.fog = [origin[0] + OFFSET, origin[1] + OFFSET, size[0], size[1]];
        let [x, y, w, h] = mission.fog;
        mission
            .map_data
            .retain(|&[tx, ty, _]| (x..x + w).contains(&tx) && (y..y + h).contains(&ty));
    }

    fn apply(self, mission: &mut Mission) {
        if let Some((origin, size)) = match self {
            Self::Screen => Some(([43, 43], [16, 11])),
            Self::Strongpoint => Some(([43, 42], [20, 12])),
            _ => None,
        } {
            Self::restrict(mission, origin, size);
        }
        // The first three entities are the headquarters and utility buildings,
        // followed by the four seed-selected defenders.
        let (positions, extra): (&[_; 7], &[_]) = match self {
            Self::Open => return,
            Self::Gate => (
                &[
                    [59, 48],
                    [55, 43],
                    [56, 52],
                    [51, 46],
                    [55, 46],
                    [55, 50],
                    [51, 50],
                ],
                &[
                    (3002, 52, 43),
                    (3002, 52, 44),
                    (3002, 52, 45),
                    (3002, 52, 46),
                    (3002, 52, 50),
                    (3002, 52, 51),
                    (3002, 52, 52),
                    (3002, 52, 53),
                    (1021, 56, 48),
                ],
            ),
            Self::TwoLanes => (
                &[
                    [62, 48],
                    [55, 43],
                    [55, 52],
                    [52, 44],
                    [56, 45],
                    [56, 51],
                    [52, 52],
                ],
                &[(1006, 53, 48), (1016, 58, 48)],
            ),
            Self::Courtyard => (
                &[
                    [61, 46],
                    [54, 43],
                    [55, 52],
                    [51, 44],
                    [57, 44],
                    [57, 49],
                    [52, 51],
                ],
                &[
                    (3002, 55, 47),
                    (3002, 56, 47),
                    (3002, 57, 47),
                    (3002, 59, 43),
                    (3002, 59, 50),
                    (1021, 58, 48),
                ],
            ),
            Self::Coast => (
                &[
                    [61, 53],
                    [53, 45],
                    [55, 53],
                    [52, 49],
                    [57, 50],
                    [58, 54],
                    [52, 52],
                ],
                &[
                    (3002, 54, 47),
                    (3002, 54, 48),
                    (3002, 54, 51),
                    (1016, 58, 45),
                    (1021, 58, 48),
                ],
            ),
            Self::Offset => (
                &[
                    [62, 50],
                    [56, 43],
                    [57, 54],
                    [52, 44],
                    [58, 45],
                    [57, 49],
                    [52, 53],
                ],
                &[
                    (3002, 56, 47),
                    (3002, 56, 48),
                    (3002, 56, 49),
                    (1021, 60, 46),
                ],
            ),
            Self::Switchback => (
                &[
                    [63, 47],
                    [55, 44],
                    [58, 54],
                    [52, 46],
                    [58, 46],
                    [60, 51],
                    [53, 52],
                ],
                &[
                    (3002, 55, 47),
                    (3002, 56, 48),
                    (3002, 57, 48),
                    (3002, 58, 48),
                    (3002, 55, 51),
                    (1021, 59, 48),
                ],
            ),
            Self::Wide => (
                &[
                    [63, 53],
                    [55, 43],
                    [54, 53],
                    [51, 44],
                    [58, 43],
                    [61, 49],
                    [50, 52],
                ],
                &[
                    (3002, 53, 46),
                    (3002, 53, 47),
                    (3002, 53, 48),
                    (3002, 58, 52),
                    (3002, 57, 52),
                    (1021, 59, 53),
                ],
            ),
            Self::Breach => (
                &[
                    [62, 46],
                    [55, 43],
                    [54, 54],
                    [51, 44],
                    [53, 47],
                    [58, 48],
                    [59, 52],
                ],
                &[
                    (3002, 52, 45),
                    (3002, 52, 46),
                    (3002, 52, 47),
                    (3002, 53, 48),
                    (3002, 54, 48),
                    (1021, 57, 46),
                ],
            ),
            Self::Salient => (
                &[
                    [62, 52],
                    [55, 44],
                    [57, 54],
                    [51, 44],
                    [55, 47],
                    [59, 47],
                    [51, 51],
                ],
                &[
                    (3002, 52, 48),
                    (3002, 53, 48),
                    (3002, 54, 48),
                    (3002, 54, 49),
                    (3002, 54, 50),
                    (1021, 60, 48),
                ],
            ),
            Self::Screen => (
                &[
                    [57, 48],
                    [50, 44],
                    [50, 52],
                    [52, 46],
                    [53, 51],
                    [55, 45],
                    [55, 52],
                ],
                &[(3002, 52, 48), (3002, 53, 48)],
            ),
            Self::Strongpoint => (
                &[
                    [61, 48],
                    [51, 44],
                    [54, 51],
                    [53, 46],
                    [55, 44],
                    [57, 51],
                    [56, 49],
                ],
                &[
                    (3002, 53, 47),
                    (3002, 53, 48),
                    (3002, 53, 49),
                    (3002, 54, 49),
                    (1021, 57, 47),
                ],
            ),
        };
        for (unit, &[x, y]) in mission.entities.iter_mut().zip(positions) {
            unit.x = f64::from(x);
            unit.y = f64::from(y);
        }
        for &(id, x, y) in extra {
            mission.entities.push(SeedEntity {
                uid: format!("layout-{}", mission.entities.len()),
                id,
                x: f64::from(x),
                y: f64::from(y),
                d: "nw".into(),
                fraction: "enemy".into(),
            });
        }
    }

    fn varied_army(
        self,
        mission: &mut Mission,
        seed: usize,
        suite: LabSuite,
        defs: &BTreeMap<u32, Definition>,
    ) -> Option<Vec<u32>> {
        let reserve = match self {
            Self::Open => [[57, 44], [57, 53]],
            Self::Gate => [[54, 51], [58, 44]],
            Self::TwoLanes => [[54, 45], [58, 52]],
            Self::Breach => [[55, 51], [61, 53]],
            Self::Salient => [[57, 50], [57, 46]],
            Self::Courtyard => [[52, 47], [59, 52]],
            Self::Coast => [[50, 49], [61, 47]],
            Self::Switchback => [[52, 43], [61, 51]],
            Self::Wide => [[54, 50], [62, 45]],
            _ => return None,
        };
        const ATTACKERS: [&[u32]; 6] = [
            &[2017, 2017, 2017, 2017, 2017, 2017],
            &[2009, 2017, 2005, 2007, 2015],
            &[2011, 2009, 2009],
            &[2005, 2005, 2007, 2017, 2017],
            &[2011, 2015],
            &[2009, 2009, 2011, 2005, 2017, 2015],
        ];
        const DEFENDERS: [&[u32]; 6] = [
            &[2017, 2017, 2011],
            &[2009, 2009, 2005, 2005, 2017, 2015],
            &[2011, 2011, 2005, 2007, 2017],
            &[2015, 2017, 2017, 2017, 2005],
            &[2009, 2015, 2005, 2017],
            &[2001, 2005, 2007, 2009, 2011, 2017],
        ];
        // Holdout lineups vary both army sizes and capabilities, including
        // troops absent from the original 36 training matchups.
        const MIXED_ATTACKERS: [&[u32]; 6] = [
            &[2028, 2004, 2006],
            &[2009, 2009, 2029, 2016],
            &[2015, 2016, 2028],
            &[2000, 2000, 2004, 2004, 2016, 2007],
            &[2011, 2009],
            &[2015, 2011, 2029, 2005, 2016],
        ];
        const MIXED_DEFENDERS: [&[u32]; 6] = [
            &[2028, 2029, 2011],
            &[2015, 2009, 2009, 2016],
            &[2006, 2029, 2028, 2016, 2016],
            &[2011, 2000, 2000, 2004, 2004, 2009],
            &[2015, 2029],
            &[2015, 2015, 2006, 2004],
        ];
        let (army, defenders) = if suite == LabSuite::FullGarrison {
            let attackers = 6 + seed % 9;
            let defenders = 4 + 2 * (seed / 9 % 9);
            generated_lab_armies(defs, seed, attackers, defenders)?
        } else if suite == LabSuite::Garrison {
            generated_lab_armies(defs, seed, 4 + seed % 9, 8 + 4 * (seed / 9 % 4))?
        } else if matches!(suite, LabSuite::Varied | LabSuite::Arena | LabSuite::Dense) {
            let min_attackers = if suite == LabSuite::Dense { 6 } else { 2 };
            generated_lab_armies(defs, seed, min_attackers + seed % 5, 2 + seed / 5 % 5)?
        } else {
            let (attackers, garrisons) = if matches!(suite, LabSuite::Mixed | LabSuite::ArenaMixed)
            {
                (&MIXED_ATTACKERS, &MIXED_DEFENDERS)
            } else {
                (&ATTACKERS, &DEFENDERS)
            };
            let (attacker, defender) = if matches!(
                suite,
                LabSuite::Matchups | LabSuite::Mixed | LabSuite::ArenaMixed
            ) {
                // A complete cycle covers every pair before repeating any one.
                (
                    seed % ATTACKERS.len(),
                    seed / ATTACKERS.len() % DEFENDERS.len(),
                )
            } else {
                (
                    (seed / 3 + seed / 9) % ATTACKERS.len(),
                    (seed / 3 + seed / 18) % DEFENDERS.len(),
                )
            };
            (attackers[attacker].to_vec(), garrisons[defender].to_vec())
        };
        for (unit, &id) in mission.entities[3..7].iter_mut().zip(&defenders) {
            unit.id = id;
        }
        if defenders.len() < 4 {
            mission.entities.drain(3 + defenders.len()..7);
        }
        for (i, (&id, [x, y])) in defenders.iter().skip(4).zip(reserve).enumerate() {
            mission.entities.push(SeedEntity {
                uid: format!("reserve-{i}"),
                id,
                x: f64::from(x),
                y: f64::from(y),
                d: "nw".into(),
                fraction: "enemy".into(),
            });
        }
        if matches!(suite, LabSuite::Garrison | LabSuite::FullGarrison) {
            populate_lab_garrison(mission, defs, seed, &defenders[defenders.len().min(6)..])?;
        }
        Some(army)
    }
}

/// Explore different size and power ratios without hard-coding troop roles.
fn generated_lab_armies(
    defs: &BTreeMap<u32, Definition>,
    seed: usize,
    attacker_count: usize,
    defender_count: usize,
) -> Option<(Vec<u32>, Vec<u32>)> {
    let mut profiles = BTreeMap::<_, Vec<_>>::new();
    for (&id, d) in defs {
        // Use the scale of recruitable and campaign troops, omitting test
        // definitions and vehicles that cannot attack.
        if d.group == "units"
            && [d.width, d.height] == [1, 1]
            && (1..=24).contains(&d.health)
            && (1..=12).contains(&d.attack)
            && (1..=8).contains(&d.speed)
            && (1..=9).contains(&d.distance)
        {
            profiles
                .entry((d.health, d.attack, d.distance, d.speed, d.ability, d.heavy))
                .or_default()
                .push(id);
        }
    }
    let profiles: Vec<_> = profiles.into_values().collect();
    if profiles.is_empty() {
        return None;
    }
    let mut rng = SelfPlayRng(seed as u64 ^ 0x8d72_a34f_63e7_5f01);
    let material = |army: &[u32]| -> i32 {
        army.iter()
            .map(|id| {
                let d = &defs[id];
                2 * d.health + 3 * d.attack + d.distance + d.speed
            })
            .sum()
    };
    let mut roster = |count: usize| -> Vec<_> {
        (0..count)
            .map(|_| {
                let group = &profiles[(rng.uniform() * profiles.len() as f64) as usize];
                group[(rng.uniform() * group.len() as f64) as usize]
            })
            .collect()
    };
    let attackers = roster(attacker_count);
    let target = [7, 9, 10, 11, 14][(seed / 25) % 5] * material(&attackers);
    let defenders = (0..10)
        .map(|_| roster(defender_count))
        .min_by_key(|army| (10 * material(army) - target).abs())?;
    Some((attackers, defenders))
}

fn populate_lab_garrison(
    mission: &mut Mission,
    defs: &BTreeMap<u32, Definition>,
    seed: usize,
    reserves: &[u32],
) -> Option<()> {
    let footprint = |id, x: i32, y: i32| {
        let d = &defs[&id];
        let left = x - d.width / 2;
        let top = y - d.height / 2;
        (left..left + d.width).flat_map(move |px| (top..top + d.height).map(move |py| [px, py]))
    };
    let mut occupied: std::collections::BTreeSet<_> = mission
        .entities
        .iter()
        .flat_map(|u| footprint(u.id, u.x as i32, u.y as i32))
        .chain(
            mission
                .map_data
                .iter()
                .map(|&[x, y, _]| [x - OFFSET, y - OFFSET]),
        )
        .collect();
    let [fx, fy, fw, fh] = mission.fog;
    let place = |mission: &mut Mission,
                 occupied: &mut std::collections::BTreeSet<_>,
                 id,
                 [x, y]: [i32; 2]| {
        if !footprint(id, x, y).all(|[px, py]| {
            (fx..fx + fw).contains(&(px + OFFSET))
                && (fy..fy + fh).contains(&(py + OFFSET))
                && !occupied.contains(&[px, py])
        }) {
            return false;
        }
        occupied.extend(footprint(id, x, y));
        mission.entities.push(SeedEntity {
            uid: format!("garrison-{}", mission.entities.len()),
            id,
            x: f64::from(x),
            y: f64::from(y),
            d: "nw".into(),
            fraction: "enemy".into(),
        });
        true
    };
    let mut sites: Vec<_> = (53..=68)
        .step_by(3)
        .flat_map(|x| (41..=62).step_by(3).map(move |y| [x, y]))
        .collect();
    let rotation = seed % sites.len();
    sites.rotate_left(rotation);
    let mut sites = sites.into_iter();
    let existing = mission
        .entities
        .iter()
        .filter(|u| defs[&u.id].group == "buildings")
        .count();
    let base_size = 17 + seed / 36 % 6;
    let buildings = [1003, 1007, 1016, 1020, 1006, 1021, 1010];
    for i in existing..base_size {
        let id = buildings[(seed + i) % buildings.len()];
        sites.find(|&cell| place(mission, &mut occupied, id, cell))?;
    }

    let mut posts: Vec<_> = (49..=69)
        .step_by(2)
        .flat_map(|x| (41..=63).step_by(2).map(move |y| [x, y]))
        .collect();
    let rotation = (seed.wrapping_mul(13)) % posts.len();
    posts.rotate_left(rotation);
    let mut posts = posts.into_iter();
    for &id in reserves {
        posts.find(|&cell| place(mission, &mut occupied, id, cell))?;
    }
    Some(())
}

fn lab_attack_headquarters(c: &Config, battle: &mut Battle) -> Result<bool, String> {
    let Some(target) = lab_headquarters(battle).and_then(|hq| battle.index(&hq.uid)) else {
        return Ok(false);
    };
    for i in battle.own() {
        let actor = &battle.units[i];
        if actor.attack_at(actor.distance_to(&battle.units[target]))
            && battle.player_attack(c, i, target)?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn lab_kite(c: &Config, battle: &mut Battle) -> Result<bool, String> {
    let (guards, turrets) = battle.attackers();
    let threats: Vec<_> = guards
        .into_iter()
        .chain(turrets)
        .map(|i| &battle.units[i])
        .collect();
    let mut options = Vec::new();
    for i in battle.own() {
        let actor = &battle.units[i];
        if actor.speed <= 0 || actor.distance < 4 || actor.can_move_and_attack() {
            continue;
        }
        let damage = |p| {
            threats
                .iter()
                .filter(|u| u.attack_at(u.distance_from(p)))
                .map(|u| u.damage_to(actor))
                .sum::<i32>()
        };
        let keep_contact = |p| {
            threats.iter().any(|u| {
                actor.damage_to(u) > 0 && actor.direct_fire_gap(u.distance_from(p)) <= actor.speed
            })
        };
        let origin = actor.cell();
        let incoming = damage(origin);
        if incoming < actor.hp {
            continue;
        }
        let map = battle.collisions(c);
        let [x, y] = origin;
        let speed = actor.speed.clamp(1, 32);
        let field = Field::new(&map, origin, actor.heavy, speed as usize, |_| 0);
        let escape = ((x - speed).max(1)..=(x + speed).min(126))
            .flat_map(|x| ((y - speed).max(1)..=(y + speed).min(126)).map(move |y| [x, y]))
            .filter(|&p| {
                p != origin
                    && Battle::free(&map, p)
                    && field.steps[idx(p[0], p[1])] <= speed as usize
            })
            .filter(|&p| keep_contact(p))
            .map(|p| (damage(p), field.steps[idx(p[0], p[1])], p))
            .filter(|(risk, _, _)| *risk < actor.hp)
            .min();
        if let Some((risk, steps, tile)) = escape {
            options.push((risk, Reverse(lab_value(actor) as i32), steps, i, tile));
        }
    }
    options.sort_unstable();
    for (_, _, _, i, tile) in options {
        if battle.player_move(c, i, tile.map(|x| x - OFFSET))? {
            return Ok(true);
        }
    }
    Ok(false)
}

impl LabAttacker {
    fn act(
        self,
        c: &Config,
        battle: &mut Battle,
        variation: usize,
        objective: LabObjective,
    ) -> Result<bool, String> {
        let approach = |battle: &mut Battle| {
            if objective == LabObjective::Elimination {
                lab_approach_targets(c, battle, true)
            } else {
                lab_approach(c, battle)
            }
        };
        match self {
            Self::Legacy => Ok(lab_attack(c, battle, variation)? || approach(battle)?),
            Self::HeadquartersRush => Ok(lab_attack_headquarters(c, battle)?
                || approach(battle)?
                || lab_attack(c, battle, 0)?),
            Self::FrontlineRush => Ok(approach(battle)? || lab_attack(c, battle, 0)?),
            Self::FocusFire => Ok(lab_attack(c, battle, 0)? || approach(battle)?),
            Self::Skirmish => {
                Ok(lab_kite(c, battle)? || lab_attack(c, battle, 0)? || approach(battle)?)
            }
            Self::Analyst => lab_analysis_attack(c, battle, variation),
        }
    }
}

#[derive(Default, Serialize)]
struct LabStats {
    battles: usize,
    turns: usize,
    stars: u64,
    attacker_losses: usize,
    defender_losses: usize,
    headquarters_destroyed: usize,
    garrison_victories: usize,
    outcomes: BTreeMap<String, usize>,
}

#[derive(Serialize)]
struct LabEnd<'a> {
    result: &'a str,
    attacker_won: Option<bool>,
    stars: u32,
    headquarters_destroyed: bool,
    victory_condition: Option<LabVictory>,
    attacker_losses: usize,
    defender_losses: usize,
}

impl<'a> LabEnd<'a> {
    fn new(
        battle: &'a Battle,
        objective: LabObjective,
        victory_condition: Option<LabVictory>,
    ) -> Self {
        let result = battle.result.as_deref().unwrap_or("turn_limit");
        let score = (objective != LabObjective::Elimination)
            .then(|| battle.pvp_score())
            .flatten();
        Self {
            result,
            attacker_won: match result {
                "win" => Some(true),
                "lose" => Some(false),
                _ => None,
            },
            stars: score.as_ref().map_or(0, |score| score.stars),
            headquarters_destroyed: score.is_some_and(|score| score.headquarters),
            victory_condition,
            attacker_losses: battle
                .units
                .iter()
                .filter(|u| u.profile.is_some() && u.hp <= 0)
                .count(),
            defender_losses: battle.units.iter().filter(|u| u.enemy && u.hp <= 0).count(),
        }
    }
}

impl LabStats {
    fn record(&mut self, end: &LabEnd<'_>, turns: usize) {
        self.battles += 1;
        self.turns += turns;
        self.stars += u64::from(end.stars);
        self.headquarters_destroyed += usize::from(end.headquarters_destroyed);
        self.garrison_victories += usize::from(end.victory_condition == Some(LabVictory::Garrison));
        self.attacker_losses += end.attacker_losses;
        self.defender_losses += end.defender_losses;
        *self.outcomes.entry(end.result.to_owned()).or_insert(0) += 1;
    }
}

#[derive(Default)]
pub struct LabExports<'a> {
    pub replays: Option<&'a std::path::Path>,
    pub dataset: Option<&'a std::path::Path>,
    pub results: Option<&'a std::path::Path>,
    pub sample_outcomes: bool,
}

fn lab_export_file(path: &std::path::Path) -> std::io::Result<std::io::BufWriter<std::fs::File>> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::File::create_new(path).map(std::io::BufWriter::new)
}

pub fn benchmark_lab(
    scene: &crate::Scene,
    matches: usize,
    checkpoint: Option<&Checkpoint>,
    suite: LabSuite,
    objective: LabObjective,
    exports: LabExports<'_>,
) -> Result<Value, String> {
    use std::io::Write;

    if matches == 0 {
        return Err("Run at least one training raid".into());
    }
    if exports.dataset.is_some() && checkpoint.is_none_or(|model| model.format < LAB_SEARCH) {
        return Err(
            "Use a search checkpoint (version 2 or newer) to export candidate scores".into(),
        );
    }
    if exports.sample_outcomes
        && (exports.dataset.is_none()
            || !matches!(suite, LabSuite::Train | LabSuite::Curriculum)
            || checkpoint.and_then(Checkpoint::search_limit).is_some())
    {
        return Err("Outcome samples require full search on the training set".into());
    }
    if let Some(path) = exports.replays {
        std::fs::create_dir_all(path).map_err(|error| error.to_string())?;
    }
    let mut dataset = exports
        .dataset
        .map(lab_export_file)
        .transpose()
        .map_err(|error| error.to_string())?;
    let mut results = exports
        .results
        .map(lab_export_file)
        .transpose()
        .map_err(|error| error.to_string())?;

    const TURN_LIMIT: usize = 80;
    let started = std::time::Instant::now();
    let mut totals = LabStats::default();
    let mut matchups = BTreeMap::<(LabLayout, LabAttacker), LabStats>::new();
    let mut positions = 0;
    for seed in 0..matches {
        let (layout, mut attacker, variation) = suite.scenario(seed);
        if objective == LabObjective::Elimination && attacker == LabAttacker::HeadquartersRush {
            attacker = LabAttacker::FrontlineRush;
        }
        let (mut config, mut battle) =
            lab_start(scene, variation, checkpoint, layout, objective, suite, None)?;
        config.lab_objective = Some(objective);
        config.lab_decisions = dataset.as_ref().map(|_| {
            std::sync::Arc::new(LabDecisionLog {
                sample_outcomes: exports.sample_outcomes,
                ..Default::default()
            })
        });
        let number = seed + 1;
        let destination = exports
            .replays
            .filter(|_| [1, 1_000, 10_000, 100_000].contains(&number));
        let mission = &*config.missions[crate::online::RAID];
        let mut replay = destination.map(|_| {
            json!({
                "format": "warzone-native-raid-replay-v1",
                "battle_number": number,
                "suite": suite,
                "objective": objective,
                "layout": layout,
                "attacker": attacker,
                "branch_limit": checkpoint.and_then(Checkpoint::search_limit),
                "coordinate_offset": OFFSET,
                "projection": scene.projection,
                "asset_provenance": scene.provenance,
                "mission": mission,
                "initial": battle,
                "turns": [],
            })
        });
        let mut turns = 0;
        let mut victory = None;
        for turn in 0..TURN_LIMIT {
            battle.visuals.clear();
            victory = objective.finish(&mut battle)?;
            if battle.result.is_none() {
                if !attacker.act(&config, &mut battle, variation + turn, objective)? {
                    battle.skip(&config)?;
                }
                if objective != LabObjective::Headquarters || battle.result.is_some() {
                    victory = objective.finish(&mut battle)?;
                }
            }
            turns += 1;
            if let Some(replay) = &mut replay {
                replay["turns"].as_array_mut().unwrap().push(json!({
                    "state": battle,
                    "events": battle.visuals,
                }));
            }
            if battle.result.is_some() {
                break;
            }
        }
        let outcome = LabEnd::new(&battle, objective, victory);
        totals.record(&outcome, turns);
        matchups
            .entry((layout, attacker))
            .or_default()
            .record(&outcome, turns);
        if let Some(writer) = &mut results {
            let result = json!({
                "battle_number": number,
                "suite": suite,
                "objective": objective,
                "variation": variation,
                "layout": layout,
                "attacker": attacker,
                "turns": turns,
                "outcome": outcome,
            });
            serde_json::to_writer(&mut *writer, &result).map_err(|error| error.to_string())?;
            writer.write_all(b"\n").map_err(|error| error.to_string())?;
        }
        if let Some((path, mut replay)) = destination.zip(replay) {
            replay["result"] = outcome.result.into();
            replay["victory_condition"] = json!(outcome.victory_condition);
            let bytes = serde_json::to_vec(&replay).map_err(|error| error.to_string())?;
            std::fs::write(path.join(format!("raid-{number:06}.json")), bytes)
                .map_err(|error| error.to_string())?;
        }
        if let Some((writer, decisions)) = dataset.as_mut().zip(config.lab_decisions.as_ref()) {
            let decisions = decisions.rows.lock().map_err(|error| error.to_string())?;
            positions += decisions.len();
            let record = json!({
                "format": "warzone-lab-dataset-v1",
                "suite": suite,
                "objective": objective,
                "battle_number": number,
                "layout": layout,
                "attacker": attacker,
                "checkpoint": checkpoint.map(|model| [model.format, model.epoch]),
                "branch_limit": checkpoint.and_then(Checkpoint::search_limit),
                "coordinate_offset": OFFSET,
                "mission": mission,
                "decisions": &*decisions,
                "outcome": outcome,
            });
            serde_json::to_writer(&mut *writer, &record).map_err(|error| error.to_string())?;
            writer.write_all(b"\n").map_err(|error| error.to_string())?;
        }
    }
    if let Some(mut writer) = dataset {
        writer.flush().map_err(|error| error.to_string())?;
    }
    if let Some(mut writer) = results {
        writer.flush().map_err(|error| error.to_string())?;
    }
    let elapsed = started.elapsed().as_secs_f64();
    let breakdown: Vec<_> = matchups.into_iter().map(|((layout, attacker), stats)| {
        json!({"layout": layout, "attacker": attacker, "stats": stats})
    }).collect();

    Ok(json!({
        "suite": suite,
        "objective": objective,
        "battles": totals.battles,
        "turns": totals.turns,
        "turn_limit": TURN_LIMIT,
        "branch_limit": checkpoint.and_then(Checkpoint::search_limit),
        "stars": totals.stars,
        "attacker_losses": totals.attacker_losses,
        "defender_losses": totals.defender_losses,
        "headquarters_destroyed": totals.headquarters_destroyed,
        "garrison_victories": totals.garrison_victories,
        "outcomes": totals.outcomes,
        "elapsed_seconds": elapsed,
        "battles_per_second": matches as f64 / elapsed,
        "recorded_positions": positions,
        "matchups": breakdown,
    }))
}
