/// Flexible audio container detection and WAV normalization for GM8 fangame compatibility.
/// Handles uppercase extensions, magic-byte sniffing, odd-sized RIFF metadata chunks,
/// truncated chunk headers, MP3-in-WAV (0x0055), A-law, mu-law, IMA ADPCM, MS ADPCM, and 64-bit float WAVs.

pub enum DetectedAudio {
    Wav(Box<[u8]>),
    Mp3(Box<[u8]>),
    Unknown,
}

pub enum FfmpegAudioInput<'a> {
    Bytes(&'a [u8]),
    FilePath(&'a std::path::Path),
}

fn cached_ffmpeg_bin() -> Option<&'static std::path::PathBuf> {
    static FFMPEG_BIN: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();
    FFMPEG_BIN
        .get_or_init(|| {
            let exe_dir = std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(std::path::Path::to_path_buf))
                .unwrap_or_else(|| std::path::PathBuf::from("."));
            crate::game::resolve_ffmpeg_bin(&exe_dir).ok()
        })
        .as_ref()
}

/// Decodes arbitrary audio containers (.ogg, .flac, .wma, .m4a, .opus, or quirky .wav/.mp3)
/// into canonical 44.1kHz stereo 16-bit PCM WAV bytes via FFmpeg.
pub fn transcode_to_wav_with_ffmpeg(input: FfmpegAudioInput<'_>) -> Option<Box<[u8]>> {
    use std::io::{Read, Write};
    use std::process::{Command, Stdio};

    let ffmpeg_bin = cached_ffmpeg_bin()?;
    let mut cmd = Command::new(ffmpeg_bin);
    cmd.arg("-v").arg("error").arg("-nostdin");
    match input {
        FfmpegAudioInput::FilePath(path) => {
            cmd.arg("-i").arg(path).stdin(Stdio::null());
        },
        FfmpegAudioInput::Bytes(_) => {
            cmd.arg("-i").arg("pipe:0").stdin(Stdio::piped());
        },
    }
    cmd.args(["-vn", "-sn", "-dn", "-ar", "44100", "-ac", "2", "-f", "s16le", "pipe:1"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }

    let mut child = cmd.spawn().ok()?;
    let mut stdout = child.stdout.take()?;

    let writer_handle = if let FfmpegAudioInput::Bytes(bytes) = input {
        let mut stdin = child.stdin.take()?;
        let owned = bytes.to_vec();
        Some(std::thread::spawn(move || {
            let _ = stdin.write_all(&owned);
            drop(stdin);
        }))
    } else {
        None
    };

    let mut pcm = Vec::new();
    let read_res = stdout.read_to_end(&mut pcm);
    if let Some(h) = writer_handle {
        let _ = h.join();
    }
    let status = child.wait().ok()?;
    if read_res.is_err() || !status.success() || pcm.is_empty() {
        return None;
    }

    build_canonical_wav(1, 2, 44100, 16, &pcm)
}

const SUBTYPE_PCM: [u8; 16] = [1, 0, 0, 0, 0, 0, 16, 0, 128, 0, 0, 170, 0, 56, 155, 113];
const SUBTYPE_FLOAT: [u8; 16] = [3, 0, 0, 0, 0, 0, 16, 0, 128, 0, 0, 170, 0, 56, 155, 113];
const SUBTYPE_ALAW: [u8; 16] = [6, 0, 0, 0, 0, 0, 16, 0, 128, 0, 0, 170, 0, 56, 155, 113];
const SUBTYPE_MULAW: [u8; 16] = [7, 0, 0, 0, 0, 0, 16, 0, 128, 0, 0, 170, 0, 56, 155, 113];

const IMA_INDEX_TABLE: [i32; 16] = [-1, -1, -1, -1, 2, 4, 6, 8, -1, -1, -1, -1, 2, 4, 6, 8];
const IMA_STEP_TABLE: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66, 73, 80, 88, 97,
    107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449, 494, 544, 598, 658, 724, 796,
    876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272, 2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871,
    5358, 5894, 6484, 7132, 7845, 8630, 9493, 10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623,
    27086, 29794, 32767,
];

const MS_ADPCM_ADAPT_TABLE: [i32; 16] = [
    230, 230, 230, 230, 307, 409, 512, 614, 768, 614, 512, 409, 307, 230, 230, 230,
];
const MS_ADPCM_DEFAULT_COEFFS: [(i32, i32); 7] = [
    (256, 0),
    (512, -256),
    (0, 0),
    (192, 64),
    (240, 0),
    (460, -208),
    (392, -232),
];

pub fn detect_and_normalize_audio(ext: &[u8], data: Box<[u8]>) -> DetectedAudio {
    let clean_ext = ext.strip_prefix(b".").unwrap_or(ext);

    let is_riff_wave = data.len() >= 12 && &data[0..4] == b"RIFF" && &data[8..12] == b"WAVE";
    if is_riff_wave {
        return parse_and_normalize_wav(data);
    }

    let is_mp3_magic = data.starts_with(b"ID3") || (data.len() >= 2 && data[0] == 0xFF && (data[1] & 0xE0) == 0xE0);
    if clean_ext.eq_ignore_ascii_case(b"mp3") || is_mp3_magic {
        return DetectedAudio::Mp3(data);
    }

    if clean_ext.eq_ignore_ascii_case(b"wav") {
        // Not a valid RIFF/WAVE header despite .wav extension; fall through cleanly.
        return DetectedAudio::Unknown;
    }

    DetectedAudio::Unknown
}

fn find_riff_chunks<'a>(file: &'a [u8], word_align: bool) -> (Option<&'a [u8]>, Option<&'a [u8]>) {
    let mut fmt_chunk = None;
    let mut data_chunk = None;
    let mut pos = 12usize;
    while pos + 8 <= file.len() {
        let id = &file[pos..pos + 4];
        let raw_len = u32::from_le_bytes([file[pos + 4], file[pos + 5], file[pos + 6], file[pos + 7]]) as usize;
        let payload_start = pos + 8;
        let payload_end = payload_start.saturating_add(raw_len).min(file.len());
        let payload = &file[payload_start..payload_end];
        if id == b"fmt " && fmt_chunk.is_none() {
            fmt_chunk = Some(payload);
        } else if id == b"data" && data_chunk.is_none() {
            data_chunk = Some(payload);
        }
        if fmt_chunk.is_some() && data_chunk.is_some() {
            break;
        }
        let step = if word_align { (raw_len.saturating_add(1)) & !1 } else { raw_len };
        let next = match payload_start.checked_add(step) {
            Some(n) if n > pos => n,
            _ => break,
        };
        pos = next;
    }
    (fmt_chunk, data_chunk)
}

fn parse_and_normalize_wav(data: Box<[u8]>) -> DetectedAudio {
    let (mut fmt_opt, mut data_opt) = find_riff_chunks(&data, true);
    if fmt_opt.is_none() || data_opt.is_none() {
        let (f2, d2) = find_riff_chunks(&data, false);
        if fmt_opt.is_none() {
            fmt_opt = f2;
        }
        if data_opt.is_none() {
            data_opt = d2;
        }
    }

    let (Some(fmt), Some(raw_audio)) = (fmt_opt, data_opt) else {
        return DetectedAudio::Unknown;
    };
    if fmt.len() < 16 {
        return DetectedAudio::Unknown;
    }

    let raw_format = u16::from_le_bytes([fmt[0], fmt[1]]);
    let channels = u16::from_le_bytes([fmt[2], fmt[3]]);
    let sample_rate = u32::from_le_bytes([fmt[4], fmt[5], fmt[6], fmt[7]]);
    let block_align = u16::from_le_bytes([fmt[12], fmt[13]]);
    let bits_per_sample = u16::from_le_bytes([fmt[14], fmt[15]]);

    if channels == 0 || sample_rate == 0 {
        return DetectedAudio::Unknown;
    }

    let format = if raw_format == 0xFFFE && fmt.len() >= 40 {
        let guid = &fmt[24..40];
        if guid == SUBTYPE_PCM {
            1
        } else if guid == SUBTYPE_FLOAT {
            3
        } else if guid == SUBTYPE_ALAW {
            6
        } else if guid == SUBTYPE_MULAW {
            7
        } else {
            return DetectedAudio::Unknown;
        }
    } else {
        raw_format
    };

    match format {
        0x0055 | 0x0050 => {
            if raw_audio.is_empty() {
                DetectedAudio::Unknown
            } else {
                DetectedAudio::Mp3(raw_audio.to_vec().into_boxed_slice())
            }
        },
        1 if matches!(bits_per_sample, 8 | 16 | 24 | 32) => {
            build_canonical_wav(1, channels, sample_rate, bits_per_sample, raw_audio)
                .map(DetectedAudio::Wav)
                .unwrap_or(DetectedAudio::Unknown)
        },
        3 if bits_per_sample == 32 => {
            build_canonical_wav(3, channels, sample_rate, 32, raw_audio)
                .map(DetectedAudio::Wav)
                .unwrap_or(DetectedAudio::Unknown)
        },
        3 if bits_per_sample == 64 => {
            let mut out = Vec::with_capacity((raw_audio.len() / 8) * 4);
            for chunk in raw_audio.chunks_exact(8) {
                let v = f64::from_le_bytes(chunk.try_into().unwrap()) as f32;
                out.extend_from_slice(&v.to_le_bytes());
            }
            build_canonical_wav(3, channels, sample_rate, 32, &out)
                .map(DetectedAudio::Wav)
                .unwrap_or(DetectedAudio::Unknown)
        },
        6 => {
            let mut out = Vec::with_capacity(raw_audio.len() * 2);
            for &b in raw_audio {
                out.extend_from_slice(&decode_alaw(b).to_le_bytes());
            }
            build_canonical_wav(1, channels, sample_rate, 16, &out)
                .map(DetectedAudio::Wav)
                .unwrap_or(DetectedAudio::Unknown)
        },
        7 => {
            let mut out = Vec::with_capacity(raw_audio.len() * 2);
            for &b in raw_audio {
                out.extend_from_slice(&decode_mulaw(b).to_le_bytes());
            }
            build_canonical_wav(1, channels, sample_rate, 16, &out)
                .map(DetectedAudio::Wav)
                .unwrap_or(DetectedAudio::Unknown)
        },
        17 => {
            let pcm = decode_ima_adpcm(raw_audio, channels as usize, block_align as usize);
            build_canonical_wav(1, channels, sample_rate, 16, &pcm)
                .map(DetectedAudio::Wav)
                .unwrap_or(DetectedAudio::Unknown)
        },
        2 => {
            let pcm = decode_ms_adpcm(fmt, raw_audio, channels as usize, block_align as usize);
            build_canonical_wav(1, channels, sample_rate, 16, &pcm)
                .map(DetectedAudio::Wav)
                .unwrap_or(DetectedAudio::Unknown)
        },
        _ => DetectedAudio::Unknown,
    }
}

pub(super) fn build_canonical_wav(
    format_tag: u16,
    channels: u16,
    sample_rate: u32,
    bits_per_sample: u16,
    pcm_bytes: &[u8],
) -> Option<Box<[u8]>> {
    if channels == 0 || sample_rate == 0 || bits_per_sample == 0 || bits_per_sample % 8 != 0 {
        return None;
    }
    let frame_bytes = usize::from(channels).checked_mul(usize::from(bits_per_sample / 8))?;
    if frame_bytes == 0 {
        return None;
    }
    let valid_len = (pcm_bytes.len() / frame_bytes) * frame_bytes;
    let data_len_u32 = u32::try_from(valid_len).ok()?;
    let riff_size = 36u32.checked_add(data_len_u32)?;
    let byte_rate = sample_rate.saturating_mul(frame_bytes as u32);
    let block_align = u16::try_from(frame_bytes).ok()?;

    let mut out = Vec::with_capacity(44 + valid_len);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&format_tag.to_le_bytes());
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&bits_per_sample.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len_u32.to_le_bytes());
    out.extend_from_slice(&pcm_bytes[..valid_len]);
    Some(out.into_boxed_slice())
}

#[inline]
fn decode_alaw(a_val: u8) -> i16 {
    let v = a_val ^ 0x55;
    let mut t = i32::from((v & 0x0F) << 4);
    let seg = (v & 0x70) >> 4;
    match seg {
        0 => t += 8,
        1 => t += 0x108,
        _ => {
            t += 0x108;
            t <<= seg - 1;
        },
    }
    if (v & 0x80) != 0 {
        t as i16
    } else {
        (-t) as i16
    }
}

#[inline]
fn decode_mulaw(u_val: u8) -> i16 {
    let v = !u_val;
    let mut t = i32::from(((v & 0x0F) << 3) + 0x84);
    t <<= (v & 0x70) >> 4;
    if (v & 0x80) != 0 {
        (0x84 - t) as i16
    } else {
        (t - 0x84) as i16
    }
}

#[inline]
fn ima_step(nibble: u8, predictor: &mut i32, step_index: &mut i32) -> i16 {
    let step = IMA_STEP_TABLE[*step_index as usize];
    let mut diff = step >> 3;
    if (nibble & 1) != 0 {
        diff += step >> 2;
    }
    if (nibble & 2) != 0 {
        diff += step >> 1;
    }
    if (nibble & 4) != 0 {
        diff += step;
    }
    if (nibble & 8) != 0 {
        *predictor = (*predictor - diff).max(-32768);
    } else {
        *predictor = (*predictor + diff).min(32767);
    }
    *step_index = (*step_index + IMA_INDEX_TABLE[(nibble & 0x0F) as usize]).clamp(0, 88);
    *predictor as i16
}

fn decode_ima_adpcm(data: &[u8], channels: usize, block_align: usize) -> Vec<u8> {
    if channels == 0 || block_align < channels * 4 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(data.len() * 4);
    for block in data.chunks(block_align) {
        if block.len() < channels * 4 {
            break;
        }
        let mut predictors = vec![0i32; channels];
        let mut step_indices = vec![0i32; channels];
        for ch in 0..channels {
            let off = ch * 4;
            predictors[ch] = i32::from(i16::from_le_bytes([block[off], block[off + 1]]));
            step_indices[ch] = i32::from(block[off + 2]).clamp(0, 88);
        }
        for &p in &predictors {
            out.extend_from_slice(&(p as i16).to_le_bytes());
        }

        let mut pos = channels * 4;
        if channels == 1 {
            while pos < block.len() {
                let b = block[pos];
                pos += 1;
                let s0 = ima_step(b & 0x0F, &mut predictors[0], &mut step_indices[0]);
                let s1 = ima_step((b >> 4) & 0x0F, &mut predictors[0], &mut step_indices[0]);
                out.extend_from_slice(&s0.to_le_bytes());
                out.extend_from_slice(&s1.to_le_bytes());
            }
        } else {
            // Microsoft WAV IMA ADPCM interleaves 4 bytes (8 samples) per channel.
            let chunk_bytes = channels * 4;
            while pos + chunk_bytes <= block.len() {
                let mut channel_samples = vec![[0i16; 8]; channels];
                for ch in 0..channels {
                    let word_off = pos + ch * 4;
                    for byte_i in 0..4 {
                        let b = block[word_off + byte_i];
                        channel_samples[ch][byte_i * 2] =
                            ima_step(b & 0x0F, &mut predictors[ch], &mut step_indices[ch]);
                        channel_samples[ch][byte_i * 2 + 1] =
                            ima_step((b >> 4) & 0x0F, &mut predictors[ch], &mut step_indices[ch]);
                    }
                }
                for s_i in 0..8 {
                    for ch in 0..channels {
                        out.extend_from_slice(&channel_samples[ch][s_i].to_le_bytes());
                    }
                }
                pos += chunk_bytes;
            }
        }
    }
    out
}

fn decode_ms_adpcm(fmt: &[u8], data: &[u8], channels: usize, block_align: usize) -> Vec<u8> {
    let header_len = channels * 7;
    if channels == 0 || block_align < header_len {
        return Vec::new();
    }

    let mut coeffs: Vec<(i32, i32)> = if fmt.len() >= 22 {
        let num_coef = usize::from(u16::from_le_bytes([fmt[20], fmt[21]]));
        let mut parsed = Vec::with_capacity(num_coef);
        for i in 0..num_coef {
            let off = 22 + i * 4;
            if off + 4 <= fmt.len() {
                let c0 = i32::from(i16::from_le_bytes([fmt[off], fmt[off + 1]]));
                let c1 = i32::from(i16::from_le_bytes([fmt[off + 2], fmt[off + 3]]));
                parsed.push((c0, c1));
            }
        }
        parsed
    } else {
        Vec::new()
    };
    if coeffs.is_empty() {
        coeffs.extend_from_slice(&MS_ADPCM_DEFAULT_COEFFS);
    }

    let samples_per_block_cfg = if fmt.len() >= 20 {
        usize::from(u16::from_le_bytes([fmt[18], fmt[19]]))
    } else {
        0
    };

    let mut out = Vec::with_capacity(data.len() * 4);
    for block in data.chunks(block_align) {
        if block.len() < header_len {
            break;
        }
        let mut c0 = vec![0i32; channels];
        let mut c1 = vec![0i32; channels];
        let mut delta = vec![0i32; channels];
        let mut sample1 = vec![0i32; channels];
        let mut sample2 = vec![0i32; channels];

        let mut pos = 0usize;
        for ch in 0..channels {
            let pred = usize::from(block[pos]).min(coeffs.len() - 1);
            c0[ch] = coeffs[pred].0;
            c1[ch] = coeffs[pred].1;
            pos += 1;
        }
        for ch in 0..channels {
            delta[ch] = i32::from(i16::from_le_bytes([block[pos], block[pos + 1]])).max(16);
            pos += 2;
        }
        for ch in 0..channels {
            sample1[ch] = i32::from(i16::from_le_bytes([block[pos], block[pos + 1]]));
            pos += 2;
        }
        for ch in 0..channels {
            sample2[ch] = i32::from(i16::from_le_bytes([block[pos], block[pos + 1]]));
            pos += 2;
        }

        for ch in 0..channels {
            out.extend_from_slice(&(sample2[ch] as i16).to_le_bytes());
        }
        for ch in 0..channels {
            out.extend_from_slice(&(sample1[ch] as i16).to_le_bytes());
        }

        let max_nibbles = (block.len() - pos) * 2;
        let total_nibbles = if samples_per_block_cfg > 2 {
            ((samples_per_block_cfg - 2) * channels).min(max_nibbles)
        } else {
            max_nibbles
        };

        let mut cur_ch = 0usize;
        for nib_idx in 0..total_nibbles {
            let b = block[pos + (nib_idx / 2)];
            let raw = if (nib_idx & 1) == 0 { (b >> 4) & 0x0F } else { b & 0x0F };
            let signed = if raw >= 8 { i32::from(raw) - 16 } else { i32::from(raw) };

            let pred = ((sample1[cur_ch] * c0[cur_ch]) + (sample2[cur_ch] * c1[cur_ch])) >> 8;
            let new_sample = (pred + signed * delta[cur_ch]).clamp(-32768, 32767);
            sample2[cur_ch] = sample1[cur_ch];
            sample1[cur_ch] = new_sample;
            delta[cur_ch] = ((MS_ADPCM_ADAPT_TABLE[raw as usize] * delta[cur_ch]) >> 8).max(16);

            out.extend_from_slice(&(new_sample as i16).to_le_bytes());
            cur_ch += 1;
            if cur_ch == channels {
                cur_ch = 0;
            }
        }
    }
    out
}
