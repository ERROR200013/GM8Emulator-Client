use super::SoundParams;
use std::sync::{
    atomic::{AtomicU32, Ordering},
    mpsc::{self, Receiver, Sender},
    Arc,
};
use udon::source::{ChannelCount, Sample, SampleRate, Source};

const INIT_CAPACITY: usize = 16;

struct FadeState {
    id: i32,
    params: Arc<SoundParams>,
    start_vol: f32,
    target_vol: f32,
    elapsed_frames: u64,
    total_frames: u64,
}

/// An audio mixer compatible with udon and based on udon's built-in Mixer type, but designed specifically for GM8.
pub struct Mixer {
    channels: ChannelCount,
    sample_rate: SampleRate,
    sources: Vec<(Box<dyn Source + Send + 'static>, Arc<SoundParams>, i32)>,
    exclusive_source: Option<(Box<dyn Source + Send + 'static>, Arc<SoundParams>, i32)>,
    fades: Vec<FadeState>,
    global_volume: Arc<AtomicU32>,
    input_buffer: Vec<Sample>,
    receiver: Receiver<Command>,
}

enum Command {
    Add { source: Box<dyn Source + Send + 'static>, params: Arc<SoundParams>, id: i32 },
    AddExclusive { source: Box<dyn Source + Send + 'static>, params: Arc<SoundParams>, id: i32 },
    Fade { id: i32, params: Arc<SoundParams>, target_vol: f32, duration_frames: u64 },
    Stop(i32),
    StopBuiltIn,
    StopAll,
}

/// Returned from Mixer::new(), and permanently associated with the Mixer created alongside it.
/// Used for dynamically adding sounds to the Mixer with `handle.add()`
pub struct MixerHandle(Sender<Command>);

/// Error type for Mixer calls
#[derive(Debug, Clone, Copy)]
pub enum Error {
    /// Indicates that something could not be sent to the Mixer via a MixerHandle.
    /// This usually happens because the Mixer no longer exists.
    SendError,
}

impl Mixer {
    pub fn new(sample_rate: SampleRate, channels: ChannelCount, global_volume: Arc<AtomicU32>) -> (Self, MixerHandle) {
        let (sender, receiver) = mpsc::channel();
        (
            Self {
                channels,
                sample_rate,
                sources: Vec::with_capacity(INIT_CAPACITY),
                exclusive_source: None,
                fades: Vec::new(),
                global_volume,
                input_buffer: Vec::new(),
                receiver,
            },
            MixerHandle(sender),
        )
    }
}

impl Source for Mixer {
    fn write_samples(&mut self, buffer: &mut [Sample]) -> usize {
        // Check for new incoming commands
        while let Ok(cmd) = self.receiver.try_recv() {
            match cmd {
                Command::Add { source, params, id } => self.sources.push((source, params, id)),
                Command::AddExclusive { source, params, id } => {
                    self.exclusive_source = Some((source, params, id));
                },
                Command::Fade { id, params, target_vol, duration_frames } => {
                    self.fades.retain(|f| f.id != id);
                    if duration_frames == 0 {
                        params.volume.store(target_vol.to_bits(), Ordering::Release);
                    } else {
                        let start_vol = f32::from_bits(params.volume.load(Ordering::Acquire));
                        self.fades.push(FadeState {
                            id,
                            params,
                            start_vol,
                            target_vol,
                            elapsed_frames: 0,
                            total_frames: duration_frames,
                        });
                    }
                },
                Command::Stop(id) => {
                    self.sources.retain(|(_, _, x)| *x != id);
                    self.fades.retain(|f| f.id != id);
                    if let Some((_, _, x)) = &self.exclusive_source {
                        if *x == id {
                            self.exclusive_source = None;
                        }
                    }
                },
                Command::StopBuiltIn => {
                    self.sources.retain(|(_, _, x)| *x < 0);
                    self.fades.retain(|f| f.id < 0);
                    if let Some((_, _, x)) = &self.exclusive_source {
                        if *x >= 0 {
                            self.exclusive_source = None;
                        }
                    }
                },
                Command::StopAll => {
                    self.sources.clear();
                    self.fades.clear();
                    self.exclusive_source = None;
                },
            }
        }

        let block_frames = (buffer.len() / usize::from(self.channels.get()).max(1)) as u64;
        if !self.fades.is_empty() && block_frames > 0 {
            self.fades.retain_mut(|fade| {
                fade.elapsed_frames = fade.elapsed_frames.saturating_add(block_frames);
                if fade.elapsed_frames >= fade.total_frames {
                    fade.params.volume.store(fade.target_vol.to_bits(), Ordering::Release);
                    false
                } else {
                    let t = fade.elapsed_frames as f32 / fade.total_frames as f32;
                    let vol = fade.start_vol + (fade.target_vol - fade.start_vol) * t;
                    fade.params.volume.store(vol.to_bits(), Ordering::Release);
                    true
                }
            });
        }

        let global_volume = f32::from_bits(self.global_volume.load(Ordering::Acquire));

        if let Some((source, params, _)) = &mut self.exclusive_source {
            let ex_vol = f32::from_bits(params.volume.load(Ordering::Acquire)) * global_volume;
            let count = source.write_samples(buffer);
            for s in &mut buffer[..count] {
                *s *= ex_vol;
            }
            if buffer.len() != count {
                buffer[count..].fill(0.0);
                self.exclusive_source = None;
            }
        } else {
            buffer.fill(0.0);
        }

        let input_buffer = &mut self.input_buffer;
        input_buffer.resize_with(buffer.len(), Default::default);

        RetainMut::retain_mut(&mut self.sources, |(source, params, _)| {
            let volume = f32::from_bits(params.volume.load(Ordering::Acquire));
            let count = source.write_samples(input_buffer);

            for (in_sample, out_sample) in input_buffer.iter().take(count).copied().zip(buffer.iter_mut()) {
                *out_sample += in_sample * volume * global_volume;
            }

            count == input_buffer.len()
        });

        buffer.len()
    }

    fn channel_count(&self) -> ChannelCount {
        self.channels
    }

    fn sample_rate(&self) -> SampleRate {
        self.sample_rate
    }

    fn reset(&mut self) {
        self.sources.clear();
        self.exclusive_source = None;
        self.fades.clear();
    }
}

impl MixerHandle {
    /// Adds a sound to be mixed, along with its ID and atomic params
    pub fn add(&self, source: impl Source + Send + 'static, params: Arc<SoundParams>, id: i32) -> Result<(), Error> {
        let command = Command::Add { source: Box::new(source), params, id };
        self.0.send(command).map_err(|_| Error::SendError)
    }

    /// Adds an exclusive sound
    pub fn add_exclusive(
        &self,
        source: impl Source + Send + 'static,
        params: Arc<SoundParams>,
        id: i32,
    ) -> Result<(), Error> {
        let command = Command::AddExclusive { source: Box::new(source), params, id };
        self.0.send(command).map_err(|_| Error::SendError)
    }

    /// Starts or replaces a smooth volume fade for the given sound id
    pub fn fade(&self, id: i32, params: Arc<SoundParams>, target_vol: f32, duration_frames: u64) -> Result<(), Error> {
        self.0.send(Command::Fade { id, params, target_vol, duration_frames }).map_err(|_| Error::SendError)
    }

    /// Stops all sounds with a certain ID
    pub fn stop(&self, id: i32) -> Result<(), Error> {
        self.0.send(Command::Stop(id)).map_err(|_| Error::SendError)
    }

    /// Stops all built-in GM8 sounds (`id >= 0`), leaving external DLL audio (`id < 0`) playing
    pub fn stop_builtin(&self) -> Result<(), Error> {
        self.0.send(Command::StopBuiltIn).map_err(|_| Error::SendError)
    }

    /// Stops all sounds
    pub fn stop_all(&self) -> Result<(), Error> {
        self.0.send(Command::StopAll).map_err(|_| Error::SendError)
    }
}

trait RetainMut<T> {
    fn retain_mut(&mut self, f: impl FnMut(&mut T) -> bool);
}

impl<T> RetainMut<T> for Vec<T> {
    fn retain_mut(&mut self, mut f: impl FnMut(&mut T) -> bool) {
        let len = self.len();
        let mut del = 0;
        {
            let v = &mut **self;

            for i in 0..len {
                if !f(&mut v[i]) {
                    del += 1;
                } else if del > 0 {
                    v.swap(i - del, i);
                }
            }
        }
        if del > 0 {
            self.truncate(len - del);
        }
    }
}
