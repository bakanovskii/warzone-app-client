use super::{Battle, CollisionCell, Config, RaidTerrain, idx, inside};
use std::sync::MutexGuard;

// An arena can search adjacent positions on the same mission thousands of
// times. Keep unchanged bodies in priority order, undoing only the suffix
// after the first changed footprint. An overlapping body may become visible
// when an earlier body moves, so that suffix must be drawn again.
#[derive(Debug, Default)]
pub(super) struct RaidOccupancy {
    cells: Vec<CollisionCell>,
    occupied: Vec<bool>,
    writes: Vec<(usize, CollisionCell)>,
    layers: Vec<(Footprint, usize)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Footprint {
    center: [i32; 2],
    size: [i32; 2],
    body: CollisionCell,
}

impl RaidOccupancy {
    fn rewind(&mut self, keep: usize) {
        if let Some(&(_, boundary)) = self.layers.get(keep) {
            for (i, prev) in self.writes.drain(boundary..) {
                self.cells[i] = prev;
                self.occupied[i] = false;
            }
            self.layers.truncate(keep);
        }
    }

    fn update(&mut self, terrain: &RaidTerrain, b: &Battle) {
        if self.cells.is_empty() {
            self.cells.clone_from(&terrain.base);
            self.occupied.resize(self.cells.len(), false);
            for &(i, cell) in &terrain.blockers {
                self.cells[i] = cell;
            }
        }
        let mut keep = 0;
        for u in &b.units {
            let Some((center, size, body)) = b.footprint(u) else {
                continue;
            };
            if body == CollisionCell::Free {
                continue;
            }
            let shape = Footprint { center, size, body };
            if self.layers.get(keep).is_none_or(|(prev, _)| *prev != shape) {
                self.rewind(keep);
                self.layers.push((shape, self.writes.len()));
                // Water wins over all bodies. Units win over stationary
                // obstacles, even if a blocker was present in the base map.
                let [x, y] = center;
                let [w, h] = size;
                for px in x - w / 2..x - w / 2 + w {
                    for py in y - h / 2..y - h / 2 + h {
                        if inside(px, py) {
                            let i = idx(px, py);
                            if terrain.base[i] == CollisionCell::Free && !self.occupied[i] {
                                self.writes.push((i, self.cells[i]));
                                self.cells[i] = body;
                                self.occupied[i] = true;
                            }
                        }
                    }
                }
            }
            keep += 1;
        }
        self.rewind(keep);
    }
}

pub(super) enum MovementMap<'a> {
    Cached(MutexGuard<'a, RaidOccupancy>),
    Full(Vec<CollisionCell>),
}
impl std::ops::Deref for MovementMap<'_> {
    type Target = [CollisionCell];
    fn deref(&self) -> &[CollisionCell] {
        match self {
            Self::Cached(m) => &m.cells,
            Self::Full(m) => m,
        }
    }
}

impl Battle {
    pub(super) fn movement_map<'a>(&self, c: &'a Config) -> MovementMap<'a> {
        // Only the offline controller installs a request-local board pool.
        // Fall back to an owned copy on nested calls or concurrent readers.
        if c.lab_rollout && c.lab_boards.is_some() && self.mission == crate::online::RAID {
            let m = &c.missions[&self.mission];
            let terrain = Self::raid_terrain(c, m);
            if std::ptr::eq(&*terrain.mission, &**m)
                && std::ptr::eq(&*terrain.defs, &*c.defs)
                && let Ok(mut grid) = terrain.occupancy.try_lock()
            {
                grid.update(terrain, self);
                return MovementMap::Cached(grid);
            }
        }
        MovementMap::Full(self.collisions(c))
    }
}
