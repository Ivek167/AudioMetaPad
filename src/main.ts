import { invoke, convertFileSrc } from "@tauri-apps/api/core";
import { open, save } from "@tauri-apps/plugin-dialog";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { getVersion } from "@tauri-apps/api/app";
import { initCoverEditor, loadImageFileIntoEditor } from "./cover-editor";

interface TrackMetadata {
  path: string;
  filename: string;
  title: string;
  artist: string;
  album: string;
  album_artist: string;
  year: string;
  track: string;
  genre: string;
  comment: string;
  duration_sec: number;
  bitrate: number;
  sample_rate: number;
  bit_depth: number;
  channels: number;
  codec: string;
  file_size_mb: number;
  format: string;
  cover_base64: string | null;
}

interface AppConfig {
  last_folder: string | null;
  dark_mode: boolean;
  rename_pattern: string;
}

let tracks: TrackMetadata[] = [];
let modifiedPaths = new Set<string>();
let selectedIndices = new Set<number>();
let lastClickedIdx: number | null = null;
let darkMode = true;
let newCoverPath: string | null = null;
let removeCover = false;

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;

function setStatus(msg: string) {
  $("status-msg").textContent = msg;
}

function formatTime(sec: number) {
  if (!sec || isNaN(sec)) return "0:00";
  const m = Math.floor(sec / 60);
  const s = Math.floor(sec % 60);
  return `${m}:${String(s).padStart(2, "0")}`;
}

function updateUIButtons() {
  const selCount = selectedIndices.size;
  const modCount = modifiedPaths.size;

  $("btn-select-all").textContent = `Select All (${tracks.length})`;
  ($("btn-select-all") as HTMLButtonElement).disabled = tracks.length === 0;

  $("btn-save").textContent = `💾 Save Changes (${modCount})`;
  ($("btn-save") as HTMLButtonElement).disabled = modCount === 0;
  ($("btn-export-txt") as HTMLButtonElement).disabled = tracks.length === 0;

  $("btn-apply").textContent = `Apply to Selected (${selCount})`;
  const disableSel = selCount === 0;
  [
    "btn-apply", "btn-autonum", "btn-pick-cover", "btn-remove-cover",
    "btn-do-rename", "btn-do-parse", "btn-case-title", "btn-case-upper",
    "btn-case-lower", "btn-do-replace", "btn-import-txt", "btn-mb-search"
  ].forEach((id) => {
    ($(id) as HTMLButtonElement).disabled = disableSel;
  });

  renderRenamePreview();
}

function renderTable() {
  const tbody = $("track-tbody");
  tbody.innerHTML = "";

  tracks.forEach((tr, idx) => {
    const row = document.createElement("tr");
    if (selectedIndices.has(idx)) row.classList.add("selected");
    if (modifiedPaths.has(tr.path)) row.classList.add("modified");

    row.innerHTML = `
      <td>${tr.filename}</td>
      <td>${tr.track}</td>
      <td>${tr.title}</td>
      <td>${tr.artist}</td>
      <td>${tr.album}</td>
      <td>${tr.year}</td>
      <td>${tr.genre}</td>
      <td>${formatTime(tr.duration_sec)}</td>
      <td>${tr.bitrate ? tr.bitrate + " kbps" : ""}</td>
      <td>${tr.format}</td>
    `;

    row.addEventListener("mousedown", (e) => {
      if (e.button !== 0) return;
      handleSelectRow(idx, e);
    });
    row.addEventListener("dblclick", () => playTrack(tr));

    tbody.appendChild(row);
  });

  updateUIButtons();
}

function updateSelectionStyles() {
  const rows = $("track-tbody").querySelectorAll("tr");
  rows.forEach((row, idx) => {
    row.classList.toggle("selected", selectedIndices.has(idx));
  });
  updateUIButtons();
}

function handleSelectRow(idx: number, e: MouseEvent) {
  e.preventDefault();

  if (e.shiftKey && lastClickedIdx !== null) {
    const start = Math.min(lastClickedIdx, idx);
    const end = Math.max(lastClickedIdx, idx);
    if (!e.ctrlKey && !e.metaKey) selectedIndices.clear();
    for (let i = start; i <= end; i++) selectedIndices.add(i);
  } else if (e.ctrlKey || e.metaKey) {
    if (selectedIndices.has(idx)) selectedIndices.delete(idx);
    else selectedIndices.add(idx);
  } else {
    selectedIndices.clear();
    selectedIndices.add(idx);
  }
  lastClickedIdx = idx;
  syncFormWithSelection();
  updateSelectionStyles();
}

function syncFormWithSelection() {
  newCoverPath = null;
  removeCover = false;
  const items = Array.from(selectedIndices).map((i) => tracks[i]).filter(Boolean);
  if (items.length === 0) return;

  const setVal = (id: string, val: string) => {
    ($<HTMLInputElement>(id)).value = val;
  };

  if (items.length === 1) {
    const t = items[0];
    setVal("inp-title", t.title);
    setVal("inp-artist", t.artist);
    setVal("inp-album", t.album);
    setVal("inp-album-artist", t.album_artist);
    setVal("inp-year", t.year);
    setVal("inp-track", t.track);
    setVal("inp-genre", t.genre);
    setVal("inp-comment", t.comment);
  } else {
    const common = (key: keyof TrackMetadata) => {
      const first = String(items[0][key] || "");
      return items.every((x) => String(x[key] || "") === first) ? first : "<keep>";
    };
    setVal("inp-title", common("title"));
    setVal("inp-artist", common("artist"));
    setVal("inp-album", common("album"));
    setVal("inp-album-artist", common("album_artist"));
    setVal("inp-year", common("year"));
    setVal("inp-track", "<keep>");
    setVal("inp-genre", common("genre"));
    setVal("inp-comment", common("comment"));
  }

  const firstTrack = items[0];
  const mbArtist = $<HTMLInputElement>("inp-mb-artist");
  const mbAlbum = $<HTMLInputElement>("inp-mb-album");
  if (firstTrack.artist || firstTrack.album) {
    mbArtist.value = firstTrack.artist;
    mbAlbum.value = firstTrack.album;
  } else {
    const parts = firstTrack.path.split(/[/\\]/);
    const folderName = parts.length >= 2 ? parts[parts.length - 2] : "";
    const dashSplit = folderName.split(/\s+-\s+/);
    if (dashSplit.length >= 2) {
      mbArtist.value = dashSplit[0].trim();
      mbAlbum.value = dashSplit.slice(1).join(" - ").replace(/\(\d{4}\)|\[\d{4}\]/g, "").trim();
    } else {
      mbArtist.value = "";
      mbAlbum.value = folderName;
    }
  }

  const preview = $("cover-preview");
  if (firstTrack.cover_base64) {
    preview.innerHTML = `<img src="${firstTrack.cover_base64}" alt="cover" />`;
  } else {
    preview.textContent = "No Cover";
  }

  let techBar = document.getElementById("tech-bar");
  if (!techBar) {
    techBar = document.createElement("div");
    techBar.id = "tech-bar";
    techBar.className = "tech-bar";
    const playerBar = document.querySelector(".player-bar");
    if (playerBar && playerBar.parentNode) {
      playerBar.parentNode.insertBefore(techBar, playerBar);
    }
  }

  const chText = firstTrack.channels === 1 ? "1 (Mono)" : firstTrack.channels === 2 ? "2 (Stereo)" : firstTrack.channels ? `${firstTrack.channels} ch` : "-";
  const bitText = firstTrack.bit_depth ? `${firstTrack.bit_depth}-bit` : "-";
  const srText = firstTrack.sample_rate ? `${firstTrack.sample_rate} Hz` : "-";
  const brText = firstTrack.bitrate ? `${firstTrack.bitrate} kbps` : "-";
  techBar.innerHTML = `
    <span><strong>Format:</strong> ${firstTrack.format} (${firstTrack.codec})</span>
    <span><strong>Sample Rate:</strong> ${srText}</span>
    <span><strong>Bit Depth:</strong> ${bitText}</span>
    <span><strong>Bitrate:</strong> ${brText}</span>
    <span><strong>Channels:</strong> ${chText}</span>
    <span><strong>Size:</strong> ${firstTrack.file_size_mb.toFixed(2)} MB</span>
  `;
}

function previewRename(tr: TrackMetadata, pattern: string) {
  const ext = tr.filename.split(".").pop() || "";
  const stem = pattern
    .replace(/%artist%/g, tr.artist || "Unknown Artist")
    .replace(/%title%/g, tr.title || "Untitled")
    .replace(/%album%/g, tr.album || "Unknown Album")
    .replace(/%albumartist%/g, tr.album_artist || "")
    .replace(/%track%/g, tr.track || "00")
    .replace(/%year%/g, tr.year || "")
    .replace(/%genre%/g, tr.genre || "")
    .replace(/[<>:"/\\|?*]/g, "_");
  return `${stem}.${ext}`;
}

function renderRenamePreview() {
  const box = $("rename-preview");
  const pattern = $<HTMLInputElement>("inp-rename-pattern").value;
  const sel = Array.from(selectedIndices).map((i) => tracks[i]).filter(Boolean);
  if (sel.length === 0) {
    box.innerHTML = "Select tracks in table to preview";
    return;
  }
  box.innerHTML = sel
    .map(
      (tr) =>
        `<div class="preview-item"><div style="color:var(--text-muted)">${tr.filename}</div><div style="color:var(--success)">➔ ${previewRename(tr, pattern)}</div></div>`
    )
    .join("");
}

const RENAME_PRESETS_KEY = "audiometapad_rename_presets";
const DEFAULT_PRESETS = [
  "%track%. %title%",
  "%track%. %artist% - %title%",
  "%artist% - %title%"
];

function setupRenamePresets() {
  const select = $<HTMLSelectElement>("sel-rename-preset");
  const input = $<HTMLInputElement>("inp-rename-pattern");
  const btnSave = $("btn-save-preset");
  const btnDel = $("btn-del-preset");

  let presets: string[] = [...DEFAULT_PRESETS];
  try {
    const raw = localStorage.getItem(RENAME_PRESETS_KEY);
    if (raw) {
      const parsed = JSON.parse(raw);
      if (Array.isArray(parsed) && parsed.length > 0) presets = parsed;
    } else {
      localStorage.setItem(RENAME_PRESETS_KEY, JSON.stringify(presets));
    }
  } catch {}

  const refreshDropdown = (activeVal?: string) => {
    select.innerHTML = "";
    presets.forEach((p) => {
      const opt = document.createElement("option");
      opt.value = p;
      opt.textContent = p;
      select.appendChild(opt);
    });
    if (activeVal && presets.includes(activeVal)) {
      select.value = activeVal;
    }
  };

  refreshDropdown(input.value);

  select.addEventListener("change", () => {
    input.value = select.value;
    renderRenamePreview();
  });

  btnSave.addEventListener("click", () => {
    const val = input.value.trim();
    if (!val) return;
    if (!presets.includes(val)) {
      presets.push(val);
      localStorage.setItem(RENAME_PRESETS_KEY, JSON.stringify(presets));
      refreshDropdown(val);
      setStatus(`Saved rename preset: ${val}`);
    } else {
      setStatus("Preset already exists.");
    }
  });

  btnDel.addEventListener("click", () => {
    if (presets.length <= 1) {
      setStatus("At least one preset must remain.");
      return;
    }
    const current = select.value;
    presets = presets.filter((p) => p !== current);
    localStorage.setItem(RENAME_PRESETS_KEY, JSON.stringify(presets));
    refreshDropdown();
    input.value = select.value;
    renderRenamePreview();
    setStatus(`Deleted preset: ${current}`);
  });
}

function buildPatternRegex(pattern: string): RegExp {
  const regexStr = pattern
    .replace(/[.*+?^${}()|[\]\\]/g, "\\$&")
    .replace(/\s+/g, "\\s*")
    .replace(/%artist%/g, "(?<artist>.+?)")
    .replace(/%title%/g, "(?<title>.+?)")
    .replace(/%album%/g, "(?<album>.+?)")
    .replace(/%track%/g, "(?<track>\\d+)")
    .replace(/%year%/g, "(?<year>\\d{4})");
  return new RegExp(`^${regexStr}$`, "i");
}

function applyTxtTracklist(rawText: string) {
  const lines = rawText
    .split(/\r?\n/)
    .map((l) => l.trim())
    .filter((l) => l.length > 0);

  if (lines.length === 0) {
    setStatus("The selected .txt file is empty.");
    return;
  }

  const pattern = $<HTMLInputElement>("inp-txt-pattern").value.trim();
  const regex = buildPatternRegex(pattern);
  const sortedSel = Array.from(selectedIndices).sort((a, b) => a - b);
  let matched = 0;

  sortedSel.forEach((trackIdx, i) => {
    if (i >= lines.length) return;
    const line = lines[i];
    const tr = tracks[trackIdx];
    const m = line.match(regex);

    if (m && m.groups) {
      if (m.groups.artist) tr.artist = m.groups.artist.trim();
      if (m.groups.title) tr.title = m.groups.title.trim();
      if (m.groups.album) tr.album = m.groups.album.trim();
      if (m.groups.track) tr.track = m.groups.track.padStart(2, "0");
      if (m.groups.year) tr.year = m.groups.year;
      modifiedPaths.add(tr.path);
      matched++;
    }
  });

  syncFormWithSelection();
  renderTable();
  setStatus(`Imported ${matched}/${sortedSel.length} tracks from .txt. Click Save Changes!`);
}

async function searchMusicBrainz() {
  const artist = $<HTMLInputElement>("inp-mb-artist").value.trim();
  const album = $<HTMLInputElement>("inp-mb-album").value.trim();
  const box = $("mb-results");

  if (!artist && !album) {
    setStatus("Enter Artist or Album name first.");
    return;
  }

  const parts: string[] = [];
  if (artist) parts.push(`artist:"${artist}"`);
  if (album) parts.push(`release:"${album}"`);
  const query = encodeURIComponent(parts.join(" AND "));

  setStatus("Searching MusicBrainz...");
  box.innerHTML = "Searching...";

  try {
   const mbSearchUrl = "https://musicbrainz.org/ws/2/release/?query=" + query + "&fmt=json&limit=12";
   const res = await fetch(mbSearchUrl, {
   headers: { "User-Agent": "AudioMetaPad/0.1.0 (https://github.com)" }
   });
    const data = await res.json();
    const releases = data.releases || [];

    if (releases.length === 0) {
      box.innerHTML = "No releases found. Try simpler search terms.";
      setStatus("MusicBrainz: 0 releases found.");
      return;
    }

    box.innerHTML = "";
    releases.forEach((rel: any) => {
      const relArtist = rel["artist-credit"]?.[0]?.name || artist || "Unknown";
      const relDate = (rel.date || "").slice(0, 4);
      const relCountry = rel.country || "";
      const trackCount = rel["track-count"] || "?";

      const item = document.createElement("div");
      item.className = "preview-item";
      item.style.cursor = "pointer";
      item.innerHTML = `
        <div style="font-weight:bold;color:var(--accent);">${rel.title}</div>
        <div style="color:var(--text-muted);">${relArtist} ${relDate ? `(${relDate})` : ""} • ${relCountry} • ${trackCount} tracks</div>
      `;
      item.addEventListener("click", () => applyMusicBrainzRelease(rel.id));
      box.appendChild(item);
    });
    setStatus(`Found ${releases.length} release(s). Click one to apply.`);
  } catch (err) {
    box.innerHTML = "Search failed. Check internet connection.";
    setStatus(`MusicBrainz Error: ${err}`);
  }
}

async function applyMusicBrainzRelease(releaseId: string) {
  const sortedSel = Array.from(selectedIndices).sort((a, b) => a - b);
  if (sortedSel.length === 0) return;

  setStatus("Fetching tracklist from MusicBrainz...");
  try {
   const mbRelUrl = "https://musicbrainz.org/ws/2/release/" + releaseId + "?inc=recordings+artist-credits&fmt=json";
   const res = await fetch(mbRelUrl, {
   headers: { "User-Agent": "AudioMetaPad/0.1.0 (https://github.com)" }
   });
    const rel = await res.json();

    const albumTitle = rel.title || "";
    const albumArtist = rel["artist-credit"]?.map((c: any) => c.name + (c.joinphrase || "")).join("") || "";
    const year = (rel.date || "").slice(0, 4);

    const mbTracks: any[] = [];
    (rel.media || []).forEach((m: any) => {
      (m.tracks || []).forEach((t: any) => mbTracks.push(t));
    });

    let applied = 0;
    sortedSel.forEach((trackIdx, i) => {
      if (i >= mbTracks.length) return;
      const mb = mbTracks[i];
      const tr = tracks[trackIdx];
      const trArtist = mb["artist-credit"]?.map((c: any) => c.name + (c.joinphrase || "")).join("") || albumArtist;

      if (mb.title) tr.title = mb.title;
      if (trArtist) tr.artist = trArtist;
      if (albumTitle) tr.album = albumTitle;
      if (albumArtist) tr.album_artist = albumArtist;
      if (year) tr.year = year;
      tr.track = String(mb.position || i + 1).padStart(2, "0");

      modifiedPaths.add(tr.path);
      applied++;
    });

    if ($<HTMLInputElement>("chk-mb-cover").checked) {
      setStatus("Checking Cover Art Archive...");
      try {
        const covBase = "https:" + "https://coverartarchive.org";
        const covUrl = covBase + releaseId + "/front-500";
        const covRes = await fetch(covUrl);
        if (covRes.ok) {
          const buf = await covRes.arrayBuffer();
          const isPng = (covRes.headers.get("content-type") || "").includes("png");
          const savedCover = await invoke<string>("save_temp_cover", {
            bytes: Array.from(new Uint8Array(buf)),
            isPng
          });
          newCoverPath = savedCover;
          removeCover = false;
          $("cover-preview").innerHTML = `<img src="${convertFileSrc(savedCover)}?t=${Date.now()}" alt="cover" />`;
        }
      } catch {}
    }

    updateSelectionStyles();
    renderTable();
    setStatus(`Applied ${applied}/${sortedSel.length} tracks from MusicBrainz. Click Save Changes!`);
  } catch (err) {
    setStatus(`MusicBrainz Fetch Error: ${err}`);
  }
}

async function loadFolder(folderPath: string) {
  try {
    setStatus("Scanning folder...");
    const recursive = $<HTMLInputElement>("chk-recursive").checked;
    tracks = await invoke<TrackMetadata[]>("scan_folder", { folderPath, recursive });
    modifiedPaths.clear();
    selectedIndices.clear();
    renderTable();
    setStatus(`Loaded ${tracks.length} tracks`);
    const renamePattern = $<HTMLInputElement>("inp-rename-pattern").value;
    invoke("save_config", {
      config: { last_folder: folderPath, dark_mode: darkMode, rename_pattern: renamePattern },
    }).catch(() => {});
  } catch (err) {
    setStatus(`Error: ${err}`);
  }
}

async function playTrack(tr: TrackMetadata) {
  const audio = $<HTMLAudioElement>("audio-player");
  const ext = tr.format.toUpperCase();
  const needsDecode = ["DSF", "APE", "ALAC", "WV", "AIFF", "AIF", "TTA", "MLP", "THD"].includes(ext) || tr.codec === "ALAC";

  ($("btn-play") as HTMLButtonElement).disabled = false;
  $("player-info").textContent = `${tr.artist || "Unknown"} - ${tr.title || tr.filename}`;

  try {
    let playPath = tr.path;
    if (needsDecode) {
      setStatus(`Decoding ${tr.format} (${tr.codec}) for preview...`);
      playPath = await invoke<string>("prepare_audio_preview", { path: tr.path });
    }
    const url = convertFileSrc(playPath) + (needsDecode ? `?t=${Date.now()}` : "");
    audio.src = url;
    audio.volume = Number($<HTMLInputElement>("vol-slider").value);
    await audio.play();
    $("btn-play").textContent = "⏸ Pause";
    if (needsDecode) setStatus(`Playing ${tr.filename}`);
  } catch {
    try {
      setStatus(`Decoding ${tr.format} via Symphonia...`);
      const decodedPath = await invoke<string>("prepare_audio_preview", { path: tr.path });
      audio.src = `${convertFileSrc(decodedPath)}?t=${Date.now()}`;
      audio.volume = Number($<HTMLInputElement>("vol-slider").value);
      await audio.play();
      $("btn-play").textContent = "⏸ Pause";
      setStatus(`Playing ${tr.filename}`);
    } catch {
      setStatus(`Built-in player does not support ${tr.format} playback`);
    }
  }
}

window.addEventListener("DOMContentLoaded", () => {
    document.querySelectorAll(".tab").forEach((btn) => {
    btn.addEventListener("click", () => {
      document.querySelectorAll(".tab").forEach((t) => t.classList.remove("active"));
      btn.classList.add("active");
      const target = btn.getAttribute("data-tab");
      ["edit", "rename", "parse", "batch", "online", "cover"].forEach((id) => {
        $(`tab-${id}`).style.display = id === target ? "flex" : "none";
      });
      const isCover = target === "cover";
      document.querySelector(".workspace")?.classList.toggle("cover-mode", isCover);
      $("tracks-table-container").style.display = isCover ? "none" : "block";
      $("cover-editor-container").style.display = isCover ? "flex" : "none";
    });
  });



  $("btn-theme").addEventListener("click", () => {
    darkMode = !darkMode;
    $("app").classList.toggle("light-theme", !darkMode);
    $("btn-theme").textContent = darkMode ? "☀️ Light" : "🌙 Dark";
  });

  $("btn-open").addEventListener("click", async () => {
    const selected = await open({ directory: true, multiple: false });
    if (selected && typeof selected === "string") loadFolder(selected);
  });

  $("btn-select-all").addEventListener("click", () => {
    tracks.forEach((_, i) => selectedIndices.add(i));
    syncFormWithSelection();
    updateSelectionStyles();
  });

  $("btn-apply").addEventListener("click", () => {
    const getVal = (id: string) => $<HTMLInputElement>(id).value;
    selectedIndices.forEach((idx) => {
      const tr = tracks[idx];
      if (getVal("inp-title") !== "<keep>") tr.title = getVal("inp-title");
      if (getVal("inp-artist") !== "<keep>") tr.artist = getVal("inp-artist");
      if (getVal("inp-album") !== "<keep>") tr.album = getVal("inp-album");
      if (getVal("inp-album-artist") !== "<keep>") tr.album_artist = getVal("inp-album-artist");
      if (getVal("inp-year") !== "<keep>") tr.year = getVal("inp-year");
      if (getVal("inp-track") !== "<keep>") tr.track = getVal("inp-track");
      if (getVal("inp-genre") !== "<keep>") tr.genre = getVal("inp-genre");
      if (getVal("inp-comment") !== "<keep>") tr.comment = getVal("inp-comment");
      modifiedPaths.add(tr.path);
    });
    renderTable();
    setStatus(`Applied edits to ${selectedIndices.size} track(s). Press Ctrl+S or Save.`);
  });

  $("btn-autonum").addEventListener("click", () => {
    const sorted = Array.from(selectedIndices).sort((a, b) => a - b);
    sorted.forEach((idx, i) => {
      tracks[idx].track = String(i + 1).padStart(2, "0");
      modifiedPaths.add(tracks[idx].path);
    });
    renderTable();
  });

  $("btn-pick-cover").addEventListener("click", async () => {
    const file = await open({
      multiple: false,
      filters: [{ name: "Images", extensions: ["jpg", "jpeg", "png"] }],
    });
    if (file && typeof file === "string") {
      newCoverPath = file;
      removeCover = false;
      const imgUrl = convertFileSrc(file);
      $("cover-preview").innerHTML = `<img src="${imgUrl}" alt="cover" />`;
      selectedIndices.forEach((idx) => modifiedPaths.add(tracks[idx].path));
      updateUIButtons();
    }
  });

  $("btn-remove-cover").addEventListener("click", () => {
    removeCover = true;
    newCoverPath = null;
    $("cover-preview").textContent = "Removed";
    selectedIndices.forEach((idx) => modifiedPaths.add(tracks[idx].path));
    updateUIButtons();
  });

  $("btn-save").addEventListener("click", async () => {
    const toSave = tracks.filter((t) => modifiedPaths.has(t.path));
    if (toSave.length === 0) return;
    try {
      setStatus(`Saving ${toSave.length} file(s)...`);
      const savedList = await invoke<TrackMetadata[]>("save_tracks", {
        tracks: toSave,
        newCoverPath,
        removeCover,
      });
      const map = new Map(savedList.map((s) => [s.path, s]));
      tracks = tracks.map((t) => map.get(t.path) || t);
      modifiedPaths.clear();
      newCoverPath = null;
      removeCover = false;
      syncFormWithSelection();
      renderTable();
      setStatus(`Successfully saved ${savedList.length} file(s)!`);
    } catch (err) {
      setStatus(`Save Error: ${err}`);
    }
  });


  setupRenamePresets();
  $("inp-rename-pattern").addEventListener("input", renderRenamePreview);
  $("btn-do-rename").addEventListener("click", async () => {
    const selectedTracks = Array.from(selectedIndices).map((i) => tracks[i]);
    const pattern = $<HTMLInputElement>("inp-rename-pattern").value;
    try {
      const renamed = await invoke<TrackMetadata[]>("rename_tracks", { tracks: selectedTracks, pattern });
      const oldToNew = new Map(selectedTracks.map((old, i) => [old.path, renamed[i]]));
      tracks = tracks.map((t) => oldToNew.get(t.path) || t);
      renderTable();
      setStatus(`Renamed ${renamed.length} file(s).`);
    } catch (err) {
      setStatus(`Rename Error: ${err}`);
    }
  });

  $("btn-do-parse").addEventListener("click", () => {
    const pattern = $<HTMLInputElement>("inp-parse-pattern").value;
    const regex = buildPatternRegex(pattern);
    let matched = 0;

    selectedIndices.forEach((idx) => {
      const tr = tracks[idx];
      const stem = tr.filename.replace(/\.[^/.]+$/, "");
      const m = stem.match(regex);
      if (m && m.groups) {
        if (m.groups.artist) tr.artist = m.groups.artist.trim();
        if (m.groups.title) tr.title = m.groups.title.trim();
        if (m.groups.album) tr.album = m.groups.album.trim();
        if (m.groups.track) tr.track = m.groups.track.padStart(2, "0");
        if (m.groups.year) tr.year = m.groups.year;
        modifiedPaths.add(tr.path);
        matched++;
      }
    });
    renderTable();
    setStatus(`Parsed tags for ${matched}/${selectedIndices.size} track(s).`);
  });

  $("btn-import-txt").addEventListener("click", () => {
    const picker = document.createElement("input");
    picker.type = "file";
    picker.accept = ".txt,text/plain";
    picker.onchange = async () => {
      const file = picker.files?.[0];
      if (!file) return;
      const text = await file.text();
      applyTxtTracklist(text);
    };
    picker.click();
  });


  $("btn-export-txt").addEventListener("click", async () => {
    const listToExport =
      selectedIndices.size > 0
        ? Array.from(selectedIndices).sort((a, b) => a - b).map((i) => tracks[i])
        : tracks;

    if (listToExport.length === 0) return;

    const pattern = $<HTMLInputElement>("inp-txt-pattern").value.trim() || "%track%. %artist% - %title%";
    const lines = listToExport.map((tr, i) =>
      pattern
        .replace(/%artist%/g, tr.artist || "Unknown Artist")
        .replace(/%title%/g, tr.title || tr.filename)
        .replace(/%album%/g, tr.album || "Unknown Album")
        .replace(/%albumartist%/g, tr.album_artist || "")
        .replace(/%track%/g, tr.track || String(i + 1).padStart(2, "0"))
        .replace(/%year%/g, tr.year || "")
        .replace(/%genre%/g, tr.genre || "")
    );

    try {
      const filePath = await save({
        defaultPath: "tracklist.txt",
        filters: [{ name: "Text File", extensions: ["txt"] }],
      });

      if (!filePath) return;

      await invoke("save_text_file", {
        path: filePath,
        content: lines.join("\n"),
      });

      setStatus(`Exported ${listToExport.length} track(s) to ${filePath}`);
    } catch (err) {
      setStatus(`Export Error: ${err}`);
    }
  });


  getVersion().then((v) => {
    $("about-version").textContent = `v${v}`;
  }).catch(() => {});

  $("btn-about").addEventListener("click", () => {
    $("about-modal").style.display = "flex";
  });

  $("btn-close-about").addEventListener("click", () => {
    $("about-modal").style.display = "none";
  });

  $("about-modal").addEventListener("click", (e) => {
    if (e.target === $("about-modal")) {
      $("about-modal").style.display = "none";
    }
  });


  $("btn-mb-search").addEventListener("click", searchMusicBrainz);

  const applyCase = (mode: "title" | "upper" | "lower") => {
    const field = $<HTMLSelectElement>("sel-batch-field").value as keyof TrackMetadata;
    selectedIndices.forEach((idx) => {
      const tr = tracks[idx];
      const val = String(tr[field] || "");
      let nextVal = val;
      if (mode === "upper") nextVal = val.toUpperCase();
      if (mode === "lower") nextVal = val.toLowerCase();
      if (mode === "title") {
        nextVal = val.replace(/\w\S*/g, (w) => w.charAt(0).toUpperCase() + w.slice(1).toLowerCase());
      }
      (tr[field] as string) = nextVal;
      modifiedPaths.add(tr.path);
    });
    renderTable();
  };

  $("btn-case-title").addEventListener("click", () => applyCase("title"));
  $("btn-case-upper").addEventListener("click", () => applyCase("upper"));
  $("btn-case-lower").addEventListener("click", () => applyCase("lower"));

  $("btn-do-replace").addEventListener("click", () => {
    const find = $<HTMLInputElement>("inp-find").value;
    const replace = $<HTMLInputElement>("inp-replace").value;
    if (!find) return;
    const field = $<HTMLSelectElement>("sel-batch-field").value as keyof TrackMetadata;
    selectedIndices.forEach((idx) => {
      const tr = tracks[idx];
      const val = String(tr[field] || "");
      (tr[field] as string) = val.split(find).join(replace);
      modifiedPaths.add(tr.path);
    });
    renderTable();
  });

  const audio = $<HTMLAudioElement>("audio-player");
  $("btn-play").addEventListener("click", () => {
    if (audio.paused) { audio.play(); $("btn-play").textContent = "⏸ Pause"; }
    else { audio.pause(); $("btn-play").textContent = "▶️ Play"; }
  });

  audio.addEventListener("timeupdate", () => {
    $("time-current").textContent = formatTime(audio.currentTime);
    $("time-total").textContent = formatTime(audio.duration);
    $<HTMLInputElement>("seek-slider").max = String(audio.duration || 100);
    $<HTMLInputElement>("seek-slider").value = String(audio.currentTime);
  });

  $("seek-slider").addEventListener("input", (e) => {
    audio.currentTime = Number((e.target as HTMLInputElement).value);
  });

  $("vol-slider").addEventListener("input", (e) => {
    audio.volume = Number((e.target as HTMLInputElement).value);
  });

  window.addEventListener("keydown", (e) => {
    const isCtrlOrCmd = e.ctrlKey || e.metaKey;

    if (isCtrlOrCmd && e.key.toLowerCase() === "s") {
      e.preventDefault();
      if (modifiedPaths.size > 0) $("btn-save").click();
    }

    if (isCtrlOrCmd && e.key.toLowerCase() === "a") {
      const activeTag = document.activeElement?.tagName.toLowerCase();
      if (activeTag === "input" || activeTag === "textarea") return;
      e.preventDefault();
      if (tracks.length > 0) {
        tracks.forEach((_, i) => selectedIndices.add(i));
        syncFormWithSelection();
        updateSelectionStyles();
      }
    }

    if (e.key === "Escape") {
      const activeTag = document.activeElement?.tagName.toLowerCase();
      if (activeTag !== "input" && activeTag !== "textarea" && selectedIndices.size > 0) {
        selectedIndices.clear();
        lastClickedIdx = null;
        updateSelectionStyles();
      }
    }
  });

  const appWin = getCurrentWebviewWindow();
  appWin.onDragDropEvent(async (event) => {
    if (event.payload.type === "over") $("app").classList.add("drag-over");
    else if (event.payload.type === "leave") $("app").classList.remove("drag-over");
    else if (event.payload.type === "drop") {
      $("app").classList.remove("drag-over");
      const droppedPaths = event.payload.paths;
            if (droppedPaths && droppedPaths.length > 0) {
        const isCoverTab = $("cover-editor-container").style.display === "flex";
        const firstExt = droppedPaths[0].split(".").pop()?.toLowerCase() || "";
        const imgExts = ["jpg", "jpeg", "png", "gif", "bmp", "jp2", "j2k"];
        if (isCoverTab && imgExts.includes(firstExt)) {
          await loadImageFileIntoEditor(droppedPaths[0], setStatus);
          return;
        }
 try {
          setStatus("Loading dropped files/folders...");
          const recursive = $<HTMLInputElement>("chk-recursive").checked;
          const added = await invoke<TrackMetadata[]>("scan_paths", { paths: droppedPaths, recursive });
          const existing = new Set(tracks.map((t) => t.path));
          const uniqueAdded = added.filter((t) => !existing.has(t.path));
          tracks = [...tracks, ...uniqueAdded];
          renderTable();
          setStatus(`Added ${uniqueAdded.length} track(s) via Drag & Drop.`);
        } catch (err) {
          setStatus(`Drop Error: ${err}`);
        }
      }
    }
  });
  initCoverEditor({
    setStatus,
    getSelectedTrackCover: () => {
      const firstIdx = Array.from(selectedIndices)[0];
      return firstIdx !== undefined ? tracks[firstIdx]?.cover_base64 || null : null;
    },
    applyCoverToSelectedTracks: async (base64Image: string) => {
      if (selectedIndices.size === 0) {
        setStatus("Select at least one track in the table first.");
        return;
      }
      try {
        const isPng = base64Image.startsWith("data:image/png");
        const cleanB64 = base64Image.split(",")[1];
        const binStr = atob(cleanB64);
        const bytes = new Uint8Array(binStr.length);
        for (let i = 0; i < binStr.length; i++) bytes[i] = binStr.charCodeAt(i);

        const savedPath = await invoke<string>("save_temp_cover", {
          bytes: Array.from(bytes),
          isPng: isPng,
        });

        newCoverPath = savedPath;
        removeCover = false;
        $("cover-preview").innerHTML = `<img src="${convertFileSrc(savedPath)}?t=${Date.now()}" alt="cover" />`;
        selectedIndices.forEach((idx) => modifiedPaths.add(tracks[idx].path));
        updateUIButtons();
        setStatus(`Edited cover assigned to ${selectedIndices.size} track(s). Click Save Changes!`);
      } catch (err) {
        setStatus(`Apply Cover Error: ${err}`);
      }
    },
  });

  invoke<AppConfig>("load_config").then((cfg) => {
    darkMode = cfg.dark_mode;
    $("app").classList.toggle("light-theme", !darkMode);
    $("btn-theme").textContent = darkMode ? "☀️ Light" : "🌙 Dark";
    if (cfg.rename_pattern) $<HTMLInputElement>("inp-rename-pattern").value = cfg.rename_pattern;
    if (cfg.last_folder) loadFolder(cfg.last_folder);
  }).catch(() => {});
});
