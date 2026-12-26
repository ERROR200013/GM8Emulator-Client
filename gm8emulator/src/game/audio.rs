pub mod ext_audio;
mod mixer;
mod mp3;
mod resampler;
mod wav_compat;

use crate::{
    asset::{self, sound::FileType},
    game::{VideoCaptureConfig, VideoFormat},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    io::{BufWriter, Write},
    path::Path,
    process::{self, Child, Stdio},
    sync::{
        atomic::{AtomicU32, Ordering},
        mpsc::{self, Receiver, SyncSender},
        Arc,
    },
};
use udon::{
    cycle::Cycle,
    rechanneler::Rechanneler,
    session::{Api, Session},
    source::{ChannelCount, Sample, SampleRate, Source},
    wav::WavPlayer,
};

use self::{
    ext_audio::{ExtAudioDll, ExtAudioManager, ExtAudioSnapshot, MixerEmitCtx},
    mixer::{Mixer, MixerHandle},
    mp3::Mp3Player,
    resampler::{LinearResampler, SkipSource},
    wav_compat::{detect_and_normalize_audio, transcode_to_wav_with_ffmpeg, DetectedAudio, FfmpegAudioInput},
};

fn default_sound_params() -> Arc<SoundParams> {
    Arc::new(SoundParams { volume: AtomicU32::new(1.0f32.to_bits()) })
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Mp3Handle {
    player: Mp3Player,
    id: i32,
    #[serde(skip, default = "default_sound_params")]
    params: Arc<SoundParams>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct WavHandle {
    player: WavPlayer,
    params: Arc<SoundParams>,
    _use_3d: bool,
    exclusive: bool,
    id: i32,
}

#[derive(Serialize, Deserialize)]
pub struct SoundParams {
    pub volume: AtomicU32,
}

pub struct AudioManager {
    mixer: Option<Mixer>,
    sample_sender: Option<SyncSender<Sample>>,
    mixer_handle: MixerHandle,
    mixer_channel_count: ChannelCount,
    mixer_sample_rate: SampleRate,
    do_output: bool,
    suppress_output: bool,
    global_volume: Arc<AtomicU32>,
    end_times: HashMap<i32, Option<u128>>,
    multimedia_end: Option<(i32, Option<u128>)>,
    play_start_times: HashMap<i32, u128>,
    multimedia_start_time: Option<(i32, u128)>,
    ext_audio: ExtAudioManager,
    audio_recorder: Option<Child>,
    audio_writer_tx: Option<SyncSender<Vec<u8>>>,
    audio_free_rx: Option<Receiver<Vec<u8>>>,
    audio_writer_handle: Option<std::thread::JoinHandle<()>>,
    capture_scratch: Vec<Sample>,
    capture_sample_rem: u32,
}

pub struct InterprocessSource {
    receiver: Receiver<Sample>,
    channels: ChannelCount,
    sample_rate: SampleRate,
}

impl InterprocessSource {
    pub fn new(receiver: Receiver<Sample>, channels: ChannelCount, sample_rate: SampleRate) -> InterprocessSource {
        Self { receiver, channels, sample_rate }
    }
}

impl Source for InterprocessSource {
    fn channel_count(&self) -> ChannelCount {
        self.channels
    }

    fn sample_rate(&self) -> SampleRate {
        self.sample_rate
    }

    fn write_samples(&mut self, buffer: &mut [Sample]) -> usize {
        buffer.fill_with(|| self.receiver.recv().unwrap_or_default());

        buffer.len()
    }

    fn reset(&mut self) {}
}

impl AudioManager {
    pub fn new(
        do_output: bool,
        monitor_speakers: bool,
        capture_cfg: Option<&VideoCaptureConfig>,
    ) -> Result<Self, String> {
        let global_volume = Arc::new(AtomicU32::from(1.0f32.to_bits()));

        if let Some(cfg) = capture_cfg {
            let use_virtual_device = !(do_output && monitor_speakers);
            let (session_opt, device_opt, sample_rate, channel_count) = if use_virtual_device {
                (
                    None,
                    None,
                    SampleRate::new(48000).unwrap(),
                    ChannelCount::new(2).unwrap(),
                )
            } else {
                let session = Session::new(Api::SoundIo).map_err(|e| format!("Audio session error: {:?}", e))?;
                let device = session
                    .default_output_device()
                    .map_err(|e| format!("Audio output device error: {:?}", e))?;
                let sr = device.sample_rate();
                let ch = device.channel_count();
                (Some(session), Some(device), sr, ch)
            };

            let (mixer, mixer_handle) = Mixer::new(sample_rate, channel_count, global_volume.clone());

            let mut cmd = process::Command::new(&cfg.ffmpeg_bin);
            cmd.arg("-y")
                .arg("-f")
                .arg("f32le")
                .arg("-ar")
                .arg(sample_rate.to_string())
                .arg("-ac")
                .arg(channel_count.to_string())
                .arg("-i")
                .arg("-");
            match cfg.format {
                VideoFormat::Mkv => {
                    cmd.arg("-c:a").arg("flac").arg("-compression_level").arg("1");
                },
                VideoFormat::Mp4 => {
                    cmd.arg("-c:a").arg("aac").arg("-b:a").arg("320k");
                },
            }
            cmd.arg(&cfg.temp_audio_path)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(0x0800_0000);
            }
            let mut audio_recorder = cmd.spawn().map_err(|e| {
                format!(
                    "Failed to start FFmpeg audio encoder ({}): {}",
                    cfg.ffmpeg_bin.display(),
                    e
                )
            })?;
            let audio_stdin = audio_recorder
                .stdin
                .take()
                .ok_or_else(|| "Failed to acquire FFmpeg audio encoder stdin pipe".to_owned())?;
            let (audio_writer_tx, audio_writer_rx) = mpsc::sync_channel::<Vec<u8>>(32);
            let (audio_free_tx, audio_free_rx) = mpsc::channel::<Vec<u8>>();
            let audio_writer_handle = std::thread::Builder::new()
                .name("opengmk-aud-writer".into())
                .spawn(move || {
                    let mut writer = BufWriter::with_capacity(256 * 1024, audio_stdin);
                    while let Ok(buf) = audio_writer_rx.recv() {
                        let ok = writer.write_all(&buf).is_ok();
                        let _ = audio_free_tx.send(buf);
                        if !ok {
                            break;
                        }
                    }
                    let _ = writer.flush();
                })
                .map_err(|e| format!("Failed to spawn audio pipe writer thread: {}", e))?;

            let sample_sender = if let (Some(session), Some(device)) = (session_opt, device_opt) {
                let cap = ((u32::from(sample_rate) as usize) * usize::from(u16::from(channel_count)).max(1)) / 2;
                let (tx, rx) = mpsc::sync_channel(cap.max(1024));
                let interprocess_source = InterprocessSource::new(rx, channel_count, sample_rate);
                std::thread::spawn(move || {
                    if let Ok(stream) = session.open_output_stream(device) {
                        let _ = stream.play(interprocess_source);
                    }
                });
                Some(tx)
            } else {
                None
            };

            Ok(Self {
                mixer: Some(mixer),
                sample_sender,
                mixer_handle,
                mixer_channel_count: channel_count,
                mixer_sample_rate: sample_rate,
                do_output,
                suppress_output: false,
                global_volume,
                end_times: HashMap::new(),
                multimedia_end: None,
                play_start_times: HashMap::new(),
                multimedia_start_time: None,
                ext_audio: ExtAudioManager::new(),
                audio_recorder: Some(audio_recorder),
                audio_writer_tx: Some(audio_writer_tx),
                audio_free_rx: Some(audio_free_rx),
                audio_writer_handle: Some(audio_writer_handle),
                capture_scratch: Vec::new(),
                capture_sample_rem: 0,
            })
        } else {
            let session = Session::new(Api::SoundIo).map_err(|e| format!("Audio session error: {:?}", e))?;
            let device = session
                .default_output_device()
                .map_err(|e| format!("Audio output device error: {:?}", e))?;
            let sample_rate = device.sample_rate();
            let channel_count = device.channel_count();
            let (mixer, mixer_handle) = Mixer::new(sample_rate, channel_count, global_volume.clone());

            std::thread::spawn(move || {
                if let Ok(stream) = session.open_output_stream(device) {
                    let _ = stream.play(mixer);
                }
            });

            Ok(Self {
                mixer: None,
                sample_sender: None,
                mixer_handle,
                mixer_channel_count: channel_count,
                mixer_sample_rate: sample_rate,
                do_output,
                suppress_output: false,
                global_volume,
                end_times: HashMap::new(),
                multimedia_end: None,
                play_start_times: HashMap::new(),
                multimedia_start_time: None,
                ext_audio: ExtAudioManager::new(),
                audio_recorder: None,
                audio_writer_tx: None,
                audio_free_rx: None,
                audio_writer_handle: None,
                capture_scratch: Vec::new(),
                capture_sample_rem: 0,
            })
        }
    }

    #[cfg(test)]
    pub(crate) fn new_for_test(sample_rate: u32, channels: u16, do_output: bool) -> Self {
        let sample_rate = SampleRate::new(sample_rate).unwrap();
        let channel_count = ChannelCount::new(channels).unwrap();
        let global_volume = Arc::new(AtomicU32::from(1.0f32.to_bits()));
        let (mixer, mixer_handle) = Mixer::new(sample_rate, channel_count, global_volume.clone());
        Self {
            mixer: Some(mixer),
            sample_sender: None,
            mixer_handle,
            mixer_channel_count: channel_count,
            mixer_sample_rate: sample_rate,
            do_output,
            suppress_output: false,
            global_volume,
            end_times: HashMap::new(),
            multimedia_end: None,
            play_start_times: HashMap::new(),
            multimedia_start_time: None,
            ext_audio: ExtAudioManager::new(),
            audio_recorder: None,
            audio_writer_tx: None,
            audio_free_rx: None,
            audio_writer_handle: None,
            capture_scratch: Vec::new(),
            capture_sample_rem: 0,
        }
    }

    #[inline]
    fn should_emit(&self) -> bool {
        self.do_output && !self.suppress_output
    }

    pub fn capture_audio(&mut self) {
        if let Some(mixer) = &mut self.mixer {
            let sr = u32::from(self.mixer_sample_rate);
            let ch = usize::from(u16::from(self.mixer_channel_count)).max(1);
            let num = sr + self.capture_sample_rem;
            let frames = (num / 50) as usize;
            self.capture_sample_rem = num % 50;
            self.capture_scratch.resize(frames * ch, 0.0);

            mixer.write_samples(&mut self.capture_scratch);
            if let Some(tx) = self.audio_writer_tx.as_ref() {
                let bytes_len = self.capture_scratch.len() * 4;
                let samples = unsafe {
                    std::slice::from_raw_parts(self.capture_scratch.as_ptr() as *const u8, bytes_len)
                };
                let mut buf = self
                    .audio_free_rx
                    .as_ref()
                    .and_then(|rx| rx.try_recv().ok())
                    .unwrap_or_else(|| Vec::with_capacity(bytes_len));
                buf.clear();
                buf.extend_from_slice(samples);
                let _ = tx.send(buf);
            }

            if self.do_output {
                if let Some(sample_sender) = &self.sample_sender {
                    for &s in &self.capture_scratch {
                        let _ = sample_sender.try_send(s);
                    }
                }
            }
        }
    }

    pub fn stop_audio_capture(&mut self) {
        drop(self.audio_writer_tx.take());
        if let Some(handle) = self.audio_writer_handle.take() {
            let _ = handle.join();
        }
        self.audio_free_rx = None;
        if let Some(mut recorder) = self.audio_recorder.take() {
            drop(recorder.stdin.take());
            let _ = recorder.wait_with_output();
        }
    }

    pub fn set_output_enabled(&mut self, enabled: bool) {
        self.do_output = enabled;
        if !enabled {
            let _ = self.mixer_handle.stop_all();
        }
    }

    pub fn output_enabled(&self) -> bool {
        self.do_output
    }

    /// Temporarily suppresses new mixer commands (e.g. during background trajectory scanning)
    /// WITHOUT clearing currently playing audio sources in the mixer.
    pub fn set_suppress_output(&mut self, suppress: bool) -> bool {
        let prev = self.suppress_output;
        self.suppress_output = suppress;
        prev
    }

    pub fn add_mp3(&mut self, file: Box<[u8]>, sound_id: i32) -> Option<Mp3Handle> {
        Mp3Player::new(file)
            .map(|player| Mp3Handle { player, id: sound_id, params: default_sound_params() })
            .ok()
    }

    pub fn add_wav(
        &mut self,
        file: Box<[u8]>,
        sound_id: i32,
        volume: f64,
        use_3d: bool,
        exclusive: bool,
    ) -> Option<WavHandle> {
        WavPlayer::new(file)
            .map(|player| WavHandle {
                player,
                params: Arc::new(SoundParams { volume: AtomicU32::new(make_volume(volume).to_bits()) }),
                _use_3d: use_3d,
                exclusive,
                id: sound_id,
            })
            .ok()
    }

    pub fn load_sound_data(
        &mut self,
        ext: &[u8],
        data: Box<[u8]>,
        sound_id: i32,
        volume: f64,
        use_3d: bool,
        exclusive: bool,
    ) -> FileType {
        let loaded = match detect_and_normalize_audio(ext, data.clone()) {
            DetectedAudio::Mp3(bytes) => {
                self.add_mp3(bytes, sound_id).map(FileType::Mp3).unwrap_or(FileType::None)
            },
            DetectedAudio::Wav(bytes) => self
                .add_wav(bytes, sound_id, volume, use_3d, exclusive)
                .map(FileType::Wav)
                .unwrap_or(FileType::None),
            DetectedAudio::Unknown => {
                if let Some(wav) = self.add_wav(data.clone(), sound_id, volume, use_3d, exclusive) {
                    FileType::Wav(wav)
                } else if let Some(mp3) = self.add_mp3(data.clone(), sound_id) {
                    FileType::Mp3(mp3)
                } else {
                    FileType::None
                }
            },
        };
        if !matches!(loaded, FileType::None) {
            return loaded;
        }
        // Fallback: transcode .ogg/.flac/.wma/quirky containers via FFmpeg into PCM WAV
        if let Some(wav_bytes) = transcode_to_wav_with_ffmpeg(FfmpegAudioInput::Bytes(&data)) {
            if let Some(wav) = self.add_wav(wav_bytes, sound_id, volume, use_3d, exclusive) {
                return FileType::Wav(wav);
            }
        }
        FileType::None
    }

    pub fn play_mp3(&mut self, handle: &Mp3Handle, start_time: u128) {
        let end_time = handle.duration_ns() + start_time;
        self.multimedia_end = Some((handle.id, Some(end_time)));
        self.multimedia_start_time = Some((handle.id, start_time));
        if self.should_emit() {
            let _ = self.mixer_handle.add_exclusive(
                Rechanneler::new(
                    LinearResampler::new(handle.player.clone(), self.mixer_sample_rate),
                    self.mixer_channel_count,
                ),
                handle.params.clone(),
                handle.id,
            );
        }
    }

    pub fn play_wav(&mut self, handle: &WavHandle, start_time: u128) {
        let end_time = handle.duration_ns() + start_time;
        if handle.exclusive {
            self.multimedia_end = Some((handle.id, Some(end_time)));
            self.multimedia_start_time = Some((handle.id, start_time));
        } else if self.end_times.get(&handle.id) != Some(&None) {
            self.end_times.insert(handle.id, Some(end_time));
            self.play_start_times.insert(handle.id, start_time);
        }

        if self.should_emit() {
            if handle.exclusive {
                let _ = self.mixer_handle.add_exclusive(
                    Rechanneler::new(
                        LinearResampler::new(handle.player.clone(), self.mixer_sample_rate),
                        self.mixer_channel_count,
                    ),
                    handle.params.clone(),
                    handle.id,
                );
            } else {
                let _ = self.mixer_handle.add(
                    Rechanneler::new(
                        LinearResampler::new(handle.player.clone(), self.mixer_sample_rate),
                        self.mixer_channel_count,
                    ),
                    handle.params.clone(),
                    handle.id,
                );
            }
        }
    }

    pub fn loop_mp3(&mut self, handle: &Mp3Handle, start_time: u128) {
        self.multimedia_end = Some((handle.id, None));
        self.multimedia_start_time = Some((handle.id, start_time));
        if self.should_emit() {
            let _ = self.mixer_handle.add_exclusive(
                Cycle::new(Rechanneler::new(
                    LinearResampler::new(handle.player.clone(), self.mixer_sample_rate),
                    self.mixer_channel_count,
                )),
                handle.params.clone(),
                handle.id,
            );
        }
    }

    pub fn loop_wav(&mut self, handle: &WavHandle, start_time: u128) {
        if handle.exclusive {
            self.multimedia_end = Some((handle.id, None));
            self.multimedia_start_time = Some((handle.id, start_time));
        } else {
            self.end_times.insert(handle.id, None);
            self.play_start_times.insert(handle.id, start_time);
        }

        if self.should_emit() {
            if handle.exclusive {
                let _ = self.mixer_handle.add_exclusive(
                    Cycle::new(Rechanneler::new(
                        LinearResampler::new(handle.player.clone(), self.mixer_sample_rate),
                        self.mixer_channel_count,
                    )),
                    handle.params.clone(),
                    handle.id,
                );
            } else {
                // Stop previous loop of same ID so repeated sound_loop() doesn't stack infinite cycles.
                let _ = self.mixer_handle.stop(handle.id);
                let _ = self.mixer_handle.add(
                    Cycle::new(Rechanneler::new(
                        LinearResampler::new(handle.player.clone(), self.mixer_sample_rate),
                        self.mixer_channel_count,
                    )),
                    handle.params.clone(),
                    handle.id,
                );
            }
        }
    }

    pub fn stop_sound(&mut self, id: i32) {
        self.end_times.remove(&id);
        self.play_start_times.remove(&id);
        if self.multimedia_end.map(|(x, _)| x) == Some(id) {
            self.multimedia_end = None;
        }
        if self.multimedia_start_time.map(|(x, _)| x) == Some(id) {
            self.multimedia_start_time = None;
        }
        if self.should_emit() {
            let _ = self.mixer_handle.stop(id);
        }
    }

    pub fn stop_all(&mut self) {
        self.end_times.clear();
        self.play_start_times.clear();
        self.multimedia_end = None;
        self.multimedia_start_time = None;
        if self.should_emit() {
            let _ = self.mixer_handle.stop_builtin();
        }
    }

    pub fn fade_sound(&mut self, id: i32, params: &Arc<SoundParams>, target_vol: f64, time_ms: f64) {
        let target = make_volume(target_vol);
        if time_ms <= 0.0 || !self.should_emit() {
            params.volume.store(target.to_bits(), Ordering::Release);
        } else {
            let sr = f64::from(u32::from(self.mixer_sample_rate));
            let duration_frames = ((time_ms / 1000.0) * sr).round().max(1.0) as u64;
            let _ = self.mixer_handle.fade(id, params.clone(), target, duration_frames);
        }
    }

    /// Rebuilds live mixer sources from the logical active-sound state (`multimedia_end` & `end_times`),
    /// seeking looping or in-flight audio to the appropriate sample offset for `current_time`.
    pub fn sync_active_sounds_to_mixer(&mut self, sounds: &[Option<crate::util::Shared<asset::Sound>>], current_time: u128) {
        if !self.should_emit() {
            return;
        }
        let _ = self.mixer_handle.stop_all();

        let mixer_sr = self.mixer_sample_rate;
        let mixer_ch = self.mixer_channel_count;

        let compute_skip_samples = |skip_ns: u128, src_sr: SampleRate, src_ch: ChannelCount| -> usize {
            let frames = (skip_ns.saturating_mul(u128::from(u32::from(src_sr)))) / 1_000_000_000;
            (frames as usize).saturating_mul(usize::from(u16::from(src_ch)))
        };

        if let Some((id, end_opt)) = self.multimedia_end {
            if let Ok(idx) = usize::try_from(id) {
                if let Some(Some(sound)) = sounds.get(idx) {
                    let start_time_opt = self.multimedia_start_time.and_then(|(sid, st)| (sid == id).then_some(st));
                    match &sound.handle {
                        FileType::Mp3(handle) => {
                            let dur_ns = handle.duration_ns();
                            match end_opt {
                                None => {
                                    let skip_ns = match start_time_opt {
                                        Some(st) if dur_ns > 0 => current_time.saturating_sub(st) % dur_ns,
                                        _ => 0,
                                    };
                                    let skip = compute_skip_samples(
                                        skip_ns,
                                        handle.player.sample_rate(),
                                        handle.player.channel_count(),
                                    );
                                    let _ = self.mixer_handle.add_exclusive(
                                        Cycle::new(Rechanneler::new(
                                            LinearResampler::new(
                                                SkipSource::new(handle.player.clone(), skip),
                                                mixer_sr,
                                            ),
                                            mixer_ch,
                                        )),
                                        handle.params.clone(),
                                        handle.id,
                                    );
                                },
                                Some(end) if end > current_time && (end - current_time) > 20_000_000 => {
                                    let rem = end - current_time;
                                    let skip_ns = dur_ns.saturating_sub(rem);
                                    let skip = compute_skip_samples(
                                        skip_ns,
                                        handle.player.sample_rate(),
                                        handle.player.channel_count(),
                                    );
                                    let _ = self.mixer_handle.add_exclusive(
                                        Rechanneler::new(
                                            LinearResampler::new(
                                                SkipSource::new(handle.player.clone(), skip),
                                                mixer_sr,
                                            ),
                                            mixer_ch,
                                        ),
                                        handle.params.clone(),
                                        handle.id,
                                    );
                                },
                                _ => (),
                            }
                        },
                        FileType::Wav(handle) => {
                            let dur_ns = handle.duration_ns();
                            match end_opt {
                                None => {
                                    let skip_ns = match start_time_opt {
                                        Some(st) if dur_ns > 0 => current_time.saturating_sub(st) % dur_ns,
                                        _ => 0,
                                    };
                                    let skip = compute_skip_samples(
                                        skip_ns,
                                        handle.player.sample_rate(),
                                        handle.player.channel_count(),
                                    );
                                    let _ = self.mixer_handle.add_exclusive(
                                        Cycle::new(Rechanneler::new(
                                            LinearResampler::new(
                                                SkipSource::new(handle.player.clone(), skip),
                                                mixer_sr,
                                            ),
                                            mixer_ch,
                                        )),
                                        handle.params.clone(),
                                        handle.id,
                                    );
                                },
                                Some(end) if end > current_time && (end - current_time) > 20_000_000 => {
                                    let rem = end - current_time;
                                    let skip_ns = dur_ns.saturating_sub(rem);
                                    let skip = compute_skip_samples(
                                        skip_ns,
                                        handle.player.sample_rate(),
                                        handle.player.channel_count(),
                                    );
                                    let _ = self.mixer_handle.add_exclusive(
                                        Rechanneler::new(
                                            LinearResampler::new(
                                                SkipSource::new(handle.player.clone(), skip),
                                                mixer_sr,
                                            ),
                                            mixer_ch,
                                        ),
                                        handle.params.clone(),
                                        handle.id,
                                    );
                                },
                                _ => (),
                            }
                        },
                        FileType::None => (),
                    }
                }
            }
        }

        for (&id, &end_opt) in &self.end_times {
            let Ok(idx) = usize::try_from(id) else {
                continue;
            };
            let Some(Some(sound)) = sounds.get(idx) else {
                continue;
            };
            let FileType::Wav(handle) = &sound.handle else {
                continue;
            };
            let dur_ns = handle.duration_ns();
            match end_opt {
                None => {
                    let skip_ns = match self.play_start_times.get(&id).copied() {
                        Some(st) if dur_ns > 0 => current_time.saturating_sub(st) % dur_ns,
                        _ => 0,
                    };
                    let skip = compute_skip_samples(
                        skip_ns,
                        handle.player.sample_rate(),
                        handle.player.channel_count(),
                    );
                    let _ = self.mixer_handle.add(
                        Cycle::new(Rechanneler::new(
                            LinearResampler::new(SkipSource::new(handle.player.clone(), skip), mixer_sr),
                            mixer_ch,
                        )),
                        handle.params.clone(),
                        handle.id,
                    );
                },
                Some(end) if end > current_time && (end - current_time) > 20_000_000 => {
                    let rem = end - current_time;
                    let skip_ns = dur_ns.saturating_sub(rem);
                    let skip = compute_skip_samples(
                        skip_ns,
                        handle.player.sample_rate(),
                        handle.player.channel_count(),
                    );
                    let _ = self.mixer_handle.add(
                        Rechanneler::new(
                            LinearResampler::new(SkipSource::new(handle.player.clone(), skip), mixer_sr),
                            mixer_ch,
                        ),
                        handle.params.clone(),
                        handle.id,
                    );
                },
                _ => (),
            }
        }

        let emit_ctx = MixerEmitCtx {
            handle: &self.mixer_handle,
            sample_rate: self.mixer_sample_rate,
            channel_count: self.mixer_channel_count,
            should_emit: self.should_emit(),
        };
        self.ext_audio.sync_to_mixer(&emit_ctx, current_time);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn call_external_audio(
        &mut self,
        dll: ExtAudioDll,
        symbol: &str,
        ret_type: crate::game::external::dll::ValueType,
        args: &[crate::gml::Value],
        decode_str: &dyn Fn(&crate::gml::String) -> String,
        search_dirs: &[&Path],
        current_time_ns: u128,
        speculative_sim: bool,
    ) -> crate::gml::Value {
        let emit_ctx = MixerEmitCtx {
            handle: &self.mixer_handle,
            sample_rate: self.mixer_sample_rate,
            channel_count: self.mixer_channel_count,
            should_emit: self.should_emit() && !speculative_sim,
        };
        let defer_decode = speculative_sim || !self.should_emit();
        self.ext_audio.call(
            dll,
            symbol,
            ret_type,
            args,
            decode_str,
            search_dirs,
            current_time_ns,
            defer_decode,
            &emit_ctx,
        )
    }

    pub fn ext_audio_snapshot(&self) -> ExtAudioSnapshot {
        self.ext_audio.snapshot()
    }

    pub fn restore_ext_audio_snapshot(&mut self, snap: ExtAudioSnapshot) {
        self.ext_audio.restore_snapshot(snap);
    }

    pub fn set_global_volume(&self, vol: f64) {
        self.global_volume.store(make_volume(vol).to_bits(), Ordering::Release)
    }

    pub fn sound_playing(&self, sound_id: i32, current_time: u128) -> bool {
        self.mp3_playing(sound_id, current_time) || self.wav_playing(sound_id, current_time)
    }

    fn mp3_playing(&self, sound_id: i32, current_time: u128) -> bool {
        self.multimedia_end
            .map(|(id, end_time)| id == sound_id && end_time.map(|x| x > current_time).unwrap_or(true))
            .unwrap_or(false)
    }

    fn wav_playing(&self, sound_id: i32, current_time: u128) -> bool {
        match self.end_times.get(&sound_id) {
            Some(&Some(x)) => x > current_time,
            Some(None) => true,
            None => false,
        }
    }

    pub fn state(&self) -> AudioState {
        AudioState {
            global_volume: Arc::new(AtomicU32::new(self.global_volume.load(Ordering::Acquire))),
            end_times: self.end_times.clone(),
            multimedia_end: self.multimedia_end,
        }
    }

    pub fn set_state(&mut self, state: AudioState) {
        self.global_volume.store(state.global_volume.load(Ordering::Acquire), Ordering::Release);
        self.end_times = state.end_times;
        self.multimedia_end = state.multimedia_end;
        self.play_start_times.clear();
        self.multimedia_start_time = None;
        self.ext_audio.reset_logical();
    }

    pub fn global_volume_bits(&self) -> u32 {
        self.global_volume.load(Ordering::Acquire)
    }

    pub fn set_global_volume_bits(&self, bits: u32) {
        self.global_volume.store(bits, Ordering::Release);
    }
}

impl Mp3Handle {
    pub fn set_volume(&self, vol: f64) {
        self.params.volume.store(make_volume(vol).to_bits(), Ordering::Release);
    }

    pub fn params(&self) -> &Arc<SoundParams> {
        &self.params
    }

    pub fn duration_ns(&self) -> u128 {
        length_to_ns(
            self.player.length(),
            self.player.sample_rate().into(),
            1, // mp3 length() already takes channels into account
        )
    }
}

impl WavHandle {
    pub fn set_volume(&self, vol: f64) {
        self.params.volume.store(make_volume(vol).to_bits(), Ordering::Release);
    }

    pub fn params(&self) -> &Arc<SoundParams> {
        &self.params
    }

    pub fn duration_ns(&self) -> u128 {
        length_to_ns(
            self.player.length(),
            self.player.sample_rate().into(),
            self.player.channel_count().into(),
        )
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct AudioState {
    global_volume: Arc<AtomicU32>,
    end_times: HashMap<i32, Option<u128>>,
    multimedia_end: Option<(i32, Option<u128>)>,
}

fn length_to_ns(sample_count: usize, sample_rate: u32, channels: u16) -> u128 {
    (sample_count as u128 * 1_000_000_000) / (u128::from(sample_rate) * u128::from(channels))
}

// This function takes a volume between 0.0 and 1.0 and converts it to the logarithmic scale used by DirectMusic.
// This is, roughly, the same function used by GM8/DirectMusic.
// Note that the minimum possible output from this function is 0.001. I think that's accurate to GM8.
fn make_volume(vol: f64) -> f32 {
    1000.0f64.powf(vol.clamp(0.0, 1.0) - 1.0) as f32
}

impl Drop for AudioManager {
    fn drop(&mut self) {
        self.stop_audio_capture();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MemSource {
        samples: Vec<f32>,
        pos: usize,
        channels: ChannelCount,
        rate: SampleRate,
    }

    impl MemSource {
        fn new(samples: Vec<f32>, channels: u16, rate: u32) -> Self {
            Self {
                samples,
                pos: 0,
                channels: ChannelCount::new(channels).unwrap(),
                rate: SampleRate::new(rate).unwrap(),
            }
        }
    }

    impl Source for MemSource {
        fn channel_count(&self) -> ChannelCount {
            self.channels
        }

        fn sample_rate(&self) -> SampleRate {
            self.rate
        }

        fn write_samples(&mut self, buffer: &mut [Sample]) -> usize {
            let rem = self.samples.len().saturating_sub(self.pos);
            let n = rem.min(buffer.len());
            buffer[..n].copy_from_slice(&self.samples[self.pos..self.pos + n]);
            self.pos += n;
            n
        }

        fn reset(&mut self) {
            self.pos = 0;
        }
    }

    fn build_wav(format_tag: u16, channels: u16, rate: u32, bits: u16, extra: &[u8], payload: &[u8]) -> Box<[u8]> {
        let block_align = channels * (bits / 8).max(1);
        let byte_rate = rate * u32::from(block_align);
        let fmt_len = 16u32 + extra.len() as u32;
        let riff_len = 4 + 8 + fmt_len + 8 + payload.len() as u32;
        let mut out = Vec::with_capacity(8 + riff_len as usize);
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&riff_len.to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&fmt_len.to_le_bytes());
        out.extend_from_slice(&format_tag.to_le_bytes());
        out.extend_from_slice(&channels.to_le_bytes());
        out.extend_from_slice(&rate.to_le_bytes());
        out.extend_from_slice(&byte_rate.to_le_bytes());
        out.extend_from_slice(&block_align.to_le_bytes());
        out.extend_from_slice(&bits.to_le_bytes());
        out.extend_from_slice(extra);
        out.extend_from_slice(b"data");
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(payload);
        out.into_boxed_slice()
    }

    fn build_test_pcm16_wav(frames: usize, rate: u32, amplitude: i16) -> Box<[u8]> {
        let mut pcm = Vec::with_capacity(frames * 2);
        for _ in 0..frames {
            pcm.extend_from_slice(&amplitude.to_le_bytes());
        }
        build_wav(1, 1, rate, 16, &[], &pcm)
    }

    #[test]
    fn linear_resampler_preserves_short_sounds_passthrough_and_loops() {
        // 1. Short 100-frame 44.1kHz -> 48kHz sound must NOT produce 0 samples (udon's Kaiser bug dropped < ~6400 samples).
        let input: Vec<f32> = (0..100).map(|i| 0.5 + (i as f32) * 0.001).collect();
        let src = MemSource::new(input.clone(), 1, 44100);
        let mut res = LinearResampler::new(src, SampleRate::new(48000).unwrap());
        let mut out = vec![0.0f32; 256];
        let written = res.write_samples(&mut out);
        assert!(written >= 105 && written <= 112, "expected ~109 resampled frames, got {}", written);
        assert!(out[..written].iter().all(|&s| s > 0.4));

        // 2. Same sample rate is exact pass-through.
        let src_same = MemSource::new(vec![0.25, -0.5, 0.75, -1.0], 2, 48000);
        let mut res_same = LinearResampler::new(src_same, SampleRate::new(48000).unwrap());
        let mut out_same = [0.0f32; 4];
        assert_eq!(res_same.write_samples(&mut out_same), 4);
        assert_eq!(out_same, [0.25, -0.5, 0.75, -1.0]);

        // 3. Cycle<LinearResampler<...>> loops cleanly across boundaries.
        let cyc_src = MemSource::new(vec![0.5; 50], 1, 24000);
        let mut cyc = Cycle::new(LinearResampler::new(cyc_src, SampleRate::new(48000).unwrap()));
        let mut cyc_out = vec![0.0f32; 250];
        assert_eq!(cyc.write_samples(&mut cyc_out), 250);
        assert!(cyc_out.iter().all(|&s| (s - 0.5).abs() < 1e-4));
    }

    #[test]
    fn skip_source_skips_first_pass_and_resets_for_loops() {
        let samples: Vec<f32> = (0..6).map(|i| (i + 1) as f32 * 0.1).collect();
        let mut cyc = Cycle::new(SkipSource::new(MemSource::new(samples, 1, 48000), 3));
        let mut out = [0.0f32; 7];
        assert_eq!(cyc.write_samples(&mut out), 7);
        // First pass starts at index 3 (0.4, 0.5, 0.6), second pass starts at 0 (0.1, 0.2, 0.3, 0.4)
        let expected = [0.4f32, 0.5, 0.6, 0.1, 0.2, 0.3, 0.4];
        for (a, b) in out.iter().zip(expected.iter()) {
            assert!((a - b).abs() < 1e-6, "got {:?}, expected {:?}", out, expected);
        }
    }

    #[test]
    fn wav_compat_handles_uppercase_quirks_and_encodings() {
        // 1. Uppercase extension + odd-sized LIST chunk + truncated 'data' chunk length header
        let mut riff = Vec::new();
        riff.extend_from_slice(b"RIFF");
        riff.extend_from_slice(&0u32.to_le_bytes()); // dummy size
        riff.extend_from_slice(b"WAVE");
        riff.extend_from_slice(b"LIST");
        riff.extend_from_slice(&3u32.to_le_bytes()); // odd size 3 + 1 pad byte = 4
        riff.extend_from_slice(b"abc\0");
        riff.extend_from_slice(b"fmt ");
        riff.extend_from_slice(&16u32.to_le_bytes());
        riff.extend_from_slice(&1u16.to_le_bytes());
        riff.extend_from_slice(&1u16.to_le_bytes());
        riff.extend_from_slice(&22050u32.to_le_bytes());
        riff.extend_from_slice(&(22050u32 * 2).to_le_bytes());
        riff.extend_from_slice(&2u16.to_le_bytes());
        riff.extend_from_slice(&16u16.to_le_bytes());
        riff.extend_from_slice(b"data");
        riff.extend_from_slice(&9999u32.to_le_bytes()); // deliberately oversized/truncated!
        riff.extend_from_slice(&1000i16.to_le_bytes());
        riff.extend_from_slice(&2000i16.to_le_bytes());

        match detect_and_normalize_audio(b".WAV", riff.into_boxed_slice()) {
            DetectedAudio::Wav(norm) => {
                let p = WavPlayer::new(norm).expect("normalized quirk WAV must parse");
                assert_eq!(p.length(), 2);
            },
            _ => panic!("expected WAV"),
        }

        // 2. A-law (6) & mu-law (7) & F64 (3, 64-bit)
        for fmt in [6u16, 7u16] {
            let enc = build_wav(fmt, 1, 22050, 8, &[], &[0x55, 0xD5, 0x2A, 0xAA]);
            match detect_and_normalize_audio(b"WAV", enc) {
                DetectedAudio::Wav(norm) => assert!(WavPlayer::new(norm).is_ok()),
                _ => panic!("expected decoded PCM WAV for format {}", fmt),
            }
        }
        let f64_payload: Vec<u8> = [0.25f64, -0.25f64].iter().flat_map(|v| v.to_le_bytes()).collect();
        let f64_wav = build_wav(3, 1, 44100, 64, &[], &f64_payload);
        match detect_and_normalize_audio(b"", f64_wav) {
            DetectedAudio::Wav(norm) => {
                let mut p = WavPlayer::new(norm).expect("F64->F32 WAV must parse");
                let mut s = [0.0f32; 2];
                assert_eq!(p.write_samples(&mut s), 2);
                assert!((s[0] - 0.25).abs() < 1e-6 && (s[1] + 0.25).abs() < 1e-6);
            },
            _ => panic!("expected F64 WAV normalization"),
        }

        // 3. IMA ADPCM (0x0011) & MS ADPCM (0x0002)
        let ima_block = vec![0x00, 0x01, 10, 0, 0x12, 0x34, 0x56, 0x78]; // mono header(4) + 4 bytes (8 nibbles)
        let mut ima_wav = build_wav(17, 1, 22050, 4, &[], &ima_block);
        // Patch block_align at byte 32..34 in our canonical build_wav helper
        ima_wav[32] = 8;
        ima_wav[33] = 0;
        match detect_and_normalize_audio(b".wav", ima_wav) {
            DetectedAudio::Wav(norm) => {
                let p = WavPlayer::new(norm).expect("IMA ADPCM must decode to PCM WAV");
                assert_eq!(p.length(), 9); // 1 header sample + 8 nibbles
            },
            _ => panic!("expected IMA ADPCM WAV"),
        }

        let mut ms_block = vec![0u8; 10];
        ms_block[0] = 0; // predictor 0
        ms_block[1..3].copy_from_slice(&16i16.to_le_bytes()); // delta
        ms_block[3..5].copy_from_slice(&100i16.to_le_bytes()); // sample1
        ms_block[5..7].copy_from_slice(&50i16.to_le_bytes()); // sample2
        ms_block[7..10].copy_from_slice(&[0x12, 0x34, 0x56]); // 6 nibbles
        let mut ms_wav = build_wav(2, 1, 22050, 4, &[0, 0, 8, 0], &ms_block);
        ms_wav[32] = 10;
        ms_wav[33] = 0;
        match detect_and_normalize_audio(b".wav", ms_wav) {
            DetectedAudio::Wav(norm) => {
                let p = WavPlayer::new(norm).expect("MS ADPCM must decode to PCM WAV");
                assert_eq!(p.length(), 8); // 2 initial samples + 6 nibbles
            },
            _ => panic!("expected MS ADPCM WAV"),
        }

        // 4. MP3 inside WAV (format 0x0055) extracts as Mp3
        let mp3_in_wav = build_wav(0x0055, 2, 44100, 0, &[], &[0xFF, 0xFB, 0x90, 0x64]);
        match detect_and_normalize_audio(b".WAV", mp3_in_wav) {
            DetectedAudio::Mp3(bytes) => assert_eq!(&bytes[0..2], &[0xFF, 0xFB]),
            _ => panic!("expected Mp3 extracted from 0x0055 WAV"),
        }
    }

    #[test]
    fn set_state_preserves_shared_global_volume_arc_and_mixer_scales_exclusive() {
        let mut mgr = AudioManager::new_for_test(48000, 2, true);
        let bgm = mgr
            .add_wav(build_test_pcm16_wav(4800, 48000, 16384), 0, 1.0, false, true)
            .unwrap();

        let snap = mgr.state();
        mgr.set_global_volume(0.0);
        // Restore saved state (simulating savestate / SimSnapshot load), then change global volume again.
        mgr.set_state(snap.clone());
        // Verify snapshot did not alias live Arc: mutating mgr's volume must NOT mutate snap.
        mgr.set_global_volume(0.5);
        assert_ne!(
            snap.global_volume.load(Ordering::Acquire),
            mgr.global_volume_bits(),
            "AudioState must snapshot global_volume instead of aliasing live Arc"
        );

        // Now start an exclusive sound and render mixer output; mixer must reflect global_volume = make_volume(0.5)!
        mgr.loop_wav(&bgm, 0);
        let mut buf = [0.0f32; 64];
        assert_eq!(mgr.mixer.as_mut().unwrap().write_samples(&mut buf), 64);
        let expected_amp = (16384.0 / 32767.0) * make_volume(0.5);
        assert!(
            (buf[0] - expected_amp).abs() < 1e-3,
            "exclusive_source must honor global_volume (got {}, expected {})",
            buf[0],
            expected_amp
        );

        // Changing global_volume AFTER set_state must immediately propagate to mixer!
        mgr.set_global_volume(0.0);
        assert_eq!(mgr.mixer.as_mut().unwrap().write_samples(&mut buf), 64);
        let expected_muted = (16384.0 / 32767.0) * make_volume(0.0);
        assert!(
            (buf[0] - expected_muted).abs() < 1e-3,
            "mixer lost connection to global_volume Arc after set_state!"
        );
    }

    #[test]
    fn suppress_output_preserves_live_audio_and_skips_speculative_commands() {
        let mut mgr = AudioManager::new_for_test(48000, 1, true);
        let bgm = mgr
            .add_wav(build_test_pcm16_wav(4800, 48000, 16384), 0, 1.0, false, true)
            .unwrap();
        let sfx = mgr
            .add_wav(build_test_pcm16_wav(1000, 48000, 8192), 1, 1.0, false, false)
            .unwrap();

        mgr.loop_wav(&bgm, 0);

        let prev = mgr.set_suppress_output(true);
        assert!(!prev);
        // Speculative play + stop_all while suppressed must update logical state but NOT stop live mixer or enqueue SFX!
        mgr.play_wav(&sfx, 100);
        assert!(mgr.sound_playing(1, 200));
        mgr.stop_all();
        assert!(!mgr.sound_playing(0, 200));
        mgr.set_suppress_output(false);

        let mut buf = [0.0f32; 16];
        let mixer = mgr.mixer.as_mut().unwrap();
        mixer.write_samples(&mut buf);
        assert!(buf[0] > 0.25, "live BGM should still be playing in mixer despite suppress_output + speculative stop_all");
    }

    #[test]
    fn mixer_applies_fade_and_sync_resumes_frame0_looping_music() {
        let mut mgr = AudioManager::new_for_test(48000, 1, false);
        let bgm = mgr
            .add_wav(build_test_pcm16_wav(4800, 48000, 16384), 0, 1.0, false, true)
            .unwrap();
        let sounds = vec![Some(crate::util::Shared::new(asset::Sound {
            name: "bgm".into(),
            handle: FileType::Wav(bgm.clone()),
            gml_kind: 3.into(),
            gml_preload: 1.into(),
        }))];

        // Simulate Frame-0 init when output was disabled: logical state records loop, mixer has nothing yet.
        mgr.loop_wav(&bgm, 0);
        let mut buf = [0.0f32; 480];
        mgr.mixer.as_mut().unwrap().write_samples(&mut buf);
        assert_eq!(buf[0], 0.0);

        // Enable audio & sync active sounds (like starting replay playback): BGM resumes automatically!
        mgr.set_output_enabled(true);
        mgr.sync_active_sounds_to_mixer(&sounds, 50_000_000);
        mgr.mixer.as_mut().unwrap().write_samples(&mut buf);
        assert!(buf[0] > 0.4, "sync_active_sounds_to_mixer must restart active Frame-0 BGM (got {})", buf[0]);

        // Test Mixer fade over 10ms (480 frames @ 48kHz)
        mgr.fade_sound(0, bgm.params(), 0.0, 10.0);
        mgr.mixer.as_mut().unwrap().write_samples(&mut buf);
        let faded_amp = (16384.0 / 32767.0) * make_volume(0.0);
        assert!(
            (buf[0] - faded_amp).abs() < 1e-3,
            "expected faded amplitude {}, got {}",
            faded_amp,
            buf[0]
        );
    }

    fn val_real(v: crate::gml::Value) -> f64 {
        match v {
            crate::gml::Value::Real(r) => f64::from(r),
            _ => panic!("expected Real"),
        }
    }

    fn val_str(v: crate::gml::Value) -> String {
        match v {
            crate::gml::Value::Str(s) => s.decode(encoding_rs::UTF_8).into_owned(),
            _ => panic!("expected Str"),
        }
    }

    #[test]
    fn gmfmodsimple_emulation_plays_scales_survives_stop_builtin_and_stops() {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("opengmk_fmod_{}", nanos));
        std::fs::create_dir_all(&dir).unwrap();
        let wav_path = dir.join("bgm.wav");
        std::fs::write(&wav_path, build_test_pcm16_wav(4800, 48000, 16384)).unwrap();

        let mut mgr = AudioManager::new_for_test(48000, 2, true);
        let dec = |s: &crate::gml::String| s.decode(encoding_rs::UTF_8).into_owned();
        let dirs = [dir.as_path()];
        let rt = crate::game::external::dll::ValueType::Real;

        assert_eq!(val_real(mgr.call_external_audio(ExtAudioDll::GmFmodSimple, "FMODinit", rt, &[], &dec, &dirs, 0, false)), 1.0);
        let snd = val_real(mgr.call_external_audio(
            ExtAudioDll::GmFmodSimple,
            "FMODSoundAdd",
            rt,
            &[crate::gml::Value::Str("BGM.WAV".into()), 0.into(), 1.into()],
            &dec,
            &dirs,
            0,
            false,
        ));
        assert!(snd >= 1.0);

        // Start paused -> verify paused=1 produces 0 output -> set volume 0.5 -> unpause -> mixes ~0.25!
        let inst = val_real(mgr.call_external_audio(
            ExtAudioDll::GmFmodSimple,
            "FMODSoundLoop",
            rt,
            &[snd.into(), 1.into()],
            &dec,
            &dirs,
            0,
            false,
        ));
        assert!(inst >= 1.0);
        let mut buf = [0.0f32; 64];
        mgr.mixer.as_mut().unwrap().write_samples(&mut buf);
        assert_eq!(buf[0], 0.0);

        mgr.call_external_audio(ExtAudioDll::GmFmodSimple, "FMODInstanceSetVolume", rt, &[inst.into(), 0.5.into()], &dec, &dirs, 0, false);
        mgr.call_external_audio(ExtAudioDll::GmFmodSimple, "FMODInstanceSetPaused", rt, &[inst.into(), 0.into()], &dec, &dirs, 0, false);
        assert_eq!(val_real(mgr.call_external_audio(ExtAudioDll::GmFmodSimple, "FMODInstanceIsPlaying", rt, &[inst.into()], &dec, &dirs, 100, false)), 1.0);

        mgr.mixer.as_mut().unwrap().write_samples(&mut buf);
        let expected_half = (16384.0 / 32767.0) * 0.5;
        assert!((buf[0] - expected_half).abs() < 1e-3, "got {}, expected {}", buf[0], expected_half);

        // Built-in GM8 sound_stop_all() must NOT kill FMOD music!
        mgr.stop_all();
        mgr.mixer.as_mut().unwrap().write_samples(&mut buf);
        assert!((buf[0] - expected_half).abs() < 1e-3);

        // FMODGroupSetVolume scales it live
        mgr.call_external_audio(ExtAudioDll::GmFmodSimple, "FMODGroupSetVolume", rt, &[0.into(), 0.5.into()], &dec, &dirs, 200, false);
        mgr.mixer.as_mut().unwrap().write_samples(&mut buf);
        let expected_quarter = (16384.0 / 32767.0) * 0.25;
        assert!((buf[0] - expected_quarter).abs() < 1e-3);

        // Stopping FMOD instance silences it cleanly
        mgr.call_external_audio(ExtAudioDll::GmFmodSimple, "FMODInstanceStop", rt, &[inst.into()], &dec, &dirs, 300, false);
        assert_eq!(val_real(mgr.call_external_audio(ExtAudioDll::GmFmodSimple, "FMODInstanceIsPlaying", rt, &[inst.into()], &dec, &dirs, 300, false)), 0.0);
        mgr.mixer.as_mut().unwrap().write_samples(&mut buf);
        assert_eq!(buf[0], 0.0);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn supersound_and_caster_emulation_mix_and_stop() {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("opengmk_sscaster_{}", nanos));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("track.wav"), build_test_pcm16_wav(4800, 48000, 16384)).unwrap();

        let mut mgr = AudioManager::new_for_test(48000, 2, true);
        let dec = |s: &crate::gml::String| s.decode(encoding_rs::UTF_8).into_owned();
        let dirs = [dir.as_path()];
        let rt = crate::game::external::dll::ValueType::Real;
        let st = crate::game::external::dll::ValueType::Str;

        // SuperSound
        assert_eq!(val_str(mgr.call_external_audio(ExtAudioDll::SuperSound, "SS_Init", st, &[], &dec, &dirs, 0, false)), "Yes");
        let ss = val_real(mgr.call_external_audio(ExtAudioDll::SuperSound, "SS_LoadSound", rt, &[crate::gml::Value::Str("track.wav".into())], &dec, &dirs, 0, false));
        assert!(ss >= 1.0);
        mgr.call_external_audio(ExtAudioDll::SuperSound, "SS_LoopSound", rt, &[ss.into()], &dec, &dirs, 0, false);
        mgr.call_external_audio(ExtAudioDll::SuperSound, "SS_SetSoundVol", rt, &[ss.into(), 5000.into()], &dec, &dirs, 0, false);
        let mut buf = [0.0f32; 64];
        mgr.mixer.as_mut().unwrap().write_samples(&mut buf);
        let expected_half = (16384.0 / 32767.0) * 0.5;
        assert!((buf[0] - expected_half).abs() < 1e-3);
        mgr.call_external_audio(ExtAudioDll::SuperSound, "SS_StopSound", rt, &[ss.into()], &dec, &dirs, 0, false);

        // Caster
        let cs = val_real(mgr.call_external_audio(ExtAudioDll::Caster, "caster_load", rt, &[crate::gml::Value::Str("track.wav".into())], &dec, &dirs, 0, false));
        assert!(cs >= 1.0);
        mgr.call_external_audio(ExtAudioDll::Caster, "caster_loop", rt, &[cs.into(), 0.5.into()], &dec, &dirs, 0, false);
        mgr.mixer.as_mut().unwrap().write_samples(&mut buf);
        assert!((buf[0] - expected_half).abs() < 1e-3);
        mgr.call_external_audio(ExtAudioDll::Caster, "caster_stop_all", rt, &[], &dec, &dirs, 0, false);
        mgr.mixer.as_mut().unwrap().write_samples(&mut buf);
        assert_eq!(buf[0], 0.0);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[ignore = "requires FFmpeg with libvorbis; run the optional FFmpeg integration tests"]
    fn ffmpeg_ogg_decode_fallback_and_videodump_av_sync() {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("opengmk_ogg_{}", nanos));
        std::fs::create_dir_all(&dir).unwrap();
        let src_wav = dir.join("src.wav");
        let ogg_path = dir.join("bgm.ogg");

        // Build 1.2s of 440Hz sine WAV so Vorbis cleanly encodes non-DC signal
        let sr = 44100u32;
        let frames = (sr as usize) * 6 / 5;
        let mut pcm = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let s = ((i as f64) * 2.0 * std::f64::consts::PI * 440.0 / f64::from(sr)).sin();
            pcm.extend_from_slice(&((s * 12000.0) as i16).to_le_bytes());
        }
        std::fs::write(&src_wav, build_wav(1, 1, sr, 16, &[], &pcm)).unwrap();

        let ffmpeg_bin = crate::game::resolve_ffmpeg_bin(Path::new(".")).expect("FFmpeg must exist for test");
        let status = std::process::Command::new(&ffmpeg_bin)
            .args(["-y", "-v", "error", "-i"])
            .arg(&src_wav)
            .args(["-c:a", "libvorbis", "-q:a", "4"])
            .arg(&ogg_path)
            .status()
            .expect("run ffmpeg vorbis");
        assert!(status.success(), "FFmpeg vorbis encoding must succeed");

        // 1. Direct built-in load_sound_data(".ogg", ...) fallback
        let mut mgr = AudioManager::new_for_test(48000, 2, true);
        let ogg_bytes = std::fs::read(&ogg_path).unwrap().into_boxed_slice();
        let ft = mgr.load_sound_data(b".ogg", ogg_bytes, 0, 1.0, false, false);
        assert!(matches!(ft, FileType::Wav(_)), "load_sound_data must decode .ogg via FFmpeg fallback");

        // 2. External FMODSoundAdd("bgm.ogg") + VideoDump 50-frame capture_audio sync (exact 48,000 stereo frames!)
        let dec = |s: &crate::gml::String| s.decode(encoding_rs::UTF_8).into_owned();
        let dirs = [dir.as_path()];
        let rt = crate::game::external::dll::ValueType::Real;
        let fmod_snd = val_real(mgr.call_external_audio(
            ExtAudioDll::GmFmodSimple,
            "FMODSoundAdd",
            rt,
            &[crate::gml::Value::Str("bgm.ogg".into()), 0.into(), 1.into()],
            &dec,
            &dirs,
            0,
            false,
        ));
        assert!(fmod_snd >= 1.0);
        mgr.call_external_audio(ExtAudioDll::GmFmodSimple, "FMODSoundLoop", rt, &[fmod_snd.into()], &dec, &dirs, 0, false);

        // Also play a built-in WAV SFX simultaneously
        let sfx = mgr.add_wav(build_test_pcm16_wav(4800, 48000, 4096), 1, 1.0, false, false).unwrap();
        mgr.play_wav(&sfx, 0);

        let cap_wav = dir.join("cap.f32");
        let (tx, rx) = mpsc::sync_channel::<Sample>(128 * 1024);
        mgr.sample_sender = Some(tx);
        for _ in 0..50 {
            mgr.capture_audio();
        }
        drop(mgr.sample_sender.take());
        let captured: Vec<f32> = rx.try_iter().collect();
        // 50 frames @ 50fps = 1.000s => 48000 stereo frames * 2 channels = 96000 samples exact!
        assert_eq!(captured.len(), 96000);
        let peak = captured.iter().copied().fold(0.0f32, |a, x| a.max(x.abs()));
        assert!(peak > 0.1, "VideoDump captured audio must include mixed FMOD OGG + SFX (peak {})", peak);
        let _ = cap_wav;

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn window_trick_ext_audio_position_jump_and_mixer_sync() {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("opengmk_wt_audio_{}", nanos));
        std::fs::create_dir_all(&dir).unwrap();
        let wav_path = dir.join("avoidance_track.wav");
        // 10 seconds @ 48kHz mono PCM16 (480,000 frames)
        std::fs::write(&wav_path, build_test_pcm16_wav(480_000, 48000, 12000)).unwrap();

        let mut mgr = AudioManager::new_for_test(48000, 2, true);
        let dec = |s: &crate::gml::String| s.decode(encoding_rs::UTF_8).into_owned();
        let dirs = [dir.as_path()];
        let rt = crate::game::external::dll::ValueType::Real;

        assert_eq!(val_real(mgr.call_external_audio(ExtAudioDll::GmFmodSimple, "FMODinit", rt, &[], &dec, &dirs, 0, false)), 1.0);
        let snd = val_real(mgr.call_external_audio(
            ExtAudioDll::GmFmodSimple,
            "FMODSoundAdd",
            rt,
            &[crate::gml::Value::Str("avoidance_track.wav".into()), 0.into(), 1.into()],
            &dec,
            &dirs,
            0,
            false,
        ));
        let inst = val_real(mgr.call_external_audio(
            ExtAudioDll::GmFmodSimple,
            "FMODSoundLoop",
            rt,
            &[snd.into(), 0.into()],
            &dec,
            &dirs,
            0,
            false,
        ));

        let pos_before = val_real(mgr.call_external_audio(
            ExtAudioDll::GmFmodSimple,
            "FMODInstanceGetPosition",
            rt,
            &[inst.into()],
            &dec,
            &dirs,
            1_000_000_000, // 1.0 s out of 10.0 s = 0.1
            false,
        ));
        assert!((pos_before - 0.1).abs() < 1e-4, "expected 0.10 before jump, got {}", pos_before);

        // Apply +5000 ms Window Trick clock jump -> 6.0 s out of 10.0 s = 0.6
        let jumped_ns = crate::game::recording::window_trick::compute_window_trick_target_time(1_000_000_000, 5000).unwrap();
        mgr.sync_active_sounds_to_mixer(&[], jumped_ns);

        let pos_after = val_real(mgr.call_external_audio(
            ExtAudioDll::GmFmodSimple,
            "FMODInstanceGetPosition",
            rt,
            &[inst.into()],
            &dec,
            &dirs,
            jumped_ns,
            false,
        ));
        assert!((pos_after - 0.6).abs() < 1e-4, "expected 0.60 after +5s Window Trick, got {}", pos_after);

        let mut buf = [0.0f32; 64];
        mgr.mixer.as_mut().unwrap().write_samples(&mut buf);
        assert!(buf[0].abs() > 0.2, "mixer should keep playing synced FMOD audio after Window Trick jump");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
