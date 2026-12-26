use crate::{gml::Value, util::packed_file};
use byteorder::{ReadBytesExt, WriteBytesExt, LE};
use lzzzz::lz4;
use serde::{Deserialize, Serialize};
use std::{
    collections::hash_map::DefaultHasher,
    fs::File,
    hash::{Hash, Hasher},
    io::{self, Write},
    path::PathBuf,
};

const HASH_STRIDE: usize = 256;

// Checkpoints are derived from complete frame blocks, never serialized or copied into saves.
#[derive(Debug, Default)]
struct PrefixCache(std::sync::Mutex<Vec<DefaultHasher>>);

impl Clone for PrefixCache {
    fn clone(&self) -> Self { Self::default() }
}

impl PartialEq for PrefixCache {
    fn eq(&self, _: &Self) -> bool { true }
}

impl Eq for PrefixCache {}

// Represents an entire replay (TAS) file
#[derive(Eq, PartialEq, Clone, Debug, Serialize, Deserialize)]
pub struct Replay {
    // System time to use at the beginning of this replay.
    // Will be used to spoof some GML variables such as `current_time`.
    pub start_time: u128,

    // RNG seed to use at the beginning of this replay.
    pub start_seed: i32,

    // Special list of stored events used during startup (before frame 0)
    pub startup_events: Vec<Event>,

    // List of frames in this replay.
    frames: Vec<Frame>,
    #[serde(skip)]
    prefixes: PrefixCache,
}

#[derive(Eq, PartialEq, Clone, Debug, Hash, Serialize, Deserialize)]
pub enum FrameRng {
    Override(i32),
    Increment(i32),
}

impl FrameRng {
    pub fn increase(&mut self) {
        *self = match self {
            FrameRng::Increment(amount) => FrameRng::Increment(amount.saturating_add(1)),
            FrameRng::Override(seed) => FrameRng::Override(seed.wrapping_add(1))
        }
    }

    pub fn decrease(&mut self) -> bool {
        *self = match self {
            FrameRng::Increment(amount) => if *amount <= 1 { FrameRng::Increment(0) } else { FrameRng::Increment(*amount-1) }
            FrameRng::Override(seed) => FrameRng::Override(seed.wrapping_sub(1))
        };

        // Return false if we would not actually change the seed at all (0 increments).
        // We can't identify this situation for Override since we don't know the original seed.
        !matches!(*self, FrameRng::Increment(0))
    }
}

// Associated data for a single frame of playback
#[derive(Eq, PartialEq, Clone, Debug, Serialize, Deserialize)]
pub struct Frame {
    pub mouse_x: i32,
    pub mouse_y: i32,
    pub inputs: Vec<Input>,
    pub events: Vec<Event>,
    pub new_seed: Option<FrameRng>,
    pub new_time: Option<u128>,
}

// Stored events for certain things which must always happen the same way during replay
#[derive(Eq, PartialEq, Clone, Debug, Serialize, Deserialize)]
pub enum Event {
    GetInteger(Value),   // value returned from get_integer()
    GetString(Value),    // value returned from get_string()
    Randomize(i32),      // value assigned to seed by randomize()
    ShowMenu(Value),     // value returned from show_menu()
    ShowMessage,         // acknowledges that a show_message() does not need to be shown during replay
    ShowQuestion(Value), // value returned from show_question()
}

// An input event which takes place during a frame
#[derive(Eq, PartialEq, Clone, Debug, Hash, Serialize, Deserialize)]
pub enum Input {
    KeyPress(u8),
    KeyRelease(u8),
    MousePress(i8),
    MouseRelease(i8),
    MouseWheelUp,
    MouseWheelDown,
}

#[derive(Debug)]
pub enum ReadError {
    IOErr(io::Error),
    DecompressErr(lzzzz::Error),
    DeserializeErr(Box<bincode::ErrorKind>),
    UnknownVersion(u32),
}

#[derive(Debug)]
pub enum WriteError {
    IOErr(io::Error),
    CompressErr(lzzzz::Error),
    SerializeErr(Box<bincode::ErrorKind>),
}

impl Replay {
    pub fn new(start_time: u128, start_seed: i32) -> Self {
        Self { start_time, start_seed, startup_events: Vec::new(), frames: Vec::new(), prefixes: PrefixCache::default() }
    }

    // Loads a Replay from a gmtas-format file (doesn't check the file extension)
    pub fn from_file(path: &PathBuf) -> Result<Self, ReadError> {
        let mut lz4_buf = Vec::new();
        let mut bin_buf = Vec::new();
        let mut file = File::open(path).map_err(ReadError::IOErr)?;

        let version = file.read_u32::<LE>().map_err(ReadError::IOErr)?;
        if version != 1 {
            return Err(ReadError::UnknownVersion(version));
        }
        packed_file::read_block(file, &mut lz4_buf, &mut bin_buf, packed_file::REPLAY_LIMIT)
            .map_err(|e| match e {
                packed_file::ReadError::Io(e) => ReadError::IOErr(e),
                packed_file::ReadError::Lz4(e) => ReadError::DecompressErr(e),
            })?;
        bincode::deserialize(&bin_buf).map_err(ReadError::DeserializeErr)
    }

    // Serializes this replay into a file
    pub fn to_file(&self, path: &PathBuf) -> Result<(), WriteError> {
        let mut lz4_buf = Vec::new();
        let mut bin_buf = Vec::new();
        bincode::serialize_into(&mut bin_buf, self).map_err(WriteError::SerializeErr)?;
        packed_file::check_size(bin_buf.len() as u64, packed_file::REPLAY_LIMIT).map_err(WriteError::IOErr)?;
        lz4::compress_to_vec(bin_buf.as_slice(), lz4_buf.as_mut(), lz4::ACC_LEVEL_DEFAULT)
            .map_err(WriteError::CompressErr)?;

        super::recording::project_config_store::replace_with(path, |f| {
            f.write_u32::<LE>(1)?;
            f.write_u64::<LE>(bin_buf.len() as u64)?;
            f.write_all(lz4_buf.as_slice())?;
            f.flush()
        }).map_err(WriteError::IOErr)
    }

    // Adds a new frame of input to the end of the replay.
    // Mouse position will be the same as the previous frame unless this is the first frame,
    // in which case it will be (0, 0)
    pub fn new_frame(&mut self) -> &mut Frame {
        let (mouse_x, mouse_y) = match self.frames.last() {
            Some(frame) => (frame.mouse_x, frame.mouse_y),
            None => (0, 0),
        };
        self.frames.push(Frame {
            mouse_x,
            mouse_y,
            inputs: Vec::new(),
            events: Vec::new(),
            new_seed: None,
            new_time: None,
        });
        self.frames.last_mut().unwrap() // Last cannot be None since we just pushed an element
    }

    // Adds a new frame of input to the specified position of the replay.
    // Mouse position will be the same as the previous frame unless this is the first frame,
    // in which case it will be (0, 0)
    pub fn insert_new_frame(&mut self, index: usize) -> &mut Frame {
        let (mouse_x, mouse_y) = match index.checked_sub(1).and_then(|i| self.frames.get(i)) {
            Some(frame) => (frame.mouse_x, frame.mouse_y),
            None => (0, 0),
        };
        self.prefixes.0.get_mut().unwrap().truncate(index / HASH_STRIDE);
        self.frames.insert(index, Frame {
            mouse_x,
            mouse_y,
            inputs: Vec::new(),
            events: Vec::new(),
            new_seed: None,
            new_time: None,
        });
        self.frames.get_mut(index).unwrap()
    }

    pub fn delete_frame(&mut self, index: usize) -> Frame {
        self.prefixes.0.get_mut().unwrap().truncate(index / HASH_STRIDE);
        self.frames.remove(index)
    }

    // Gets the data associated with a given frame, if any
    pub fn get_frame(&self, index: usize) -> Option<&Frame> {
        self.frames.get(index)
    }

    // Returns a contiguous slice of frames if in bounds
    pub fn get_slice(&self, start: usize, end: usize) -> Option<&[Frame]> {
        self.frames.get(start..end)
    }

    // Replaces `start..end` with `replacement` while preserving surrounding frames
    pub fn splice_frames(&mut self, start: usize, end: usize, replacement: &[Frame]) {
        let s = start.min(self.frames.len());
        let e = end.clamp(s, self.frames.len());
        self.prefixes.0.get_mut().unwrap().truncate(s / HASH_STRIDE);
        self.frames.splice(s..e, replacement.iter().cloned());
    }

    // Gets the data associated with a given frame, if any
    pub fn get_frame_mut(&mut self, index: usize) -> Option<&mut Frame> {
        self.prefixes.0.get_mut().unwrap().truncate(index / HASH_STRIDE);
        self.frames.get_mut(index)
    }

    // Gets the replay's frame count
    pub fn frame_count(&self) -> usize {
        self.frames.len()
    }

    pub fn truncate_frames(&mut self, len: usize) {
        self.prefixes.0.get_mut().unwrap().truncate(len / HASH_STRIDE);
        self.frames.truncate(len)
    }

    // Returns whether this replay begins the same way as the other one.
    pub fn contains_part(&self, other: &Replay) -> bool {
        self.start_time == other.start_time
            && self.start_seed == other.start_seed
            && self.startup_events == other.startup_events
            && self.frames.starts_with(&other.frames)
    }

    pub fn prefix_hash(&self, frame_count: usize) -> u64 {
        fn hash_value(v: &Value, hasher: &mut DefaultHasher) {
            match v {
                Value::Real(r) => {
                    0u8.hash(hasher);
                    r.into_inner().to_bits().hash(hasher);
                },
                Value::Str(s) => {
                    1u8.hash(hasher);
                    s.as_ref().hash(hasher);
                },
            }
        }
        fn hash_event(ev: &Event, hasher: &mut DefaultHasher) {
            match ev {
                Event::GetInteger(v) => {
                    0u8.hash(hasher);
                    hash_value(v, hasher);
                },
                Event::GetString(v) => {
                    1u8.hash(hasher);
                    hash_value(v, hasher);
                },
                Event::Randomize(seed) => {
                    2u8.hash(hasher);
                    seed.hash(hasher);
                },
                Event::ShowMenu(v) => {
                    3u8.hash(hasher);
                    hash_value(v, hasher);
                },
                Event::ShowMessage => {
                    4u8.hash(hasher);
                },
                Event::ShowQuestion(v) => {
                    5u8.hash(hasher);
                    hash_value(v, hasher);
                },
            }
        }

        let count = frame_count.min(self.frames.len());
        let mut cache = self.prefixes.0.lock().unwrap();
        let blocks = (count / HASH_STRIDE).min(cache.len());
        let start = blocks * HASH_STRIDE;
        let mut hasher = if blocks == 0 { DefaultHasher::new() } else { cache[blocks - 1].clone() };
        for (i, frame) in self.frames[start..count].iter().enumerate() {
            frame.mouse_x.hash(&mut hasher);
            frame.mouse_y.hash(&mut hasher);
            frame.inputs.hash(&mut hasher);
            frame.events.len().hash(&mut hasher);
            for ev in &frame.events {
                hash_event(ev, &mut hasher);
            }
            frame.new_seed.hash(&mut hasher);
            frame.new_time.hash(&mut hasher);
            if (i + 1) % HASH_STRIDE == 0 {
                cache.push(hasher.clone());
            }
        }
        // Public startup fields can change independently of frame edits.
        self.start_time.hash(&mut hasher);
        self.start_seed.hash(&mut hasher);
        self.startup_events.len().hash(&mut hasher);
        for ev in &self.startup_events {
            hash_event(ev, &mut hasher);
        }
        count.hash(&mut hasher);
        hasher.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::{Event, FrameRng, Input, Replay};
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn insert_new_frame_at_zero_does_not_underflow() {
        let mut rep = Replay::new(0, 123);
        rep.insert_new_frame(0);
        assert_eq!(rep.frame_count(), 1);
        rep.insert_new_frame(0);
        assert_eq!(rep.frame_count(), 2);
    }

    #[test]
    fn replay_prefix_checks_startup_and_frame_state() {
        let mut part = Replay::new(1, 2);
        part.new_frame();
        let mut full = part.clone();
        full.new_frame();
        assert!(full.contains_part(&part));
        assert!(!part.contains_part(&full));
        part.start_seed += 1;
        assert!(!full.contains_part(&part));
        part.start_seed -= 1;
        part.startup_events.push(Event::ShowMessage);
        assert!(!full.contains_part(&part));
        part.startup_events.clear();
        part.frames[0].new_time = Some(42);
        assert!(!full.contains_part(&part));
    }

    #[test]
    fn cached_prefix_survives_edits_and_rewind() {
        let mut r = Replay::new(1, 2);
        for i in 0..800 { r.new_frame().mouse_x = i; }
        let check = |r: &Replay| {
            for n in [800, 255, 256, 511, 512, r.frame_count()] {
                assert_eq!(r.prefix_hash(n), r.clone().prefix_hash(n));
            }
        };
        check(&r);
        r.get_frame_mut(255).unwrap().new_time = Some(3);
        check(&r);
        r.delete_frame(256);
        check(&r);
        r.insert_new_frame(0);
        check(&r);
        r.splice_frames(128, 300, &[]);
        check(&r);
        r.truncate_frames(257);
        for _ in 0..300 { r.new_frame(); }
        r.start_seed += 1;
        check(&r);
    }

    #[test]
    fn prefix_hash_matches_equal_prefixes_and_detects_edits() {
        let mut a = Replay::new(100, 42);
        a.new_frame().inputs.push(Input::KeyPress(37));
        a.new_frame().mouse_x = 120;
        let mut b = a.clone();
        b.new_frame().inputs.push(Input::KeyPress(39));
        assert_eq!(a.prefix_hash(2), b.prefix_hash(2));
        assert_ne!(a.prefix_hash(1), a.prefix_hash(2));
        b.get_frame_mut(1).unwrap().mouse_x = 121;
        assert_ne!(a.prefix_hash(2), b.prefix_hash(2));
    }

    #[test]
    fn replay_to_file_roundtrip_preserves_rng_and_atomic_overwrite() {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let path = std::env::temp_dir().join(format!("opengmk_replay_rt_{}.gmtas", nanos));

        let mut rep1 = Replay::new(987_654_321, -424242);
        rep1.startup_events.push(Event::Randomize(111222333));
        {
            let f0 = rep1.new_frame();
            f0.inputs.push(Input::KeyPress(39));
            f0.new_seed = Some(FrameRng::Override(-99887766));
            f0.new_time = Some(987_654_321 + 20_000_000);
        }
        {
            let f1 = rep1.new_frame();
            f1.events.push(Event::Randomize(555666777));
            f1.new_seed = Some(FrameRng::Increment(63));
        }

        rep1.to_file(&path).unwrap();
        let loaded1 = Replay::from_file(&path).unwrap();
        assert_eq!(loaded1, rep1);

        // Overwrite atomically and check updated content is intact
        let mut rep2 = rep1.clone();
        let f2 = rep2.new_frame();
        f2.new_seed = Some(FrameRng::Override(123456789));
        rep2.to_file(&path).unwrap();
        let loaded2 = Replay::from_file(&path).unwrap();
        assert_eq!(loaded2, rep2);

        let _ = std::fs::remove_file(&path);
    }
}
