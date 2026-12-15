use super::{
    mixer::MixerHandle,
    mp3::Mp3Player,
    resampler::{LinearResampler, SkipSource},
    wav_compat::{detect_and_normalize_audio, transcode_to_wav_with_ffmpeg, DetectedAudio, FfmpegAudioInput},
    SoundParams,
};
use crate::{game::external::dll, gml};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, VecDeque},
    fs::File,
    io::{Read, Seek, SeekFrom},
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

const MAX_DECODED_AUDIO_ENTRIES: usize = 8;
const MAX_DECODED_AUDIO_BYTES: usize = 192 * 1024 * 1024;

#[derive(Clone, Copy, Debug)]
struct ExtAudioMeta {
    duration_ns: u128,
    sample_rate: u32,
    channels: u16,
}

pub struct CachedExtAudio {
    pub player: CachedExtPlayer,
    pub duration_ns: u128,
    pub sample_rate: u32,
    pub channels: u16,
    pub approx_bytes: usize,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct ExtSound {
    pub id: i32,
    pub path_key: String,
    pub duration_ns: u128,
    pub sample_rate: u32,
    pub channels: u16,
    pub metadata_loaded: bool,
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

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ExtInstanceSaved {
    pub inst_id: i32,
    pub sound_id: i32,
    pub mixer_id: i32,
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

#[derive(Clone, Serialize, Deserialize)]
pub struct ExtAudioSavedState {
    sounds: HashMap<i32, ExtSound>,
    instances: HashMap<i32, ExtInstanceSaved>,
    ss_instances: HashMap<i32, i32>,
    group_volumes: HashMap<i32, f32>,
    group_paused: HashMap<i32, bool>,
    group_muted: HashMap<i32, bool>,
    master_volume: f32,
    next_sound_id: i32,
    next_instance_id: i32,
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

impl ExtAudioSnapshot {
    pub fn to_saved(&self) -> ExtAudioSavedState {
        let instances = self
            .instances
            .iter()
            .map(|(&id, inst)| {
                (
                    id,
                    ExtInstanceSaved {
                        inst_id: inst.inst_id,
                        sound_id: inst.sound_id,
                        mixer_id: inst.mixer_id,
                        volume: inst.volume,
                        paused: inst.paused,
                        muted: inst.muted,
                        looping: inst.looping,
                        start_time_ns: inst.start_time_ns,
                        pause_offset_ns: inst.pause_offset_ns,
                        end_time_ns: inst.end_time_ns,
                        group: inst.group,
                        pitch: inst.pitch,
                    },
                )
            })
            .collect();
        ExtAudioSavedState {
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
}

impl ExtAudioSavedState {
    pub fn into_snapshot(self) -> ExtAudioSnapshot {
        let instances = self
            .instances
            .into_iter()
            .map(|(id, saved)| {
                (
                    id,
                    ExtInstance {
                        inst_id: saved.inst_id,
                        sound_id: saved.sound_id,
                        mixer_id: saved.mixer_id,
                        params: Arc::new(SoundParams {
                            volume: AtomicU32::new(1.0f32.to_bits()),
                        }),
                        volume: saved.volume,
                        paused: saved.paused,
                        muted: saved.muted,
                        looping: saved.looping,
                        start_time_ns: saved.start_time_ns,
                        pause_offset_ns: saved.pause_offset_ns,
                        end_time_ns: saved.end_time_ns,
                        group: saved.group,
                        pitch: saved.pitch,
                    },
                )
            })
            .collect();
        ExtAudioSnapshot {
            sounds: self.sounds,
            instances,
            ss_instances: self.ss_instances,
            group_volumes: self.group_volumes,
            group_paused: self.group_paused,
            group_muted: self.group_muted,
            master_volume: self.master_volume,
            next_sound_id: self.next_sound_id,
            next_instance_id: self.next_instance_id,
        }
    }
}

pub struct ExtAudioManager {
    metadata_cache: HashMap<String, ExtAudioMeta>,
    decoded_cache: HashMap<String, Arc<CachedExtAudio>>,
    decoded_lru: VecDeque<String>,
    decoded_bytes: usize,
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
            metadata_cache: HashMap::new(),
            decoded_cache: HashMap::new(),
            decoded_lru: VecDeque::new(),
            decoded_bytes: 0,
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

    fn touch_decoded_cache(&mut self, key: &str) {
        if let Some(pos) = self.decoded_lru.iter().position(|k| k == key) {
            self.decoded_lru.remove(pos);
        }
        self.decoded_lru.push_back(key.to_owned());
    }

    fn insert_decoded_cache(&mut self, key: String, arc: Arc<CachedExtAudio>) {
        let added_bytes = arc.approx_bytes;
        if let Some(prev) = self.decoded_cache.insert(key.clone(), arc) {
            self.decoded_bytes = self.decoded_bytes.saturating_sub(prev.approx_bytes);
        }
        self.decoded_bytes += added_bytes;
        self.touch_decoded_cache(&key);

        while self.decoded_cache.len() > MAX_DECODED_AUDIO_ENTRIES || self.decoded_bytes > MAX_DECODED_AUDIO_BYTES {
            let Some(oldest) = self.decoded_lru.pop_front() else {
                break;
            };
            if self.decoded_cache.len() <= 1 && oldest == key {
                self.decoded_lru.push_back(oldest);
                break;
            }
            if let Some(evicted) = self.decoded_cache.remove(&oldest) {
                self.decoded_bytes = self.decoded_bytes.saturating_sub(evicted.approx_bytes);
            }
        }
    }

    fn decode_from_path(&mut self, key: &str, path: &Path) -> Option<Arc<CachedExtAudio>> {
        if let Some(cached) = self.decoded_cache.get(key).cloned() {
            self.touch_decoded_cache(key);
            return Some(cached);
        }
        let data = std::fs::read(path).ok()?.into_boxed_slice();
        let ext_bytes = path
            .extension()
            .and_then(std::ffi::OsStr::to_str)
            .map(str::as_bytes)
            .unwrap_or(b"");

        let decoded = decode_audio_bytes_or_ffmpeg(ext_bytes, data, path)?;
        let arc = Arc::new(decoded);
        self.insert_decoded_cache(key.to_owned(), Arc::clone(&arc));
        Some(arc)
    }

    fn apply_meta_to_sound(&mut self, sound_id: i32, meta: ExtAudioMeta) {
        if let Some(s) = self.sounds.get_mut(&sound_id) {
            if !s.metadata_loaded {
                s.duration_ns = meta.duration_ns;
                s.sample_rate = meta.sample_rate;
                s.channels = meta.channels;
                s.frequency = meta.sample_rate as f32;
                s.metadata_loaded = true;
            }
        }
    }

    fn ensure_decoded_for_sound(&mut self, sound_id: i32) -> Option<Arc<CachedExtAudio>> {
        let path_key = self.sounds.get(&sound_id)?.path_key.clone();
        let arc = self.decode_from_path(&path_key, Path::new(&path_key))?;
        let meta = ExtAudioMeta {
            duration_ns: arc.duration_ns,
            sample_rate: arc.sample_rate,
            channels: arc.channels,
        };
        self.metadata_cache.entry(path_key).or_insert(meta);
        self.apply_meta_to_sound(sound_id, meta);
        Some(arc)
    }

    fn ensure_metadata_for_sound(&mut self, sound_id: i32) -> Option<ExtAudioMeta> {
        let path_key = {
            let s = self.sounds.get(&sound_id)?;
            if s.metadata_loaded {
                return Some(ExtAudioMeta {
                    duration_ns: s.duration_ns,
                    sample_rate: s.sample_rate,
                    channels: s.channels,
                });
            }
            s.path_key.clone()
        };

        if let Some(&meta) = self.metadata_cache.get(&path_key) {
            self.apply_meta_to_sound(sound_id, meta);
            return Some(meta);
        }

        if let Some(cached) = self.decoded_cache.get(&path_key) {
            let meta = ExtAudioMeta {
                duration_ns: cached.duration_ns,
                sample_rate: cached.sample_rate,
                channels: cached.channels,
            };
            self.metadata_cache.insert(path_key, meta);
            self.apply_meta_to_sound(sound_id, meta);
            return Some(meta);
        }

        if let Some(meta) = probe_audio_metadata(Path::new(&path_key)) {
            self.metadata_cache.insert(path_key, meta);
            self.apply_meta_to_sound(sound_id, meta);
            return Some(meta);
        }

        let arc = self.ensure_decoded_for_sound(sound_id)?;
        Some(ExtAudioMeta {
            duration_ns: arc.duration_ns,
            sample_rate: arc.sample_rate,
            channels: arc.channels,
        })
    }

    fn sound_duration_ns(&mut self, sound_id: i32) -> u128 {
        self.ensure_metadata_for_sound(sound_id).map(|m| m.duration_ns).unwrap_or(0)
    }

    fn emit_instance(&mut self, inst: &ExtInstance, emit_ctx: &MixerEmitCtx<'_>, skip_ns: u128) {
        if !emit_ctx.should_emit {
            return;
        }
        let _ = emit_ctx.handle.stop(inst.mixer_id);
        let g_paused = self.group_paused.get(&inst.group).copied().unwrap_or(false);
        if inst.paused || g_paused {
            return;
        }
        let Some(audio) = self.ensure_decoded_for_sound(inst.sound_id) else {
            return;
        };
        let Some(sound) = self.sounds.get(&inst.sound_id) else {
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
            let Some(mut inst) = self.instances.get(&inst_id).cloned() else {
                continue;
            };
            if !self.sounds.contains_key(&inst.sound_id) {
                finished.push(inst_id);
                continue;
            }
            let dur_ns = self.sound_duration_ns(inst.sound_id);
            let g_paused = self.group_paused.get(&inst.group).copied().unwrap_or(false);
            if inst.paused || g_paused {
                continue;
            }
            if !inst.looping && inst.end_time_ns == Some(inst.start_time_ns) && dur_ns > 0 {
                inst.end_time_ns = Some(inst.start_time_ns.saturating_add(dur_ns));
                if let Some(stored) = self.instances.get_mut(&inst_id) {
                    stored.end_time_ns = inst.end_time_ns;
                }
            }
            if inst.looping {
                let elapsed = current_time_ns.saturating_sub(inst.start_time_ns);
                let skip_ns = if dur_ns > 0 { elapsed % dur_ns } else { 0 };
                self.emit_instance(&inst, emit_ctx, skip_ns);
            } else if let Some(end) = inst.end_time_ns {
                if end > current_time_ns && (end - current_time_ns) > 20_000_000 {
                    let rem = end - current_time_ns;
                    let skip_ns = dur_ns.saturating_sub(rem);
                    self.emit_instance(&inst, emit_ctx, skip_ns);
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
        defer_decode: bool,
    ) -> Option<(String, Option<Arc<CachedExtAudio>>)> {
        let resolved = resolve_audio_path(raw_path, search_dirs)?;
        let key = resolved.to_string_lossy().replace('\\', "/").to_ascii_lowercase();
        if let Some(cached) = self.decoded_cache.get(&key).cloned() {
            self.touch_decoded_cache(&key);
            return Some((key, Some(cached)));
        }
        if defer_decode {
            return Some((key, None));
        }

        let arc = self.decode_from_path(&key, &resolved)?;
        Some((key, Some(arc)))
    }

    fn register_sound(&mut self, raw_path: &str, search_dirs: &[&Path], defer_decode: bool) -> Option<i32> {
        let (path_key, audio) = self.load_audio_file(raw_path, search_dirs, defer_decode)?;
        let id = self.next_sound_id;
        self.next_sound_id += 1;
        let (duration_ns, sample_rate, channels, metadata_loaded) = match audio.as_ref() {
            Some(a) => (a.duration_ns, a.sample_rate, a.channels, true),
            None => (0, 44100, 2, false),
        };
        self.sounds.insert(
            id,
            ExtSound {
                id,
                path_key,
                duration_ns,
                sample_rate,
                channels,
                metadata_loaded,
                group: 0,
                max_volume: 1.0,
                loop_count: -1,
                loop_start: 0.0,
                loop_end: 1.0,
                default_volume: 1.0,
                default_pitch: 1.0,
                frequency: sample_rate as f32,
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
        let dur_ns = self.sound_duration_ns(sound_id);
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
        let dur_ns = self.sound_duration_ns(inst.sound_id);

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
            "fmodsoundgetlength" => {
                let sid = arg_i32(0, 0);
                self.sound_duration_ns(sid) as f64 / 1_000_000.0
            },
            "fmodsoundgetnumchannels" => {
                let sid = arg_i32(0, 0);
                let _ = self.ensure_metadata_for_sound(sid);
                self.sounds.get(&sid).map(|s| f64::from(s.channels)).unwrap_or(0.0)
            },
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
                    let dur_ns = self.sound_duration_ns(inst.sound_id);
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
                if let Some(inst) = self.instances.get(&iid).cloned() {
                    let dur_ns = self.sound_duration_ns(inst.sound_id);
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
                            let dur_ns = self.sound_duration_ns(inst.sound_id);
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
                        let dur_ns = self.sound_duration_ns(sid);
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
            "ss_getsoundlength" => {
                let sid = arg_i32(0, 0);
                self.sound_duration_ns(sid) as f64 / 1_000_000.0
            },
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

fn probe_wav_metadata(path: &Path) -> Option<ExtAudioMeta> {
    let mut file = File::open(path).ok()?;
    let mut hdr = [0u8; 12];
    file.read_exact(&mut hdr).ok()?;
    if &hdr[0..4] != b"RIFF" || &hdr[8..12] != b"WAVE" {
        return None;
    }

    let mut channels: u16 = 0;
    let mut sample_rate: u32 = 0;
    let mut bits_per_sample: u16 = 0;
    let mut format_tag: u16 = 0;
    let mut data_size: u64 = 0;

    let mut chunk_hdr = [0u8; 8];
    while file.read_exact(&mut chunk_hdr).is_ok() {
        let id = &chunk_hdr[0..4];
        let size = u32::from_le_bytes([chunk_hdr[4], chunk_hdr[5], chunk_hdr[6], chunk_hdr[7]]);
        if id == b"fmt " && size >= 16 {
            let read_len = (size as usize).min(64);
            let mut fmt_buf = vec![0u8; read_len];
            file.read_exact(&mut fmt_buf).ok()?;
            format_tag = u16::from_le_bytes([fmt_buf[0], fmt_buf[1]]);
            channels = u16::from_le_bytes([fmt_buf[2], fmt_buf[3]]);
            sample_rate = u32::from_le_bytes([fmt_buf[4], fmt_buf[5], fmt_buf[6], fmt_buf[7]]);
            bits_per_sample = u16::from_le_bytes([fmt_buf[14], fmt_buf[15]]);
            let remaining = (size as i64) - (read_len as i64) + i64::from(size & 1);
            if remaining > 0 {
                file.seek(SeekFrom::Current(remaining)).ok()?;
            }
        } else if id == b"data" {
            data_size = u64::from(size);
            break;
        } else {
            let skip = i64::from(size) + i64::from(size & 1);
            file.seek(SeekFrom::Current(skip)).ok()?;
        }
    }

    if !matches!(format_tag, 1 | 3)
        || channels == 0
        || sample_rate == 0
        || bits_per_sample < 8
        || bits_per_sample % 8 != 0
        || data_size == 0
    {
        return None;
    }

    let bytes_per_sample = u64::from(bits_per_sample / 8);
    let sample_count = usize::try_from(data_size / bytes_per_sample).ok()?;
    let duration_ns = super::length_to_ns(sample_count, sample_rate, channels);
    Some(ExtAudioMeta {
        duration_ns,
        sample_rate,
        channels,
    })
}

fn probe_ogg_vorbis_metadata(path: &Path) -> Option<ExtAudioMeta> {
    let mut file = File::open(path).ok()?;
    let file_len = file.metadata().ok()?.len();
    if file_len < 58 {
        return None;
    }

    let head_len = (file_len as usize).min(8192);
    let mut head = vec![0u8; head_len];
    file.read_exact(&mut head).ok()?;
    if head.get(0..4)? != b"OggS" || *head.get(4)? != 0 {
        return None;
    }
    let serial: [u8; 4] = head.get(14..18)?.try_into().ok()?;

    let vorbis_pos = head.windows(7).position(|w| w == b"\x01vorbis")?;
    let id_hdr = head.get(vorbis_pos..vorbis_pos + 16)?;
    let channels = u16::from(id_hdr[11]);
    let sample_rate = u32::from_le_bytes([id_hdr[12], id_hdr[13], id_hdr[14], id_hdr[15]]);
    if channels == 0 || sample_rate == 0 {
        return None;
    }

    let tail_start = file_len.saturating_sub(65536);
    file.seek(SeekFrom::Start(tail_start)).ok()?;
    let mut tail = Vec::with_capacity((file_len - tail_start) as usize);
    file.read_to_end(&mut tail).ok()?;

    let mut pos = tail.len();
    while pos >= 27 {
        let Some(rel) = tail[..pos].windows(5).rposition(|w| w == b"OggS\0") else {
            break;
        };
        let segs = *tail.get(rel + 26)? as usize;
        if rel + 27 + segs <= tail.len() && tail[rel + 14..rel + 18] == serial {
            let granule = u64::from_le_bytes(tail[rel + 6..rel + 14].try_into().ok()?);
            if granule != u64::MAX && granule > 0 {
                let duration_ns = (u128::from(granule) * 1_000_000_000) / u128::from(sample_rate);
                return Some(ExtAudioMeta {
                    duration_ns,
                    sample_rate,
                    channels,
                });
            }
        }
        if rel == 0 {
            break;
        }
        pos = rel + 4;
    }

    None
}

fn probe_audio_metadata(path: &Path) -> Option<ExtAudioMeta> {
    let mut file = File::open(path).ok()?;
    let mut magic = [0u8; 12];
    let n = file.read(&mut magic).ok()?;
    if n >= 12 && &magic[0..4] == b"RIFF" && &magic[8..12] == b"WAVE" {
        if let Some(meta) = probe_wav_metadata(path) {
            return Some(meta);
        }
    }
    if n >= 4 && &magic[0..4] == b"OggS" {
        if let Some(meta) = probe_ogg_vorbis_metadata(path) {
            return Some(meta);
        }
    }
    let is_mp3_ext = path
        .extension()
        .and_then(std::ffi::OsStr::to_str)
        .map(|s| s.eq_ignore_ascii_case("mp3"))
        .unwrap_or(false);
    let looks_like_mp3 = (n >= 3 && &magic[0..3] == b"ID3")
        || (n >= 2 && magic[0] == 0xFF && (magic[1] & 0xE0) == 0xE0);
    if is_mp3_ext || looks_like_mp3 {
        drop(file);
        if let Ok(bytes) = std::fs::read(path) {
            if let Ok(mp3) = Mp3Player::new(bytes.into_boxed_slice()) {
                let sample_rate = mp3.sample_rate().get();
                let channels = mp3.channel_count().get();
                let duration_ns = super::length_to_ns(mp3.length(), sample_rate, 1);
                return Some(ExtAudioMeta {
                    duration_ns,
                    sample_rate,
                    channels,
                });
            }
        }
    }
    None
}

fn decode_audio_bytes_or_ffmpeg(ext_bytes: &[u8], data: Box<[u8]>, resolved_path: &Path) -> Option<CachedExtAudio> {
    match detect_and_normalize_audio(ext_bytes, data.clone()) {
        DetectedAudio::Wav(wav_bytes) => {
            let approx_bytes = wav_bytes.len();
            if let Ok(wav) = WavPlayer::new(wav_bytes) {
                let sample_rate = wav.sample_rate().get();
                let channels = wav.channel_count().get();
                let duration_ns = super::length_to_ns(wav.length(), sample_rate, channels);
                return Some(CachedExtAudio {
                    player: CachedExtPlayer::Wav(wav),
                    duration_ns,
                    sample_rate,
                    channels,
                    approx_bytes,
                });
            }
        },
        DetectedAudio::Mp3(mp3_bytes) => {
            let approx_bytes = mp3_bytes.len();
            if let Ok(mp3) = Mp3Player::new(mp3_bytes) {
                let sample_rate = mp3.sample_rate().get();
                let channels = mp3.channel_count().get();
                let duration_ns = super::length_to_ns(mp3.length(), sample_rate, 1);
                return Some(CachedExtAudio {
                    player: CachedExtPlayer::Mp3(mp3),
                    duration_ns,
                    sample_rate,
                    channels,
                    approx_bytes,
                });
            }
        },
        DetectedAudio::Unknown => {},
    }

    // Fallback: try raw WavPlayer / Mp3Player directly, then FFmpeg (.ogg / .flac / .wma / .m4a / .opus)
    let raw_len = data.len();
    if let Ok(wav) = WavPlayer::new(data.clone()) {
        let sample_rate = wav.sample_rate().get();
        let channels = wav.channel_count().get();
        let duration_ns = super::length_to_ns(wav.length(), sample_rate, channels);
        return Some(CachedExtAudio {
            player: CachedExtPlayer::Wav(wav),
            duration_ns,
            sample_rate,
            channels,
            approx_bytes: raw_len,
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
            approx_bytes: raw_len,
        });
    }

    let transcoded = transcode_to_wav_with_ffmpeg(FfmpegAudioInput::FilePath(resolved_path))?;
    let approx_bytes = transcoded.len();
    let wav = WavPlayer::new(transcoded).ok()?;
    let sample_rate = wav.sample_rate().get();
    let channels = wav.channel_count().get();
    let duration_ns = super::length_to_ns(wav.length(), sample_rate, channels);
    Some(CachedExtAudio {
        player: CachedExtPlayer::Wav(wav),
        duration_ns,
        sample_rate,
        channels,
        approx_bytes,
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

#[cfg(test)]
mod tests {
    use super::{CachedExtAudio, CachedExtPlayer, ExtAudioManager, MixerEmitCtx, MAX_DECODED_AUDIO_ENTRIES};
    use crate::game::audio::mixer::Mixer;
    use std::{
        sync::{atomic::AtomicU32, Arc},
        time::{SystemTime, UNIX_EPOCH},
    };
    use udon::{
        source::{ChannelCount, SampleRate},
        wav::WavPlayer,
    };

    fn make_dummy_wav_bytes() -> Box<[u8]> {
        let mut out = Vec::with_capacity(44 + 8);
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36u32 + 8).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&44100u32.to_le_bytes());
        out.extend_from_slice(&(44100u32 * 2).to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&8u32.to_le_bytes());
        out.extend_from_slice(&[0u8; 8]);
        out.into_boxed_slice()
    }

    #[test]
    fn decoded_cache_evicts_lru_entries_and_defers_decode() {
        let mut mgr = ExtAudioManager::new();
        for i in 0..(MAX_DECODED_AUDIO_ENTRIES + 4) {
            let wav = WavPlayer::new(make_dummy_wav_bytes()).unwrap();
            let arc = Arc::new(CachedExtAudio {
                player: CachedExtPlayer::Wav(wav),
                duration_ns: 1_000_000,
                sample_rate: 44100,
                channels: 1,
                approx_bytes: 52,
            });
            mgr.insert_decoded_cache(format!("track_{}.wav", i), arc);
        }
        assert_eq!(mgr.decoded_cache.len(), MAX_DECODED_AUDIO_ENTRIES);
        assert!(!mgr.decoded_cache.contains_key("track_0.wav"));
        assert!(mgr.decoded_cache.contains_key(&format!("track_{}.wav", MAX_DECODED_AUDIO_ENTRIES + 3)));

        // Deferred registration should not touch decoded_cache until playback emits.
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let tmp_wav = std::env::temp_dir().join(format!("opengmk_ext_defer_{}.wav", nanos));
        std::fs::write(&tmp_wav, make_dummy_wav_bytes()).unwrap();
        let cache_before = mgr.decoded_cache.len();
        let key_str = tmp_wav.to_string_lossy().to_string();
        let sid = mgr.register_sound(&key_str, &[], true).expect("register deferred");
        assert_eq!(mgr.decoded_cache.len(), cache_before);
        assert!(!mgr.sounds[&sid].metadata_loaded);

        let (_mixer, handle) = Mixer::new(
            SampleRate::new(44100).unwrap(),
            ChannelCount::new(2).unwrap(),
            Arc::new(AtomicU32::new(1.0f32.to_bits())),
        );
        let emit_ctx = MixerEmitCtx {
            handle: &handle,
            sample_rate: SampleRate::new(44100).unwrap(),
            channel_count: ChannelCount::new(2).unwrap(),
            should_emit: true,
        };
        let iid = mgr.start_instance(sid, true, false, None, 0, &emit_ctx);
        assert!(iid > 0);
        assert!(mgr.sounds[&sid].metadata_loaded);
        assert_eq!(mgr.decoded_cache.len(), MAX_DECODED_AUDIO_ENTRIES);
        let _ = std::fs::remove_file(&tmp_wav);
    }

    #[test]
    fn fmod_queries_are_deterministic_when_muted_and_unmuted() {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let tmp_wav = std::env::temp_dir().join(format!("opengmk_ext_det_{}.wav", nanos));
        let sample_count = 4410u32; // 100 ms at 44100 Hz mono 16-bit
        let data_size = sample_count * 2;
        let mut wav_bytes = Vec::with_capacity(44 + data_size as usize);
        wav_bytes.extend_from_slice(b"RIFF");
        wav_bytes.extend_from_slice(&(36u32 + data_size).to_le_bytes());
        wav_bytes.extend_from_slice(b"WAVEfmt ");
        wav_bytes.extend_from_slice(&16u32.to_le_bytes());
        wav_bytes.extend_from_slice(&1u16.to_le_bytes());
        wav_bytes.extend_from_slice(&1u16.to_le_bytes());
        wav_bytes.extend_from_slice(&44100u32.to_le_bytes());
        wav_bytes.extend_from_slice(&(44100u32 * 2).to_le_bytes());
        wav_bytes.extend_from_slice(&2u16.to_le_bytes());
        wav_bytes.extend_from_slice(&16u16.to_le_bytes());
        wav_bytes.extend_from_slice(b"data");
        wav_bytes.extend_from_slice(&data_size.to_le_bytes());
        wav_bytes.resize(44 + data_size as usize, 0);
        std::fs::write(&tmp_wav, &wav_bytes).unwrap();

        let (_mixer, handle) = Mixer::new(
            SampleRate::new(44100).unwrap(),
            ChannelCount::new(2).unwrap(),
            Arc::new(AtomicU32::new(1.0f32.to_bits())),
        );
        let muted_ctx = MixerEmitCtx {
            handle: &handle,
            sample_rate: SampleRate::new(44100).unwrap(),
            channel_count: ChannelCount::new(2).unwrap(),
            should_emit: false,
        };
        let unmuted_ctx = MixerEmitCtx {
            handle: &handle,
            sample_rate: SampleRate::new(44100).unwrap(),
            channel_count: ChannelCount::new(2).unwrap(),
            should_emit: true,
        };

        let key_str = tmp_wav.to_string_lossy().to_string();
        let decode_fn = |_: &crate::gml::String| unreachable!();

        let run_seq = |emit_ctx: &MixerEmitCtx<'_>, defer_decode: bool| -> (ExtAudioManager, Vec<f64>) {
            let mut mgr = ExtAudioManager::new();
            let sid = mgr.register_sound(&key_str, &[], defer_decode).unwrap();
            let args_sid = [crate::gml::Value::Real(f64::from(sid).into())];
            let len_ms = match mgr.call(
                super::ExtAudioDll::GmFmodSimple,
                "FMODSoundGetLength",
                crate::game::external::dll::ValueType::Real,
                &args_sid,
                &decode_fn,
                &[],
                0,
                defer_decode,
                emit_ctx,
            ) {
                crate::gml::Value::Real(r) => f64::from(r),
                _ => -1.0,
            };
            let chans = match mgr.call(
                super::ExtAudioDll::GmFmodSimple,
                "FMODSoundGetNumChannels",
                crate::game::external::dll::ValueType::Real,
                &args_sid,
                &decode_fn,
                &[],
                0,
                defer_decode,
                emit_ctx,
            ) {
                crate::gml::Value::Real(r) => f64::from(r),
                _ => -1.0,
            };
            let iid = mgr.start_instance(sid, false, false, None, 10_000_000, emit_ctx);
            let args_iid = [crate::gml::Value::Real(f64::from(iid).into())];
            let playing_mid = match mgr.call(
                super::ExtAudioDll::GmFmodSimple,
                "FMODInstanceIsPlaying",
                crate::game::external::dll::ValueType::Real,
                &args_iid,
                &decode_fn,
                &[],
                60_000_000,
                defer_decode,
                emit_ctx,
            ) {
                crate::gml::Value::Real(r) => f64::from(r),
                _ => -1.0,
            };
            let pos_mid = match mgr.call(
                super::ExtAudioDll::GmFmodSimple,
                "FMODInstanceGetPosition",
                crate::game::external::dll::ValueType::Real,
                &args_iid,
                &decode_fn,
                &[],
                60_000_000,
                defer_decode,
                emit_ctx,
            ) {
                crate::gml::Value::Real(r) => f64::from(r),
                _ => -1.0,
            };
            let set_args = [
                crate::gml::Value::Real(f64::from(iid).into()),
                crate::gml::Value::Real(0.25.into()),
            ];
            let _ = mgr.call(
                super::ExtAudioDll::GmFmodSimple,
                "FMODInstanceSetPosition",
                crate::game::external::dll::ValueType::Real,
                &set_args,
                &decode_fn,
                &[],
                60_000_000,
                defer_decode,
                emit_ctx,
            );
            let pos_after_set = match mgr.call(
                super::ExtAudioDll::GmFmodSimple,
                "FMODInstanceGetPosition",
                crate::game::external::dll::ValueType::Real,
                &args_iid,
                &decode_fn,
                &[],
                85_000_000,
                defer_decode,
                emit_ctx,
            ) {
                crate::gml::Value::Real(r) => f64::from(r),
                _ => -1.0,
            };
            let playing_end = match mgr.call(
                super::ExtAudioDll::GmFmodSimple,
                "FMODInstanceIsPlaying",
                crate::game::external::dll::ValueType::Real,
                &args_iid,
                &decode_fn,
                &[],
                150_000_000,
                defer_decode,
                emit_ctx,
            ) {
                crate::gml::Value::Real(r) => f64::from(r),
                _ => -1.0,
            };
            (mgr, vec![len_ms, chans, playing_mid, pos_mid, pos_after_set, playing_end])
        };

        let (muted_mgr, muted_vals) = run_seq(&muted_ctx, true);
        let (_unmuted_mgr, unmuted_vals) = run_seq(&unmuted_ctx, false);
        assert_eq!(muted_vals, unmuted_vals);
        assert!((muted_vals[0] - 100.0).abs() < 1e-6);
        assert_eq!(muted_vals[1], 1.0);
        assert_eq!(muted_vals[2], 1.0);
        assert!((muted_vals[3] - 0.5).abs() < 1e-6);
        assert!((muted_vals[4] - 0.5).abs() < 1e-6);
        assert_eq!(muted_vals[5], 0.0);
        assert!(muted_mgr.decoded_cache.is_empty());

        let _ = std::fs::remove_file(&tmp_wav);
    }

    #[test]
    fn ogg_vorbis_metadata_probe_reads_header_and_granule() {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let tmp_ogg = std::env::temp_dir().join(format!("opengmk_ext_ogg_{}.ogg", nanos));

        let mut ogg = Vec::new();
        // Page 1: header with \x01vorbis, channels=2, sample_rate=48000, serial=0x12345678
        ogg.extend_from_slice(b"OggS\0\x02");
        ogg.extend_from_slice(&0u64.to_le_bytes()); // granule
        ogg.extend_from_slice(&0x1234_5678u32.to_le_bytes()); // serial
        ogg.extend_from_slice(&0u32.to_le_bytes()); // seq
        ogg.extend_from_slice(&0u32.to_le_bytes()); // crc
        ogg.push(1); // 1 segment
        ogg.push(30); // segment len
        ogg.extend_from_slice(b"\x01vorbis");
        ogg.extend_from_slice(&0u32.to_le_bytes()); // vorbis version
        ogg.push(2); // channels
        ogg.extend_from_slice(&48000u32.to_le_bytes()); // sample_rate
        ogg.resize(ogg.len() + 14, 0);

        // Page 2: audio packet ending at granule 96000 (2.0 seconds)
        ogg.extend_from_slice(b"OggS\0\x04");
        ogg.extend_from_slice(&96000u64.to_le_bytes());
        ogg.extend_from_slice(&0x1234_5678u32.to_le_bytes());
        ogg.extend_from_slice(&1u32.to_le_bytes());
        ogg.extend_from_slice(&0u32.to_le_bytes());
        ogg.push(1);
        ogg.push(4);
        ogg.extend_from_slice(&[1, 2, 3, 4]);

        std::fs::write(&tmp_ogg, &ogg).unwrap();
        let meta = super::probe_audio_metadata(&tmp_ogg).expect("probe ogg metadata");
        assert_eq!(meta.channels, 2);
        assert_eq!(meta.sample_rate, 48000);
        assert_eq!(meta.duration_ns, 2_000_000_000);
        let _ = std::fs::remove_file(&tmp_ogg);
    }

    #[test]
    fn ext_audio_saved_state_roundtrip() {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let tmp_wav = std::env::temp_dir().join(format!("opengmk_ext_save_{}.wav", nanos));
        std::fs::write(&tmp_wav, make_dummy_wav_bytes()).unwrap();

        let (_mixer, handle) = Mixer::new(
            SampleRate::new(44100).unwrap(),
            ChannelCount::new(2).unwrap(),
            Arc::new(AtomicU32::new(1.0f32.to_bits())),
        );
        let muted_ctx = MixerEmitCtx {
            handle: &handle,
            sample_rate: SampleRate::new(44100).unwrap(),
            channel_count: ChannelCount::new(2).unwrap(),
            should_emit: false,
        };

        let mut mgr = ExtAudioManager::new();
        let sid = mgr.register_sound(&tmp_wav.to_string_lossy(), &[], true).unwrap();
        let iid = mgr.start_instance(sid, true, false, Some(0.5), 123_456, &muted_ctx);
        assert!(iid > 0);

        let saved = mgr.snapshot().to_saved();
        let bytes = bincode::serialize(&saved).unwrap();
        let loaded: super::ExtAudioSavedState = bincode::deserialize(&bytes).unwrap();

        let mut mgr2 = ExtAudioManager::new();
        mgr2.restore_snapshot(loaded.into_snapshot());
        assert_eq!(mgr2.sounds.len(), 1);
        assert_eq!(mgr2.instances.len(), 1);
        assert_eq!(mgr2.instances[&iid].sound_id, sid);
        assert!(mgr2.instances[&iid].looping);
        assert!((mgr2.instances[&iid].volume - 0.5).abs() < 1e-6);

        let _ = std::fs::remove_file(&tmp_wav);
    }
}
