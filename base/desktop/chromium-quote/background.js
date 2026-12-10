// SPDX-License-Identifier: MIT
const MENU_ID = "crowbaros-quote";
const NATIVE_HOST = "com.crowbaros.quote";
const MAX_IMAGES = 6;
const MAX_IMAGE_BYTES = 2 * 1024 * 1024;
const MAX_FETCH_BYTES = 16 * 1024 * 1024;
const MAX_DECODE_EDGE = 8192;
const FETCH_TIMEOUT_MS = 4000;
const MAX_TEXT_BYTES = 64 * 1024;
const EDGE_STEPS = [1920, 1280, 960, 640];

function detectBrowserApp() {
  const brands = globalThis.navigator && navigator.userAgentData && navigator.userAgentData.brands;
  if (Array.isArray(brands) && brands.some((b) => /google chrome/i.test(String(b.brand || "")))) {
    return "google-chrome";
  }
  return "chromium";
}

function registerMenu() {
  chrome.contextMenus.removeAll(() => {
    void chrome.runtime.lastError;
    chrome.contextMenus.create(
      {
        id: MENU_ID,
        title: "Quote",
        contexts: ["selection", "image"],
      },
      () => {
        void chrome.runtime.lastError;
      },
    );
  });
}

chrome.runtime.onInstalled.addListener(registerMenu);
chrome.runtime.onStartup.addListener(registerMenu);

let badgeClearTimer = null;

function flashErrorBadge(message) {
  console.warn("CrowbarOS Quote:", message);
  if (!chrome.action) return;
  try {
    if (badgeClearTimer !== null) {
      clearTimeout(badgeClearTimer);
    }
    chrome.action.setBadgeBackgroundColor({ color: "#c93b3b" });
    chrome.action.setBadgeText({ text: "!" });
    chrome.action.setTitle({ title: `CrowbarOS Quote: ${message}` });
    badgeClearTimer = setTimeout(() => {
      badgeClearTimer = null;
      try {
        chrome.action.setBadgeText({ text: "" });
        chrome.action.setTitle({ title: "CrowbarOS Quote" });
      } catch {
      }
    }, 3000);
  } catch {
  }
}

function filenameFromUrl(rawUrl) {
  if (!rawUrl || typeof rawUrl !== "string") return null;
  if (rawUrl.startsWith("data:") || rawUrl.startsWith("blob:")) return null;
  try {
    const parsed = new URL(rawUrl);
    const segment = parsed.pathname.split("/").filter(Boolean).pop();
    return segment ? decodeURIComponent(segment).slice(0, 128) : null;
  } catch {
    return null;
  }
}

function truncateUtf8(text, maxBytes) {
  const encoder = new TextEncoder();
  const bytes = encoder.encode(text);
  if (bytes.length <= maxBytes) return text;
  let end = maxBytes;
  while (end > 0 && (bytes[end] & 0xc0) === 0x80) {
    end -= 1;
  }
  return new TextDecoder("utf-8").decode(bytes.subarray(0, end));
}

function bytesToBase64(bytes) {
  const chunk = 0x8000;
  let binary = "";
  for (let i = 0; i < bytes.length; i += chunk) {
    binary += String.fromCharCode(...bytes.subarray(i, i + chunk));
  }
  return btoa(binary);
}

async function readBoundedResponseBlob(response) {
  const contentLength = Number(response.headers.get("content-length") || "0");
  if (Number.isFinite(contentLength) && contentLength > MAX_FETCH_BYTES) {
    return null;
  }
  if (!response.body || typeof response.body.getReader !== "function") {
    const blob = await response.blob();
    return blob.size > 0 && blob.size <= MAX_FETCH_BYTES ? blob : null;
  }
  const reader = response.body.getReader();
  const chunks = [];
  let total = 0;
  try {
    while (true) {
      const { done, value } = await reader.read();
      if (done) break;
      if (!value) continue;
      total += value.byteLength;
      if (total > MAX_FETCH_BYTES) {
        await reader.cancel();
        return null;
      }
      chunks.push(value);
    }
  } finally {
    reader.releaseLock();
  }
  if (total === 0) return null;
  return new Blob(chunks, { type: response.headers.get("content-type") || "application/octet-stream" });
}

async function fetchAndNormalizeImage(url, label) {
  try {
    const signal =
      typeof AbortSignal !== "undefined" && typeof AbortSignal.timeout === "function"
        ? AbortSignal.timeout(FETCH_TIMEOUT_MS)
        : undefined;
    const response = await fetch(url, { credentials: "include", signal });
    if (!response.ok) return null;
    const blob = await readBoundedResponseBlob(response);
    if (!blob) return null;
    const bitmap = await createImageBitmap(blob);
    try {
      const longest = Math.max(bitmap.width, bitmap.height);
      if (longest <= 0 || longest > MAX_DECODE_EDGE) return null;
      for (const maxEdge of EDGE_STEPS) {
        const scale = longest > maxEdge ? maxEdge / longest : 1;
        const w = Math.max(1, Math.round(bitmap.width * scale));
        const h = Math.max(1, Math.round(bitmap.height * scale));
        const canvas = new OffscreenCanvas(w, h);
        const ctx = canvas.getContext("2d");
        if (!ctx) return null;
        ctx.drawImage(bitmap, 0, 0, w, h);
        const pngBlob = await canvas.convertToBlob({ type: "image/png" });
        const bytes = new Uint8Array(await pngBlob.arrayBuffer());
        if (bytes.length > 0 && bytes.length <= MAX_IMAGE_BYTES) {
          const out = {
            mime_type: "image/png",
            data_base64: bytesToBase64(bytes),
          };
          if (label) out.label = label;
          return out;
        }
      }
      return null;
    } finally {
      bitmap.close();
    }
  } catch {
    return null;
  }
}

async function extractFromTab(tab, info) {
  const clickedSrc = info.mediaType === "image" ? info.srcUrl || null : null;
  if (tab && typeof tab.id === "number") {
    const target = { tabId: tab.id };
    if (typeof info.frameId === "number" && info.frameId >= 0) {
      target.frameIds = [info.frameId];
    }
    try {
      await chrome.scripting.executeScript({ target, files: ["content.js"] });
      const results = await chrome.scripting.executeScript({
        target,
        func: (src) =>
          typeof globalThis.__crowbarQuoteExtract === "function"
            ? globalThis.__crowbarQuoteExtract(src)
            : null,
        args: [clickedSrc],
      });
      if (results && results[0] && results[0].result) {
        return results[0].result;
      }
    } catch {
    }
  }
  const fallbackImages = clickedSrc
    ? [{ kind: "url", url: clickedSrc, label: filenameFromUrl(clickedSrc) }]
    : [];
  return {
    text: clickedSrc ? "" : info.selectionText || "",
    images: fallbackImages,
    title: (tab && tab.title) || "",
    url: info.pageUrl || (tab && tab.url) || "",
  };
}

chrome.contextMenus.onClicked.addListener(async (info, tab) => {
  if (info.menuItemId !== MENU_ID) return;

  const extracted = await extractFromTab(tab, info);
  const rawText = (extracted.text || (info.mediaType === "image" ? "" : info.selectionText || "")).trim();
  const text = rawText ? truncateUtf8(rawText, MAX_TEXT_BYTES) : "";

  const candidates = (extracted.images || []).slice(0, MAX_IMAGES);
  const resolved = await Promise.all(
    candidates.map(async (item) => {
      if (item.kind === "data" && item.data_base64) {
        const out = {
          mime_type: item.mime_type || "image/png",
          data_base64: item.data_base64,
        };
        if (item.label) out.label = item.label;
        return out;
      }
      if (item.kind === "url" && item.url) {
        return fetchAndNormalizeImage(item.url, item.label);
      }
      return null;
    }),
  );
  const images = resolved.filter(Boolean).slice(0, MAX_IMAGES);

  if (!text && images.length === 0) {
    if (candidates.length > 0) {
      flashErrorBadge("Could not capture image");
    }
    return;
  }

  const metadata = { app: detectBrowserApp() };
  const topFrame = info.frameId === undefined || info.frameId === 0;
  const title = (topFrame && extracted.title) || (tab && tab.title) || extracted.title || "";
  if (title) metadata.title = title;
  const url = info.pageUrl || (topFrame && extracted.url) || (tab && tab.url) || extracted.url || "";
  if (url) metadata.url = url;

  const payload = { op: "submit", metadata };
  if (text) payload.text = text;
  if (images.length > 0) payload.images = images;

  try {
    const reply = await chrome.runtime.sendNativeMessage(NATIVE_HOST, payload);
    if (!reply || reply.ok !== true) {
      flashErrorBadge((reply && reply.error) || "Shell refused quote");
    }
  } catch (err) {
    flashErrorBadge(err && err.message ? err.message : String(err));
  }
});
