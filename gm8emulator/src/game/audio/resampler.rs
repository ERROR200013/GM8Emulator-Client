use udon::source::{ChannelCount, Sample, SampleRate, Source};

const RESAMPLE_CHUNK_FRAMES: usize = 512;

/// Fast, stateful linear-interpolation resampler with zero huge per-sound allocations
/// and exact tail preservation for short sounds.
pub struct LinearResampler<S: Source> {
    source: S,
    channels: usize,
    src_rate: u32,
    dest_rate: SampleRate,
    buf: Vec<Sample>,
    buf_frames: usize,
    pos: f64,
    step: f64,
    eof: bool,
}

impl<S: Source> LinearResampler<S> {
    pub fn new(source: S, dest_rate: SampleRate) -> Self {
        let channels = usize::from(source.channel_count().get()).max(1);
        let src_rate = source.sample_rate().get();
        let step = f64::from(src_rate) / f64::from(dest_rate.get());
        Self {
            source,
            channels,
            src_rate,
            dest_rate,
            buf: Vec::new(),
            buf_frames: 0,
            pos: 0.0,
            step,
            eof: false,
        }
    }

    fn shift_and_refill(&mut self, consume_frames: usize) {
        let ch = self.channels;
        let consume = consume_frames.min(self.buf_frames);
        if consume > 0 {
            let remaining_frames = self.buf_frames - consume;
            if remaining_frames > 0 {
                self.buf.copy_within(consume * ch..self.buf_frames * ch, 0);
            }
            self.buf_frames = remaining_frames;
            self.pos = (self.pos - consume as f64).max(0.0);
        }

        if self.eof {
            return;
        }

        let target_frames = (self.buf_frames + RESAMPLE_CHUNK_FRAMES).max(4);
        let target_samples = target_frames * ch;
        if self.buf.len() < target_samples {
            self.buf.resize(target_samples, 0.0);
        }

        let write_start = self.buf_frames * ch;
        let to_read = target_samples - write_start;
        if to_read == 0 {
            return;
        }

        let got = self.source.write_samples(&mut self.buf[write_start..write_start + to_read]);
        let got_frames = got / ch;
        self.buf_frames += got_frames;
        if got < to_read {
            self.eof = true;
        }
    }
}

impl<S: Source> Source for LinearResampler<S> {
    #[inline]
    fn channel_count(&self) -> ChannelCount {
        self.source.channel_count()
    }

    #[inline]
    fn sample_rate(&self) -> SampleRate {
        self.dest_rate
    }

    fn write_samples(&mut self, buffer: &mut [Sample]) -> usize {
        if self.src_rate == self.dest_rate.get() {
            return self.source.write_samples(buffer);
        }

        let ch = self.channels;
        let mut written = 0usize;

        for out_frame in buffer.chunks_exact_mut(ch) {
            let mut i0 = self.pos.floor() as usize;
            while !self.eof && i0.saturating_add(1) >= self.buf_frames {
                self.shift_and_refill(i0);
                i0 = self.pos.floor() as usize;
                if self.buf_frames == 0 && self.eof {
                    break;
                }
            }

            if i0 >= self.buf_frames {
                break;
            }

            let frac = (self.pos - i0 as f64).clamp(0.0, 1.0) as f32;
            let base0 = i0 * ch;
            if i0 + 1 < self.buf_frames {
                let base1 = base0 + ch;
                for c in 0..ch {
                    let s0 = self.buf[base0 + c];
                    let s1 = self.buf[base1 + c];
                    out_frame[c] = s0 + (s1 - s0) * frac;
                }
            } else {
                // Final input frame: hold sample to preserve exact tail duration without zero-padding pops.
                out_frame.copy_from_slice(&self.buf[base0..base0 + ch]);
            }

            self.pos += self.step;
            written += ch;
        }

        written
    }

    fn reset(&mut self) {
        self.source.reset();
        self.buf_frames = 0;
        self.pos = 0.0;
        self.eof = false;
    }
}

/// Skips an initial number of samples from an inner `Source` on its first pass,
/// then clears the skip offset on `reset()` so looping sources resume from 0:00.
pub struct SkipSource<S: Source> {
    source: S,
    remaining_samples: usize,
    channels: usize,
}

impl<S: Source> SkipSource<S> {
    pub fn new(source: S, skip_samples: usize) -> Self {
        let channels = usize::from(source.channel_count().get()).max(1);
        let remaining_samples = (skip_samples / channels) * channels;
        Self { source, remaining_samples, channels }
    }
}

impl<S: Source> Source for SkipSource<S> {
    #[inline]
    fn channel_count(&self) -> ChannelCount {
        self.source.channel_count()
    }

    #[inline]
    fn sample_rate(&self) -> SampleRate {
        self.source.sample_rate()
    }

    fn write_samples(&mut self, buffer: &mut [Sample]) -> usize {
        if self.remaining_samples > 0 {
            let mut discard = [0.0f32; 1024];
            let max_chunk = if self.channels <= discard.len() {
                (discard.len() / self.channels) * self.channels
            } else {
                discard.len()
            };
            while self.remaining_samples > 0 {
                let to_skip = self.remaining_samples.min(max_chunk.max(1));
                let got = self.source.write_samples(&mut discard[..to_skip]);
                self.remaining_samples = self.remaining_samples.saturating_sub(got);
                if got < to_skip {
                    self.remaining_samples = 0;
                    return 0;
                }
            }
        }
        self.source.write_samples(buffer)
    }

    fn reset(&mut self) {
        self.remaining_samples = 0;
        self.source.reset();
    }
}
