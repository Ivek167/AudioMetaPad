import Cropper from "cropperjs";
import { invoke } from "@tauri-apps/api/core";
import { open, save } from "@tauri-apps/plugin-dialog";

export interface CoverEditorCallbacks {
  setStatus: (msg: string) => void;
  getSelectedTrackCover: () => string | null;
  applyCoverToSelectedTracks: (base64Image: string) => Promise<void>;
}

let cropper: Cropper | null = null;
let originalDataUrl: string | null = null;
let currentWidth = 0;
let currentHeight = 0;
let aspectRatio = 1;
let isSourcePng = false;

const $ce = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;

function getUnit(): "px" | "percent" {
  const checked = document.querySelector('input[name="ce-unit"]:checked') as HTMLInputElement;
  return (checked?.value as "px" | "percent") || "px";
}

function updateDimensionsUI(w: number, h: number) {
  currentWidth = Math.round(w);
  currentHeight = Math.round(h);
  aspectRatio = currentHeight > 0 ? currentWidth / currentHeight : 1;

  const unit = getUnit();
  if (unit === "px") {
    $ce<HTMLInputElement>("inp-ce-width").value = String(currentWidth);
    $ce<HTMLInputElement>("inp-ce-height").value = String(currentHeight);
  } else {
    $ce<HTMLInputElement>("inp-ce-width").value = "100";
    $ce<HTMLInputElement>("inp-ce-height").value = "100";
  }

  $ce("ce-dimensions-info").textContent = `Dimensions: ${currentWidth} x ${currentHeight} px`;
}
function setEditorButtonsEnabled(enabled: boolean) {
  [
    "btn-ce-cutout",
    "btn-ce-reset",
    "btn-ce-resize",
    "btn-ce-save-jpg",
    "btn-ce-save-png",
    "btn-ce-apply-track",
  ].forEach((id) => {
    ($ce(id) as HTMLButtonElement).disabled = !enabled;
  });
}

function mountImage(dataUrl: string, isInitial = false) {
  if (isInitial) {
    originalDataUrl = dataUrl;
    isSourcePng = dataUrl.startsWith("data:image/png");
  }
  const imgEl = $ce<HTMLImageElement>("ce-image");
  $ce("ce-placeholder").style.display = "none";
  imgEl.style.display = "block";

  if (cropper) {
    cropper.destroy();
    cropper = null;
  }

  imgEl.onload = () => {
    updateDimensionsUI(imgEl.naturalWidth, imgEl.naturalHeight);
    cropper = new Cropper(imgEl, {
      viewMode: 1,
      autoCropArea: 0.85,
      background: false,
      responsive: true,
    });
    setEditorButtonsEnabled(true);
  };

  imgEl.src = dataUrl;
}

export async function loadImageFileIntoEditor(filePath: string, setStatus: (msg: string) => void) {
  try {
    setStatus("Loading image into Cover Editor...");
    const dataUrl = await invoke<string>("decode_image_for_editor", { path: filePath });
    mountImage(dataUrl, true);
    setStatus("Image loaded into Cover Editor.");
  } catch (err) {
    setStatus(`Image Load Error: ${err}`);
  }
}
function getCurrentImageBase64(): string | null {
  const imgEl = $ce<HTMLImageElement>("ce-image");
  return imgEl && imgEl.src && imgEl.src.startsWith("data:") ? imgEl.src : null;
}

export function initCoverEditor(callbacks: CoverEditorCallbacks) {
  const widthInp = $ce<HTMLInputElement>("inp-ce-width");
  const heightInp = $ce<HTMLInputElement>("inp-ce-height");
  const lockChk = $ce<HTMLInputElement>("chk-ce-ratio");

  // 1. Open Image from Disk
  $ce("btn-ce-open").addEventListener("click", async () => {
    const file = await open({
      multiple: false,
      filters: [
        { name: "Images", extensions: ["jpg", "jpeg", "png", "gif", "bmp", "jp2", "j2k"] },
      ],
    });
    if (file && typeof file === "string") {
      await loadImageFileIntoEditor(file, callbacks.setStatus);
    }
  });

  // 2. Load Cover from Currently Selected Track
  $ce("btn-ce-from-track").addEventListener("click", () => {
    const trackCover = callbacks.getSelectedTrackCover();
    if (!trackCover) {
      callbacks.setStatus("Selected track has no cover image.");
      return;
    }
    mountImage(trackCover, true);
    callbacks.setStatus("Loaded cover from selected track.");
  });

  // 3. Cut Out Selection (Lasso Crop)
  $ce("btn-ce-cutout").addEventListener("click", () => {
    if (!cropper) return;
    const croppedCanvas = cropper.getCroppedCanvas();
    if (!croppedCanvas) return;
    const mime = isSourcePng ? "image/png" : "image/jpeg";
    const dataUrl = croppedCanvas.toDataURL(mime, 0.92);
    mountImage(dataUrl, false);
    callbacks.setStatus("Cropped selection applied.");
  });

  // 4. Reset to Original Loaded Image
  $ce("btn-ce-reset").addEventListener("click", () => {
    if (!originalDataUrl) return;
    mountImage(originalDataUrl, false);
    callbacks.setStatus("Image reset to original.");
  });
  // 5. Resize Inputs & Aspect Ratio Lock
  widthInp.addEventListener("input", () => {
    if (!lockChk.checked) return;
    const val = parseFloat(widthInp.value) || 0;
    if (getUnit() === "percent") {
      heightInp.value = String(val);
    } else {
      heightInp.value = String(Math.max(1, Math.round(val / aspectRatio)));
    }
  });

  heightInp.addEventListener("input", () => {
    if (!lockChk.checked) return;
    const val = parseFloat(heightInp.value) || 0;
    if (getUnit() === "percent") {
      widthInp.value = String(val);
    } else {
      widthInp.value = String(Math.max(1, Math.round(val * aspectRatio)));
    }
  });

  document.querySelectorAll('input[name="ce-unit"]').forEach((radio) => {
    radio.addEventListener("change", () => {
      if (getUnit() === "percent") {
        widthInp.value = "100";
        heightInp.value = "100";
      } else {
        widthInp.value = String(currentWidth || 500);
        heightInp.value = String(currentHeight || 500);
      }
    });
  });

  // 6. Apply Resize
  $ce("btn-ce-resize").addEventListener("click", () => {
    const base64 = getCurrentImageBase64();
    if (!base64) return;

    let targetW = parseFloat(widthInp.value) || currentWidth;
    let targetH = parseFloat(heightInp.value) || currentHeight;

    if (getUnit() === "percent") {
      targetW = Math.round((currentWidth * targetW) / 100);
      targetH = Math.round((currentHeight * targetH) / 100);
    }
    targetW = Math.max(1, Math.round(targetW));
    targetH = Math.max(1, Math.round(targetH));

    const tempImg = new Image();
    tempImg.onload = () => {
      const canvas = document.createElement("canvas");
      canvas.width = targetW;
      canvas.height = targetH;
      const ctx = canvas.getContext("2d");
      if (!ctx) return;
      ctx.imageSmoothingEnabled = true;
      ctx.imageSmoothingQuality = "high";
      ctx.drawImage(tempImg, 0, 0, targetW, targetH);
      const mime = isSourcePng ? "image/png" : "image/jpeg";
      mountImage(canvas.toDataURL(mime, 0.92), false);
      callbacks.setStatus(`Resized to ${targetW} x ${targetH} px.`);
    };
    tempImg.src = base64;
  });

  // 7. Save JPG & Save PNG
  const handleSave = async (isPng: boolean) => {
    const base64 = getCurrentImageBase64();
    if (!base64) return;
    const ext = isPng ? "png" : "jpg";
    const filePath = await save({
      defaultPath: `cover.${ext}`,
      filters: [{ name: ext.toUpperCase(), extensions: [ext] }],
    });
    if (!filePath) return;

    try {
      await invoke("save_edited_image", { base64Data: base64, savePath: filePath, isPng });
      callbacks.setStatus(`Saved image to ${filePath}`);
    } catch (err) {
      callbacks.setStatus(`Save Image Error: ${err}`);
    }
  };

  $ce("btn-ce-save-jpg").addEventListener("click", () => handleSave(false));
  $ce("btn-ce-save-png").addEventListener("click", () => handleSave(true));

  // 8. Apply Directly as Track Cover
  $ce("btn-ce-apply-track").addEventListener("click", async () => {
    const base64 = getCurrentImageBase64();
    if (!base64) return;
    await callbacks.applyCoverToSelectedTracks(base64);
  });
}
