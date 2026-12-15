use super::*;
use crate::game::{
    recording::{
        record_settings::RecordFrameHistory,
        replay_player::step_replay_frame_in_batch,
    },
    replay::Replay,
};
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct SegmentOptResult {
    pub start_frame: usize,
    pub orig_end_frame: usize,
    pub orig_frames: usize,
    pub opt_frames: usize,
    pub replacement: Vec<Frame>,
    pub traj: Vec<ShortcutTrajPoint>,
    pub target_room: i32,
    pub note: String,
}

pub fn apply_segment_replacement(
    replay: &mut Replay,
    start_frame: usize,
    orig_end_frame: usize,
    replacement: &[Frame],
) {
    replay.splice_frames(start_frame, orig_end_frame, replacement);
}

fn verify_candidate_real_engine(
    game: &mut Game,
    start_snap: &FastSearchSnapshot,
    classifier: &mut ObjectClassifier,
    record_settings: &RecordSettings,
    analysis: &RoomAnalysis,
    frames: &[Frame],
    start_room: i32,
    end_room: i32,
    end_pos: Option<(f64, f64)>,
    end_grounded: bool,
) -> Option<Vec<ShortcutTrajPoint>> {
    start_snap.restore(game);
    let mut traj = Vec::with_capacity(frames.len() + 1);
    if let Some(si0) = fast_step_check(game, classifier, record_settings.player_mask_override, analysis) {
        traj.push(ShortcutTrajPoint {
            room_id: game.room.id,
            x: si0.x as f32,
            y: si0.y as f32,
            is_jump: false,
            is_shoot: false,
            is_mechanic: false,
        });
    }

    for (idx, fr) in frames.iter().enumerate() {
        let is_last = idx + 1 == frames.len();
        if let Some(_err) = step_replay_frame_in_batch(game, fr, true) {
            return None;
        }
        if has_death_obj_only(game, &analysis.death_obj_flags) {
            return None;
        }
        if game.room.id != start_room {
            if end_room != start_room && game.room.id == end_room && is_last {
                return Some(traj);
            }
            // If room switched before the last frame, allow remaining frames only if target room is reached at end
            if end_room == start_room || (!is_last && game.room.id != end_room) {
                return None;
            }
            continue;
        }
        let si = fast_step_check(game, classifier, record_settings.player_mask_override, analysis)?;
        traj.push(ShortcutTrajPoint {
            room_id: game.room.id,
            x: si.x as f32,
            y: si.y as f32,
            is_jump: false,
            is_shoot: false,
            is_mechanic: false,
        });
    }

    if end_room != start_room {
        return if game.room.id == end_room { Some(traj) } else { None };
    }
    if game.room.id != start_room {
        return None;
    }
    let si_end = fast_step_check(game, classifier, record_settings.player_mask_override, analysis)?;
    if let Some((tx, ty)) = end_pos {
        if (si_end.x - tx).hypot(si_end.y - ty) > 2.5 {
            return None;
        }
        if end_grounded {
            let grounded_now = check_grounded_fast(game, classifier, analysis, si_end.bbox, si_end.vspeed)
                || (si_end.vspeed.abs() <= 0.5 && (si_end.y - ty).abs() <= 1.5);
            if !grounded_now {
                return None;
            }
        }
    }
    Some(traj)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn optimize_recorded_segment(
    game: &mut Game,
    game_renderer_state: &RendererState,
    ui_renderer_state: &RendererState,
    classifier: &mut ObjectClassifier,
    record_settings: &RecordSettings,
    record_history: &RecordFrameHistory,
    replay: &Replay,
    current_frame: usize,
    start_frame: usize,
    end_frame: usize,
    cached_surrogate: &mut Option<CachedSurrogateRoom>,
) -> Result<SegmentOptResult, String> {
    let total = replay.frame_count();
    if start_frame >= end_frame || end_frame > total {
        return Err(format!(
            "Invalid segment range [{}..{}) for replay length {}",
            start_frame, end_frame, total
        ));
    }
    let orig_slice = replay
        .get_slice(start_frame, end_frame)
        .ok_or_else(|| "Failed to read replay frame slice".to_owned())?
        .to_vec();
    let orig_frames = orig_slice.len();

    let caller_snap = SimSnapshot::capture(game, game_renderer_state.clone());
    let prev_vfs = game.virtual_fs;
    let prev_spec = game.speculative_sim;
    let prev_suppress = game.renderer.set_suppress_draws(true);
    let prev_sup_audio = game.audio.set_suppress_output(true);
    game.virtual_fs = true;
    game.speculative_sim = true;

    let res = (|| -> Result<SegmentOptResult, String> {
        // 1. Seek real engine state cleanly to `start_frame`
        if start_frame != current_frame {
            if let Some((ckpt_f, ckpt_snap)) = record_history.best_sim_checkpoint_before(start_frame, replay) {
                let _ = ckpt_snap.restore(game);
                for f in ckpt_f..start_frame {
                    let fr = replay
                        .get_frame(f)
                        .ok_or_else(|| format!("Missing frame {} while seeking", f))?;
                    if let Some(err) = step_replay_frame_in_batch(game, fr, true) {
                        return Err(format!("Engine error seeking to frame {}: {}", start_frame, err));
                    }
                }
            } else if let Some((ckpt_f, ckpt_state)) = record_history.best_full_checkpoint_before(start_frame, replay) {
                let _ = (*ckpt_state).clone().load_into(game);
                for f in ckpt_f..start_frame {
                    let fr = replay
                        .get_frame(f)
                        .ok_or_else(|| format!("Missing frame {} while seeking", f))?;
                    if let Some(err) = step_replay_frame_in_batch(game, fr, true) {
                        return Err(format!("Engine error seeking to frame {}: {}", start_frame, err));
                    }
                }
            } else {
                return Err(format!(
                    "No valid checkpoint found at or before frame {} (seek closer first)",
                    start_frame
                ));
            }
        }

        let start_snap_rc = Rc::new(FastSearchSnapshot::capture(game));
        let verify_snap = &*start_snap_rc;
        let start_room = game.room.id;
        let vks = ShortcutVks::resolve();
        let start_held = read_held_mask_from_game(game, &vks);
        let start_mouse = (game.input.mouse_x(), game.input.mouse_y());
        let analysis = RoomAnalysis::analyze(game, game_renderer_state, ui_renderer_state, classifier, record_settings);

        verify_snap.restore(game);
        let mut orig_traj = Vec::with_capacity(orig_frames + 1);
        if let Some(si0) = fast_step_check(game, classifier, record_settings.player_mask_override, &analysis) {
            orig_traj.push(ShortcutTrajPoint {
                room_id: game.room.id,
                x: si0.x as f32,
                y: si0.y as f32,
                is_jump: false,
                is_shoot: false,
                is_mechanic: false,
            });
        }
        for fr in &orig_slice {
            if let Some(err) = step_replay_frame_in_batch(game, fr, true) {
                return Err(format!("Original segment errored: {}", err));
            }
            if has_death_obj_only(game, &analysis.death_obj_flags) {
                return Err("Player dies inside original segment; fix or trim deaths first".to_owned());
            }
            if let Some(si) = fast_step_check(game, classifier, record_settings.player_mask_override, &analysis) {
                orig_traj.push(ShortcutTrajPoint {
                    room_id: game.room.id,
                    x: si.x as f32,
                    y: si.y as f32,
                    is_jump: false,
                    is_shoot: false,
                    is_mechanic: false,
                });
            }
        }
        let end_room = game.room.id;
        let (end_pos, end_grounded) = if end_room == start_room {
            let si_end = fast_step_check(game, classifier, record_settings.player_mask_override, &analysis)
                .ok_or_else(|| "Player missing at end of original segment".to_owned())?;
            let grounded = check_grounded_fast(game, classifier, &analysis, si_end.bbox, si_end.vspeed);
            (Some((si_end.x, si_end.y)), grounded)
        } else {
            (None, false)
        };

        let mut best_frames = orig_slice;
        let mut best_traj = orig_traj;
        let mut used_surrogate = false;

        // Pass A: Static room FastSurrogatePlanner re-solve targeting exact endpoint/exit
        if analysis.moving_hazard_count == 0
            && analysis.moving_solid_count == 0
            && analysis.mechanics.is_empty()
            && !orig_frames.eq(&0)
        {
            let target_goal_mode = if end_room != start_room {
                ShortcutGoalMode::Auto
            } else if let Some((tx, ty)) = end_pos {
                ShortcutGoalMode::CustomPoint(tx.round() as i32, ty.round() as i32)
            } else {
                ShortcutGoalMode::Auto
            };
            let geom_hash = compute_static_geom_hash(&analysis);
            let cache_hit = cached_surrogate.as_ref().filter(|c| c.room_id == analysis.room_id && c.static_geom_hash == geom_hash);
            if let Some(mut planner) = FastSurrogatePlanner::try_new(
                game,
                &start_snap_rc,
                &analysis,
                target_goal_mode,
                classifier,
                record_settings,
                &vks,
                start_mouse,
                cache_hit,
                Language::English,
            ) {
                let mut dummy_cand: Option<CompleteCandidate> = None;
                let mut dummy_heur = f32::INFINITY;
                let mut dummy_dots = Vec::new();
                let mut dummy_trail = Vec::new();
                let mut dummy_rollouts = 0usize;
                let mut dummy_sim = 0u64;
                let mut prng = SplitMix64::new(0x9E37_79B9_7F4A_7C15);
                let avoid = HashSet::new();
                let mut partial = None;
                let pass_a_start = Instant::now();
                while pass_a_start.elapsed() < Duration::from_millis(1800) {
                    let res = planner.tick(
                        game,
                        classifier,
                        record_settings,
                        &analysis,
                        &vks,
                        start_mouse,
                        start_room,
                        1,
                        &avoid,
                        &mut dummy_cand,
                        &mut dummy_heur,
                        &mut dummy_dots,
                        &mut dummy_trail,
                        &mut dummy_rollouts,
                        &mut dummy_sim,
                        &mut prng,
                        Instant::now(),
                        25_000,
                        &[],
                        &mut partial,
                        Language::English,
                    );
                    if !matches!(res, SurrogateTickResult::Continue) {
                        break;
                    }
                }
                if let Some(cand) = dummy_cand {
                    if cand.extra_frames.len() < best_frames.len() {
                        let mut cand_frames = Vec::with_capacity(cand.extra_frames.len());
                        let mut h = start_held;
                        for &mask in &cand.extra_frames {
                            let (fr, nh) = build_frame_from_mask(h, mask, &vks, start_mouse);
                            h = nh;
                            cand_frames.push(fr);
                        }
                        if let Some(vtraj) = verify_candidate_real_engine(
                            game,
                            verify_snap,
                            classifier,
                            record_settings,
                            &analysis,
                            &cand_frames,
                            start_room,
                            end_room,
                            end_pos,
                            end_grounded,
                        ) {
                            best_frames = cand_frames;
                            best_traj = vtraj;
                            used_surrogate = true;
                        }
                    }
                }
                if cached_surrogate.is_none() {
                    *cached_surrogate = Some(planner.export_cache(&analysis, record_settings));
                }
            }
        }

        // Pass B: Real-engine window chop (skip if segment contains Window Trick or RNG overrides)
        let has_special_events = best_frames
            .iter()
            .any(|f| f.new_time.is_some() || f.new_seed.is_some() || !f.events.is_empty());
        let mut chopped = 0usize;
        if !has_special_events && best_frames.len() > 2 {
            let pass_b_start = Instant::now();
            for &win_sz in &[8usize, 4, 2, 1] {
                let mut i = 0usize;
                while i + win_sz <= best_frames.len() && best_frames.len() > win_sz {
                    if pass_b_start.elapsed() > Duration::from_millis(1500) {
                        break;
                    }
                    let mut cand = Vec::with_capacity(best_frames.len() - win_sz);
                    cand.extend_from_slice(&best_frames[..i]);
                    cand.extend_from_slice(&best_frames[i + win_sz..]);
                    if let Some(vtraj) = verify_candidate_real_engine(
                        game,
                        verify_snap,
                        classifier,
                        record_settings,
                        &analysis,
                        &cand,
                        start_room,
                        end_room,
                        end_pos,
                        end_grounded,
                    ) {
                        best_frames = cand;
                        best_traj = vtraj;
                        chopped += win_sz;
                        continue;
                    }
                    i += (win_sz / 2).max(1);
                }
            }
        }

        let saved = orig_frames.saturating_sub(best_frames.len());
        let note = if saved == 0 {
            "Segment already near-optimal for this endpoint".to_owned()
        } else if used_surrogate && chopped > 0 {
            format!("Surrogate re-solve + chopped {} redundant frames", chopped)
        } else if used_surrogate {
            "Optimized via Surrogate path solver".to_owned()
        } else {
            format!("Chopped {} redundant frames in real engine", chopped)
        };

        Ok(SegmentOptResult {
            start_frame,
            orig_end_frame: end_frame,
            orig_frames,
            opt_frames: best_frames.len(),
            replacement: best_frames,
            traj: best_traj,
            target_room: end_room,
            note,
        })
    })();

    let _ = caller_snap.restore(game);
    game.virtual_fs = prev_vfs;
    game.speculative_sim = prev_spec;
    game.renderer.set_suppress_draws(prev_suppress);
    game.audio.set_suppress_output(prev_sup_audio);
    game.renderer.set_state(ui_renderer_state);
    res
}
