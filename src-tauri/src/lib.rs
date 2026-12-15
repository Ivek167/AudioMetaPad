use base64::{engine::general_purpose, Engine as _};
use lofty::config::WriteOptions;
use lofty::file::{AudioFile, TaggedFileExt};
use lofty::picture::{MimeType, Picture, PictureType};
use lofty::probe::Probe;
use lofty::tag::{Accessor, ItemKey, Tag, TagExt};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::fs;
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
fn is_supported_audio(path: &Path) -> bool {
    let supported = [
        "mp3", "ogg", "m4a", "m4b", "mp4", "alac", "ape", "flac", "mpc",
        "wv", "mlp", "thd", "mka", "opus", "wav", "aif", "aiff", "dsf", "tta", "wma"
    ];
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| supported.contains(&e.to_lowercase().as_str()))
        .unwrap_or(false)
}

fn read_single_track(path: &Path) -> Option<TrackMetadata> {
    let opts_no_props = lofty::config::ParseOptions::new().read_properties(false);

    let tagged_file = Probe::open(path)
        .ok()
        .and_then(|p| p.guess_file_type().ok())
        .and_then(|p| p.read().ok())
        .or_else(|| Probe::open(path).ok().and_then(|p| p.read().ok()))
        .or_else(|| {
            Probe::open(path)
                .ok()
                .map(|p| p.options(opts_no_props))
                .and_then(|p| p.read().ok())
        })?;

    let file_type = tagged_file.file_type();
    let properties = tagged_file.properties();
    let tag = tagged_file
        .primary_tag()
        .or_else(|| tagged_file.first_tag());

    let filename = path.file_name()?.to_string_lossy().to_string();
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_uppercase())
        .unwrap_or_default();

    let file_size_mb = fs::metadata(path)
        .map(|m| (m.len() as f64) / (1024.0 * 1024.0))
        .unwrap_or(0.0);

    let codec_name = format!("{:?}", file_type);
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
        meta.title = t.title().as_deref().unwrap_or("").to_string();
        meta.artist = t.artist().as_deref().unwrap_or("").to_string();
        meta.album = t.album().as_deref().unwrap_or("").to_string();
        meta.album_artist = t
            .get_string(&ItemKey::AlbumArtist)
            .unwrap_or("")
            .to_string();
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
#[tauri::command]
fn save_tracks(
    tracks: Vec<TrackMetadata>,
    new_cover_path: Option<String>,
    remove_cover: bool,
) -> Result<Vec<TrackMetadata>, String> {
    let mut updated = Vec::new();
    let new_picture = if let Some(ref img_path) = new_cover_path {
        let bytes = fs::read(img_path).map_err(|e| format!("Cover read error: {}", e))?;
        let mime = if img_path.to_lowercase().ends_with(".png") {
            MimeType::Png
        } else {
            MimeType::Jpeg
        };
        Some(Picture::new_unchecked(PictureType::CoverFront, Some(mime), None, bytes))
    } else {
        None
    };

    for tr in tracks {
        let path = Path::new(&tr.path);
        let mut tagged_file = Probe::open(path).map_err(|e| e.to_string())?.read().map_err(|e| e.to_string())?;
        let tag_type = if path.extension().and_then(|e| e.to_str()).map(|e| e.eq_ignore_ascii_case("mp3") || e.eq_ignore_ascii_case("dsf")).unwrap_or(false) {
            lofty::tag::TagType::Id3v2
        } else {
            tagged_file.primary_tag_type()
        };
        if tagged_file.tag(tag_type).is_none() {
            tagged_file.insert_tag(Tag::new(tag_type));
        }
        if let Some(tag) = tagged_file.tag_mut(tag_type) {
            if tr.title.is_empty() { tag.remove_title(); } else { tag.set_title(tr.title.clone()); }
            if tr.artist.is_empty() { tag.remove_artist(); } else { tag.set_artist(tr.artist.clone()); }
            if tr.album.is_empty() { tag.remove_album(); } else { tag.set_album(tr.album.clone()); }
            if tr.album_artist.is_empty() { tag.remove_key(&ItemKey::AlbumArtist); } else { tag.insert_text(ItemKey::AlbumArtist, tr.album_artist.clone()); }
            if let Ok(y) = tr.year.trim().parse::<u32>() { tag.set_year(y); } else { tag.remove_year(); }
            if let Ok(t_num) = tr.track.trim().parse::<u32>() { tag.set_track(t_num); } else { tag.remove_track(); }
            if tr.genre.is_empty() { tag.remove_genre(); } else { tag.set_genre(tr.genre.clone()); }
            if tr.comment.is_empty() { tag.remove_comment(); } else { tag.set_comment(tr.comment.clone()); }
            if remove_cover {
                tag.remove_picture_type(PictureType::CoverFront);
            } else if let Some(ref pic) = new_picture {
                while !tag.pictures().is_empty() { tag.remove_picture(0); }
                tag.push_picture(pic.clone());
            }
        }
        tagged_file.save_to_path(path, WriteOptions::default()).map_err(|e| format!("Failed saving {}: {}", tr.filename, e))?;
        if let Some(reloaded) = read_single_track(path) { updated.push(reloaded); }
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
        .invoke_handler(tauri::generate_handler![
            load_config,
            save_config,
            scan_folder,
            scan_paths,
            save_tracks,
            rename_tracks
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
        
