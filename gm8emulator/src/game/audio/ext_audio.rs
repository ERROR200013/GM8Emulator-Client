use super::{
    mixer::MixerHandle,
    mp3::Mp3Player,
    resampler::{LinearResampler, SkipSource},
    wav_compat::{detect_and_normalize_audio, transcode_to_wav_with_ffmpeg, DetectedAudio, FfmpegAudioInput},
    SoundParams,
};
use crate::{game::external::dll, gml};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU32, Ordering},
        Arc,
    },
};
use udon::{
    cycle::Cycle,
    rechanneler::Rechanneler,
    source::{ChannelCount, SampleRate, Source},
    wav::WavPlayer,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ExtAudioDll {
    GmFmodSimple,
    SuperSound,
    Caster,
}

pub struct MixerEmitCtx<'a> {
    pub handle: &'a MixerHandle,
    pub sample_rate: SampleRate,
    pub channel_count: ChannelCount,
    pub should_emit: bool,
}

#[derive(Clone)]
pub enum CachedExtPlayer {
    Wav(WavPlayer),
    Mp3(Mp3Player),
}

pub struct CachedExtAudio {
    pub player: CachedExtPlayer,
    pub duration_ns: u128,
    pub sample_rate: u32,
    pub channels: u16,
}

#[derive(Clone)]
pub struct ExtSound {
    pub id: i32,
    pub path_key: String,
    pub audio: Option<Arc<CachedExtAudio>>,
    pub group: i32,
    pub max_volume: f32,
    pub loop_count: i32,
    pub loop_start: f64,
    pub loop_end: f64,
    pub default_volume: f32,
    pub default_pitch: f32,
    pub frequency: f32,
}

#[derive(Clone)]
pub struct ExtInstance {
    pub inst_id: i32,
    pub sound_id: i32,
    pub mixer_id: i32,
    pub params: Arc<SoundParams>,
    pub volume: f32,
    pub paused: bool,
    pub muted: bool,
    pub looping: bool,
    pub start_time_ns: u128,
    pub pause_offset_ns: u128,
    pub end_time_ns: Option<u128>,
    pub group: i32,
    pub pitch: f32,
}

#[derive(Clone)]
pub struct ExtAudioSnapshot {
    sounds: HashMap<i32, ExtSound>,
    instances: HashMap<i32, ExtInstance>,
    ss_instances: HashMap<i32, i32>,
    group_volumes: HashMap<i32, f32>,
    group_paused: HashMap<i32, bool>,
    group_muted: HashMap<i32, bool>,
    master_volume: f32,
    next_sound_id: i32,
    next_instance_id: i32,
}

pub struct ExtAudioManager {
    decoded_cache: HashMap<String, Arc<CachedExtAudio>>,
    sounds: HashMap<i32, ExtSound>,
    instances: HashMap<i32, ExtInstance>,
    ss_instances: HashMap<i32, i32>,
    group_volumes: HashMap<i32, f32>,
    group_paused: HashMap<i32, bool>,
    group_muted: HashMap<i32, bool>,
    master_volume: f32,
    next_sound_id: i32,
    next_instance_id: i32,
}

impl ExtAudioManager {
    pub fn new() -> Self {
        Self {
            decoded_cache: HashMap::new(),
            sounds: HashMap::new(),
            instances: HashMap::new(),
            ss_instances: HashMap::new(),
            group_volumes: HashMap::new(),
            group_paused: HashMap::new(),
            group_muted: HashMap::new(),
            master_volume: 1.0,
            next_sound_id: 1,
            next_instance_id: 1,
        }
    }

    pub fn reset_logical(&mut self) {
        self.sounds.clear();
        self.instances.clear();
        self.ss_instances.clear();
        self.group_volumes.clear();
        self.group_paused.clear();
        self.group_muted.clear();
        self.master_volume = 1.0;
        self.next_sound_id = 1;
        self.next_instance_id = 1;
    }

    pub fn snapshot(&self) -> ExtAudioSnapshot {
        let mut instances = HashMap::with_capacity(self.instances.len());
        for (&id, inst) in &self.instances {
            let mut copy = inst.clone();
            copy.params = Arc::new(SoundParams {
                volume: AtomicU32::new(inst.params.volume.load(Ordering::Acquire)),
            });
            instances.insert(id, copy);
        }
        ExtAudioSnapshot {
            sounds: self.sounds.clone(),
            instances,
            ss_instances: self.ss_instances.clone(),
            group_volumes: self.group_volumes.clone(),
            group_paused: self.group_paused.clone(),
            group_muted: self.group_muted.clone(),
            master_volume: self.master_volume,
            next_sound_id: self.next_sound_id,
            next_instance_id: self.next_instance_id,
        }
    }

    pub fn restore_snapshot(&mut self, snap: ExtAudioSnapshot) {
        self.sounds = snap.sounds;
        self.instances = snap.instances;
        self.ss_instances = snap.ss_instances;
        self.group_volumes = snap.group_volumes;
        self.group_paused = snap.group_paused;
        self.group_muted = snap.group_muted;
        self.master_volume = snap.master_volume;
        self.next_sound_id = snap.next_sound_id;
        self.next_instance_id = snap.next_instance_id;
    }

    fn compute_gain(&self, sound: &ExtSound, inst: &ExtInstance) -> f32 {
        let g_paused = self.group_paused.get(&inst.group).copied().unwrap_or(false);
        let g_muted = self.group_muted.get(&inst.group).copied().unwrap_or(false);
        if inst.paused || g_paused || inst.muted || g_muted {
            return 0.0;
        }
        let g_vol = self.group_volumes.get(&inst.group).copied().unwrap_or(1.0);
        (inst.volume * sound.max_volume * g_vol * self.master_volume).clamp(0.0, 1.0)
    }

    fn refresh_instance_param(&self, inst_id: i32, emit_ctx: &MixerEmitCtx<'_>) {
        if !emit_ctx.should_emit {
            return;
        }
        if let Some(inst) = self.instances.get(&inst_id) {
            if let Some(sound) = self.sounds.get(&inst.sound_id) {
                let gain = self.compute_gain(sound, inst);
                inst.params.volume.store(gain.to_bits(), Ordering::Release);
            }
        }
    }

    fn refresh_all_params(&self, emit_ctx: &MixerEmitCtx<'_>) {
        if !emit_ctx.should_emit {
            return;
        }
        for inst in self.instances.values() {
            if let Some(sound) = self.sounds.get(&inst.sound_id) {
                let gain = self.compute_gain(sound, inst);
                inst.params.volume.store(gain.to_bits(), Ordering::Release);
            }
        }
    }

    fn emit_instance(&self, inst: &ExtInstance, emit_ctx: &MixerEmitCtx<'_>, skip_ns: u128) {
        if !emit_ctx.should_emit {
            return;
        }
        let _ = emit_ctx.handle.stop(inst.mixer_id);
        let g_paused = self.group_paused.get(&inst.group).copied().unwrap_or(false);
        if inst.paused || g_paused {
            return;
        }
        let Some(sound) = self.sounds.get(&inst.sound_id) else {
            return;
        };
        let Some(audio) = sound.audio.as_ref() else {
            return;
        };

        let gain = self.compute_gain(sound, inst);
        inst.params.volume.store(gain.to_bits(), Ordering::Release);

        let skip_frames = (skip_ns.saturating_mul(u128::from(audio.sample_rate))) / 1_000_000_000;
        let skip_samples = (skip_frames as usize).saturating_mul(usize::from(audio.channels));

        match &audio.player {
            CachedExtPlayer::Wav(wav) => {
                let src = LinearResampler::new(SkipSource::new(wav.clone(), skip_samples), emit_ctx.sample_rate);
                if inst.looping {
                    let _ = emit_ctx.handle.add(
                        Cycle::new(Rechanneler::new(src, emit_ctx.channel_count)),
                        inst.params.clone(),
                        inst.mixer_id,
                    );
                } else {
                    let _ = emit_ctx.handle.add(
                        Rechanneler::new(src, emit_ctx.channel_count),
                        inst.params.clone(),
                        inst.mixer_id,
                    );
                }
            },
            CachedExtPlayer::Mp3(mp3) => {
                let src = LinearResampler::new(SkipSource::new(mp3.clone(), skip_samples), emit_ctx.sample_rate);
                if inst.looping {
                    let _ = emit_ctx.handle.add(
                        Cycle::new(Rechanneler::new(src, emit_ctx.channel_count)),
                        inst.params.clone(),
                        inst.mixer_id,
                    );
                } else {
                    let _ = emit_ctx.handle.add(
                        Rechanneler::new(src, emit_ctx.channel_count),
                        inst.params.clone(),
                        inst.mixer_id,
                    );
                }
            },
        }
    }

    pub fn sync_to_mixer(&mut self, emit_ctx: &MixerEmitCtx<'_>, current_time_ns: u128) {
        if !emit_ctx.should_emit {
            return;
        }

        let mut finished = Vec::new();
        let ids: Vec<i32> = self.instances.keys().copied().collect();
        for inst_id in ids {
            let Some(inst) = self.instances.get(&inst_id) else {
                continue;
            };
            let Some(sound) = self.sounds.get(&inst.sound_id) else {
                finished.push(inst_id);
                continue;
            };
            let dur_ns = sound.audio.as_ref().map(|a| a.duration_ns).unwrap_or(0);
            let g_paused = self.group_paused.get(&inst.group).copied().unwrap_or(false);
            if inst.paused || g_paused {
                continue;
            }
            if inst.looping {
                let elapsed = current_time_ns.saturating_sub(inst.start_time_ns);
                let skip_ns = if dur_ns > 0 { elapsed % dur_ns } else { 0 };
                self.emit_instance(inst, emit_ctx, skip_ns);
            } else if let Some(end) = inst.end_time_ns {
                if end > current_time_ns && (end - current_time_ns) > 20_000_000 {
                    let rem = end - current_time_ns;
                    let skip_ns = dur_ns.saturating_sub(rem);
                    self.emit_instance(inst, emit_ctx, skip_ns);
                } else if end <= current_time_ns {
                    finished.push(inst_id);
                }
            }
        }
        for inst_id in finished {
            self.remove_instance(inst_id, emit_ctx);
        }
    }

    fn load_audio_file(
        &mut self,
        raw_path: &str,
        search_dirs: &[&Path],
        speculative_sim: bool,
    ) -> Option<(String, Option<Arc<CachedExtAudio>>)> {
        let resolved = resolve_audio_path(raw_path, search_dirs)?;
        let key = resolved.to_string_lossy().replace('\\', "/").to_ascii_lowercase();
        if let Some(cached) = self.decoded_cache.get(&key) {
            return Some((key, Some(Arc::clone(cached))));
        }
        if speculative_sim {
            return Some((key, None));
        }

        let data = std::fs::read(&resolved).ok()?.into_boxed_slice();
        let ext_bytes = resolved
            .extension()
            .and_then(std::ffi::OsStr::to_str)
            .map(str::as_bytes)
            .unwrap_or(b"");

        let decoded = decode_audio_bytes_or_ffmpeg(ext_bytes, data, &resolved)?;
        let arc = Arc::new(decoded);
        self.decoded_cache.insert(key.clone(), Arc::clone(&arc));
        Some((key, Some(arc)))
    }

    fn register_sound(&mut self, raw_path: &str, search_dirs: &[&Path], speculative_sim: bool) -> Option<i32> {
        let (path_key, audio) = self.load_audio_file(raw_path, search_dirs, speculative_sim)?;
        let id = self.next_sound_id;
        self.next_sound_id += 1;
        let sample_rate = audio.as_ref().map(|a| a.sample_rate as f32).unwrap_or(44100.0);
        self.sounds.insert(
            id,
            ExtSound {
                id,
                path_key,
                audio,
                group: 0,
                max_volume: 1.0,
                loop_count: -1,
                loop_start: 0.0,
                loop_end: 1.0,
                default_volume: 1.0,
                default_pitch: 1.0,
                frequency: sample_rate,
            },
        );
        Some(id)
    }

    fn start_instance(
        &mut self,
        sound_id: i32,
        looping: bool,
        start_paused: bool,
        volume_override: Option<f32>,
        current_time_ns: u128,
        emit_ctx: &MixerEmitCtx<'_>,
    ) -> i32 {
        let Some(sound) = self.sounds.get(&sound_id).cloned() else {
            return 0;
        };
        let inst_id = self.next_instance_id;
        self.next_instance_id += 1;
        let mixer_id = -(1000 + inst_id);
        let dur_ns = sound.audio.as_ref().map(|a| a.duration_ns).unwrap_or(0);
        let end_time_ns = if looping || start_paused {
            None
        } else {
            Some(current_time_ns.saturating_add(dur_ns))
        };

        let inst = ExtInstance {
            inst_id,
            sound_id,
            mixer_id,
            params: Arc::new(SoundParams {
                volume: AtomicU32::new(1.0f32.to_bits()),
            }),
            volume: volume_override.unwrap_or(sound.default_volume).clamp(0.0, 1.0),
            paused: start_paused,
            muted: false,
            looping,
            start_time_ns: current_time_ns,
            pause_offset_ns: 0,
            end_time_ns,
            group: sound.group,
            pitch: sound.default_pitch,
        };
        let gain = self.compute_gain(&sound, &inst);
        inst.params.volume.store(gain.to_bits(), Ordering::Release);

        self.emit_instance(&inst, emit_ctx, 0);
        self.instances.insert(inst_id, inst);
        inst_id
    }

    fn remove_instance(&mut self, inst_id: i32, emit_ctx: &MixerEmitCtx<'_>) {
        if let Some(inst) = self.instances.remove(&inst_id) {
            if emit_ctx.should_emit {
                let _ = emit_ctx.handle.stop(inst.mixer_id);
            }
            self.ss_instances.retain(|_, &mut v| v != inst_id);
        }
    }

    fn stop_sound_instances(&mut self, sound_id: i32, emit_ctx: &MixerEmitCtx<'_>) {
        let ids: Vec<i32> = self
            .instances
            .iter()
            .filter_map(|(&id, inst)| (inst.sound_id == sound_id).then_some(id))
            .collect();
        for id in ids {
            self.remove_instance(id, emit_ctx);
        }
        self.ss_instances.remove(&sound_id);
    }

    fn stop_all_instances(&mut self, emit_ctx: &MixerEmitCtx<'_>) {
        let ids: Vec<i32> = self.instances.keys().copied().collect();
        for id in ids {
            self.remove_instance(id, emit_ctx);
        }
        self.ss_instances.clear();
    }

    fn set_instance_paused(
        &mut self,
        inst_id: i32,
        paused: bool,
        current_time_ns: u128,
        emit_ctx: &MixerEmitCtx<'_>,
    ) -> bool {
        let Some(mut inst) = self.instances.get(&inst_id).cloned() else {
            return false;
        };
        if inst.paused == paused {
            return true;
        }
        let dur_ns = self
            .sounds
            .get(&inst.sound_id)
            .and_then(|s| s.audio.as_ref())
            .map(|a| a.duration_ns)
            .unwrap_or(0);

        if paused {
            let elapsed = current_time_ns.saturating_sub(inst.start_time_ns);
            inst.pause_offset_ns = if inst.looping && dur_ns > 0 {
                elapsed % dur_ns
            } else {
                elapsed.min(dur_ns)
            };
            inst.paused = true;
            inst.end_time_ns = None;
            self.instances.insert(inst_id, inst.clone());
            if emit_ctx.should_emit {
                let _ = emit_ctx.handle.stop(inst.mixer_id);
            }
        } else {
            let offset = inst.pause_offset_ns;
            inst.paused = false;
            inst.start_time_ns = current_time_ns.saturating_sub(offset);
            inst.end_time_ns = if inst.looping {
                None
            } else {
                Some(current_time_ns.saturating_add(dur_ns.saturating_sub(offset)))
            };
            self.instances.insert(inst_id, inst.clone());
            self.emit_instance(&inst, emit_ctx, offset);
        }
        true
    }

    pub fn call(
        &mut self,
        dll: ExtAudioDll,
        symbol: &str,
        ret_type: dll::ValueType,
        args: &[gml::Value],
        decode_str: &dyn Fn(&gml::String) -> String,
        search_dirs: &[&Path],
        current_time_ns: u128,
        speculative_sim: bool,
        emit_ctx: &MixerEmitCtx<'_>,
    ) -> gml::Value {
        let arg_f64 = |idx: usize, default: f64| -> f64 {
            match args.get(idx) {
                Some(gml::Value::Real(r)) => f64::from(*r),
                Some(gml::Value::Str(s)) => decode_str(s).trim().parse::<f64>().unwrap_or(default),
                None => default,
            }
        };
        let arg_i32 = |idx: usize, default: i32| -> i32 { arg_f64(idx, f64::from(default)).round() as i32 };
        let arg_str = |idx: usize| -> String {
            match args.get(idx) {
                Some(gml::Value::Str(s)) => decode_str(s),
                _ => String::new(),
            }
        };

        let sym = symbol.trim();
        let default_ret = || match ret_type {
            dll::ValueType::Real => gml::Value::Real(0.0.into()),
            dll::ValueType::Str => gml::Value::Str("".into()),
        };

        match dll {
            ExtAudioDll::GmFmodSimple => self.dispatch_fmod(
                sym,
                ret_type,
                &arg_f64,
                &arg_i32,
                &arg_str,
                search_dirs,
                current_time_ns,
                speculative_sim,
                emit_ctx,
            ),
            ExtAudioDll::SuperSound => self.dispatch_supersound(
                sym,
                ret_type,
                &arg_f64,
                &arg_i32,
                &arg_str,
                search_dirs,
                current_time_ns,
                speculative_sim,
                emit_ctx,
            ),
            ExtAudioDll::Caster => self.dispatch_caster(
                sym,
                ret_type,
                &arg_f64,
                &arg_i32,
                &arg_str,
                search_dirs,
                current_time_ns,
                speculative_sim,
                emit_ctx,
            ),
        }
        .unwrap_or_else(default_ret)
    }

    #[allow(clippy::too_many_arguments)]
    fn dispatch_fmod(
        &mut self,
        sym: &str,
        _ret_type: dll::ValueType,
        arg_f64: &dyn Fn(usize, f64) -> f64,
        arg_i32: &dyn Fn(usize, i32) -> i32,
        arg_str: &dyn Fn(usize) -> String,
        search_dirs: &[&Path],
        current_time_ns: u128,
        speculative_sim: bool,
        emit_ctx: &MixerEmitCtx<'_>,
    ) -> Option<gml::Value> {
        let val = match sym.to_ascii_lowercase().as_str() {
            "fmodinit" => 1.0,
            "fmodfree" => {
                self.stop_all_instances(emit_ctx);
                self.sounds.clear();
                1.0
            },
            "fmodupdate" | "fmodsetpassword" | "fmodsoundisstreamed" => 0.0,
            "fmodsoundadd" | "fmodsoundaddasyncstream" | "fmodsoundaddfrom" => {
                let raw = arg_str(0);
                f64::from(self.register_sound(&raw, search_dirs, speculative_sim).unwrap_or(0))
            },
            "fmodsoundfree" => {
                let sid = arg_i32(0, 0);
                self.stop_sound_instances(sid, emit_ctx);
                self.sounds.remove(&sid);
                1.0
            },
            "fmodsoundsetgroup" => {
                let sid = arg_i32(0, 0);
                let grp = arg_i32(1, 0);
                if let Some(s) = self.sounds.get_mut(&sid) {
                    s.group = grp;
                    1.0
                } else {
                    0.0
                }
            },
            "fmodsoundsetmaxvolume" => {
                let sid = arg_i32(0, 0);
                let vol = (arg_f64(1, 1.0) as f32).clamp(0.0, 1.0);
                if let Some(s) = self.sounds.get_mut(&sid) {
                    s.max_volume = vol;
                    self.refresh_all_params(emit_ctx);
                    1.0
                } else {
                    0.0
                }
            },
            "fmodsoundgetmaxvolume" => self.sounds.get(&arg_i32(0, 0)).map(|s| f64::from(s.max_volume)).unwrap_or(0.0),
            "fmodsoundsetloopcount" => {
                let sid = arg_i32(0, 0);
                let cnt = arg_i32(1, -1);
                if let Some(s) = self.sounds.get_mut(&sid) {
                    s.loop_count = cnt;
                    1.0
                } else {
                    0.0
                }
            },
            "fmodsoundsetlooppoints" => {
                let sid = arg_i32(0, 0);
                let st = arg_f64(1, 0.0).clamp(0.0, 1.0);
                let en = arg_f64(2, 1.0).clamp(0.0, 1.0);
                if let Some(s) = self.sounds.get_mut(&sid) {
                    s.loop_start = st;
                    s.loop_end = en;
                    1.0
                } else {
                    0.0
                }
            },
            "fmodsoundgetlength" => self
                .sounds
                .get(&arg_i32(0, 0))
                .and_then(|s| s.audio.as_ref())
                .map(|a| a.duration_ns as f64 / 1_000_000.0)
                .unwrap_or(0.0),
            "fmodsoundgetnumchannels" => self
                .sounds
                .get(&arg_i32(0, 0))
                .and_then(|s| s.audio.as_ref())
                .map(|a| f64::from(a.channels))
                .unwrap_or(0.0),
            "fmodsoundplay" | "fmodsoundplay3d" => {
                let sid = arg_i32(0, 0);
                let paused = arg_f64(1, 0.0) != 0.0;
                f64::from(self.start_instance(sid, false, paused, None, current_time_ns, emit_ctx))
            },
            "fmodsoundloop" | "fmodsoundloop3d" => {
                let sid = arg_i32(0, 0);
                let paused = arg_f64(1, 0.0) != 0.0;
                f64::from(self.start_instance(sid, true, paused, None, current_time_ns, emit_ctx))
            },
            "fmodinstancestop" => {
                let iid = arg_i32(0, 0);
                self.remove_instance(iid, emit_ctx);
                1.0
            },
            "fmodinstanceisplaying" => {
                let iid = arg_i32(0, 0);
                if let Some(inst) = self.instances.get(&iid) {
                    if inst.looping || inst.paused {
                        1.0
                    } else if let Some(end) = inst.end_time_ns {
                        if end > current_time_ns { 1.0 } else { 0.0 }
                    } else {
                        0.0
                    }
                } else {
                    0.0
                }
            },
            "fmodinstancesetpaused" => {
                let iid = arg_i32(0, 0);
                let paused = arg_f64(1, 0.0) != 0.0;
                if self.set_instance_paused(iid, paused, current_time_ns, emit_ctx) {
                    1.0
                } else {
                    0.0
                }
            },
            "fmodinstancegetpaused" => {
                if self.instances.get(&arg_i32(0, 0)).map(|i| i.paused).unwrap_or(false) {
                    1.0
                } else {
                    0.0
                }
            },
            "fmodinstancesetvolume" => {
                let iid = arg_i32(0, 0);
                let vol = (arg_f64(1, 1.0) as f32).clamp(0.0, 1.0);
                if let Some(inst) = self.instances.get_mut(&iid) {
                    inst.volume = vol;
                    self.refresh_instance_param(iid, emit_ctx);
                    1.0
                } else {
                    0.0
                }
            },
            "fmodinstancegetvolume" => self.instances.get(&arg_i32(0, 0)).map(|i| f64::from(i.volume)).unwrap_or(0.0),
            "fmodinstancesetmuted" => {
                let iid = arg_i32(0, 0);
                let muted = arg_f64(1, 0.0) != 0.0;
                if let Some(inst) = self.instances.get_mut(&iid) {
                    inst.muted = muted;
                    self.refresh_instance_param(iid, emit_ctx);
                    1.0
                } else {
                    0.0
                }
            },
            "fmodinstancegetmuted" => {
                if self.instances.get(&arg_i32(0, 0)).map(|i| i.muted).unwrap_or(false) {
                    1.0
                } else {
                    0.0
                }
            },
            "fmodinstancesetposition" => {
                let iid = arg_i32(0, 0);
                let pos = arg_f64(1, 0.0).clamp(0.0, 1.0);
                if let Some(mut inst) = self.instances.get(&iid).cloned() {
                    let dur_ns = self
                        .sounds
                        .get(&inst.sound_id)
                        .and_then(|s| s.audio.as_ref())
                        .map(|a| a.duration_ns)
                        .unwrap_or(0);
                    let offset_ns = (pos * dur_ns as f64).round() as u128;
                    if inst.paused {
                        inst.pause_offset_ns = offset_ns;
                        self.instances.insert(iid, inst);
                    } else {
                        inst.start_time_ns = current_time_ns.saturating_sub(offset_ns);
                        inst.end_time_ns = if inst.looping {
                            None
                        } else {
                            Some(current_time_ns.saturating_add(dur_ns.saturating_sub(offset_ns)))
                        };
                        self.instances.insert(iid, inst.clone());
                        self.emit_instance(&inst, emit_ctx, offset_ns);
                    }
                    1.0
                } else {
                    0.0
                }
            },
            "fmodinstancegetposition" => {
                let iid = arg_i32(0, 0);
                if let Some(inst) = self.instances.get(&iid) {
                    let dur_ns = self
                        .sounds
                        .get(&inst.sound_id)
                        .and_then(|s| s.audio.as_ref())
                        .map(|a| a.duration_ns)
                        .unwrap_or(0);
                    if dur_ns == 0 {
                        0.0
                    } else {
                        let offset = if inst.paused {
                            inst.pause_offset_ns
                        } else {
                            let elapsed = current_time_ns.saturating_sub(inst.start_time_ns);
                            if inst.looping { elapsed % dur_ns } else { elapsed.min(dur_ns) }
                        };
                        (offset as f64 / dur_ns as f64).clamp(0.0, 1.0)
                    }
                } else {
                    0.0
                }
            },
            "fmodinstancegetsound" => self.instances.get(&arg_i32(0, 0)).map(|i| f64::from(i.sound_id)).unwrap_or(0.0),
            "fmodinstancesetfrequency" => {
                let iid = arg_i32(0, 0);
                let freq = arg_f64(1, 44100.0) as f32;
                if let Some(inst) = self.instances.get(&iid) {
                    if let Some(s) = self.sounds.get_mut(&inst.sound_id) {
                        s.frequency = freq;
                    }
                    1.0
                } else {
                    0.0
                }
            },
            "fmodinstancegetfrequency" => self
                .instances
                .get(&arg_i32(0, 0))
                .and_then(|i| self.sounds.get(&i.sound_id))
                .map(|s| f64::from(s.frequency))
                .unwrap_or(44100.0),
            "fmodinstancesetpitch" => {
                let iid = arg_i32(0, 0);
                let p = arg_f64(1, 1.0) as f32;
                if let Some(inst) = self.instances.get_mut(&iid) {
                    inst.pitch = p;
                    1.0
                } else {
                    0.0
                }
            },
            "fmodinstancegetpitch" => self.instances.get(&arg_i32(0, 0)).map(|i| f64::from(i.pitch)).unwrap_or(1.0),
            "fmodallstop" => {
                self.stop_all_instances(emit_ctx);
                1.0
            },
            "fmodgroupstop" => {
                let grp = arg_i32(0, 0);
                let ids: Vec<i32> = self
                    .instances
                    .iter()
                    .filter_map(|(&id, inst)| (inst.group == grp).then_some(id))
                    .collect();
                for id in ids {
                    self.remove_instance(id, emit_ctx);
                }
                1.0
            },
            "fmodgroupsetvolume" => {
                let grp = arg_i32(0, 0);
                let vol = (arg_f64(1, 1.0) as f32).clamp(0.0, 1.0);
                self.group_volumes.insert(grp, vol);
                self.refresh_all_params(emit_ctx);
                1.0
            },
            "fmodgroupgetvolume" => f64::from(self.group_volumes.get(&arg_i32(0, 0)).copied().unwrap_or(1.0)),
            "fmodgroupsetpaused" => {
                let grp = arg_i32(0, 0);
                let paused = arg_f64(1, 0.0) != 0.0;
                self.group_paused.insert(grp, paused);
                let ids: Vec<i32> = self
                    .instances
                    .iter()
                    .filter_map(|(&id, inst)| (inst.group == grp).then_some(id))
                    .collect();
                for id in ids {
                    if let Some(inst) = self.instances.get(&id).cloned() {
                        if paused {
                            if emit_ctx.should_emit {
                                let _ = emit_ctx.handle.stop(inst.mixer_id);
                            }
                        } else if !inst.paused {
                            let dur_ns = self
                                .sounds
                                .get(&inst.sound_id)
                                .and_then(|s| s.audio.as_ref())
                                .map(|a| a.duration_ns)
                                .unwrap_or(0);
                            let elapsed = current_time_ns.saturating_sub(inst.start_time_ns);
                            let skip_ns = if inst.looping && dur_ns > 0 { elapsed % dur_ns } else { elapsed };
                            self.emit_instance(&inst, emit_ctx, skip_ns);
                        }
                    }
                }
                1.0
            },
            "fmodgroupsetmuted" => {
                let grp = arg_i32(0, 0);
                let muted = arg_f64(1, 0.0) != 0.0;
                self.group_muted.insert(grp, muted);
                self.refresh_all_params(emit_ctx);
                1.0
            },
            "fmodmastersetvolume" => {
                self.master_volume = (arg_f64(0, 1.0) as f32).clamp(0.0, 1.0);
                self.refresh_all_params(emit_ctx);
                1.0
            },
            "fmodmastergetvolume" => f64::from(self.master_volume),
            "fmodgetnuminstances" => self.instances.len() as f64,
            _ => return None,
        };
        Some(gml::Value::Real(val.into()))
    }

    #[allow(clippy::too_many_arguments)]
    fn dispatch_supersound(
        &mut self,
        sym: &str,
        ret_type: dll::ValueType,
        arg_f64: &dyn Fn(usize, f64) -> f64,
        arg_i32: &dyn Fn(usize, i32) -> i32,
        arg_str: &dyn Fn(usize) -> String,
        search_dirs: &[&Path],
        current_time_ns: u128,
        speculative_sim: bool,
        emit_ctx: &MixerEmitCtx<'_>,
    ) -> Option<gml::Value> {
        let val = match sym.to_ascii_lowercase().as_str() {
            "ss_init" => {
                return Some(match ret_type {
                    dll::ValueType::Str => gml::Value::Str("Yes".into()),
                    dll::ValueType::Real => gml::Value::Real(1.0.into()),
                });
            },
            "ss_unload" => {
                self.stop_all_instances(emit_ctx);
                self.sounds.clear();
                1.0
            },
            "ss_loadsound" => {
                let raw = arg_str(0);
                f64::from(self.register_sound(&raw, search_dirs, speculative_sim).unwrap_or(0))
            },
            "ss_freesound" => {
                let sid = arg_i32(0, 0);
                self.stop_sound_instances(sid, emit_ctx);
                self.sounds.remove(&sid);
                1.0
            },
            "ss_playsound" => {
                let sid = arg_i32(0, 0);
                self.stop_sound_instances(sid, emit_ctx);
                let iid = self.start_instance(sid, false, false, None, current_time_ns, emit_ctx);
                if iid > 0 {
                    self.ss_instances.insert(sid, iid);
                    1.0
                } else {
                    0.0
                }
            },
            "ss_loopsound" => {
                let sid = arg_i32(0, 0);
                self.stop_sound_instances(sid, emit_ctx);
                let iid = self.start_instance(sid, true, false, None, current_time_ns, emit_ctx);
                if iid > 0 {
                    self.ss_instances.insert(sid, iid);
                    1.0
                } else {
                    0.0
                }
            },
            "ss_stopsound" => {
                let sid = arg_i32(0, 0);
                self.stop_sound_instances(sid, emit_ctx);
                1.0
            },
            "ss_pausesound" => {
                let sid = arg_i32(0, 0);
                if let Some(&iid) = self.ss_instances.get(&sid) {
                    let _ = self.set_instance_paused(iid, true, current_time_ns, emit_ctx);
                }
                1.0
            },
            "ss_resumesound" => {
                let sid = arg_i32(0, 0);
                if let Some(&iid) = self.ss_instances.get(&sid) {
                    let _ = self.set_instance_paused(iid, false, current_time_ns, emit_ctx);
                }
                1.0
            },
            "ss_issoundplaying" => {
                let sid = arg_i32(0, 0);
                if let Some(&iid) = self.ss_instances.get(&sid) {
                    if let Some(inst) = self.instances.get(&iid) {
                        if inst.paused {
                            0.0
                        } else if inst.looping || inst.end_time_ns.map(|e| e > current_time_ns).unwrap_or(false) {
                            1.0
                        } else {
                            0.0
                        }
                    } else {
                        0.0
                    }
                } else {
                    0.0
                }
            },
            "ss_issoundpaused" => {
                let sid = arg_i32(0, 0);
                let paused = self
                    .ss_instances
                    .get(&sid)
                    .and_then(|iid| self.instances.get(iid))
                    .map(|i| i.paused)
                    .unwrap_or(false);
                if paused { 1.0 } else { 0.0 }
            },
            "ss_ishandlevalid" => {
                if self.sounds.contains_key(&arg_i32(0, 0)) { 1.0 } else { 0.0 }
            },
            "ss_setsoundvol" => {
                let sid = arg_i32(0, 0);
                let vol = (arg_f64(1, 10000.0) / 10000.0).clamp(0.0, 1.0) as f32;
                if let Some(s) = self.sounds.get_mut(&sid) {
                    s.default_volume = vol;
                }
                if let Some(&iid) = self.ss_instances.get(&sid) {
                    if let Some(inst) = self.instances.get_mut(&iid) {
                        inst.volume = vol;
                    }
                    self.refresh_instance_param(iid, emit_ctx);
                }
                1.0
            },
            "ss_getsoundvol" => {
                let sid = arg_i32(0, 0);
                self.sounds
                    .get(&sid)
                    .map(|s| f64::from(s.default_volume) * 10000.0)
                    .unwrap_or(0.0)
            },
            "ss_setsoundposition" => {
                let sid = arg_i32(0, 0);
                let pos_ms = arg_f64(1, 0.0).max(0.0);
                if let Some(&iid) = self.ss_instances.get(&sid) {
                    if let Some(mut inst) = self.instances.get(&iid).cloned() {
                        let dur_ns = self
                            .sounds
                            .get(&sid)
                            .and_then(|s| s.audio.as_ref())
                            .map(|a| a.duration_ns)
                            .unwrap_or(0);
                        let offset_ns = ((pos_ms * 1_000_000.0) as u128).min(dur_ns);
                        if inst.paused {
                            inst.pause_offset_ns = offset_ns;
                            self.instances.insert(iid, inst);
                        } else {
                            inst.start_time_ns = current_time_ns.saturating_sub(offset_ns);
                            inst.end_time_ns = if inst.looping {
                                None
                            } else {
                                Some(current_time_ns.saturating_add(dur_ns.saturating_sub(offset_ns)))
                            };
                            self.instances.insert(iid, inst.clone());
                            self.emit_instance(&inst, emit_ctx, offset_ns);
                        }
                    }
                }
                1.0
            },
            "ss_getsoundposition" => {
                let sid = arg_i32(0, 0);
                if let Some(&iid) = self.ss_instances.get(&sid) {
                    if let Some(inst) = self.instances.get(&iid) {
                        let offset = if inst.paused {
                            inst.pause_offset_ns
                        } else {
                            current_time_ns.saturating_sub(inst.start_time_ns)
                        };
                        offset as f64 / 1_000_000.0
                    } else {
                        0.0
                    }
                } else {
                    0.0
                }
            },
            "ss_getsoundlength" => self
                .sounds
                .get(&arg_i32(0, 0))
                .and_then(|s| s.audio.as_ref())
                .map(|a| a.duration_ns as f64 / 1_000_000.0)
                .unwrap_or(0.0),
            "ss_setsoundfreq" => {
                let sid = arg_i32(0, 0);
                if let Some(s) = self.sounds.get_mut(&sid) {
                    s.frequency = arg_f64(1, 44100.0) as f32;
                }
                1.0
            },
            "ss_getsoundfreq" => self
                .sounds
                .get(&arg_i32(0, 0))
                .map(|s| f64::from(s.frequency))
                .unwrap_or(44100.0),
            "ss_setsoundpan" | "ss_getsoundpan" => 0.0,
            _ => return None,
        };
        Some(gml::Value::Real(val.into()))
    }

    #[allow(clippy::too_many_arguments)]
    fn dispatch_caster(
        &mut self,
        sym: &str,
        _ret_type: dll::ValueType,
        arg_f64: &dyn Fn(usize, f64) -> f64,
        arg_i32: &dyn Fn(usize, i32) -> i32,
        arg_str: &dyn Fn(usize) -> String,
        search_dirs: &[&Path],
        current_time_ns: u128,
        speculative_sim: bool,
        emit_ctx: &MixerEmitCtx<'_>,
    ) -> Option<gml::Value> {
        let lower = sym.to_ascii_lowercase();
        let val = match lower.as_str() {
            "caster_init" => 1.0,
            "caster_version" => return Some(gml::Value::Str("1.0".into())),
            "caster_error_message" => return Some(gml::Value::Str("".into())),
            "caster_load" => {
                let raw = arg_str(0);
                f64::from(self.register_sound(&raw, search_dirs, speculative_sim).unwrap_or(-1))
            },
            "caster_free" => {
                let sid = arg_i32(0, -1);
                self.stop_sound_instances(sid, emit_ctx);
                self.sounds.remove(&sid);
                0.0
            },
            "caster_play" => {
                let sid = arg_i32(0, -1);
                let vol = args_opt_vol(args_len_val(arg_f64, 1));
                self.stop_sound_instances(sid, emit_ctx);
                let iid = self.start_instance(sid, false, false, vol, current_time_ns, emit_ctx);
                if iid > 0 {
                    self.ss_instances.insert(sid, iid);
                    1.0
                } else {
                    0.0
                }
            },
            "caster_loop" => {
                let sid = arg_i32(0, -1);
                let vol = args_opt_vol(args_len_val(arg_f64, 1));
                self.stop_sound_instances(sid, emit_ctx);
                let iid = self.start_instance(sid, true, false, vol, current_time_ns, emit_ctx);
                if iid > 0 {
                    self.ss_instances.insert(sid, iid);
                    1.0
                } else {
                    0.0
                }
            },
            "caster_stop" => {
                let sid = arg_i32(0, -1);
                self.stop_sound_instances(sid, emit_ctx);
                0.0
            },
            "caster_stop_all" => {
                self.stop_all_instances(emit_ctx);
                0.0
            },
            "caster_pause" => {
                let sid = arg_i32(0, -1);
                if let Some(&iid) = self.ss_instances.get(&sid) {
                    let _ = self.set_instance_paused(iid, true, current_time_ns, emit_ctx);
                }
                0.0
            },
            "caster_pause_all" => {
                let ids: Vec<i32> = self.instances.keys().copied().collect();
                for iid in ids {
                    let _ = self.set_instance_paused(iid, true, current_time_ns, emit_ctx);
                }
                0.0
            },
            "caster_resume" => {
                let sid = arg_i32(0, -1);
                if let Some(&iid) = self.ss_instances.get(&sid) {
                    let _ = self.set_instance_paused(iid, false, current_time_ns, emit_ctx);
                }
                0.0
            },
            "caster_resume_all" => {
                let ids: Vec<i32> = self.instances.keys().copied().collect();
                for iid in ids {
                    let _ = self.set_instance_paused(iid, false, current_time_ns, emit_ctx);
                }
                0.0
            },
            "caster_is_playing" => {
                let sid = arg_i32(0, -1);
                if let Some(&iid) = self.ss_instances.get(&sid) {
                    if let Some(inst) = self.instances.get(&iid) {
                        if !inst.paused && (inst.looping || inst.end_time_ns.map(|e| e > current_time_ns).unwrap_or(false))
                        {
                            1.0
                        } else {
                            0.0
                        }
                    } else {
                        0.0
                    }
                } else {
                    0.0
                }
            },
            "caster_is_paused" => {
                let sid = arg_i32(0, -1);
                let paused = self
                    .ss_instances
                    .get(&sid)
                    .and_then(|iid| self.instances.get(iid))
                    .map(|i| i.paused)
                    .unwrap_or(false);
                if paused { 1.0 } else { 0.0 }
            },
            "caster_is_loaded" => {
                if self.sounds.contains_key(&arg_i32(0, -1)) { 1.0 } else { 0.0 }
            },
            "caster_set_volume" => {
                let sid = arg_i32(0, -1);
                let vol = (arg_f64(1, 1.0) as f32).clamp(0.0, 1.0);
                if let Some(s) = self.sounds.get_mut(&sid) {
                    s.default_volume = vol;
                }
                if let Some(&iid) = self.ss_instances.get(&sid) {
                    if let Some(inst) = self.instances.get_mut(&iid) {
                        inst.volume = vol;
                    }
                    self.refresh_instance_param(iid, emit_ctx);
                }
                0.0
            },
            "caster_get_volume" => self
                .sounds
                .get(&arg_i32(0, -1))
                .map(|s| f64::from(s.default_volume))
                .unwrap_or(1.0),
            "caster_set_pitch" => {
                let sid = arg_i32(0, -1);
                let p = arg_f64(1, 1.0) as f32;
                if let Some(s) = self.sounds.get_mut(&sid) {
                    s.default_pitch = p;
                }
                if let Some(&iid) = self.ss_instances.get(&sid) {
                    if let Some(inst) = self.instances.get_mut(&iid) {
                        inst.pitch = p;
                    }
                }
                0.0
            },
            "caster_get_pitch" => self
                .sounds
                .get(&arg_i32(0, -1))
                .map(|s| f64::from(s.default_pitch))
                .unwrap_or(1.0),
            "caster_set_panning" | "caster_get_panning" => 0.0,
            _ => return None,
        };
        Some(gml::Value::Real(val.into()))
    }
}

#[inline]
fn args_len_val(arg_f64: &dyn Fn(usize, f64) -> f64, idx: usize) -> f64 {
    arg_f64(idx, f64::NAN)
}

#[inline]
fn args_opt_vol(v: f64) -> Option<f32> {
    if v.is_nan() {
        None
    } else {
        Some((v as f32).clamp(0.0, 1.0))
    }
}

fn decode_audio_bytes_or_ffmpeg(ext_bytes: &[u8], data: Box<[u8]>, resolved_path: &Path) -> Option<CachedExtAudio> {
    match detect_and_normalize_audio(ext_bytes, data.clone()) {
        DetectedAudio::Wav(wav_bytes) => {
            if let Ok(wav) = WavPlayer::new(wav_bytes) {
                let sample_rate = wav.sample_rate().get();
                let channels = wav.channel_count().get();
                let duration_ns = super::length_to_ns(wav.length(), sample_rate, channels);
                return Some(CachedExtAudio {
                    player: CachedExtPlayer::Wav(wav),
                    duration_ns,
                    sample_rate,
                    channels,
                });
            }
        },
        DetectedAudio::Mp3(mp3_bytes) => {
            if let Ok(mp3) = Mp3Player::new(mp3_bytes) {
                let sample_rate = mp3.sample_rate().get();
                let channels = mp3.channel_count().get();
                let duration_ns = super::length_to_ns(mp3.length(), sample_rate, 1);
                return Some(CachedExtAudio {
                    player: CachedExtPlayer::Mp3(mp3),
                    duration_ns,
                    sample_rate,
                    channels,
                });
            }
        },
        DetectedAudio::Unknown => {},
    }

    // Fallback: try raw WavPlayer / Mp3Player directly, then FFmpeg (.ogg / .flac / .wma / .m4a / .opus)
    if let Ok(wav) = WavPlayer::new(data.clone()) {
        let sample_rate = wav.sample_rate().get();
        let channels = wav.channel_count().get();
        let duration_ns = super::length_to_ns(wav.length(), sample_rate, channels);
        return Some(CachedExtAudio {
            player: CachedExtPlayer::Wav(wav),
            duration_ns,
            sample_rate,
            channels,
        });
    }
    if let Ok(mp3) = Mp3Player::new(data) {
        let sample_rate = mp3.sample_rate().get();
        let channels = mp3.channel_count().get();
        let duration_ns = super::length_to_ns(mp3.length(), sample_rate, 1);
        return Some(CachedExtAudio {
            player: CachedExtPlayer::Mp3(mp3),
            duration_ns,
            sample_rate,
            channels,
        });
    }

    let transcoded = transcode_to_wav_with_ffmpeg(FfmpegAudioInput::FilePath(resolved_path))?;
    let wav = WavPlayer::new(transcoded).ok()?;
    let sample_rate = wav.sample_rate().get();
    let channels = wav.channel_count().get();
    let duration_ns = super::length_to_ns(wav.length(), sample_rate, channels);
    Some(CachedExtAudio {
        player: CachedExtPlayer::Wav(wav),
        duration_ns,
        sample_rate,
        channels,
    })
}

pub fn resolve_audio_path(raw: &str, search_dirs: &[&Path]) -> Option<PathBuf> {
    let trimmed = raw.trim().trim_matches('"');
    if trimmed.is_empty() {
        return None;
    }
    let norm = trimmed.replace('\\', "/");
    let rel = Path::new(&norm);

    let mut candidates = Vec::with_capacity(1 + search_dirs.len());
    candidates.push(rel.to_path_buf());
    if !rel.is_absolute() {
        for dir in search_dirs {
            if !dir.as_os_str().is_empty() {
                candidates.push(dir.join(rel));
            }
        }
    }

    for cand in &candidates {
        if cand.is_file() {
            return Some(cand.clone());
        }
    }

    // Case-insensitive filename fallback in existing parent directories
    for cand in &candidates {
        if let (Some(parent), Some(fname)) = (cand.parent(), cand.file_name().and_then(|s| s.to_str())) {
            if parent.is_dir() {
                if let Ok(entries) = std::fs::read_dir(parent) {
                    for entry in entries.flatten() {
                        let p = entry.path();
                        if p.is_file() {
                            if let Some(ename) = p.file_name().and_then(|s| s.to_str()) {
                                if ename.eq_ignore_ascii_case(fname) {
                                    return Some(p);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    None
}
