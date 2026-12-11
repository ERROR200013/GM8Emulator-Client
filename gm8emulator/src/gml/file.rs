use image::{codecs::gif::GifDecoder, AnimationDecoder, ImageError, ImageFormat, Pixel, RgbaImage};
use std::{
    cell::RefCell,
    collections::{HashMap, VecDeque},
    fs::{File, OpenOptions},
    io::{self, BufReader, BufWriter, Cursor, Read, Seek, SeekFrom, Write},
    path::{Component, Path, PathBuf},
    time::SystemTime,
};

pub type Result<T> = std::result::Result<T, Error>;

trait ReadSeek: Read + Seek {}
impl<T: Read + Seek> ReadSeek for T {}

#[derive(Debug)]
pub enum TextHandle {
    Read(BufReader<File>),
    Write(BufWriter<File>),
    Scratch {
        cursor: Cursor<Vec<u8>>,
        path: Option<PathBuf>,
        writable: bool,
    },
}
#[derive(Debug)]
pub enum BinaryHandle {
    Read(BufReader<File>),
    Write(BufWriter<File>),
    ReadWrite(File),
    Scratch {
        cursor: Cursor<Vec<u8>>,
        path: Option<PathBuf>,
        writable: bool,
    },
}

#[derive(Clone, Copy, Debug)]
pub enum AccessMode {
    Read,
    Write,
    Special, // 'append' for text files, 'read-write' for binary
}

#[derive(Debug)]
pub enum Error {
    LegacyFileUnopened,
    InvalidFile(i32),
    CantRead,
    CantWrite,
    IOError(io::Error),
    ImageError(ImageError),
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::IOError(e)
    }
}

impl From<ImageError> for Error {
    fn from(e: ImageError) -> Self {
        Self::ImageError(e)
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::LegacyFileUnopened => write!(f, "file is not opened"),
            Self::InvalidFile(handle) => write!(f, "invalid file handle {}", handle),
            Self::CantRead => write!(f, "file is not open for reading"),
            Self::CantWrite => write!(f, "file is not open for writing"),
            Self::IOError(err) => write!(f, "io error: {}", err),
            Self::ImageError(err) => write!(f, "image error: {}", err),
        }
    }
}

// Helper functions

fn read_until<P>(file: impl Read, mut end_pred: P) -> io::Result<Vec<u8>>
where
    P: FnMut(u8) -> bool,
{
    let mut out = Vec::new();
    for byte_maybe in file.bytes() {
        let byte = byte_maybe?;
        out.push(byte);
        if end_pred(byte) {
            break
        }
    }
    Ok(out)
}

// Returns Ok(false) on EOF
fn skip_until<P>(file: impl Read, end_pred: P) -> io::Result<bool>
where
    P: Fn(u8) -> bool,
{
    for byte in file.bytes() {
        if end_pred(byte?) {
            return Ok(true)
        }
    }
    Ok(false)
}

/// Converts a GML string into a valid filepath by replacing backslashes with file separators
pub fn to_path(path: &str) -> std::borrow::Cow<str> {
    path.replace("\\", std::path::MAIN_SEPARATOR_STR).into()
}

/// Normalizes a file path into a stable lookup key for the in-memory speculative simulation overlay.
pub fn speculative_key(path: &str) -> PathBuf {
    let converted = to_path(path);
    let raw = Path::new(converted.as_ref());
    let joined = if raw.is_absolute() {
        raw.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(raw)
    };
    let mut parts: Vec<Component<'_>> = Vec::new();
    for comp in joined.components() {
        match comp {
            Component::CurDir => {},
            Component::ParentDir => {
                if matches!(parts.last(), Some(Component::Normal(_))) {
                    parts.pop();
                }
            },
            other => parts.push(other),
        }
    }
    let normalized: PathBuf = parts.into_iter().collect();
    #[cfg(windows)]
    {
        PathBuf::from(normalized.to_string_lossy().to_lowercase())
    }
    #[cfg(not(windows))]
    {
        normalized
    }
}

impl TextHandle {
    pub fn open(path: &str, mode: AccessMode) -> io::Result<Self> {
        #[rustfmt::skip]
        let (read, write, append) = match mode {
            AccessMode::Read    => (true,  false, false),
            AccessMode::Write   => (false, true,  false),
            AccessMode::Special => (false, true,  true ),
        };

        let file = OpenOptions::new()
            .create(!read)
            .read(read)
            .write(write)
            .append(append)
            .truncate(write && !append)
            .open(path)?;

        Ok(match mode {
            AccessMode::Read => TextHandle::Read(BufReader::new(file)),
            AccessMode::Write | AccessMode::Special => TextHandle::Write(BufWriter::new(file)),
        })
    }

    /// In-memory text handle used during speculative TAS simulation so scripts never write to disk.
    pub fn open_scratch(path: &str, mode: AccessMode) -> io::Result<Self> {
        let append = matches!(mode, AccessMode::Special);
        let data = if append && Path::new(path).exists() {
            std::fs::read(path)?
        } else {
            Vec::new()
        };
        Ok(Self::open_scratch_bytes(data, None, append, true))
    }

    pub fn open_scratch_bytes(data: Vec<u8>, path: Option<PathBuf>, append: bool, writable: bool) -> Self {
        let end = data.len() as u64;
        let mut cursor = Cursor::new(data);
        if append {
            cursor.set_position(end);
        }
        Self::Scratch {
            cursor,
            path,
            writable,
        }
    }

    pub fn take_scratch_commit(&self) -> Option<(PathBuf, Vec<u8>)> {
        match self {
            Self::Scratch {
                cursor,
                path: Some(path),
                writable: true,
            } => Some((path.clone(), cursor.get_ref().clone())),
            _ => None,
        }
    }

    fn get_reader(&mut self) -> Result<&mut dyn ReadSeek> {
        match self {
            Self::Read(f) => Ok(f),
            Self::Scratch { cursor, .. } => Ok(cursor),
            Self::Write(_) => Err(Error::CantRead),
        }
    }

    fn get_writer(&mut self) -> Result<&mut dyn Write> {
        match self {
            Self::Write(f) => Ok(f),
            Self::Scratch { cursor, .. } => Ok(cursor),
            Self::Read(_) => Err(Error::CantWrite),
        }
    }

    pub fn read_real(&mut self) -> Result<f64> {
        Ok(read_real(self.get_reader()?)?)
    }

    pub fn read_string(&mut self) -> Result<Vec<u8>> {
        let mut f = self.get_reader()?;
        let mut bytes = read_until(&mut f, |c| c == 0x0a)?;
        if bytes.last() == Some(&0x0a) {
            // LF
            bytes.pop();
            f.seek(SeekFrom::Current(-1))?;
            if bytes.last() == Some(&0x0d) {
                // CR
                bytes.pop();
                f.seek(SeekFrom::Current(-1))?;
            }
        }
        Ok(bytes)
    }

    pub fn write_real(&mut self, real: f64) -> Result<()> {
        let text = if real.fract() == 0.0 { format!(" {:.0}", real) } else { format!(" {:.6}", real) };
        self.get_writer()?.write_all(text.as_bytes())?;
        Ok(())
    }

    pub fn write_string(&mut self, text: &[u8]) -> Result<()> {
        self.get_writer()?.write_all(text)?;
        Ok(())
    }

    pub fn write_newline(&mut self) -> Result<()> {
        self.get_writer()?.write_all(b"\r\n")?;
        Ok(())
    }

    pub fn skip_line(&mut self) -> Result<()> {
        Ok(skip_line(self.get_reader()?)?)
    }

    pub fn is_eof(&mut self) -> Result<bool> {
        let f = self.get_reader()?;
        let mut buf: [u8; 1] = [0];
        let last_pos = f.stream_position()?;
        let bytes_read = f.read(&mut buf)?;
        f.seek(SeekFrom::Start(last_pos))?;
        Ok(bytes_read == 0)
    }

    pub fn is_eoln(&mut self) -> Result<bool> {
        let f = self.get_reader()?;
        let mut buf: [u8; 2] = [0, 0];
        let last_pos = f.stream_position()?;
        let bytes_read = f.read(&mut buf)?;
        f.seek(SeekFrom::Start(last_pos))?;
        Ok(bytes_read == 0 || (buf[0] == 0x0d && buf[1] == 0x0a))
    }

    pub fn flush(&mut self) -> Result<()> {
        match self {
            Self::Read(_) | Self::Scratch { .. } => Ok(()),
            Self::Write(f) => f.flush().map_err(|e| e.into()),
        }
    }
}

impl BinaryHandle {
    pub fn open(path: &str, mode: AccessMode) -> io::Result<Self> {
        let file = Self::_open(path, mode)?;
        match mode {
            AccessMode::Read => Ok(Self::Read(BufReader::new(file))),
            AccessMode::Write => Ok(Self::Write(BufWriter::new(file))),
            AccessMode::Special => Ok(Self::ReadWrite(file)),
        }
    }

    /// In-memory binary handle used during speculative TAS simulation so scripts never write to disk.
    pub fn open_scratch(path: &str, mode: AccessMode) -> io::Result<Self> {
        let data = if !matches!(mode, AccessMode::Write) && Path::new(path).exists() {
            std::fs::read(path)?
        } else {
            Vec::new()
        };
        Ok(Self::open_scratch_bytes(data, None, true))
    }

    pub fn open_scratch_bytes(data: Vec<u8>, path: Option<PathBuf>, writable: bool) -> Self {
        Self::Scratch {
            cursor: Cursor::new(data),
            path,
            writable,
        }
    }

    pub fn take_scratch_commit(&self) -> Option<(PathBuf, Vec<u8>)> {
        match self {
            Self::Scratch {
                cursor,
                path: Some(path),
                writable: true,
            } => Some((path.clone(), cursor.get_ref().clone())),
            _ => None,
        }
    }

    // Binary files are always created by GM if they doesn't exist, but in such
    // cases it opens them in read-write mode rather than specified, so both the
    // file_bin_read_byte() and file_bin_write_byte() works. However, we can't
    // simply specify the .create(true) because it's explicitly disallowed in the
    // code of std::fs for read-only mode. We also don't use Path::is_file()
    // because it may theoretically fail if someone will create a file with the
    // same name between testing and opening, and also would require an additional
    // function call every time. Instead, when a read-only or write-only mode was
    // requested for a file, we try first to create it and fail if it's exists.
    fn _open(path: &str, mode: AccessMode) -> io::Result<File> {
        let mut opts = OpenOptions::new();

        #[rustfmt::skip]
        let (read, write) = match mode {
            AccessMode::Read    => (true,  false),
            AccessMode::Write   => (false, true ),
            AccessMode::Special => (true,  true ),
        };

        if !(read && write) {
            // We don't return on other errors (that is, not AlreadyExists) here
            // because the second call to .open() may give us a more exact one.
            if let r @ Ok(_) = opts.create_new(true).read(true).write(true).open(path) {
                return r
            };

            opts.create_new(false);
        };

        // Note that .create() is necessary here not only for read-write case but
        // also to behave correctly if file was erased between .open() calls. Same
        // is also the reason why this opening attempt is secondary, not primary.
        opts.create(write) // not .create(true), read the initial comment why!
            .read(read)
            .write(write)
            .open(path)
    }

    fn get_reader(&mut self) -> Result<&mut dyn Read> {
        match self {
            Self::Read(f) => Ok(f),
            Self::Write(_) => Err(Error::CantRead),
            Self::ReadWrite(f) => Ok(f),
            Self::Scratch { cursor, .. } => Ok(cursor),
        }
    }

    fn get_writer(&mut self) -> Result<&mut dyn Write> {
        match self {
            Self::Read(_) => Err(Error::CantWrite),
            Self::Write(f) => Ok(f),
            Self::ReadWrite(f) => Ok(f),
            Self::Scratch { cursor, .. } => Ok(cursor),
        }
    }

    fn get_seeker(&mut self) -> &mut dyn Seek {
        match self {
            Self::Read(f) => f,
            Self::Write(f) => f,
            Self::ReadWrite(f) => f,
            Self::Scratch { cursor, .. } => cursor,
        }
    }

    pub fn clear(&mut self) -> Result<()> {
        match self {
            Self::Read(_) => return Err(Error::CantWrite),
            Self::Write(f) => {
                let f = f.get_mut();
                f.seek(SeekFrom::Start(0))?;
                f.set_len(0)?;
            },
            Self::ReadWrite(f) => {
                f.seek(SeekFrom::Start(0))?;
                f.set_len(0)?;
            },
            Self::Scratch { cursor, .. } => {
                cursor.set_position(0);
                cursor.get_mut().clear();
            },
        }
        Ok(())
    }

    pub fn read_byte(&mut self) -> Result<u8> {
        let mut buf: [u8; 1] = [0];
        match self.get_reader()?.read_exact(&mut buf) {
            Ok(()) => Ok(buf[0]),
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(0),
            Err(e) => Err(e.into()),
        }
    }

    pub fn write_byte(&mut self, byte: u8) -> Result<()> {
        self.get_writer()?.write_all(&[byte])?;
        Ok(())
    }

    pub fn tell(&mut self) -> Result<u64> {
        Ok(self.get_seeker().stream_position()?)
    }

    pub fn seek(&mut self, pos: i32) -> Result<()> {
        self.get_seeker().seek(SeekFrom::Start(pos.max(0) as u64))?;
        Ok(())
    }

    pub fn size(&mut self) -> Result<u64> {
        // TODO seek_stream_len feature
        let seeker = self.get_seeker();
        let pos = seeker.stream_position()?;
        seeker.seek(SeekFrom::End(0))?;
        let size = seeker.stream_position()?;
        seeker.seek(SeekFrom::Start(pos))?;
        Ok(size)
    }

    pub fn flush(&mut self) -> Result<()> {
        match self {
            Self::Read(_) | Self::Scratch { .. } => Ok(()),
            Self::Write(f) => f.flush().map_err(|e| e.into()),
            Self::ReadWrite(f) => f.flush().map_err(|e| e.into()),
        }
    }
}

pub fn read_real(mut f: impl Read + Seek) -> io::Result<f64> {
    // Read digits and at most one period or comma, plus one extra character
    let mut period_seen = false;
    let mut nonspace_seen = false;
    let mut bytes = read_until(&mut f, |b| {
        // If you read spaces or dashes at the start, skip them
        if b == 0x20 || b == 0x2d {
            return nonspace_seen
        }
        nonspace_seen = true;
        // Comma or period
        if b == 0x2e || b == 0x2c {
            if period_seen {
                true
            } else {
                period_seen = true;
                false
            }
        } else {
            b < 0x30 || b > 0x39
        }
    })?;
    // read_until leaves a trailing character, so remove that
    if let Some(&b) = bytes.last() {
        if b < 0x30 || b > 0x39 {
            // Remove the trailing character and step back if it's a CR
            if bytes.pop().unwrap() == 0x0d {
                f.seek(SeekFrom::Current(-1))?;
            }
        }
    }
    // Having done that, there may still be a trailing dot, so remove that
    if let Some(&b) = bytes.last() {
        if b == 0x2e || b == 0x2c {
            bytes.pop();
        }
    }
    // These bytes are guaranteed to be UTF-8 so no worries here
    let mut text = String::from_utf8_lossy(bytes.as_slice()).replace(",", ".");
    // Remove spaces and all dashes but one
    let mut minus_seen = false;
    text.retain(|c| {
        if c == '-' {
            if minus_seen {
                return false
            }
            minus_seen = true;
        }
        c != ' '
    });
    text.parse().or(Ok(0.0))
}

pub fn skip_line(f: impl Read) -> io::Result<()> {
    skip_until(f, |c| c == 0x0a)?;
    Ok(())
}

pub fn file_exists(path: &str) -> bool {
    Path::new(path).is_file()
}

pub fn rename(from: &str, to: &str) -> Result<()> {
    if !Path::new(to).exists() {
        std::fs::rename(from, to)?;
    }
    Ok(())
}

pub fn copy(from: &str, to: &str) -> Result<()> {
    std::fs::copy(from, to)?;
    Ok(())
}

pub fn dir_exists(path: &str) -> bool {
    Path::new(path).is_dir()
}

pub fn dir_create(path: &str) -> Result<()> {
    std::fs::create_dir_all(path)?;
    Ok(())
}

pub fn delete(path: &str) -> Result<()> {
    if Path::new(path).exists() {
        std::fs::remove_file(path)?;
    }
    Ok(())
}

pub fn load_image(path: &str) -> Result<RgbaImage> {
    const MAX_IMAGE_CACHE_ENTRIES: usize = 32;
    const MAX_IMAGE_CACHE_BYTES: usize = 64 * 1024 * 1024;
    const MAX_CACHED_FILE_BYTES: u64 = 8 * 1024 * 1024;

    #[derive(Clone, Eq, PartialEq, Hash)]
    struct ImageCacheKey {
        path: PathBuf,
        len: u64,
        modified: Option<SystemTime>,
    }

    struct ImageCache {
        map: HashMap<ImageCacheKey, RgbaImage>,
        lru: VecDeque<ImageCacheKey>,
        bytes: usize,
    }

    thread_local! {
        static IMAGE_CACHE: RefCell<ImageCache> = RefCell::new(ImageCache {
            map: HashMap::new(),
            lru: VecDeque::new(),
            bytes: 0,
        });
    }

    let meta_opt = std::fs::metadata(path).ok().filter(|m| m.is_file() && m.len() <= MAX_CACHED_FILE_BYTES);
    let key_opt = meta_opt.map(|m| {
        let p = Path::new(path);
        let full_path = if p.is_absolute() {
            p.to_path_buf()
        } else {
            std::env::current_dir().map(|d| d.join(p)).unwrap_or_else(|_| p.to_path_buf())
        };
        ImageCacheKey {
            path: full_path,
            len: m.len(),
            modified: m.modified().ok(),
        }
    });

    if let Some(ref key) = key_opt {
        let hit = IMAGE_CACHE.with(|cell| {
            let mut cache = cell.borrow_mut();
            if let Some(img) = cache.map.get(key).cloned() {
                if let Some(pos) = cache.lru.iter().position(|k| k == key) {
                    cache.lru.remove(pos);
                }
                cache.lru.push_back(key.clone());
                Some(img)
            } else {
                None
            }
        });
        if let Some(img) = hit {
            return Ok(img);
        }
    }

    let decoded = image::open(path)?.into_rgba8();
    if let Some(key) = key_opt {
        let img_bytes = decoded.as_raw().len();
        if img_bytes <= MAX_IMAGE_CACHE_BYTES {
            IMAGE_CACHE.with(|cell| {
                let mut cache = cell.borrow_mut();
                if let Some(prev) = cache.map.insert(key.clone(), decoded.clone()) {
                    cache.bytes = cache.bytes.saturating_sub(prev.as_raw().len());
                }
                if let Some(pos) = cache.lru.iter().position(|k| k == &key) {
                    cache.lru.remove(pos);
                }
                cache.lru.push_back(key.clone());
                cache.bytes += img_bytes;

                while cache.map.len() > MAX_IMAGE_CACHE_ENTRIES || cache.bytes > MAX_IMAGE_CACHE_BYTES {
                    let Some(oldest) = cache.lru.pop_front() else {
                        break;
                    };
                    if let Some(evicted) = cache.map.remove(&oldest) {
                        cache.bytes = cache.bytes.saturating_sub(evicted.as_raw().len());
                    }
                }
            });
        }
    }
    Ok(decoded)
}

pub fn load_animation(path: &str, imgnumb: usize) -> Result<Vec<RgbaImage>> {
    if ImageFormat::from_path(path)? == ImageFormat::Gif {
        GifDecoder::new(BufReader::new(File::open(path)?))?
            .into_frames()
            .map(|r| r.map(|f| f.into_buffer()).map_err(Error::from))
            .collect()
    } else {
        let image = load_image(path.as_ref())?;
        let sprite_width = image.width() as usize / imgnumb;
        let sprite_height = image.height() as usize;
        // get pixel data for each frame
        if imgnumb > 1 {
            let mut images = Vec::with_capacity(imgnumb);
            for i in 0..imgnumb {
                let mut pixels = Vec::with_capacity(sprite_width * sprite_height * 4);
                for row in image.rows() {
                    for p in row.skip(i * sprite_width).take(sprite_width) {
                        pixels.extend_from_slice(p.channels());
                    }
                }
                images.push(RgbaImage::from_vec(sprite_width as _, sprite_height as _, pixels).unwrap());
            }
            Ok(images)
        } else {
            Ok(vec![image])
        }
    }
}

pub fn save_image<P: AsRef<Path>>(path: P, image: RgbaImage) -> Result<()> {
    // save to png if the filename is .png otherwise bmp regardless of filename
    if path.as_ref().extension().and_then(|s| s.to_str()).map(|s| s.eq_ignore_ascii_case("png")).unwrap_or(false) {
        image.save_with_format(path, ImageFormat::Png)?;
    } else {
        image.save_with_format(path, ImageFormat::Bmp)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn speculative_scratch_file_and_ini_never_touch_disk() {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("opengmk_scratch_test_{}", nanos));
        std::fs::create_dir_all(&dir).unwrap();
        let txt_path = dir.join("spec_test.txt");
        let bin_path = dir.join("spec_test.bin");

        let mut th = TextHandle::open_scratch(txt_path.to_str().unwrap(), AccessMode::Write).unwrap();
        th.write_string(b"hello").unwrap();
        th.write_newline().unwrap();
        th.write_real(42.5).unwrap();
        th.flush().unwrap();
        assert!(!txt_path.exists(), "scratch text handle must never create files on disk");

        let mut bh = BinaryHandle::open_scratch(bin_path.to_str().unwrap(), AccessMode::Write).unwrap();
        bh.write_byte(0xAA).unwrap();
        bh.write_byte(0x55).unwrap();
        assert_eq!(bh.size().unwrap(), 2);
        bh.seek(0).unwrap();
        assert_eq!(bh.read_byte().unwrap(), 0xAA);
        assert_eq!(bh.read_byte().unwrap(), 0x55);
        assert!(!bin_path.exists(), "scratch binary handle must never create files on disk");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn binary_read_byte_returns_zero_on_eof_and_empty_file() {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("opengmk_bin_eof_test_{}", nanos));
        std::fs::create_dir_all(&dir).unwrap();
        let empty_path = dir.join("empty.bin");
        std::fs::write(&empty_path, b"").unwrap();

        let mut empty_bh = BinaryHandle::open(empty_path.to_str().unwrap(), AccessMode::Read).unwrap();
        assert_eq!(empty_bh.read_byte().unwrap(), 0);
        assert_eq!(empty_bh.read_byte().unwrap(), 0);

        let mut scratch_bh = BinaryHandle::open_scratch_bytes(vec![0xAB], None, false);
        assert_eq!(scratch_bh.read_byte().unwrap(), 0xAB);
        assert_eq!(scratch_bh.read_byte().unwrap(), 0);
        assert_eq!(scratch_bh.read_byte().unwrap(), 0);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn speculative_key_normalizes_relative_and_separators() {
        assert_eq!(speculative_key("save1"), speculative_key(".\\save1"));
        assert_eq!(speculative_key("./foo/../save1"), speculative_key("save1"));
    }

    #[test]
    fn vfs_scratch_binary_preserves_existing_bytes_on_write_mode_and_clears_on_rewrite() {
        let key = speculative_key("vfs_save_test");
        let mut bh = BinaryHandle::open_scratch_bytes(vec![0x11, 0x22, 0x33], Some(key.clone()), true);
        assert_eq!(bh.read_byte().unwrap(), 0x11);
        bh.seek(1).unwrap();
        bh.write_byte(0x99).unwrap();
        let (_, committed) = bh.take_scratch_commit().expect("writable commit");
        assert_eq!(committed, vec![0x11, 0x99, 0x33]);

        bh.clear().unwrap();
        let (_, cleared) = bh.take_scratch_commit().expect("writable commit after clear");
        assert!(cleared.is_empty());
    }

    #[test]
    fn vfs_cow_snapshot_isolates_mutations() {
        use crate::util::Shared;
        use std::collections::HashMap;
        use std::ops::DerefMut;

        let key = speculative_key("vfs_cow_save");
        let mut vfs: Shared<HashMap<PathBuf, Option<Vec<u8>>>> = Shared::new(HashMap::new());
        vfs.deref_mut().insert(key.clone(), Some(vec![1, 2, 3]));
        let snap = vfs.clone();

        vfs.deref_mut().insert(key.clone(), Some(vec![9, 9, 9]));
        assert_eq!(vfs.get(&key).and_then(|o| o.as_deref()), Some(&[9, 9, 9][..]));
        assert_eq!(snap.get(&key).and_then(|o| o.as_deref()), Some(&[1, 2, 3][..]));
    }
}
