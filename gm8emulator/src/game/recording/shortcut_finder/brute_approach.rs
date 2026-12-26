// Finite cross-class portfolio of promising approaches. Heuristic distance
// grants a slot, never completion; the native finish pass replays each prefix.
use super::*;

const CLASS_SIZE: usize = 3;
const ALTERNATES: usize = 4;
pub(super) const PREFIX_LIMIT: usize = 2400;
pub(super) const MIN_APPROACH_FRAMES: usize = 20;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(super) struct MotionClass {
    support: bool,
    // Preserve rising and falling arrivals even in the same position cell.
    vertical: i8,
    jump_reserve: u8,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(super) struct ApproachKey {
    class: MotionClass,
    x: i32,
    y: i32,
}

impl ApproachKey {
    pub(super) fn from_state(x: i32, y: i32, vspeed: f64, supported: bool, jumps: u8) -> Self {
        Self {
            class: MotionClass {
                support: supported,
                vertical: if vspeed < -0.75 {
                    -1
                } else if vspeed > 0.75 {
                    1
                } else {
                    0
                },
                jump_reserve: jumps.min(2),
            },
            x: x.div_euclid(24),
            y: y.div_euclid(16),
        }
    }
}

type Rank = (usize, u16, usize);

#[derive(Default)]
pub(super) struct Approaches {
    // At most (ground/air) × (rise/level/fall) × 3 reserves × CLASS_SIZE.
    groups: BTreeMap<MotionClass, Vec<(ApproachKey, Rank, Vec<u8>)>>,
}

impl Approaches {
    /// Build input history lazily, after the candidate earns a slot.
    pub(super) fn offer(&mut self, key: ApproachKey, h: u16, g: usize, build: impl FnOnce() -> Vec<u8>) {
        if !(MIN_APPROACH_FRAMES..=PREFIX_LIMIT).contains(&g) || h == u16::MAX {
            return;
        }
        // Prefer substantial progress, but keep a real time cost.
        // On a floor g+h ties hundreds of nodes and otherwise favors roots.
        let rank = (g + 3 * usize::from(h), h, g);
        let group = self.groups.entry(key.class).or_default();
        let same = group.iter().position(|(existing, _, _)| *existing == key);
        let index = same.or_else(|| {
            (group.len() >= CLASS_SIZE)
                .then(|| group.iter().enumerate().max_by_key(|(_, (k, r, _))| (*r, *k)).unwrap().0)
        });
        if index.is_some_and(|i| (rank, key) >= (group[i].1, group[i].0)) {
            return;
        }
        let route = build();
        if !(MIN_APPROACH_FRAMES..=PREFIX_LIMIT).contains(&route.len()) {
            return;
        }
        if let Some(i) = index {
            group[i] = (key, rank, route);
        } else {
            group.push((key, rank, route));
        }
    }

    pub(super) fn alternates(&self) -> impl Iterator<Item = &[u8]> {
        // Compare first within every motion class before taking a second
        // sample from one class. Explicit ties keep this independent of HashMap order.
        let mut pool = Vec::new();
        for group in self.groups.values() {
            let mut rows: Vec<_> = group.iter().collect();
            rows.sort_by_key(|(k, r, _)| (*r, *k));
            pool.extend(rows.into_iter().enumerate());
        }
        pool.sort_by_key(|(in_class, (key, rank, _))| (*in_class, *rank, *key));
        pool.into_iter().take(ALTERNATES * 3).map(|(_, (_, _, p))| p.as_slice())
    }
}

pub(super) fn push_alternate(routes: &mut Vec<Vec<u16>>, route: Vec<u16>) -> bool {
    if routes.len() >= ALTERNATES + 1 || route.is_empty() {
        return false;
    }
    // A very short truncation or equal prefix reaches a state that the
    // earlier replay already visits/samples. Distinct directional/jump
    // histories still compete, even if they end at the same coordinate.
    let duplicate = routes.iter().any(|r| {
        let n = r.len().min(route.len());
        r[..n] == route[..n] && route.len() <= r.len().saturating_add(8)
    });
    if duplicate {
        return false;
    }
    routes.push(route);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn approach_archive_retains_distinct_height_motion_and_jumps() {
        let mut a = Approaches::default();
        for (index, (y, speed, support, reserve)) in
            [(32, -2., false, 1), (32, 2., false, 1), (32, 2., false, 0), (32, 0., true, 1), (64, 2., false, 1)]
                .into_iter()
                .enumerate()
        {
            a.offer(ApproachKey::from_state(40, y, speed, support, reserve), index as u16 + 4, 36, || {
                vec![index as u8; 36]
            });
        }
        let chosen: Vec<_> = a.alternates().map(|r| r[0]).collect();
        assert_eq!(chosen, [0, 1, 2, 3, 4]);
    }

    #[test]
    fn close_duplicate_does_not_replace_a_distinct_route_or_build_rejected_prefix() {
        let mut a = Approaches::default();
        let key = ApproachKey::from_state(40, 32, -2., false, 1);
        a.offer(key, 4, 36, || vec![1; 36]);
        a.offer(key, 3, 44, || panic!("worse projected arrival should not reconstruct"));
        let mut refs = vec![vec![MASK_LEFT; 12]];
        assert!(!push_alternate(&mut refs, vec![MASK_LEFT; 16]));
        assert!(push_alternate(&mut refs, vec![MASK_RIGHT; 12]));
        assert_eq!(a.alternates().next(), Some(&[1; 36][..]));
    }
}
