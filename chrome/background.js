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

chrome.action.onClicked.addListener((tab) => addCurrentTab(tab));

const DEFAULT_BASE_URL = "http://localhost:8000/";
const NOTE_ICON_MODE_AUTO = "auto";
const RETRY_DELAY_MS = 750;

const AUTH_STORAGE_KEYS = [
  "ingestSessionId",
  "deviceName",
  "accessToken",
  "accessExpires",
  "refreshToken",
  "refreshExpires"
];

const normalizeBaseUrl = (baseUrl) => {
  if (!baseUrl || typeof baseUrl !== "string") {
    return DEFAULT_BASE_URL;
  }
  const trimmed = baseUrl.trim();
  if (trimmed === "") {
    return DEFAULT_BASE_URL;
  }
  return trimmed.endsWith("/") ? trimmed : `${trimmed}/`;
};

const storageGet = async (defaults) => {
  return await chrome.storage.local.get(defaults);
};

const storageSet = async (values) => {
  await chrome.storage.local.set(values);
};

const storageRemove = async (keys) => {
  await chrome.storage.local.remove(keys);
};

const loadSettings = async () => {
  const settings = await storageGet({
    baseUrl: DEFAULT_BASE_URL,
    ingestSessionId: null,
    deviceName: null,
    accessToken: null,
    accessExpires: null,
    refreshToken: null,
    refreshExpires: null
  });

  settings.baseUrl = normalizeBaseUrl(settings.baseUrl);
  return settings;
};

const saveAuthTokens = async (baseUrl, response) => {
  await storageSet({
    baseUrl: normalizeBaseUrl(baseUrl),
    ingestSessionId: response.ingestSessionId ?? null,
    deviceName: response.deviceName ?? null,
    accessToken: response.accessToken ?? null,
    accessExpires: response.accessExpires ?? null,
    refreshToken: response.refreshToken ?? null,
    refreshExpires: response.refreshExpires ?? null
  });
};

const clearAuthTokens = async () => {
  await storageRemove(AUTH_STORAGE_KEYS);
};

const postJson = async (url, body, headers = {}) => {
  let text;
  try {
    const response = await fetch(url, {
      method: "POST",
      headers: {
        "Accept": "application/json",
        "Content-Type": "application/json",
        ...headers
      },
      body: JSON.stringify(body)
    });
    if (!response.ok) {
      return { success: false, failure: `the server returned HTTP ${response.status}.` };
    }
    // The connection can also drop after the headers arrive.
    text = await response.text();
  } catch (_e) {
    return { success: false, networkError: true, failure: "could not reach the server." };
  }
  try {
    const result = JSON.parse(text);
    if (typeof result?.success === "boolean") {
      return result;
    }
  } catch (_e) {
    // A proxy can return an HTML page with HTTP 200.
  }
  return { success: false, failure: "the server returned an unexpected response." };
};

const addItem = async (baseUrl, accessToken, jsonData, bookmarkRetry) => {
  return await postJson(`${baseUrl}ingest/add-item`, {
    version: 2,
    jsonData,
    bookmarkRetry
  }, {
    "Authorization": `Bearer ${accessToken}`
  });
};

// The server answers "auth" only when it does not recognise the token. Any other failure (a server error, a
// changed request contract, the server being unreachable) leaves the pairing valid, so it is reported on the
// toolbar button instead. Clearing the tokens on every failure made each server-side change look like the
// extension had been unpaired.
const REASON_AUTH = "auth";

const DEFAULT_TITLE = "bookmark";

const showError = async (message) => {
  await chrome.action.setBadgeBackgroundColor({ color: "#c62828" });
  await chrome.action.setBadgeText({ text: "!" });
  await chrome.action.setTitle({ title: `Infumap: ${message}` });
};

const clearError = async () => {
  await chrome.action.setBadgeText({ text: "" });
  await chrome.action.setTitle({ title: DEFAULT_TITLE });
};

const describeFailure = (result) => {
  return result.failure ?? `the server rejected the request (${result.err ?? "unknown"}).`;
};

const refreshTokens = async (baseUrl, refreshToken) => {
  const refreshResponse = await postJson(`${baseUrl}ingest/token/refresh`, { refreshToken });
  if (refreshResponse.success) {
    await saveAuthTokens(baseUrl, refreshResponse);
  }
  return refreshResponse;
};

const unpair = async () => {
  await clearAuthTokens();
  await chrome.runtime.openOptionsPage();
};

const addCurrentTab = async (tab) => {
  if (!tab || !tab.url) {
    return;
  }

  const settings = await loadSettings();
  if (!settings.accessToken || !settings.refreshToken) {
    await chrome.runtime.openOptionsPage();
    return;
  }

  // A lost response can mean the server already saved the note. Reuse one ID across
  // both connection retries and token renewal, but give each new click its own ID.
  const title = tab.title || tab.url;
  const jsonData = JSON.stringify({
    id: crypto.randomUUID().replaceAll("-", ""),
    itemType: "note",
    title,
    urls: [{ start: 0, end: title.length, url: tab.url }],
    iconMode: NOTE_ICON_MODE_AUTO,
    spatialWidthGr: 8 * 60
  });
  let bookmarkRetry = false;
  let renewed = false;
  let accessToken = settings.accessToken;
  while (true) {
    const result = await addItem(settings.baseUrl, accessToken, jsonData, bookmarkRetry);
    if (result.success) {
      await clearError();
      return;
    }
    if (result.networkError) {
      if (bookmarkRetry) {
        await showError("Could not confirm the save after two connection failures. Check Infumap before clicking again.");
        return;
      }
      bookmarkRetry = true;
      await new Promise(resolve => setTimeout(resolve, RETRY_DELAY_MS));
      continue;
    }
    if (result.err !== REASON_AUTH || renewed) {
      await showError(`Could not add page: ${describeFailure(result)}`);
      return;
    }

    // Refresh tokens rotate on use, so a lost refresh response cannot be retried.
    const refreshed = await refreshTokens(settings.baseUrl, settings.refreshToken);
    if (refreshed.success) {
      renewed = true;
      accessToken = refreshed.accessToken;
      continue;
    }
    if (refreshed.err === REASON_AUTH) {
      await clearError();
      await unpair();
      return;
    }
    await showError(`Could not renew access: ${describeFailure(refreshed)}`);
    return;
  }
};
