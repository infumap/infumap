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

import { ATTACH_AREA_SIZE_PX, GRID_SIZE, ITEM_BORDER_WIDTH_PX, LINE_HEIGHT_PX, LIST_PAGE_TOP_PADDING_PX, RESIZE_BOX_SIZE_PX } from "../constants";
import { arrangeNow } from "../layout/arrange";
import { switchToItem } from "../layout/navigation";
import { HitboxFlags, HitboxFns } from "../layout/hitbox";
import { ItemGeometry } from "../layout/item-geometry";
import { VisualElement, VisualElementFlags, VeFns } from "../layout/visual-element";
import { StoreContextModel } from "../store/StoreProvider";
import type { PopupSource } from "../store/StoreProvider_History";
import { BoundingBox, cloneBoundingBox, Dimensions, zeroBoundingBoxTopLeft } from "../util/geometry";
import { currentUnixTimeSeconds, panic } from "../util/lang";
import { EMPTY_UID, POPUP_LINK_UID, SEARCH_WORKSPACE_UID, Uid, newUid } from "../util/uid";
import { calcGeometryOfAttachmentItemImpl } from "./base/attachments-item";
import { normalizeItemCapabilities } from "./base/capabilities-item";
import { FlagsMixin, QueryFlags } from "./base/flags-item";
import { calcBoundsInCellFromSizeBl, handleListPageLineItemClickMaybe, isInsidePopupHierarchy } from "./base/item-common-fns";
import { Item, ItemType, ItemTypeMixin, LEGACY_SEARCH_ITEM_TYPE, PinnedTo } from "./base/item";
import { PositionalMixin } from "./base/positional-item";
import { TitledMixin } from "./base/titled-item";
import { XSizableMixin } from "./base/x-sizeable-item";


const DEFAULT_WIDTH_GR = GRID_SIZE * 4;
const UNTITLED_QUERY_DISPLAY_TITLE = "Chat";
const NEW_QUERY_DISPLAY_TITLE = "New Chat";

export interface QueryItem extends QueryMeasurable, TitledMixin, Item { }
export interface QueryMeasurable extends ItemTypeMixin, PositionalMixin, XSizableMixin, FlagsMixin, Pick<Item, "pinnedTo"> { }

function queryHitboxes(query: QueryMeasurable, blockSizePx: Dimensions, innerBoundsPx: BoundingBox) {
  const isChat = query.pinnedTo != PinnedTo.Top;
  const hitboxes = [
    HitboxFns.create(isChat ? HitboxFlags.Click | HitboxFlags.ShowPointer : HitboxFlags.Click, innerBoundsPx),
    HitboxFns.create(HitboxFlags.Move, innerBoundsPx),
  ];
  if (isChat) {
    hitboxes.unshift(HitboxFns.create(HitboxFlags.OpenPopup, { x: 0, y: 0, ...blockSizePx }));
  }
  return hitboxes;
}

export function openQueryAsRoot(store: StoreContextModel, item: Item): void {
  if (item.parentId == store.user.getUserMaybe()?.trashPageId || item.id == store.history.currentRootItemId()) { return; }
  switchToItem(store, item.id, false);
}

export const QueryFns = {
  create: (ownerId: Uid, parentId: Uid, relationshipToParent: string, ordering: Uint8Array): QueryItem => {
    if (parentId == EMPTY_UID) { panic("Query item create: parent is empty."); }
    return {
      origin: null,
      itemType: ItemType.Query,
      ownerId,
      id: newUid(),
      parentId,
      relationshipToParent,
      field: null,
      groupId: null,
      pinnedTo: null,
      creationDate: currentUnixTimeSeconds(),
      lastModifiedDate: currentUnixTimeSeconds(),
      dateTime: currentUnixTimeSeconds(),
      endDateTime: null,
      ordering,
      title: "",
      flags: QueryFlags.None,
      spatialPositionGr: { x: 0.0, y: 0.0 },
      spatialWidthGr: DEFAULT_WIDTH_GR,
    };
  },

  fromObject: (o: any, origin: string | null): QueryItem => {
    return ({
      origin,
      capabilities: normalizeItemCapabilities(o.capabilities),
      itemType: ItemType.Query,
      ownerId: o.ownerId,
      id: o.id,
      parentId: o.parentId,
      relationshipToParent: o.relationshipToParent,
      field: o.field ?? null,
      groupId: o.groupId ?? null,
      pinnedTo: o.pinnedTo ?? null,
      creationDate: o.creationDate,
      lastModifiedDate: o.lastModifiedDate,
      dateTime: o.dateTime,
      endDateTime: o.endDateTime ?? null,
      ordering: new Uint8Array(o.ordering),
      title: o.title ?? "",
      flags: o.flags ?? QueryFlags.None,
      spatialPositionGr: o.spatialPositionGr ?? { x: 0.0, y: 0.0 },
      spatialWidthGr: o.spatialWidthGr ?? DEFAULT_WIDTH_GR,
    });
  },

  toObject: (query: QueryItem): object => {
    return ({
      itemType: ItemType.Query,
      ownerId: query.ownerId,
      id: query.id,
      parentId: query.parentId,
      relationshipToParent: query.relationshipToParent,
      field: query.field,
      groupId: query.groupId,
      pinnedTo: query.pinnedTo,
      creationDate: query.creationDate,
      lastModifiedDate: query.lastModifiedDate,
      dateTime: query.dateTime,
      endDateTime: query.endDateTime,
      ordering: Array.from(query.ordering),
      title: query.title,
      flags: query.flags,
      spatialPositionGr: query.spatialPositionGr,
      spatialWidthGr: query.spatialWidthGr,
    });
  },

  calcSpatialDimensionsBl: (query: QueryMeasurable): Dimensions => {
    return { w: query.spatialWidthGr / GRID_SIZE, h: 1.0 };
  },

  calcGeometry_Spatial: (query: QueryMeasurable, containerBoundsPx: BoundingBox, containerInnerSizeBl: Dimensions, _parentIsPopup: boolean, emitHitboxes: boolean): ItemGeometry => {
    const sizeBl = QueryFns.calcSpatialDimensionsBl(query);
    const blockSizePx = {
      w: containerBoundsPx.w / containerInnerSizeBl.w,
      h: containerBoundsPx.h / containerInnerSizeBl.h
    };
    const boundsPx = {
      x: (query.spatialPositionGr.x / GRID_SIZE) * blockSizePx.w + containerBoundsPx.x,
      y: (query.spatialPositionGr.y / GRID_SIZE) * blockSizePx.h + containerBoundsPx.y,
      w: sizeBl.w * blockSizePx.w + ITEM_BORDER_WIDTH_PX,
      h: sizeBl.h * blockSizePx.h + ITEM_BORDER_WIDTH_PX,
    };
    const innerBoundsPx = zeroBoundingBoxTopLeft(boundsPx);
    return {
      boundsPx,
      viewportBoundsPx: null,
      blockSizePx,
      hitboxes: emitHitboxes ? [
        ...queryHitboxes(query, blockSizePx, innerBoundsPx),
        HitboxFns.create(HitboxFlags.Resize, {
          x: innerBoundsPx.w - RESIZE_BOX_SIZE_PX,
          y: innerBoundsPx.h - RESIZE_BOX_SIZE_PX,
          w: RESIZE_BOX_SIZE_PX,
          h: RESIZE_BOX_SIZE_PX,
        }),
      ] : [],
    };
  },

  calcGeometry_InComposite: (query: QueryMeasurable, blockSizePx: Dimensions, compositeWidthBl: number, leftMarginBl: number, topPx: number): ItemGeometry => {
    const boundsPx = {
      x: leftMarginBl * blockSizePx.w,
      y: topPx,
      w: compositeWidthBl * blockSizePx.w,
      h: blockSizePx.h,
    };
    const innerBoundsPx = zeroBoundingBoxTopLeft(boundsPx);
    return {
      boundsPx,
      viewportBoundsPx: null,
      blockSizePx,
      hitboxes: [
        ...queryHitboxes(query, blockSizePx, innerBoundsPx),
        HitboxFns.create(HitboxFlags.AttachComposite, {
          x: 0,
          y: innerBoundsPx.h - ATTACH_AREA_SIZE_PX,
          w: innerBoundsPx.w,
          h: ATTACH_AREA_SIZE_PX,
        }),
      ],
    };
  },

  calcGeometry_Attachment: (query: QueryMeasurable, parentBoundsPx: BoundingBox, parentInnerSizeBl: Dimensions, index: number, isSelected: boolean): ItemGeometry => {
    return calcGeometryOfAttachmentItemImpl(query, parentBoundsPx, parentInnerSizeBl, index, isSelected, false);
  },

  calcGeometry_ListItem: (query: QueryMeasurable, blockSizePx: Dimensions, row: number, col: number, widthBl: number, padTop: boolean, _expandable: boolean): ItemGeometry => {
    const scale = blockSizePx.h / LINE_HEIGHT_PX;
    const innerBoundsPx = {
      x: 0.0,
      y: 0.0,
      w: blockSizePx.w * widthBl,
      h: blockSizePx.h
    };
    const boundsPx = {
      x: blockSizePx.w * col,
      y: blockSizePx.h * row + (padTop ? LIST_PAGE_TOP_PADDING_PX * scale : 0),
      w: blockSizePx.w * widthBl,
      h: blockSizePx.h
    };
    return {
      boundsPx,
      viewportBoundsPx: null,
      blockSizePx,
      hitboxes: queryHitboxes(query, blockSizePx, innerBoundsPx),
    };
  },

  calcGeometry_InCell: (query: QueryMeasurable, cellBoundsPx: BoundingBox, maximize: boolean): ItemGeometry => {
    const sizeBl = QueryFns.calcSpatialDimensionsBl(query);
    const boundsPx = maximize ? cloneBoundingBox(cellBoundsPx)! : calcBoundsInCellFromSizeBl(sizeBl, cellBoundsPx);
    const blockSizePx = {
      w: boundsPx.w / sizeBl.w,
      h: boundsPx.h / sizeBl.h,
    };
    const innerBoundsPx = zeroBoundingBoxTopLeft(boundsPx);
    return ({
      boundsPx: cloneBoundingBox(boundsPx)!,
      viewportBoundsPx: null,
      blockSizePx,
      hitboxes: [
        ...queryHitboxes(query, blockSizePx, innerBoundsPx),
        HitboxFns.create(HitboxFlags.Resize, {
          x: innerBoundsPx.w - RESIZE_BOX_SIZE_PX,
          y: innerBoundsPx.h - RESIZE_BOX_SIZE_PX,
          w: RESIZE_BOX_SIZE_PX,
          h: RESIZE_BOX_SIZE_PX,
        }),
      ],
    });
  },

  asQueryMeasurable: (item: ItemTypeMixin): QueryMeasurable => {
    if (isQueryItem(item)) { return item as QueryMeasurable; }
    panic("not query measurable.");
  },

  handleClick: (visualElement: VisualElement, store: StoreContextModel): void => {
    if (handleListPageLineItemClickMaybe(visualElement, store)) {
      const item = visualElement.displayItem;
      if (item.pinnedTo == PinnedTo.Top && item.parentId == store.user.getUserMaybe()?.queriesPageId) {
        store.overlay.autoFocusChatInput.set(true);
      }
      return;
    }
    if (visualElement.flags & (VisualElementFlags.Popup | VisualElementFlags.ListPageRoot)) { return; }
    openQueryAsRoot(store, visualElement.displayItem);
  },

  handleOpenPopupClick: (visualElement: VisualElement, store: StoreContextModel, source?: PopupSource): void => {
    const item = visualElement.displayItem;
    const pagePath = store.history.currentPagePath();
    if (pagePath == null || item.parentId == store.user.getUserMaybe()?.trashPageId) { return; }
    // A chat needs the full workspace even when its title is a single block high.
    const popup = { actualVeid: VeFns.actualVeidFromVe(visualElement), vePath: VeFns.veToPath(visualElement), ...source };
    if (isInsidePopupHierarchy(visualElement)) {
      store.history.pushPopup(popup);
    } else {
      store.history.replacePopup(popup);
    }
    store.history.setFocus(VeFns.addVeidToPath({ itemId: item.id, linkIdMaybe: POPUP_LINK_UID }, pagePath));
    arrangeNow(store, "query-popup");
  },

  cloneMeasurableFields: (query: QueryMeasurable): QueryMeasurable => {
    return ({
      itemType: query.itemType,
      pinnedTo: query.pinnedTo,
      spatialPositionGr: query.spatialPositionGr,
      spatialWidthGr: query.spatialWidthGr,
      flags: query.flags,
    });
  },

  debugSummary: (_queryItem: QueryItem) => {
    return "[query]";
  },

  getFingerprint: (queryItem: QueryItem): string => {
    return `${queryItem.flags}~~~!@#~~~${queryItem.pinnedTo}~~~!@#~~~${queryItem.title}`;
  },

  /** The title shown for the item, which is a placeholder until it has one. */
  displayTitle: (queryItem: QueryItem): string => {
    if (queryItem.title != "") {
      return queryItem.title;
    }
    return queryItem.pinnedTo == PinnedTo.Top
      ? NEW_QUERY_DISPLAY_TITLE
      : UNTITLED_QUERY_DISPLAY_TITLE;
  },
};


export function isQueryItem(item: ItemTypeMixin | null): item is QueryItem {
  if (item == null) { return false; }
  return item.itemType == ItemType.Query || item.itemType == LEGACY_SEARCH_ITEM_TYPE;
}

export function asQueryItem(item: ItemTypeMixin): QueryItem {
  if (isQueryItem(item)) { return item as QueryItem; }
  const item_any: any = item;
  const id = item_any["id"] ? item_any["id"] : "[unknown]";
  panic(`item (id: ${id}) is a '${item.itemType}', not a query.`);
}

export const CHAT_ICON_CLASS = "bi-chat-left-text";

export function queryIconClass(queryItem: QueryItem): string {
  return queryItem.id == SEARCH_WORKSPACE_UID ? "fas fa-search" : CHAT_ICON_CLASS;
}
