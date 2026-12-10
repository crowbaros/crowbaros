// SPDX-License-Identifier: MIT
const MENU_ID = "crowbaros-quote";
const NATIVE_HOST = "com.crowbaros.quote";
const MAX_IMAGES = 6;
const MAX_IMAGE_BYTES = 2 * 1024 * 1024;
const MAX_TEXT_BYTES = 64 * 1024;
const EDGE_STEPS = [1920, 1280, 960, 640];

function registerMenu() {
  chrome.contextMenus.removeAll(() => {
    chrome.contextMenus.create({
      id: MENU_ID,
      title: "Quote",
      contexts: ["selection", "image"],
    });
  });
}

chrome.runtime.onInstalled.addListener(registerMenu);
chrome.runtime.onStartup.addListener(registerMenu);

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

async function fetchAndNormalizeImage(url, label) {
  try {
    const response = await fetch(url, { credentials: "include" });
    if (!response.ok) return null;
    const blob = await response.blob();
    const bitmap = await createImageBitmap(blob);
    try {
      const longest = Math.max(bitmap.width, bitmap.height);
      if (longest <= 0) return null;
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
    text: info.selectionText || "",
    images: fallbackImages,
    title: (tab && tab.title) || "",
    url: (tab && tab.url) || info.pageUrl || "",
  };
}

chrome.contextMenus.onClicked.addListener(async (info, tab) => {
  if (info.menuItemId !== MENU_ID) return;

  const extracted = await extractFromTab(tab, info);
  const rawText = (extracted.text || info.selectionText || "").trim();
  const text = rawText ? truncateUtf8(rawText, MAX_TEXT_BYTES) : "";

  const images = [];
  for (const item of (extracted.images || []).slice(0, MAX_IMAGES)) {
    if (images.length >= MAX_IMAGES) break;
    if (item.kind === "data" && item.data_base64) {
      const out = {
        mime_type: item.mime_type || "image/png",
        data_base64: item.data_base64,
      };
      if (item.label) out.label = item.label;
      images.push(out);
    } else if (item.kind === "url" && item.url) {
      const fetched = await fetchAndNormalizeImage(item.url, item.label);
      if (fetched) images.push(fetched);
    }
  }

  if (!text && images.length === 0) return;

  const metadata = { app: "chromium" };
  const title = (tab && tab.title) || extracted.title || "";
  if (title) metadata.title = title;
  const url = (tab && tab.url) || info.pageUrl || extracted.url || "";
  if (url) metadata.url = url;

  const payload = { op: "submit", metadata };
  if (text) payload.text = text;
  if (images.length > 0) payload.images = images;

  try {
    await chrome.runtime.sendNativeMessage(NATIVE_HOST, payload);
  } catch (err) {
    console.warn("CrowbarOS Quote native messaging failed:", err);
  }
});
