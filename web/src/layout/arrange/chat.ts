/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { canContinueQueryChat } from "../../items/chat";
import { calcQueryChatTranscriptBoundsPx, getChatRuntime } from "../../items/chat-runtime";
import { ArrangeAlgorithm, asPageItem, isPage } from "../../items/page-item";
import type { QueryItem } from "../../items/query-item";
import { itemState } from "../../store/ItemState";
import type { StoreContextModel } from "../../store/StoreProvider";
import type { VisualElementPath } from "../visual-element";
import type { ItemGeometry } from "../item-geometry";
import { ArrangeItemFlags, arrangeItemPath } from "./item";

export function arrangeChatTranscriptPath(
  store: StoreContextModel,
  queryItem: QueryItem,
  queryItemPath: VisualElementPath,
  queryItemGeometry: ItemGeometry,
): VisualElementPath | null {
  const runtime = getChatRuntime(store, queryItem);
  const page = runtime.transcript.pageId == null ? null : itemState.get(runtime.transcript.pageId);
  if (!page || !isPage(page)) { return null; }
  const viewport = queryItemGeometry.viewportBoundsPx ?? queryItemGeometry.boundsPx;
  const transcriptBoundsPx = calcQueryChatTranscriptBoundsPx(
    viewport,
    runtime.transcript.composerHeightPx ?? undefined,
    runtime.transcript.activityHeightPx ?? undefined,
    !canContinueQueryChat(store, queryItem),
  );
  // Non-page children are positioned relative to the outer bounds, including the popup title.
  transcriptBoundsPx.y += viewport.y - queryItemGeometry.boundsPx.y;
  const pageGeometry: ItemGeometry = {
    boundsPx: transcriptBoundsPx,
    viewportBoundsPx: transcriptBoundsPx,
    blockSizePx: queryItemGeometry.blockSizePx,
    hitboxes: [],
  };

  return arrangeItemPath(
    store,
    queryItemPath,
    ArrangeAlgorithm.Document,
    asPageItem(page),
    null,
    pageGeometry,
    ArrangeItemFlags.RenderChildrenAsFull | ArrangeItemFlags.IsQueryWorkspaceRoot,
  );
}
