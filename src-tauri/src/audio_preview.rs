use ape_decoder::ApeDecoder;
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::DecoderOptions;
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

const MAX_PREVIEW_SECONDS: u64 = 45;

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

    // Omjer decimacije u bitovima (npr. 2822400 / 44100 = 64 bita po PCM uzorku)
    let decimation_bits = (sample_rate / 44100).max(1) as usize;
    let out_rate = (sample_rate / (decimation_bits as u32)).max(8000);
    let max_samples = (out_rate as u64) * MAX_PREVIEW_SECONDS;
    let total_bytes_per_ch = (sample_count / 8) as usize;

    let out_file = File::create(dst).map_err(|e| e.to_string())?;
    let mut writer = BufWriter::new(out_file);
    write_wav_header(&mut writer, out_rate, channels as u16, 0).map_err(|e| e.to_string())?;

    // 3-stupanjski CIC integrator na punoj 2.8224 MHz bit-brzini (potpuno uklanja šum u tišini)
    let mut int1 = vec![0i64; channels];
    let mut int2 = vec![0i64; channels];
    let mut int3 = vec![0i64; channels];
    let mut comb1 = vec![0i64; channels];
    let mut comb2 = vec![0i64; channels];
    let mut comb3 = vec![0i64; channels];

    // Normalizacijski faktor za 3. red CIC filtra: R^3
    let r3 = (decimation_bits as f64).powi(3);
    let gain = 2.1 / r3;

    let mut pcm_bytes_written: u32 = 0;
    let mut out_samples_written: u64 = 0;
    let mut bit_counter = 0usize;
    let mut processed_per_ch = 0usize;
    let mut ch_bufs = vec![vec![0u8; block_size]; channels];

    'outer: while processed_per_ch < total_bytes_per_ch {
        for ch in 0..channels {
            if f.read_exact(&mut ch_bufs[ch]).is_err() {
                break 'outer;
            }
        }
        let valid_bytes = (total_bytes_per_ch - processed_per_ch).min(block_size);
        for byte_idx in 0..valid_bytes {
            for bit in 0..8 {
                for ch in 0..channels {
                    // DSF koristi LSB-first redoslijed bitova
                    let b = ((ch_bufs[ch][byte_idx] >> bit) & 1) as i64;
                    let x = b * 2 - 1; // -1 ili +1
                    int1[ch] = int1[ch].wrapping_add(x);
                    int2[ch] = int2[ch].wrapping_add(int1[ch]);
                    int3[ch] = int3[ch].wrapping_add(int2[ch]);
                }
                bit_counter += 1;
                if bit_counter >= decimation_bits {
                    bit_counter = 0;
                    for ch in 0..channels {
                        let d1 = int3[ch].wrapping_sub(comb1[ch]);
                        comb1[ch] = int3[ch];
                        let d2 = d1.wrapping_sub(comb2[ch]);
                        comb2[ch] = d1;
                        let d3 = d2.wrapping_sub(comb3[ch]);
                        comb3[ch] = d2;

                        let norm = (d3 as f64) * gain;
                        let sample = (norm.clamp(-1.0, 1.0) * 32760.0) as i16;
                        writer.write_all(&sample.to_le_bytes()).map_err(|e| e.to_string())?;
                        pcm_bytes_written = pcm_bytes_written.saturating_add(2);
                    }
                    out_samples_written += 1;
                    if out_samples_written >= max_samples {
                        break 'outer;
                    }
                }
            }
        }
        processed_per_ch += valid_bytes;
    }

    writer.flush().map_err(|e| e.to_string())?;
    let mut raw_file = writer.into_inner().map_err(|e| e.to_string())?;
    raw_file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
    write_wav_header(&mut raw_file, out_rate, channels as u16, pcm_bytes_written).map_err(|e| e.to_string())?;
    Ok(())
}
fn decode_ape_to_wav(src: &Path, dst: &Path) -> Result<(), String> {
    let file = File::open(src).map_err(|e| e.to_string())?;
    let mut decoder = ApeDecoder::new(BufReader::new(file))
        .map_err(|e| format!("APE error: {:?}", e))?;
    let info = decoder.info();
    let sample_rate = info.sample_rate;
    let channels = info.channels as u16;
    let bits = info.bits_per_sample;
    let max_bytes = sample_rate * (channels as u32) * 2 * (MAX_PREVIEW_SECONDS as u32);

    let out_file = File::create(dst).map_err(|e| e.to_string())?;
    let mut writer = BufWriter::new(out_file);
    write_wav_header(&mut writer, sample_rate, channels, 0).map_err(|e| e.to_string())?;

    let mut pcm_bytes_written: u32 = 0;
    for frame_result in decoder.frames() {
        let pcm_bytes = frame_result.map_err(|e| format!("APE frame error: {:?}", e))?;
        match bits {
            16 => {
                writer.write_all(&pcm_bytes).map_err(|e| e.to_string())?;
                pcm_bytes_written = pcm_bytes_written.saturating_add(pcm_bytes.len() as u32);
            }
            24 => {
                for chunk in pcm_bytes.chunks_exact(3) {
                    let s24 = ((chunk[0] as i32) | ((chunk[1] as i32) << 8) | ((chunk[2] as i32) << 16)) << 8 >> 8;
                    let s16 = (s24 >> 8).clamp(-32768, 32767) as i16;
                    writer.write_all(&s16.to_le_bytes()).map_err(|e| e.to_string())?;
                    pcm_bytes_written = pcm_bytes_written.saturating_add(2);
                }
            }
            _ => {
                for &b in &pcm_bytes {
                    let s16 = ((b as i16) - 128) << 8;
                    writer.write_all(&s16.to_le_bytes()).map_err(|e| e.to_string())?;
                    pcm_bytes_written = pcm_bytes_written.saturating_add(2);
                }
            }
        }
        if pcm_bytes_written >= max_bytes {
            break;
        }
    }

    writer.flush().map_err(|e| e.to_string())?;
    let mut raw_file = writer.into_inner().map_err(|e| e.to_string())?;
    raw_file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
    write_wav_header(&mut raw_file, sample_rate, channels, pcm_bytes_written).map_err(|e| e.to_string())?;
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
        if packet.track_id() != track_id { continue; }
        if let Ok(decoded) = decoder.decode(&packet) {
            if sample_buf.is_none() {
                sample_buf = Some(SampleBuffer::<i16>::new(decoded.capacity() as u64, *decoded.spec()));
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
    let ext = src.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    match ext.as_str() {
        "dsf" => decode_dsf_to_wav(src, &dst)?,
        "ape" => decode_ape_to_wav(src, &dst)?,
        _ => decode_symphonia_to_wav(src, &dst)?,
    }
    Ok(dst.to_string_lossy().to_string())
}
