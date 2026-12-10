// SPDX-License-Identifier: MIT
(() => {
  const MAX_IMAGES = 6;
  const MAX_IMAGE_BYTES = 2 * 1024 * 1024;
  const EDGE_STEPS = [1920, 1280, 960, 640];

  function filenameFromUrl(rawUrl) {
    if (!rawUrl || typeof rawUrl !== "string") return null;
    if (rawUrl.startsWith("data:") || rawUrl.startsWith("blob:")) return null;
    try {
      const parsed = new URL(rawUrl, location.href);
      const segment = parsed.pathname.split("/").filter(Boolean).pop();
      return segment ? decodeURIComponent(segment).slice(0, 128) : null;
    } catch {
      return null;
    }
  }

  function labelForImage(img, fallbackUrl) {
    const alt = img && typeof img.alt === "string" ? img.alt.trim() : "";
    if (alt) return alt.slice(0, 128);
    const title = img && typeof img.title === "string" ? img.title.trim() : "";
    if (title) return title.slice(0, 128);
    return filenameFromUrl((img && (img.currentSrc || img.src)) || fallbackUrl);
  }

  function isRenderedImage(img) {
    if (!img || !img.complete || img.naturalWidth <= 0 || img.naturalHeight <= 0) {
      return false;
    }
    const style = window.getComputedStyle(img);
    if (!style || style.display === "none" || style.visibility === "hidden" || style.opacity === "0") {
      return false;
    }
    const rect = img.getBoundingClientRect();
    return rect.width > 0 && rect.height > 0;
  }

  function encodeImageViaCanvas(img) {
    const natW = img.naturalWidth;
    const natH = img.naturalHeight;
    const longest = Math.max(natW, natH);
    for (const maxEdge of EDGE_STEPS) {
      const scale = longest > maxEdge ? maxEdge / longest : 1;
      const w = Math.max(1, Math.round(natW * scale));
      const h = Math.max(1, Math.round(natH * scale));
      const canvas = document.createElement("canvas");
      canvas.width = w;
      canvas.height = h;
      const ctx = canvas.getContext("2d");
      if (!ctx) return null;
      ctx.drawImage(img, 0, 0, w, h);
      const dataUrl = canvas.toDataURL("image/png");
      const prefix = "data:image/png;base64,";
      if (!dataUrl.startsWith(prefix)) return null;
      const b64 = dataUrl.slice(prefix.length);
      const approxBytes = Math.floor((b64.length * 3) / 4);
      if (approxBytes <= MAX_IMAGE_BYTES) {
        return b64;
      }
    }
    return null;
  }

  function extractImageItem(img) {
    const src = img.currentSrc || img.src || "";
    const label = labelForImage(img, src);
    try {
      const b64 = encodeImageViaCanvas(img);
      if (b64) {
        return {
          kind: "data",
          mime_type: "image/png",
          data_base64: b64,
          label,
        };
      }
    } catch {
    }
    if (src) {
      return { kind: "url", url: src, label };
    }
    return null;
  }

  function selectedInputText() {
    const active = document.activeElement;
    if (!active) return "";
    const tag = active.tagName;
    if (tag === "TEXTAREA" || (tag === "INPUT" && typeof active.selectionStart === "number")) {
      const start = active.selectionStart;
      const end = active.selectionEnd;
      if (typeof start === "number" && typeof end === "number" && end > start) {
        return String(active.value || "").slice(start, end);
      }
    }
    return "";
  }

  function collectSelectedImages(selection) {
    const found = [];
    const seen = new Set();
    if (!selection || selection.rangeCount === 0 || selection.isCollapsed) {
      return found;
    }
    for (let i = 0; i < selection.rangeCount; i++) {
      const range = selection.getRangeAt(i);
      const container = range.commonAncestorContainer;
      const root =
        container.nodeType === Node.ELEMENT_NODE ? container : container.parentElement;
      if (!root) continue;

      const candidates = [];
      if (root.tagName === "IMG") {
        candidates.push(root);
      }
      if (typeof root.querySelectorAll === "function") {
        for (const el of root.querySelectorAll("img")) {
          candidates.push(el);
        }
      }
      for (const img of candidates) {
        if (seen.has(img)) continue;
        let intersects = false;
        try {
          intersects = range.intersectsNode(img);
        } catch {
          intersects = false;
        }
        if (!intersects || !isRenderedImage(img)) continue;
        seen.add(img);
        found.push(img);
      }
    }
    return found;
  }

  function findHoveredImageBySrc(srcUrl) {
    if (!srcUrl || typeof document.querySelectorAll !== "function") return null;
    try {
      for (const img of document.querySelectorAll("img:hover")) {
        if (!isRenderedImage(img)) continue;
        if (img.currentSrc === srcUrl || img.src === srcUrl) {
          return img;
        }
      }
    } catch {
    }
    return null;
  }

  function findImageBySrc(srcUrl) {
    const hovered = findHoveredImageBySrc(srcUrl);
    if (hovered) return hovered;
    if (!srcUrl) return null;
    for (const img of document.querySelectorAll("img")) {
      if (!isRenderedImage(img)) continue;
      if (img.currentSrc === srcUrl || img.src === srcUrl) {
        return img;
      }
    }
    return null;
  }

  function extractClickedImageOnly(clickedSrcUrl, matchedImg) {
    const matched = matchedImg || findImageBySrc(clickedSrcUrl);
    if (matched) {
      const item = extractImageItem(matched);
      return item ? [item] : [];
    }
    return [
      {
        kind: "url",
        url: clickedSrcUrl,
        label: filenameFromUrl(clickedSrcUrl),
      },
    ];
  }

  globalThis.__crowbarQuoteExtract = function crowbarQuoteExtract(clickedSrcUrl) {
    const selection = window.getSelection();
    const selectedImages = collectSelectedImages(selection);

    if (clickedSrcUrl) {
      const hovered = findHoveredImageBySrc(clickedSrcUrl);
      const clickedInSelection = hovered
        ? selectedImages.find((img) => img === hovered)
        : selectedImages.find(
            (img) => img.currentSrc === clickedSrcUrl || img.src === clickedSrcUrl,
          );
      if (!clickedInSelection) {
        return {
          text: "",
          images: extractClickedImageOnly(clickedSrcUrl, hovered),
          title: document.title || "",
          url: location.href || "",
        };
      }
      const ordered = [
        clickedInSelection,
        ...selectedImages.filter((img) => img !== clickedInSelection),
      ].slice(0, MAX_IMAGES);
      const images = [];
      for (const img of ordered) {
        const item = extractImageItem(img);
        if (item) images.push(item);
      }
      const text = (selection ? selection.toString() : "") || selectedInputText();
      return {
        text,
        images,
        title: document.title || "",
        url: location.href || "",
      };
    }

    const text = (selection ? selection.toString() : "") || selectedInputText();
    const images = [];
    for (const img of selectedImages.slice(0, MAX_IMAGES)) {
      const item = extractImageItem(img);
      if (item) images.push(item);
    }

    return {
      text,
      images,
      title: document.title || "",
      url: location.href || "",
    };
  };
})();
