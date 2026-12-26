// Bounded native endgame for the Bruteforcer. A near-miss below a door can
// have a tiny geometric heuristic and still need a full-room detour. Branch
// BEFORE committing that frontier and compare the real transition clocks.
use super::*;

const HORIZON: usize = 96;
const MAX_ANCHORS: usize = 20;
const MAX_PREFIX: usize = 2400;
const STARTS: [usize; 6] = [0, 3, 6, 10, 15, 21];
const HOLDS: [usize; 4] = [3, 8, 15, HORIZON];
const SECOND: [usize; 4] = [HORIZON, 10, 19, 28];
const PLANS: usize = 1 + STARTS.len() * HOLDS.len() * SECOND.len();

pub(super) fn exit_target(
    mode: ShortcutGoalMode,
    analysis: &RoomAnalysis,
    boxes: &[[i32; 4]],
) -> Option<Vec<[i32; 4]>> {
    let targets: Vec<_> = match mode {
        ShortcutGoalMode::SpecificEntry { bbox, .. } => vec![bbox],
        ShortcutGoalMode::WarpDestination { .. } => boxes.to_vec(),
        ShortcutGoalMode::Auto | ShortcutGoalMode::SpecificObject(_) => analysis
            .warps_and_exits
            .iter()
            .filter(|w| !matches!(mode, ShortcutGoalMode::SpecificObject(id) if id != w.object_index))
            .map(|w| w.bbox)
            .collect(),
        _ => Vec::new(), // A user-specified coordinate or switch is not a transition.
    };
    (!targets.is_empty()).then_some(targets)
}

fn distance(x: f64, y: f64, bb: [i32; 4]) -> i32 {
    let (x, y) = (gm8_round(x), gm8_round(y));
    (x - x.clamp(bb[0], bb[2])).abs() + (y - y.clamp(bb[1], bb[3])).abs()
}

/// Keep the candidate's editor notation consistent with the keys actually
/// replayed. A contact, release/re-press or alarm frame can change the length.
pub fn notation(frames: &[u16], initial: u16) -> (String, String) {
    let shifts = MASK_JUMP | MASK_JUMP_RSHIFT;
    let mut previous = initial & shifts;
    let mut moves = Vec::with_capacity(frames.len());
    for &m in frames {
        let mut b = 0;
        if m & MASK_RIGHT != 0 {
            b |= BIN_RIGHT;
        }
        if m & MASK_LEFT != 0 {
            b |= BIN_LEFT;
        }
        let tap = m & MASK_JUMP_TAP != 0;
        let next = if tap {
            0
        } else if m & MASK_JUMP_REPRESS != 0 {
            MASK_JUMP
        } else {
            m & shifts
        };
        if tap || m & MASK_JUMP_REPRESS != 0 || next & !previous != 0 {
            b |= BIN_JUMP;
        }
        if tap || m & MASK_JUMP_CACTUS != 0 || (previous != 0 && next == 0) {
            b |= BIN_RELEASE;
        }
        moves.push(b);
        previous = next;
    }
    (format_vertical_inputs(&moves, true), format_horizontal_inputs(&moves))
}

fn better_transition(prefix: usize, suffix: usize, incumbent: usize) -> bool {
    prefix.checked_add(suffix).is_some_and(|frames| frames < incumbent)
}

fn movement(plan: usize, t: usize, held: u16, x: f64, target: [i32; 4]) -> u16 {
    let center = 0.5 * (f64::from(target[0]) + f64::from(target[2]));
    let dir = if x < center - 1.5 {
        MASK_RIGHT
    } else if x > center + 1.5 {
        MASK_LEFT
    } else {
        0
    };
    if plan == 0 {
        return dir;
    }
    let p = plan - 1;
    let start = STARTS[p / (HOLDS.len() * SECOND.len())];
    let held_for = HOLDS[(p / SECOND.len()) % HOLDS.len()];
    let again = start + SECOND[p % SECOND.len()];
    let jump = if t == start || t == again {
        if held & MASK_JUMP != 0 { MASK_JUMP_REPRESS } else { MASK_JUMP }
    } else if (t > start && t < start + held_for && t < again) || t > again {
        MASK_JUMP
    } else {
        0
    };
    dir | jump
}

const ALT_MAX_ANCHORS: usize = 5;
const ALT_STALE_FRAMES: usize = 112;
const ALT_NATIVE_FRAMES: u64 = 20_000;

#[derive(Default)]
struct Stagnation {
    closest: Option<i32>,
    last_progress: usize,
}

impl Stagnation {
    fn stalled(&mut self, frame: usize, distance: i32) -> bool {
        if distance <= 192 && self.closest.map_or(true, |best| distance + 6 < best) {
            self.closest = Some(distance);
            self.last_progress = frame;
        }
        self.closest.is_some() && frame.saturating_sub(self.last_progress) >= ALT_STALE_FRAMES
    }
}

fn shared_checkpoint(previous: &[u16], next: Option<&Vec<u16>>, start_cursor: usize) -> Option<usize> {
    let count = previous.iter().zip(next?).take_while(|(a, b)| a == b).count();
    // Saving a native snapshot for just a few inputs costs more than replay, and
    // a prefix ending before the resumed cursor is never visited again.
    (count >= 16 && count >= start_cursor).then_some(count)
}

type Bookmark = (usize, u16, Rc<FastSearchSnapshot>);

pub(super) struct NativePortfolio {
    root: Rc<FastSearchSnapshot>,
    targets: Vec<[i32; 4]>,
    held: u16,
    waiting: VecDeque<Vec<u16>>,
    current: NativeFinish,
    current_started: Option<u64>,
    fallback_index: usize,
}

impl NativePortfolio {
    pub(super) fn new(routes: Vec<Vec<u16>>, targets: Vec<[i32; 4]>, root: Rc<FastSearchSnapshot>, held: u16) -> Self {
        let mut waiting = VecDeque::from(routes);
        let reference = waiting.pop_front().expect("nonempty approach portfolio");
        let mut current = NativeFinish::new(reference, targets.clone(), root.clone(), held, false);
        current.bookmark_at = shared_checkpoint(&current.reference, waiting.front(), 0);
        Self { root, targets, held, waiting, current, current_started: None, fallback_index: 0 }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn advance(
        &mut self,
        game: &mut Game,
        classifier: &ObjectClassifier,
        settings: &RecordSettings,
        analysis: &RoomAnalysis,
        goal: ShortcutGoalMode,
        lang: Language,
        vks: &ShortcutVks,
        mouse: (i32, i32),
        best: &mut Option<CompleteCandidate>,
        sim: &mut u64,
        attempts: &mut usize,
        deadline: Instant,
    ) -> bool {
        loop {
            let start = *self.current_started.get_or_insert(*sim);
            let budget_end = if self.fallback_index == 0 { u64::MAX } else { start.saturating_add(ALT_NATIVE_FRAMES) };
            if !self.current.advance(
                game, classifier, settings, analysis, goal, lang, vks, mouse, best, sim, attempts, deadline, budget_end,
            ) {
                return false;
            }
            let Some(reference) = self.waiting.pop_front() else {
                return true;
            };
            self.fallback_index += 1;
            // Do not continue from the stalled branch's world state. Resume
            // at its earlier verified, identical input prefix or at the root.
            let shared = self.current.bookmark.take();
            self.current = NativeFinish::new(reference, self.targets.clone(), self.root.clone(), self.held, true);
            if let Some((frame, held, snap)) = shared {
                self.current.cursor = frame;
                self.current.held = held;
                self.current.checkpoint = snap;
            }
            self.current.bookmark_at =
                shared_checkpoint(&self.current.reference, self.waiting.front(), self.current.cursor);
            #[cfg(test)]
            println!(
                "BRUTE APPROACH RESTART {}: checking input prefix {} from native frame {}",
                self.fallback_index,
                self.current.reference.len(),
                self.current.cursor
            );
            self.current_started = None;
            if Instant::now() >= deadline {
                return false;
            }
        }
    }
}

struct NativeFinish {
    reference: Vec<u16>,
    targets: Vec<[i32; 4]>,
    cursor: usize,
    held: u16,
    initial_held: u16,
    checkpoint: Rc<FastSearchSnapshot>,
    // Keep only the next branch's common native state. No snapshot per model node.
    bookmark_at: Option<usize>,
    bookmark: Option<Bookmark>,
    plan: Option<(usize, usize, [i32; 4])>,
    coast_frame: Option<usize>,
    coasts: usize,
    last_frame: Option<usize>,
    last_dist: i32,
    anchors: usize,
    alternate: bool,
    stagnation: Stagnation,
}

impl NativeFinish {
    fn new(
        reference: Vec<u16>,
        targets: Vec<[i32; 4]>,
        root: Rc<FastSearchSnapshot>,
        held: u16,
        alternate: bool,
    ) -> Self {
        Self {
            reference,
            targets,
            cursor: 0,
            held,
            initial_held: held,
            checkpoint: root,
            bookmark_at: None,
            bookmark: None,
            plan: None,
            coast_frame: None,
            coasts: 0,
            last_frame: None,
            last_dist: i32::MAX,
            anchors: 0,
            alternate,
            stagnation: Stagnation::default(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn advance(
        &mut self,
        game: &mut Game,
        classifier: &ObjectClassifier,
        settings: &RecordSettings,
        analysis: &RoomAnalysis,
        goal: ShortcutGoalMode,
        lang: Language,
        vks: &ShortcutVks,
        mouse: (i32, i32),
        best: &mut Option<CompleteCandidate>,
        sim: &mut u64,
        attempts: &mut usize,
        deadline: Instant,
        budget_end: u64,
    ) -> bool {
        self.checkpoint.restore(game);
        let anchor_limit = if self.alternate { ALT_MAX_ANCHORS } else { MAX_ANCHORS };
        loop {
            let bound = best.as_ref().map_or(usize::MAX, |c| c.total_frames);
            if self.cursor >= bound || self.cursor > MAX_PREFIX || *sim >= budget_end {
                return true;
            }
            if let Some((p, count, target)) = self.plan {
                *attempts += 1;
                if let Some((suffix, room, label)) = probe(
                    game,
                    classifier,
                    settings,
                    analysis,
                    goal,
                    lang,
                    vks,
                    mouse,
                    self.held,
                    target,
                    p,
                    bound.saturating_sub(self.cursor),
                    sim,
                ) {
                    self.record(best, suffix, room, label, analysis.room_id);
                }
                self.checkpoint.restore(game);
                self.plan = (p + 1 < count).then_some((p + 1, count, target));
                if Instant::now() >= deadline {
                    return false;
                }
                continue;
            }
            let Some(si) = fast_step_check(game, classifier, settings.player_mask_override, analysis) else {
                return true;
            };
            if self.bookmark_at == Some(self.cursor) && self.bookmark.is_none() {
                self.bookmark = Some((self.cursor, self.held, Rc::new(FastSearchSnapshot::capture(game))));
            }
            let (d, target) =
                self.targets.iter().map(|&bb| (distance(si.x, si.y, bb), bb)).min().expect("nonempty targets");
            if self.alternate && self.stagnation.stalled(self.cursor, d) {
                return true;
            }
            // Sample progressively closer points across the approach instead of
            // keeping only the last (possibly already doomed) airborne state.
            let fresh = self.last_frame.map_or(true, |i| self.cursor >= i + 5);
            // Save a larger fraction of alternate probes for genuinely
            // close states; otherwise the first few improvements spend their budget.
            let (range, stride) = if self.alternate { (128, 24) } else { (192, 6) };
            if self.anchors < anchor_limit && d <= range && fresh && d + stride < self.last_dist {
                self.checkpoint = Rc::new(FastSearchSnapshot::capture(game));
                self.plan = Some((0, PLANS, target));
                self.last_frame = Some(self.cursor);
                self.last_dist = d;
                self.anchors += 1;
                continue;
            }
            // On final approach the optimal change may simply be to stop
            // reproducing a late jump. Check a coasting departure on each
            // of a bounded number of nearby frames, not only sampled anchors.
            if d <= 96
                && self.coasts < 64
                && self.last_frame != Some(self.cursor)
                && self.coast_frame != Some(self.cursor)
            {
                self.checkpoint = Rc::new(FastSearchSnapshot::capture(game));
                self.plan = Some((0, 1, target));
                self.coast_frame = Some(self.cursor);
                self.coasts += 1;
                continue;
            }
            if self.cursor >= self.reference.len() || (!self.alternate && self.anchors == anchor_limit) {
                return true;
            }
            let (frame, held) = build_frame_from_mask(self.held, self.reference[self.cursor], vks, mouse);
            *sim += 1;
            if !step_goal_frame(game, &frame, classifier, settings, analysis, goal, lang)
                || has_death_obj_only(game, &analysis.death_obj_flags)
            {
                return true;
            }
            if game.room.id != analysis.room_id {
                let actual = game.room.id;
                self.record(
                    best,
                    vec![self.reference[self.cursor]],
                    actual,
                    format!("Room {} -> {}", analysis.room_id, actual),
                    analysis.room_id,
                );
                return true;
            }
            self.cursor += 1;
            self.held = held;
            if Instant::now() >= deadline {
                self.checkpoint = Rc::new(FastSearchSnapshot::capture(game));
                return false;
            }
        }
    }

    fn record(&self, best: &mut Option<CompleteCandidate>, suffix: Vec<u16>, room: i32, label: String, _from: i32) {
        let bound = best.as_ref().map_or(usize::MAX, |c| c.total_frames);
        if !better_transition(self.cursor, suffix.len(), bound) {
            return;
        }
        let total = self.cursor + suffix.len();
        let mut frames = self.reference[..self.cursor].to_vec();
        frames.extend(suffix);
        #[cfg(test)]
        println!("BRUTE VERIFIED FINISH: branch={} native frames={} room {} -> {}", self.cursor, total, _from, room);
        let (vertical, horizontal) = notation(&frames, self.initial_held);
        *best = Some(CompleteCandidate {
            node_idx: 0,
            total_frames: total,
            path_hash: hash_steps(&frames),
            extra_frames: frames,
            min_hazard_px: None,
            goal_label: label,
            reach_room: room,
            notation_vertical: vertical,
            notation_horizontal: horizontal,
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn probe(
    game: &mut Game,
    classifier: &ObjectClassifier,
    settings: &RecordSettings,
    analysis: &RoomAnalysis,
    goal: ShortcutGoalMode,
    lang: Language,
    vks: &ShortcutVks,
    mouse: (i32, i32),
    mut held: u16,
    target: [i32; 4],
    plan: usize,
    bound: usize,
    sim: &mut u64,
) -> Option<(Vec<u16>, i32, String)> {
    let mut suffix = Vec::new();
    let mut si = fast_step_check(game, classifier, settings.player_mask_override, analysis)?;
    for t in 0..HORIZON.min(bound.saturating_sub(1)) {
        // Contact is just a place to try pressing Up, never a successful finish.
        // This helper also verifies same-room landings by the newly armed door.
        let m = movement(plan, t, held, si.x, target);
        let touching = goal_has_up_activated_entry(analysis, goal, si.bbox);
        let near = si.bbox.map(|[l, t, r, b]| [l - 12, t - 12, r + 12, b + 12]);
        if touching
            || (matches!(goal, ShortcutGoalMode::SpecificEntry { .. })
                && goal_has_up_activated_entry(analysis, goal, near))
        {
            let (mut activation, n) = try_activate_up_entry_while(game, analysis, goal, vks, mouse, held, m, !touching);
            *sim += n;
            if activation.is_none() && touching && m != 0 {
                let (stationary, n) = try_activate_up_entry(game, analysis, goal, vks, mouse, held);
                activation = stationary;
                *sim += n;
            }
            if let Some(a) = activation {
                if suffix.len() + a.len() >= bound {
                    return None;
                }
                suffix.extend(a);
                return Some((suffix, game.room.id, format!("Door {} -> {}", analysis.room_id, game.room.id)));
            }
        }
        let (frame, next) = build_frame_from_mask(held, m, vks, mouse);
        held = next;
        *sim += 1;
        if !step_goal_frame(game, &frame, classifier, settings, analysis, goal, lang)
            || has_death_obj_only(game, &analysis.death_obj_flags)
        {
            return None;
        }
        suffix.push(m);
        if game.room.id != analysis.room_id {
            return Some((suffix, game.room.id, format!("Room {} -> {}", analysis.room_id, game.room.id)));
        }
        si = fast_step_check(game, classifier, settings.player_mask_override, analysis)?;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shares_only_exact_native_input_prefixes() {
        let first = vec![MASK_RIGHT; 32];
        assert_eq!(shared_checkpoint(&first, Some(&vec![MASK_LEFT; 32]), 0), None);
        let mut second = first.clone();
        second[22] = MASK_RIGHT | MASK_JUMP;
        assert_eq!(shared_checkpoint(&first, Some(&second), 0), Some(22));
        assert_eq!(shared_checkpoint(&first, Some(&second), 23), None);
        second[9] = MASK_RIGHT | MASK_JUMP;
        assert_eq!(shared_checkpoint(&first, Some(&second), 0), None);
    }
    #[test]
    fn stagnant_alternate_reopens_other_approaches_but_recent_progress_delays_it() {
        let mut missed = Stagnation::default();
        assert!(!missed.stalled(200, 200)); // no approach yet
        assert!(!missed.stalled(210, 180));
        assert!(!missed.stalled(210 + ALT_STALE_FRAMES - 1, 180));
        assert!(missed.stalled(210 + ALT_STALE_FRAMES, 179)); // tiny variation isn't progress
        assert!(!missed.stalled(210 + ALT_STALE_FRAMES, 170));
        assert!(!missed.stalled(211 + ALT_STALE_FRAMES, 170));
    }
    #[test]
    fn compares_completed_routes_including_both_prefix_and_activation() {
        assert!(better_transition(140, 22, 697));
        assert!(!better_transition(145, 22, 163));
        assert!(!better_transition(140, 23, 163)); // identical clock: keep existing replay
    }
    #[test]
    fn approach_can_move_and_jump_again_without_releasing_direction() {
        let bb = [100, 10, 120, 40];
        assert_eq!(movement(0, 0, 0, 20., bb), MASK_RIGHT);
        assert_eq!(movement(1, 0, 0, 20., bb), MASK_RIGHT | MASK_JUMP);
        assert_eq!(movement(2, 10, MASK_JUMP, 20., bb), MASK_RIGHT | MASK_JUMP_REPRESS);
        assert_eq!(movement(0, 0, 0, 150., bb), MASK_LEFT);
        assert_eq!(movement(0, 0, 0, 110., bb), 0);
    }
}
