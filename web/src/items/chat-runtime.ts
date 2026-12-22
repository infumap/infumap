/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import type { StoreContextModel } from "../store/StoreProvider";
import type { ChatRuntime } from "../store/StoreProvider_PerItem";
import type { Uid } from "../util/uid";
import type { BoundingBox } from "../util/geometry";
import type { QueryItem } from "./query-item";
import { QUERY_WORKSPACE_CONTROLS_HEIGHT_PX } from "./query-workspace";

/** Both views include recorded tool results. The formatted view groups them by turn and round. */
export function chatTranscriptUrl(query: QueryItem, raw: boolean): string {
  return new URL(`/files/${query.id}${raw ? "/chat" : ""}`, query.origin ?? window.location.origin).href;
}

export const QUERY_CHAT_COMPOSER_BOTTOM_PX = 18;
/** Space for the scope, model and tools controls underneath the composer. */
export const QUERY_CHAT_SETTINGS_HEIGHT_PX = 38;
export const QUERY_CHAT_TRANSCRIPT_COMPOSER_GAP_PX = 24;

/** `composerHeightPx` is everything above the settings row: the input and draft attachments. */
export function calcQueryChatTranscriptBoundsPx(
  boundsPx: BoundingBox,
  composerHeightPx: number = QUERY_WORKSPACE_CONTROLS_HEIGHT_PX,
  activityHeightPx: number = 0,
  readOnly = false,
): BoundingBox {
  const reservedBottomPx = readOnly ? QUERY_WORKSPACE_CONTROLS_HEIGHT_PX : QUERY_CHAT_COMPOSER_BOTTOM_PX +
    QUERY_CHAT_SETTINGS_HEIGHT_PX +
    Math.max(QUERY_WORKSPACE_CONTROLS_HEIGHT_PX, composerHeightPx) +
    Math.max(0, activityHeightPx) +
    QUERY_CHAT_TRANSCRIPT_COMPOSER_GAP_PX;
  return {
    x: 0,
    y: 0,
    w: boundsPx.w,
    h: Math.max(0, boundsPx.h - reservedBottomPx),
  };
}

type QueryItemOrId = QueryItem | Uid;

function queryItemId(queryItemOrId: QueryItemOrId): Uid {
  return typeof queryItemOrId == "string" ? queryItemOrId : queryItemOrId.id;
}

export function setQueryChatComposerHeightPx(
  store: StoreContextModel,
  queryItemOrId: QueryItemOrId,
  composerHeightPx: number,
): void {
  updateChatRuntime(store, queryItemOrId, current => ({
    ...current,
    transcript: {
      ...current.transcript,
      composerHeightPx: Math.max(QUERY_WORKSPACE_CONTROLS_HEIGHT_PX, composerHeightPx),
    },
  }));
}

export function setQueryChatActivityHeightPx(
  store: StoreContextModel,
  queryItemOrId: QueryItemOrId,
  activityHeightPx: number,
): void {
  updateChatRuntime(store, queryItemOrId, current => ({
    ...current,
    transcript: {
      ...current.transcript,
      activityHeightPx: Math.max(0, activityHeightPx),
    },
  }));
}

export function getChatRuntime(store: StoreContextModel, queryItemOrId: QueryItemOrId): ChatRuntime {
  return store.perItem.getChatRuntime(queryItemId(queryItemOrId));
}

export function updateChatRuntime(
  store: StoreContextModel,
  queryItemOrId: QueryItemOrId,
  update: (runtime: ChatRuntime) => ChatRuntime,
): ChatRuntime {
  return store.perItem.updateChatRuntime(queryItemId(queryItemOrId), update);
}
