/*
  Copyright (C) The Infumap Authors
  This file is part of Infumap.

  This program is free software: you can redistribute it and/or modify
  it under the terms of the GNU Affero General Public License as
  published by the Free Software Foundation, either version 3 of the
  License, or (at your option) any later version.

  This program is distributed in the hope that it will be useful,
  but WITHOUT ANY WARRANTY; without even the implied warranty of
  MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
  GNU Affero General Public License for more details.

  You should have received a copy of the GNU Affero General Public License
  along with this program.  If not, see <https://www.gnu.org/licenses/>.
*/

import { appendRemoteSessionHeader, applyRotatedRemoteSessionHeader } from "./remoteSession";

const OBJECT_URL_CLEANUP_MS = 60000;

function fileUrl(host: string, itemId: string): string {
  return new URL(`/files/${itemId}`, host).href;
}

function generatedItemUrl(host: string, itemId: string, suffix: string): string {
  return new URL(`/files/${itemId}/${suffix}`, host).href;
}
async function fetchRemoteFileBlob(host: string, itemId: string): Promise<Blob> {
  const headers: Record<string, string> = {};
  appendRemoteSessionHeader(host, headers);
  const response = await fetch(fileUrl(host, itemId), {
    method: "GET",
    headers,
  });
  applyRotatedRemoteSessionHeader(host, response);

  if (!response.ok || response.status !== 200) {
    throw new Error(`File fetch request failed: ${response.status}`);
  }

  return response.blob();
}

export async function fetchRemoteFileText(host: string, itemId: string): Promise<string> {
  const blob = await fetchRemoteFileBlob(host, itemId);
  return blob.text();
}

function cleanupObjectUrl(url: string): void {
  window.setTimeout(() => {
    URL.revokeObjectURL(url);
  }, OBJECT_URL_CLEANUP_MS);
}

function safeDownloadName(nameMaybe: string | null | undefined, fallback: string): string {
  if (nameMaybe == null || nameMaybe.trim().length === 0) {
    return fallback;
  }
  return nameMaybe.replace(/[\\/:*?"<>|]/g, "_");
}

export async function downloadRemoteFile(host: string, itemId: string, downloadNameMaybe?: string): Promise<void> {
  const blob = await fetchRemoteFileBlob(host, itemId);
  const objectUrl = URL.createObjectURL(blob);

  const anchor = document.createElement("a");
  anchor.href = objectUrl;
  anchor.download = safeDownloadName(downloadNameMaybe, itemId);
  anchor.rel = "noopener";
  document.body.appendChild(anchor);
  anchor.click();
  anchor.remove();

  cleanupObjectUrl(objectUrl);
}

export async function openRemoteFileInNewTab(host: string, itemId: string): Promise<void> {
  const popup = window.open("", "_blank", "noopener");
  try {
    const blob = await fetchRemoteFileBlob(host, itemId);
    const objectUrl = URL.createObjectURL(blob);
    cleanupObjectUrl(objectUrl);
    if (popup) {
      popup.location.href = objectUrl;
    } else {
      window.open(objectUrl, "_blank", "noopener");
    }
  } catch (e) {
    if (popup) {
      popup.close();
    }
    throw e;
  }
}

async function fetchGeneratedItem(host: string | null, itemId: string, suffix: string, signal?: AbortSignal): Promise<Response> {
  const headers: Record<string, string> = {};
  if (host != null) { appendRemoteSessionHeader(host, headers); }
  const response = await fetch(generatedItemUrl(host ?? window.location.origin, itemId, suffix), {
    headers, signal, cache: "no-store",
  });
  if (host != null) { applyRotatedRemoteSessionHeader(host, response); }
  if (response.status !== 200) {
    throw new Error(`Generated item fetch request failed for '${suffix}': ${response.status}`);
  }
  return response;
}

export async function fetchPdfExtractionInfo(host: string | null, itemId: string, signal: AbortSignal) {
  const response = await fetchGeneratedItem(host, itemId, "pdf-extraction", signal);
  return response.json();
}

export async function fetchPdfPagePreview(host: string | null, itemId: string, requestId: string, page: number, signal: AbortSignal): Promise<string> {
  if (!/^[0-9a-f]{32}$/i.test(requestId) || !Number.isSafeInteger(page) || page < 1) {
    throw new Error("Invalid PDF preview request.");
  }
  const response = await fetchGeneratedItem(host, itemId, `pdf-extraction/${requestId}/${page}`, signal);
  const preview = await response.json();
  if (preview?.requestId !== requestId || preview.pageNumber !== page || typeof preview.markdown !== "string") {
    throw new Error("Invalid PDF preview.");
  }
  return preview.markdown;
}

export function openPdfPagePreview(page: number, markdown: string): void {
  const text = `Unpublished preview · Page ${page}\n\n${markdown}`;
  const url = URL.createObjectURL(new Blob([text], { type: "text/plain;charset=utf-8" }));
  cleanupObjectUrl(url);
  window.open(url, "_blank", "noopener");
}

async function openRemoteGeneratedItemInNewTab(host: string, itemId: string, suffix: string): Promise<void> {
  // Reserve a single tab during the click. Passing noopener to window.open
  // returns null even on success, leaving a second open after fetch blocked.
  const popup = window.open("about:blank", "_blank");
  if (!popup) { throw new Error("Allow Infumap to open the text in a new tab."); }
  popup.opener = null;
  try {
    const response = await fetchGeneratedItem(host, itemId, suffix);
    // Never execute remote markup as a blob on the local origin.
    const blob = new Blob([await response.blob()], { type: "text/plain;charset=utf-8" });
    const objectUrl = URL.createObjectURL(blob);
    cleanupObjectUrl(objectUrl);
    popup.location.replace(objectUrl);
  } catch (e) {
    popup.close();
    throw e;
  }
}

export type PdfTextVersion = "standard" | "high-quality";

export async function openRemoteItemTextInNewTab(host: string, itemId: string, version?: PdfTextVersion): Promise<void> {
  return openRemoteGeneratedItemInNewTab(host, itemId, version ? `text?version=${version}` : "text");
}

export async function openRemoteItemFragmentsInNewTab(host: string, itemId: string): Promise<void> {
  return openRemoteGeneratedItemInNewTab(host, itemId, "fragments");
}
