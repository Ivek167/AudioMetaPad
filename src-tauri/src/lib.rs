mod audio_preview;
use base64::{engine::general_purpose, Engine as _};
use image::ImageFormat;
use lofty::config::{ParseOptions, WriteOptions};
use lofty::file::{AudioFile, TaggedFileExt};
use lofty::id3::v2::Id3v2Tag;
use lofty::mpeg::MpegFile;
use lofty::picture::{MimeType, Picture, PictureType};
use lofty::probe::Probe;
use lofty::tag::{Accessor, ItemKey, Tag, TagExt, TagType};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct TrackMetadata {
    pub path: String,
    pub filename: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_artist: String,
    pub year: String,
    pub track: String,
    pub genre: String,
    pub comment: String,
    pub duration_sec: u64,
    pub bitrate: u32,
    pub sample_rate: u32,
    pub bit_depth: u8,
    pub channels: u8,
    pub codec: String,
    pub file_size_mb: f64,
    pub format: String,
    pub cover_base64: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct AppConfig {
    pub last_folder: Option<String>,
    pub dark_mode: bool,
    pub rename_pattern: String,
}
fn get_portable_config_path() -> PathBuf {
    if let Ok(exe_path) = std::env::current_exe() {
        if let Some(exe_dir) = exe_path.parent() {
            return exe_dir.join("AudioMetaPad.config.json");
        }
    }
    PathBuf::from("AudioMetaPad.config.json")
}

#[tauri::command]
fn load_config() -> AppConfig {
    let path = get_portable_config_path();
    if let Ok(data) = fs::read_to_string(path) {
        if let Ok(cfg) = serde_json::from_str::<AppConfig>(&data) {
            return cfg;
        }
    }
    AppConfig {
        last_folder: None,
        dark_mode: true,
        rename_pattern: "%artist% - %title%".to_string(),
    }
}

#[tauri::command]
fn save_config(config: AppConfig) -> Result<(), String> {
    let path = get_portable_config_path();
    let json = serde_json::to_string_pretty(&config).map_err(|e| e.to_string())?;
    fs::write(path, json).map_err(|e| e.to_string())
}
fn detect_mp4_codec(path: &Path, has_bit_depth: bool) -> String {
    if let Ok(mut f) = fs::File::open(path) {
        let mut buf = vec![0u8; 32768];
        if let Ok(n) = f.read(&mut buf) {
            let slice = &buf[..n];
            if slice.windows(4).any(|w| w == b"alac") {
                return "ALAC".to_string();
            }
            if slice.windows(4).any(|w| w == b"mp4a") {
                return "AAC".to_string();
            }
        }
        if let Ok(len) = f.metadata().map(|m| m.len()) {
            let seek_pos = len.saturating_sub(65536);
            if f.seek(SeekFrom::Start(seek_pos)).is_ok() {
                let mut tail_buf = Vec::new();
                if f.read_to_end(&mut tail_buf).is_ok() {
                    if tail_buf.windows(4).any(|w| w == b"alac") {
                        return "ALAC".to_string();
                    }
                    if tail_buf.windows(4).any(|w| w == b"mp4a") {
                        return "AAC".to_string();
                    }
                }
            }
        }
    }
    if has_bit_depth {
        "ALAC".to_string()
    } else {
        "AAC".to_string()
    }
}

fn apply_tag_to_meta(t: &Tag, meta: &mut TrackMetadata) {
    meta.title = t.title().as_deref().unwrap_or("").to_string();
    meta.artist = t.artist().as_deref().unwrap_or("").to_string();
    meta.album = t.album().as_deref().unwrap_or("").to_string();
    meta.album_artist = t.get_string(&ItemKey::AlbumArtist).unwrap_or("").to_string();
    meta.year = t.year().map(|y| y.to_string()).unwrap_or_default();
    meta.track = t.track().map(|tr| format!("{:02}", tr)).unwrap_or_default();
    meta.genre = t.genre().as_deref().unwrap_or("").to_string();
    meta.comment = t.comment().as_deref().unwrap_or("").to_string();

    if let Some(pic) = t.pictures().first() {
        let mime = match pic.mime_type() {
            Some(MimeType::Png) => "image/png",
            _ => "image/jpeg",
        };
        let b64 = general_purpose::STANDARD.encode(pic.data());
        meta.cover_base64 = Some(format!("data:{};base64,{}", mime, b64));
    }
}
fn read_dsf_fallback(path: &Path, filename: String, file_size_mb: f64) -> Option<TrackMetadata> {
    let mut file = fs::File::open(path).ok()?;
    let file_len = file.metadata().ok()?.len();
    if file_len < 80 {
        return None;
    }

    let mut header = [0u8; 80];
    file.read_exact(&mut header).ok()?;
    if &header[0..4] != b"DSD " || &header[28..32] != b"fmt " {
        return None;
    }

    let metadata_offset = u64::from_le_bytes(header[20..28].try_into().ok()?);
    let channels = u32::from_le_bytes(header[52..56].try_into().ok()?) as u8;
    let sample_rate = u32::from_le_bytes(header[56..60].try_into().ok()?);
    let bit_depth = u32::from_le_bytes(header[60..64].try_into().ok()?) as u8;
    let sample_count = u64::from_le_bytes(header[64..72].try_into().ok()?);

    let duration_sec = if sample_rate > 0 { sample_count / (sample_rate as u64) } else { 0 };
    let bitrate = ((sample_rate as u64 * channels as u64 * bit_depth as u64) / 1000) as u32;

    let mut meta = TrackMetadata {
        path: path.to_string_lossy().to_string(),
        filename,
        title: String::new(),
        artist: String::new(),
        album: String::new(),
        album_artist: String::new(),
        year: String::new(),
        track: String::new(),
        genre: String::new(),
        comment: String::new(),
        duration_sec,
        bitrate,
        sample_rate,
        bit_depth,
        channels,
        codec: "DSD".to_string(),
        file_size_mb,
        format: "DSF".to_string(),
        cover_base64: None,
    };

    if metadata_offset > 0 && metadata_offset + 10 <= file_len {
        if file.seek(SeekFrom::Start(metadata_offset)).is_ok() {
            let mut id3_bytes = Vec::new();
            if file.read_to_end(&mut id3_bytes).is_ok() && id3_bytes.starts_with(b"ID3") {
                id3_bytes.extend_from_slice(&[0xFF, 0xFB, 0x90, 0x00]);
                let mut cursor = Cursor::new(id3_bytes);
                if let Ok(mpeg) = MpegFile::read_from(&mut cursor, ParseOptions::new().read_properties(false)) {
                    if let Some(id3v2) = mpeg.id3v2() {
                        let generic_tag: Tag = id3v2.clone().into();
                        apply_tag_to_meta(&generic_tag, &mut meta);
                    }
                }
            }
        }
    }
    Some(meta)
}
fn is_supported_audio(path: &Path) -> bool {
    let supported = [
        "mp3", "ogg", "m4a", "m4b", "mp4", "alac", "ape", "flac", "mpc",
        "wv", "mlp", "thd", "mka", "opus", "wav", "aif", "aiff", "dsf", "tta", "wma",
    ];
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| supported.contains(&e.to_lowercase().as_str()))
        .unwrap_or(false)
}

fn read_single_track(path: &Path) -> Option<TrackMetadata> {
    let filename = path.file_name()?.to_string_lossy().to_string();
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_uppercase())
        .unwrap_or_default();

    let file_size_mb = fs::metadata(path)
        .map(|m| (m.len() as f64) / (1024.0 * 1024.0))
        .unwrap_or(0.0);

    if ext == "DSF" {
        return read_dsf_fallback(path, filename, file_size_mb);
    }

    let tagged_file = Probe::open(path)
        .ok()
        .and_then(|p| p.guess_file_type().ok())
        .and_then(|p| p.read().ok())
        .or_else(|| Probe::open(path).ok().and_then(|p| p.read().ok()))?;

    let file_type = tagged_file.file_type();
    let properties = tagged_file.properties();
    let tag = tagged_file
        .primary_tag()
        .or_else(|| tagged_file.first_tag());

    let has_bit_depth = properties.bit_depth().unwrap_or(0) > 0;
    let codec_name = if ext == "M4A" || ext == "M4B" || ext == "MP4" || ext == "ALAC" {
        detect_mp4_codec(path, has_bit_depth)
    } else {
        format!("{:?}", file_type)
    };

    let mut meta = TrackMetadata {
        path: path.to_string_lossy().to_string(),
        filename,
        title: String::new(),
        artist: String::new(),
        album: String::new(),
        album_artist: String::new(),
        year: String::new(),
        track: String::new(),
        genre: String::new(),
        comment: String::new(),
        duration_sec: properties.duration().as_secs(),
        bitrate: properties.audio_bitrate().unwrap_or(0),
        sample_rate: properties.sample_rate().unwrap_or(0),
        bit_depth: properties.bit_depth().unwrap_or(0),
        channels: properties.channels().unwrap_or(0),
        codec: codec_name,
        file_size_mb,
        format: ext,
        cover_base64: None,
    };

    if let Some(t) = tag {
        apply_tag_to_meta(t, &mut meta);
    }

    Some(meta)
}
#[tauri::command]
fn scan_folder(folder_path: String, recursive: bool) -> Result<Vec<TrackMetadata>, String> {
    scan_paths(vec![folder_path], recursive)
}

#[tauri::command]
fn scan_paths(paths: Vec<String>, recursive: bool) -> Result<Vec<TrackMetadata>, String> {
    let mut tracks = Vec::new();
    for p_str in paths {
        let root = Path::new(&p_str);
        if root.is_file() {
            if is_supported_audio(root) {
                if let Some(track) = read_single_track(root) {
                    tracks.push(track);
                }
            }
        } else if root.is_dir() {
            let walker = if recursive {
                WalkDir::new(root)
            } else {
                WalkDir::new(root).max_depth(1)
            };
            for entry in walker.into_iter().filter_map(|e| e.ok()) {
                let path = entry.path();
                if path.is_file() && is_supported_audio(path) {
                    if let Some(track) = read_single_track(path) {
                        tracks.push(track);
                    }
                }
            }
        }
    }
    tracks.sort_by(|a, b| a.filename.to_lowercase().cmp(&b.filename.to_lowercase()));
    Ok(tracks)
}

fn update_tag_fields(tag: &mut Tag, tr: &TrackMetadata, new_picture: &Option<Picture>, remove_cover: bool) {
    if tr.title.is_empty() { tag.remove_title(); } else { tag.set_title(tr.title.clone()); }
    if tr.artist.is_empty() { tag.remove_artist(); } else { tag.set_artist(tr.artist.clone()); }
    if tr.album.is_empty() { tag.remove_album(); } else { tag.set_album(tr.album.clone()); }
    if tr.album_artist.is_empty() { tag.remove_key(&ItemKey::AlbumArtist); } else { tag.insert_text(ItemKey::AlbumArtist, tr.album_artist.clone()); }
    if let Ok(y) = tr.year.trim().parse::<u32>() { tag.set_year(y); } else { tag.remove_year(); }
    if let Ok(t_num) = tr.track.trim().parse::<u32>() { tag.set_track(t_num); } else { tag.remove_track(); }
    if tr.genre.is_empty() { tag.remove_genre(); } else { tag.set_genre(tr.genre.clone()); }
    if tr.comment.is_empty() { tag.remove_comment(); } else { tag.set_comment(tr.comment.clone()); }

    if remove_cover {
             while !tag.pictures().is_empty() {
         tag.remove_picture(0);
     }

    } else if let Some(ref pic) = new_picture {
        while !tag.pictures().is_empty() {
            tag.remove_picture(0);
        }
        tag.push_picture(pic.clone());
    }
}
fn save_dsf_tag(path: &Path, tr: &TrackMetadata, new_picture: &Option<Picture>, remove_cover: bool) -> Result<(), String> {
    let mut file = OpenOptions::new().read(true).write(true).open(path).map_err(|e| e.to_string())?;
    let file_len = file.metadata().map_err(|e| e.to_string())?.len();
    if file_len < 80 {
        return Err("Invalid DSF file".to_string());
    }

    let mut header = [0u8; 80];
    file.read_exact(&mut header).map_err(|e| e.to_string())?;
    if &header[0..4] != b"DSD " {
        return Err("Not a valid DSF header".to_string());
    }

    let metadata_offset = u64::from_le_bytes(header[20..28].try_into().unwrap());
    let audio_end = if metadata_offset > 0 && metadata_offset <= file_len {
        metadata_offset
    } else {
        file_len
    };

    let mut generic_tag = Tag::new(TagType::Id3v2);
    if metadata_offset > 0 && metadata_offset + 10 <= file_len {
        file.seek(SeekFrom::Start(metadata_offset)).map_err(|e| e.to_string())?;
        let mut buf = Vec::new();
        if file.read_to_end(&mut buf).is_ok() && buf.starts_with(b"ID3") {
            buf.extend_from_slice(&[0xFF, 0xFB, 0x90, 0x00]);
            let mut cursor = Cursor::new(buf);
            if let Ok(mpeg) = MpegFile::read_from(&mut cursor, ParseOptions::new().read_properties(false)) {
                if let Some(existing) = mpeg.id3v2() {
                    generic_tag = existing.clone().into();
                }
            }
        }
    }

    update_tag_fields(&mut generic_tag, tr, new_picture, remove_cover);

    let id3v2_tag: Id3v2Tag = generic_tag.into();
    let mut rendered_id3 = Vec::new();
    id3v2_tag.dump_to(&mut rendered_id3, WriteOptions::default()).map_err(|e| e.to_string())?;

    file.set_len(audio_end).map_err(|e| e.to_string())?;
    file.seek(SeekFrom::Start(audio_end)).map_err(|e| e.to_string())?;
    file.write_all(&rendered_id3).map_err(|e| e.to_string())?;

    let new_total_size = audio_end + rendered_id3.len() as u64;
    file.seek(SeekFrom::Start(12)).map_err(|e| e.to_string())?;
    file.write_all(&new_total_size.to_le_bytes()).map_err(|e| e.to_string())?;
    file.write_all(&audio_end.to_le_bytes()).map_err(|e| e.to_string())?;
    Ok(())
}
#[tauri::command]
fn save_tracks(
    tracks: Vec<TrackMetadata>,
    new_cover_path: Option<String>,
    remove_cover: bool,
) -> Result<Vec<TrackMetadata>, String> {
    let mut updated = Vec::new();
    let new_picture = if let Some(ref img_path) = new_cover_path {
        let bytes = fs::read(img_path).map_err(|e| format!("Cover read error: {}", e))?;
        let mime = if img_path.to_lowercase().ends_with(".png") { MimeType::Png } else { MimeType::Jpeg };
        Some(Picture::new_unchecked(PictureType::CoverFront, Some(mime), None, bytes))
    } else {
        None
    };

    for tr in tracks {
        let path = Path::new(&tr.path);
        let is_dsf = path.extension().and_then(|e| e.to_str()).map(|e| e.eq_ignore_ascii_case("dsf")).unwrap_or(false);
        if is_dsf {
            save_dsf_tag(path, &tr, &new_picture, remove_cover)?;
        } else {
            let mut tagged_file = Probe::open(path).map_err(|e| e.to_string())?.read().map_err(|e| e.to_string())?;
            let tag_type = if path.extension().and_then(|e| e.to_str()).map(|e| e.eq_ignore_ascii_case("mp3")).unwrap_or(false) {
                TagType::Id3v2
            } else {
                tagged_file.primary_tag_type()
            };
                        if remove_cover {
                for t_type in [
                    TagType::Id3v2,
                    TagType::Ape,
                    TagType::VorbisComments,
                    TagType::Mp4Ilst,
                    TagType::RiffInfo,
                    TagType::AiffText,
                ] {
                    if let Some(t) = tagged_file.tag_mut(t_type) {
                        while !t.pictures().is_empty() {
                            t.remove_picture(0);
                        }
                    }
                }
            }


            if tagged_file.tag(tag_type).is_none() {
                tagged_file.insert_tag(Tag::new(tag_type));
            }
            if let Some(tag) = tagged_file.tag_mut(tag_type) {
                update_tag_fields(tag, &tr, &new_picture, remove_cover);
            }
            tagged_file.save_to_path(path, WriteOptions::default()).map_err(|e| format!("Failed saving {}: {}", tr.filename, e))?;
        }
        if let Some(reloaded) = read_single_track(path) {
            updated.push(reloaded);
        }
    }
    Ok(updated)
}

fn sanitize_filename(name: &str) -> String {
    let re = Regex::new(r#"[<>:"/\\|?*]"#).unwrap();
    re.replace_all(name, "_").trim().to_string()
}

#[tauri::command]
fn rename_tracks(tracks: Vec<TrackMetadata>, pattern: String) -> Result<Vec<TrackMetadata>, String> {
    let mut results = Vec::new();
    for mut tr in tracks {
        let old_path = Path::new(&tr.path);
        let parent = old_path.parent().unwrap_or_else(|| Path::new(""));
        let ext = old_path.extension().map(|e| e.to_string_lossy().to_string()).unwrap_or_default();
        let new_stem = pattern
            .replace("%artist%", &tr.artist)
            .replace("%title%", &tr.title)
            .replace("%album%", &tr.album)
            .replace("%albumartist%", &tr.album_artist)
            .replace("%track%", &tr.track)
            .replace("%year%", &tr.year)
            .replace("%genre%", &tr.genre);
        let clean_stem = sanitize_filename(&new_stem);
        if clean_stem.is_empty() {
            results.push(tr);
            continue;
        }
        let new_filename = if ext.is_empty() { clean_stem } else { format!("{}.{}", clean_stem, ext) };
        let new_path = parent.join(&new_filename);
        if new_path != old_path {
            fs::rename(old_path, &new_path).map_err(|e| format!("Rename failed for {}: {}", tr.filename, e))?;
            tr.path = new_path.to_string_lossy().to_string();
            tr.filename = new_filename;
        }
        results.push(tr);
    }
    Ok(results)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .on_window_event(|_window, event| {
            if let tauri::WindowEvent::Destroyed = event {
                audio_preview::cleanup_preview_file();
            }
        })
                .invoke_handler(tauri::generate_handler![
            load_config,
            save_config,
            scan_folder,
            scan_paths,
            save_tracks,
            rename_tracks,
            save_temp_cover,
            decode_image_for_editor,
            save_edited_image,
            audio_preview::prepare_audio_preview
        ])

        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
#[tauri::command]
fn save_temp_cover(bytes: Vec<u8>, is_png: bool) -> Result<String, String> {
    let ext = if is_png { "png" } else { "jpg" };
    let temp_path = std::env::temp_dir().join(format!("audiometapad_mb_cover.{}", ext));
    fs::write(&temp_path, bytes).map_err(|e| e.to_string())?;
    Ok(temp_path.to_string_lossy().to_string())
}
#[tauri::command]
fn decode_image_for_editor(path: String) -> Result<String, String> {
    let p = Path::new(&path);
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();

    let dyn_img: image::DynamicImage = if ext == "jp2" || ext == "j2k" {
        let jp2_img = jpeg2k::Image::from_file(p).map_err(|e| format!("JP2 error: {:?}", e))?;
        let data = jp2_img.get_pixels(None).map_err(|e| format!("JP2 pixels error: {:?}", e))?;
        match data.data {
            jpeg2k::ImageData::Rgb8(buf) => {
                let img_buf = image::RgbImage::from_raw(data.width, data.height, buf)
                    .ok_or("Invalid JP2 RGB8 buffer")?;
                image::DynamicImage::ImageRgb8(img_buf)
            }
            jpeg2k::ImageData::Rgba8(buf) => {
                let img_buf = image::RgbaImage::from_raw(data.width, data.height, buf)
                    .ok_or("Invalid JP2 RGBA8 buffer")?;
                image::DynamicImage::ImageRgba8(img_buf)
            }
            jpeg2k::ImageData::L8(buf) => {
                let img_buf = image::GrayImage::from_raw(data.width, data.height, buf)
                    .ok_or("Invalid JP2 L8 buffer")?;
                image::DynamicImage::ImageLuma8(img_buf)
            }
            jpeg2k::ImageData::La8(buf) => {
                let img_buf = image::GrayAlphaImage::from_raw(data.width, data.height, buf)
                    .ok_or("Invalid JP2 LA8 buffer")?;
                image::DynamicImage::ImageLumaA8(img_buf)
            }
            _ => return Err("Unsupported 16-bit JP2 format".to_string()),
        }
    } else {
        image::open(p).map_err(|e| format!("Image open error: {}", e))?
    };

    let mut png_bytes: Vec<u8> = Vec::new();
    dyn_img
        .write_to(&mut Cursor::new(&mut png_bytes), ImageFormat::Png)
        .map_err(|e| e.to_string())?;

    let b64 = general_purpose::STANDARD.encode(&png_bytes);
    Ok(format!("data:image/png;base64,{}", b64))
}


#[tauri::command]
fn save_edited_image(base64_data: String, save_path: String, is_png: bool) -> Result<(), String> {
    let clean_b64 = base64_data.split(',').last().unwrap_or(&base64_data);
    let raw_bytes = general_purpose::STANDARD.decode(clean_b64).map_err(|e| e.to_string())?;

    let img = image::load_from_memory(&raw_bytes).map_err(|e| e.to_string())?;
    let format = if is_png { ImageFormat::Png } else { ImageFormat::Jpeg };

    img.save_with_format(&save_path, format).map_err(|e| e.to_string())
}

