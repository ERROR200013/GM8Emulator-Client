//! Size-checked reader for the length-prefixed raw LZ4 blocks in local TAS files.
use byteorder::{ReadBytesExt, LE};
use lzzzz::lz4;
use std::io::{self, Read};

pub(crate) const REPLAY_LIMIT: usize = 256 << 20;
pub(crate) const SAVESTATE_LIMIT: usize = 512 << 20;

pub(crate) enum ReadError {
    Io(io::Error),
    Lz4(lzzzz::Error),
}

impl From<io::Error> for ReadError {
    fn from(error: io::Error) -> Self { Self::Io(error) }
}

pub(crate) fn check_size(size: u64, limit: usize) -> io::Result<usize> {
    usize::try_from(size).ok().filter(|&n| n <= limit).ok_or_else(||
        io::Error::new(io::ErrorKind::InvalidData, format!("TAS block exceeds {limit}-byte limit")))
}

pub(crate) fn read_block(
    mut source: impl Read,
    compressed: &mut Vec<u8>,
    decoded: &mut Vec<u8>,
    limit: usize,
) -> Result<(), ReadError> {
    let len = check_size(source.read_u64::<LE>()?, limit)?;
    // The writer uses a raw LZ4 block. Even incompressible data fits this bound.
    let max_compressed = len + len / 255 + 16;
    compressed.clear();
    let mut chunk = [0; 16 * 1024];
    loop {
        let n = match source.read(&mut chunk) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        if n == 0 { break; }
        if n > max_compressed - compressed.len() {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "compressed TAS block too large").into());
        }
        compressed.try_reserve(n).map_err(|e| io::Error::new(io::ErrorKind::OutOfMemory, e))?;
        compressed.extend_from_slice(&chunk[..n]);
    }
    // Raw LZ4 cannot expand by more than 255:1. Reject implausible headers before allocating.
    if len > compressed.len().saturating_mul(255) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "inconsistent TAS block length").into());
    }
    decoded.clear();
    decoded.try_reserve_exact(len).map_err(|e| io::Error::new(io::ErrorKind::OutOfMemory, e))?;
    decoded.resize(len, 0);
    let actual = lz4::decompress(compressed, decoded).map_err(ReadError::Lz4)?;
    if actual != len {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "unexpected decoded TAS block length").into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn size_limit_is_inclusive() {
        assert_eq!(check_size(16, 16).unwrap(), 16);
        assert!(check_size(17, 16).is_err());
    }
    #[test]
    fn valid_block_roundtrips_with_reused_buffers() {
        let mut compressed = vec![];
        let mut decoded = vec![];
        for data in [&b"initial recording"[..], &b"short"[..]] {
            let mut file = (data.len() as u64).to_le_bytes().to_vec();
            let mut block = Vec::new();
            lz4::compress_to_vec(data, &mut block, lz4::ACC_LEVEL_DEFAULT).unwrap();
            file.extend_from_slice(&block);
            assert!(read_block(file.as_slice(), &mut compressed, &mut decoded, 100).is_ok());
            assert_eq!(decoded, data);
        }
    }
}
