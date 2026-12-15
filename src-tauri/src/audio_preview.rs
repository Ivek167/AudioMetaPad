use std::fs::{self, File};
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::DecoderOptions;
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

pub fn get_portable_preview_path() -> PathBuf {
    if let Ok(exe_path) = std::env::current_exe() {
        if let Some(exe_dir) = exe_path.parent() {
            return exe_dir.join("AudioMetaPad.preview.wav");
        }
    }
    PathBuf::from("AudioMetaPad.preview.wav")
}

pub fn cleanup_preview_file() {
    let p = get_portable_preview_path();
    let _ = fs::remove_file(p);
}

fn write_wav_header<W: Write>(w: &mut W, sample_rate: u32, channels: u16, data_bytes: u32) -> std::io::Result<()> {
    let byte_rate = sample_rate * (channels as u32) * 2;
    let block_align = channels * 2;
    w.write_all(b"RIFF")?;
    w.write_all(&(36 + data_bytes).to_le_bytes())?;
    w.write_all(b"WAVE")?;
    w.write_all(b"fmt ")?;
    w.write_all(&16u32.to_le_bytes())?;
    w.write_all(&1u16.to_le_bytes())?;
    w.write_all(&channels.to_le_bytes())?;
    w.write_all(&sample_rate.to_le_bytes())?;
    w.write_all(&byte_rate.to_le_bytes())?;
    w.write_all(&block_align.to_le_bytes())?;
    w.write_all(&16u16.to_le_bytes())?;
    w.write_all(b"data")?;
    w.write_all(&data_bytes.to_le_bytes())?;
    Ok(())
}
fn decode_dsf_to_wav(src: &Path, dst: &Path) -> Result<(), String> {
    let mut f = File::open(src).map_err(|e| e.to_string())?;
    let mut header = [0u8; 80];
    f.read_exact(&mut header).map_err(|e| e.to_string())?;
    if &header[0..4] != b"DSD " || &header[28..32] != b"fmt " {
        return Err("Invalid DSF file".to_string());
    }

    let channels = u32::from_le_bytes(header[52..56].try_into().unwrap()) as usize;
    let sample_rate = u32::from_le_bytes(header[56..60].try_into().unwrap());
    let sample_count = u64::from_le_bytes(header[64..72].try_into().unwrap());
    let block_size = u32::from_le_bytes(header[72..76].try_into().unwrap()) as usize;

    let mut data_hdr = [0u8; 12];
    f.read_exact(&mut data_hdr).map_err(|e| e.to_string())?;
    if &data_hdr[0..4] != b"data" {
        return Err("Missing DSF data chunk".to_string());
    }

    let decimation = ((sample_rate / 44100).max(1) as usize) / 8;
    let decimation = decimation.max(1);
    let out_rate = (sample_rate / (decimation as u32 * 8)).max(8000);
    let total_bytes_per_ch = (sample_count / 8) as usize;

    let out_file = File::create(dst).map_err(|e| e.to_string())?;
    let mut writer = BufWriter::new(out_file);
    write_wav_header(&mut writer, out_rate, channels as u16, 0).map_err(|e| e.to_string())?;

    let mut pcm_bytes_written: u32 = 0;
    let mut processed_per_ch = 0usize;
    let mut ch_bufs = vec![vec![0u8; block_size]; channels];
    let mut lp1 = vec![0.0f32; channels];
    let mut lp2 = vec![0.0f32; channels];
    let alpha = 0.18f32;

    while processed_per_ch < total_bytes_per_ch {
        for ch in 0..channels {
            if f.read_exact(&mut ch_bufs[ch]).is_err() {
                processed_per_ch = total_bytes_per_ch;
                break;
            }
        }
        if processed_per_ch >= total_bytes_per_ch {
            break;
        }
        let valid_bytes = (total_bytes_per_ch - processed_per_ch).min(block_size);
        let mut i = 0;
        while i + decimation <= valid_bytes {
            for ch in 0..channels {
                let half = (decimation / 2).max(1);
                for sub in 0..2 {
                    let start = i + sub * half;
                    let end = (start + half).min(i + decimation);
                    if start >= end { continue; }
                    let mut ones: i32 = 0;
                    for b in start..end {
                        ones += ch_bufs[ch][b].count_ones() as i32;
                    }
                    let bits = ((end - start) * 8) as f32;
                    let raw = ((ones * 2) as f32 - bits) / bits;
                    lp1[ch] += alpha * (raw - lp1[ch]);
                    lp2[ch] += alpha * (lp1[ch] - lp2[ch]);
                }
                let boosted = (lp2[ch] * 2.4).clamp(-1.0, 1.0);
                let sample = (boosted * 32760.0) as i16;
                writer.write_all(&sample.to_le_bytes()).map_err(|e| e.to_string())?;
                pcm_bytes_written = pcm_bytes_written.saturating_add(2);
            }
            i += decimation;
        }
        processed_per_ch += valid_bytes;
    }

    writer.flush().map_err(|e| e.to_string())?;
    let mut raw_file = writer.into_inner().map_err(|e| e.to_string())?;
    raw_file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
    write_wav_header(&mut raw_file, out_rate, channels as u16, pcm_bytes_written).map_err(|e| e.to_string())?;
    Ok(())
}
fn decode_symphonia_to_wav(src: &Path, dst: &Path) -> Result<(), String> {
    let file = File::open(src).map_err(|e| e.to_string())?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());

    let mut hint = Hint::new();
    if let Some(ext) = src.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }

    let probed = symphonia::default::get_probe()
        .format(&hint, mss, &FormatOptions::default(), &MetadataOptions::default())
        .map_err(|e| e.to_string())?;

    let mut format = probed.format;
    let track = format.default_track().ok_or("No audio track found")?;
    let track_id = track.id;
    let sample_rate = track.codec_params.sample_rate.unwrap_or(44100);
    let channels = track.codec_params.channels.map(|c| c.count() as u16).unwrap_or(2);

    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|e| e.to_string())?;

    let out_file = File::create(dst).map_err(|e| e.to_string())?;
    let mut writer = BufWriter::new(out_file);
    write_wav_header(&mut writer, sample_rate, channels, 0).map_err(|e| e.to_string())?;

    let mut pcm_bytes_written: u32 = 0;
    let mut sample_buf: Option<SampleBuffer<i16>> = None;

    loop {
        let packet = match format.next_packet() {
            Ok(pkt) => pkt,
            Err(SymphoniaError::IoError(_)) => break,
            Err(e) => return Err(e.to_string()),
        };
        if packet.track_id() != track_id {
            continue;
        }
        if let Ok(decoded) = decoder.decode(&packet) {
            if sample_buf.is_none() {
                let spec = *decoded.spec();
                let duration = decoded.capacity() as u64;
                sample_buf = Some(SampleBuffer::<i16>::new(duration, spec));
            }
            if let Some(buf) = &mut sample_buf {
                buf.copy_interleaved_ref(decoded);
                for &sample in buf.samples() {
                    writer.write_all(&sample.to_le_bytes()).map_err(|e| e.to_string())?;
                    pcm_bytes_written = pcm_bytes_written.saturating_add(2);
                }
            }
        }
    }

    writer.flush().map_err(|e| e.to_string())?;
    let mut raw_file = writer.into_inner().map_err(|e| e.to_string())?;
    raw_file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
    write_wav_header(&mut raw_file, sample_rate, channels, pcm_bytes_written).map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub fn prepare_audio_preview(path: String) -> Result<String, String> {
    let src = Path::new(&path);
    let dst = get_portable_preview_path();
    let is_dsf = src
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("dsf"))
        .unwrap_or(false);

    if is_dsf {
        decode_dsf_to_wav(src, &dst)?;
    } else {
        decode_symphonia_to_wav(src, &dst)?;
    }

    Ok(dst.to_string_lossy().to_string())
}
