/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import type { StoreContextModel } from "../store/StoreProvider";
import { SEARCH_WORKSPACE_UID, type Uid } from "../util/uid";

export const QUERY_WORKSPACE_SIDE_INSET_PX = 26;
export const QUERY_WORKSPACE_CONTROLS_HEIGHT_PX = 44;
export const QUERY_WORKSPACE_SETTINGS_ROW_GAP_PX = 10;
export const QUERY_WORKSPACE_SETTINGS_ROW_HEIGHT_PX = 22;
export const QUERY_WORKSPACE_CONTROLS_GAP_PX = 10;
export const QUERY_MAX_INPUT_HEIGHT_PX = 164;

export function calcQueryWorkspaceControlsWidthPx(boundsWidthPx: number): number {
  return Math.min(
    760,
    Math.max(320, boundsWidthPx - QUERY_WORKSPACE_SIDE_INSET_PX * 2),
  );
}

/** The desktop text editor commits both the search field and the first message of a new chat on blur. */
export function getQueryText(store: StoreContextModel, id: Uid): string {
  return id == SEARCH_WORKSPACE_UID ? store.search.text() : store.perItem.getChatRuntime(id).initialText;
}

export function setQueryText(store: StoreContextModel, id: Uid, text: string): void {
  if (id == SEARCH_WORKSPACE_UID) {
    store.search.setText(text);
  } else {
    store.perItem.updateChatRuntime(id, current => ({ ...current, initialText: text }));
  }
}
