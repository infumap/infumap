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

import { CHILD_ITEMS_VISIBLE_WIDTH_BL, GRID_SIZE, LINE_HEIGHT_PX, MIN_NON_ROOT_LIST_PAGE_SCALE } from "../../constants";
import { StoreContextModel } from "../../store/StoreProvider";
import { Item } from "../../items/base/item";
import { asPageItem, isPage, ArrangeAlgorithm, PageItem } from "../../items/page-item";
import { PageFlags } from "../../items/base/flags-item";
import { asTableItem, isTable } from "../../items/table-item";
import { isImage } from "../../items/image-item";
import { asQueryItem, isQueryItem } from "../../items/query-item";
import { VisualElement, VisualElementFlags, VisualElementPath, VisualElementRelationships, VisualElementSpec, VeFns, Veid } from "../visual-element";
import { VisualElementSignal } from "../../util/signals";
import { LinkItem, isLink, StandInItem } from "../../items/link-item";
import { SEARCH_WORKSPACE_UID, SOLO_ITEM_HOLDER_PAGE_UID } from "../../util/uid";
import { panic } from "../../util/lang";
import { initiateLoadChildItemsMaybe } from "../load";
import { VesCache } from "../ves-cache";
import { ItemGeometry } from "../item-geometry";
import { HitboxFlags } from "../hitbox";
import { asCompositeItem, isComposite } from "../../items/composite-item";
import { arrangeItemAttachments } from "./attachments";
import { getVePropertiesForItem, previewChildIsDetailed } from "./util";
import { MouseAction, MouseActionState } from "../../input/state";
import { arrangeTable } from "./table";
import { arrangeComposite } from "./composite";
import { arrangePageWithChildren } from "./page";
import { LIST_PAGE_MAIN_ITEM_LINK_ITEM } from "./page_list";
import { asAttachmentsItem, isAttachmentsItem } from "../../items/base/attachments-item";
import { ItemFns } from "../../items/base/item-polymorphism";
import { arrangeSearchResultsPathMaybe } from "./search";
import { arrangeChatTranscriptPath } from "./chat";
import { isLinkInTrash } from "../../items/trash-link";


export enum ArrangeItemFlags {
  None = 0x000,
  IsTopRoot = 0x001,
  IsPopupRoot = 0x002,
  IsListPageMainRoot = 0x008,
  IsEmbeddedInteractiveRoot = 0x010,
  IsDockRoot = 0x020,
  ParentIsPopup = 0x040,
  IsMoving = 0x080,
  RenderChildrenAsFull = 0x100,
  RenderAsOutline = 0x200,
  InsideCompositeOrDoc = 0x400,
  IsFixed = 0x800,
  // A root (e.g. the selected item of a list page) shown inside a non-interactive (e.g. translucent) page. Its children
  // are arranged as for a non-root page: as a miniature, with outlines where too small to read.
  IsPreview = 0x1000,
  // The chat transcript or search results page of a query. An interactive
  // workspace, not a preview, though it shows its children inside another item as a translucent page does.
  IsQueryWorkspaceRoot = 0x2000,
}

export function arrangeFlagIsRoot(flags: ArrangeItemFlags): boolean {
  return !!(flags & ArrangeItemFlags.IsTopRoot |
    flags & ArrangeItemFlags.IsPopupRoot |
    flags & ArrangeItemFlags.IsListPageMainRoot |
    flags & ArrangeItemFlags.IsEmbeddedInteractiveRoot |
    flags & ArrangeItemFlags.IsDockRoot);
}

/**
 * Whether a page is a non-interactive preview (e.g. a translucent page), so is drawn as a miniature of the full page,
 * without a minimum scale.
 */
export function pageIsPreview(page: PageItem, parentPath: VisualElementPath, flags: ArrangeItemFlags): boolean {
  if (flags & ArrangeItemFlags.IsPreview) { return true; }
  if (flags & (ArrangeItemFlags.IsTopRoot | ArrangeItemFlags.IsPopupRoot | ArrangeItemFlags.IsListPageMainRoot |
    ArrangeItemFlags.IsDockRoot | ArrangeItemFlags.IsQueryWorkspaceRoot)) {
    return false;
  }
  return !(page.flags & PageFlags.EmbeddedInteractive) || VeFns.pathDepth(parentPath) < 2;
}

/**
 * The scale, relative to natural size, of what a catalog page draws, and of the items moving in a catalog, grid,
 * justified or single cell page. A page drawn below full size is a miniature of the full page: without a minimum scale
 * if it is a preview (e.g. translucent), otherwise (embedded interactive) with a minimum scale that keeps it usable.
 * Pages in the dock are drawn at full size. The proportion is of the main area rather than the whole desktop, so that a
 * full size page is at natural size whether or not the dock is visible.
 */
export function pageContentScale(
  store: StoreContextModel,
  page: PageItem,
  parentPath: VisualElementPath,
  geometry: ItemGeometry,
  isEmbeddedInteractive: boolean,
  flags: ArrangeItemFlags,
): number {
  const mainAreaBoundsPx = store.desktopMainAreaBoundsPx();
  if (geometry.boundsPx.h == mainAreaBoundsPx.h ||
    (flags & (ArrangeItemFlags.IsPopupRoot | ArrangeItemFlags.ParentIsPopup | ArrangeItemFlags.IsDockRoot))) {
    return 1.0;
  }
  const proportionalScale = geometry.viewportBoundsPx!.w / mainAreaBoundsPx.w;
  if (pageIsPreview(page, parentPath, flags)) { return proportionalScale; }
  return isEmbeddedInteractive ? Math.max(MIN_NON_ROOT_LIST_PAGE_SCALE, proportionalScale) : 1.0;
}

/**
 * Whether the item arranged as veid, via linkItemMaybe, is in the overlay selection. A list page's selected item, shown
 * beside its rows (via LIST_PAGE_MAIN_ITEM_LINK_ITEM), is not: its row is what is selected.
 */
export function arrangedItemIsInOverlaySelection(
  store: StoreContextModel,
  veid: Veid,
  linkItemMaybe: StandInItem | null,
): boolean {
  if (linkItemMaybe?.id == LIST_PAGE_MAIN_ITEM_LINK_ITEM) { return false; }
  return store.overlay.selectedVeids.get().some(selectedVeid => VeFns.compareVeids(selectedVeid, veid) == 0);
}

export function getCommonVisualElementFlags(flags: ArrangeItemFlags): VisualElementFlags {
  return (flags & ArrangeItemFlags.IsPopupRoot ? VisualElementFlags.Popup : VisualElementFlags.None) |
    (flags & ArrangeItemFlags.IsListPageMainRoot ? VisualElementFlags.ListPageRoot : VisualElementFlags.None) |
    (flags & ArrangeItemFlags.IsTopRoot ? VisualElementFlags.TopLevelRoot : VisualElementFlags.None) |
    (flags & ArrangeItemFlags.IsMoving ? VisualElementFlags.Moving : VisualElementFlags.None) |
    (flags & ArrangeItemFlags.IsDockRoot ? VisualElementFlags.DockItem : VisualElementFlags.None) |
    (flags & ArrangeItemFlags.InsideCompositeOrDoc ? VisualElementFlags.InsideCompositeOrDoc : VisualElementFlags.None) |
    (flags & ArrangeItemFlags.IsFixed ? VisualElementFlags.Fixed : VisualElementFlags.None) |
    (flags & ArrangeItemFlags.IsPreview ? VisualElementFlags.Preview : VisualElementFlags.None) |
    (flags & ArrangeItemFlags.IsQueryWorkspaceRoot ? VisualElementFlags.QueryWorkspaceRoot : VisualElementFlags.None);
}

function movingItemIsArrangedAtParentPath(itemVeid: ReturnType<typeof VeFns.veidFromPath>, parentPath: VisualElementPath): boolean {
  const treeItem = VeFns.treeItemFromVeid(itemVeid);
  if (treeItem == null) { return false; }

  const parentVeid = VeFns.veidFromPath(parentPath);
  return treeItem.parentId == parentVeid.itemId;
}

function arrangedItemMatchesMovingVeid(itemVeid: ReturnType<typeof VeFns.veidFromPath>, movingVeid: ReturnType<typeof VeFns.veidFromPath>): boolean {
  return movingVeid.itemId == itemVeid.itemId && movingVeid.linkIdMaybe == itemVeid.linkIdMaybe;
}


export const arrangeItem = (
  store: StoreContextModel,
  parentPath: VisualElementPath,
  parentArrangeAlgorithm: string,
  itemWhichMightBeLink: Item,
  actualLinkItemMaybe: StandInItem | null,
  itemGeometry: ItemGeometry,
  flags: ArrangeItemFlags): VisualElementSignal => {

  if (flags & ArrangeItemFlags.IsPopupRoot && !isLink(itemWhichMightBeLink)) { panic("arrangeItem: popup isn't a link."); }

  const { displayItem, linkItemMaybe, spatialWidthGr } = getVePropertiesForItem(store, itemWhichMightBeLink);
  const itemVeid = VeFns.veidFromItems(displayItem, linkItemMaybe);

  let isMoving = false;
  if (!MouseActionState.empty() && MouseActionState.isAction(MouseAction.Moving)) {
    const activeElementPath = MouseActionState.getActiveElementPath()!;
    const activeVeid = VeFns.veidFromPath(activeElementPath);
    if (activeElementPath == VeFns.addVeidToPath(itemVeid, parentPath) ||
      (arrangedItemMatchesMovingVeid(itemVeid, activeVeid) && movingItemIsArrangedAtParentPath(activeVeid, parentPath))) {
      isMoving = true;
    } else {
      const activeParentPath = VeFns.parentPath(activeElementPath);
      const group = MouseActionState.getGroupMoveItems();
      if (group) {
        isMoving = group.some(g =>
          arrangedItemMatchesMovingVeid(itemVeid, g.veid) &&
          (activeParentPath == parentPath || movingItemIsArrangedAtParentPath(g.veid, parentPath)));
      }
    }
  }

  flags |= (isMoving ? ArrangeItemFlags.IsMoving : ArrangeItemFlags.None);

  const trashLink = actualLinkItemMaybe ??
    (!(flags & ArrangeItemFlags.IsListPageMainRoot) && isLink(itemWhichMightBeLink)
      ? itemWhichMightBeLink as LinkItem : null);
  if (!(flags & (ArrangeItemFlags.IsPopupRoot | ArrangeItemFlags.IsTopRoot)) &&
    isLinkInTrash(trashLink, store.user.getUserMaybe()?.trashPageId)) {
    return arrangeItemNoChildren(store, parentPath, displayItem, linkItemMaybe, actualLinkItemMaybe, itemGeometry, flags);
  }

  const renderPageWithChildren = (() => {
    if (!isPage(displayItem)) { return false; }
    if (arrangeFlagIsRoot(flags)) { return true; }
    if (flags & ArrangeItemFlags.IsPopupRoot) { return true; }
    if (flags & ArrangeItemFlags.IsTopRoot) { return true; }
    if (parentArrangeAlgorithm == ArrangeAlgorithm.List) { return true; }
    if (!(flags & ArrangeItemFlags.RenderChildrenAsFull)) { return false; }
    if (parentArrangeAlgorithm == ArrangeAlgorithm.Dock) { return true; }
    if (parentArrangeAlgorithm == ArrangeAlgorithm.SpatialStretch) {
      // This test does not depend on pixel size, so is invariant over display devices.
      return (spatialWidthGr / GRID_SIZE >= CHILD_ITEMS_VISIBLE_WIDTH_BL);
    }
    // However, this test does.
    return itemGeometry.boundsPx.w / LINE_HEIGHT_PX >= CHILD_ITEMS_VISIBLE_WIDTH_BL;
  })();

  if (renderPageWithChildren) {
    initiateLoadChildItemsMaybe(store, itemVeid);
    return arrangePageWithChildren(
      store, parentPath, asPageItem(displayItem), linkItemMaybe, actualLinkItemMaybe, itemGeometry, flags);
  }

  if (isTable(displayItem) && (itemWhichMightBeLink.parentId == store.history.currentPageVeid()!.itemId || flags & ArrangeItemFlags.RenderChildrenAsFull)) {
    initiateLoadChildItemsMaybe(store, itemVeid);
    return arrangeTable(
      store, parentPath, asTableItem(displayItem), linkItemMaybe, actualLinkItemMaybe, itemGeometry, flags);
  }

  if (isComposite(displayItem)) {
    initiateLoadChildItemsMaybe(store, itemVeid);
    return arrangeComposite(
      store, parentPath, asCompositeItem(displayItem), linkItemMaybe, actualLinkItemMaybe, itemGeometry, flags);
  }

  const renderAsOutline = !(flags & ArrangeItemFlags.RenderChildrenAsFull);
  flags |= (renderAsOutline ? ArrangeItemFlags.RenderAsOutline : ArrangeItemFlags.None);
  return arrangeItemNoChildren(store, parentPath, displayItem, linkItemMaybe, actualLinkItemMaybe, itemGeometry, flags);
}

/**
 * Arranges a child of a non-interactive page (e.g. a translucent page), drawn at the given scale (relative to natural
 * size). It is drawn in detail (with text) if large enough for its text to be legible, otherwise as an outline. Images
 * remain recognizable when small, so are not subject to this cutoff. Detailed child pages are drawn without their
 * contents. Composites and tables are arranged with their children, since those make up their visible content (note: a
 * composite arranges any page inside it with its contents, if wide enough).
 */
export function arrangePreviewChildPath(
  store: StoreContextModel,
  parentPath: VisualElementPath,
  displayItem: Item,
  linkItemMaybe: StandInItem | null,
  actualLinkItemMaybe: StandInItem | null,
  geometry: ItemGeometry,
  scale: number,
  flags: ArrangeItemFlags): VisualElementPath {

  const linkIsInTrash = isLinkInTrash(linkItemMaybe, store.user.getUserMaybe()?.trashPageId);
  if (!previewChildIsDetailed(displayItem, scale)) {
    // A composite's size depends on its children, so load them even if it is drawn as an outline.
    if (isComposite(displayItem) && !linkIsInTrash) {
      initiateLoadChildItemsMaybe(store, VeFns.veidFromItems(displayItem, linkItemMaybe));
    }
    return arrangeItemNoChildrenPath(
      store, parentPath, displayItem, linkItemMaybe, actualLinkItemMaybe, geometry,
      flags | (isImage(displayItem) ? ArrangeItemFlags.None : ArrangeItemFlags.RenderAsOutline));
  }
  if (!linkIsInTrash) {
    if (isComposite(displayItem)) {
      initiateLoadChildItemsMaybe(store, VeFns.veidFromItems(displayItem, linkItemMaybe));
      return VeFns.veToPath(arrangeComposite(
        store, parentPath, asCompositeItem(displayItem), linkItemMaybe, actualLinkItemMaybe, geometry, flags).get());
    }
    if (isTable(displayItem)) {
      initiateLoadChildItemsMaybe(store, VeFns.veidFromItems(displayItem, linkItemMaybe));
      return VeFns.veToPath(arrangeTable(
        store, parentPath, asTableItem(displayItem), linkItemMaybe, actualLinkItemMaybe, geometry, flags).get());
    }
  }
  return arrangeItemNoChildrenPath(store, parentPath, displayItem, linkItemMaybe, actualLinkItemMaybe, geometry, flags);
}

export const arrangeItemPath = (
  store: StoreContextModel,
  parentPath: VisualElementPath,
  parentArrangeAlgorithm: string,
  itemWhichMightBeLink: Item,
  actualLinkItemMaybe: StandInItem | null,
  itemGeometry: ItemGeometry,
  flags: ArrangeItemFlags): VisualElementPath => {

  return VeFns.veToPath(arrangeItem(
    store,
    parentPath,
    parentArrangeAlgorithm,
    itemWhichMightBeLink,
    actualLinkItemMaybe,
    itemGeometry,
    flags,
  ).get());
}

function soloQueryPagePath(ve: VisualElementSpec | VisualElement): VisualElementPath | null {
  if ((ve.flags ?? 0) & VisualElementFlags.Popup) { return null; }
  return ve.parentPath != null && VeFns.itemIdFromPath(ve.parentPath) == SOLO_ITEM_HOLDER_PAGE_UID
    ? ve.parentPath : null;
}

/** Only full views get a transcript. The title can be visible behind its own popup. */
export function showsQueryWorkspace(ve: VisualElementSpec | VisualElement): boolean {
  return !!((ve.flags ?? 0) & (VisualElementFlags.Popup | VisualElementFlags.ListPageRoot)) ||
    ve.linkItemMaybe?.id == LIST_PAGE_MAIN_ITEM_LINK_ITEM ||
    soloQueryPagePath(ve) != null;
}

export function queryChatFocusPath(ve: VisualElement): VisualElementPath {
  // A standalone chat shares its page's title and focus outline. Lists and popups focus the chat itself.
  return soloQueryPagePath(ve) ?? VeFns.veToPath(ve);
}

export const arrangeItemNoChildren = (
  store: StoreContextModel,
  parentVePath: VisualElementPath,
  displayItem: Item,
  linkItemMaybe: StandInItem | null,
  actualLinkItemMaybe: StandInItem | null,
  itemGeometry: ItemGeometry,
  flags: ArrangeItemFlags): VisualElementSignal => {
  const currentVePath = VeFns.addVeidToPath(VeFns.veidFromItems(displayItem, linkItemMaybe), parentVePath);

  if (displayItem == null) { panic("displayItem == null is unexpected"); }

  const highlightedPath = store.find.highlightedPath.get();
  const isHighlighted = highlightedPath !== null && highlightedPath === currentVePath;
  const trashLink = actualLinkItemMaybe ??
    (flags & ArrangeItemFlags.IsListPageMainRoot ? null : linkItemMaybe);
  const shallowTrashLink = !(flags & (ArrangeItemFlags.IsPopupRoot | ArrangeItemFlags.IsTopRoot)) &&
    isLinkInTrash(trashLink, store.user.getUserMaybe()?.trashPageId);
  const safeTrashLinkHitboxFlags = HitboxFlags.Click | HitboxFlags.Move | HitboxFlags.Resize | HitboxFlags.WidthResize |
    HitboxFlags.OpenPopup | HitboxFlags.ShowPointer | HitboxFlags.TriangleLinkSettings | HitboxFlags.ShiftLeft;
  const hitboxes = shallowTrashLink
    ? itemGeometry.hitboxes.flatMap(hitbox => {
      const type = hitbox.type & safeTrashLinkHitboxFlags;
      return type == HitboxFlags.None ? [] : [{ ...hitbox, type }];
    })
    : itemGeometry.hitboxes;

  const itemVisualElementSpec: VisualElementSpec = {
    displayItem,
    linkItemMaybe,
    actualLinkItemMaybe,
    flags: (flags & ArrangeItemFlags.RenderAsOutline ? VisualElementFlags.None : VisualElementFlags.Detailed) |
      getCommonVisualElementFlags(flags) |
      (isHighlighted ? VisualElementFlags.FindHighlighted : VisualElementFlags.None),
    _arrangeFlags_useForPartialRearrangeOnly: flags,
    boundsPx: itemGeometry.boundsPx,
    blockSizePx: itemGeometry.blockSizePx,
    row: itemGeometry.row,
    col: itemGeometry.col,
    listItemNumber: itemGeometry.listItemNumber ?? null,
    attachmentBlockSizePx: itemGeometry.attachmentBlockSizePx ?? null,
    attachmentAnchorRightPx: itemGeometry.attachmentAnchorRightPx ?? null,
    hitboxes,
    parentPath: parentVePath,
  };

  if (arrangedItemIsInOverlaySelection(store, VeFns.veidFromItems(displayItem, actualLinkItemMaybe), linkItemMaybe)) {
    itemVisualElementSpec.flags = (itemVisualElementSpec.flags || VisualElementFlags.None) | VisualElementFlags.SelectionHighlighted;
  }

  // TODO (MEDIUM): reconcile, don't override.
  // TODO (MEDIUM): perhaps attachments is a sub-signal.
  const itemRelationships: VisualElementRelationships = {};
  if (isAttachmentsItem(displayItem) &&
    !shallowTrashLink) {
    const parentItemSizeBl = ItemFns.calcSpatialDimensionsBl(linkItemMaybe == null ? displayItem : linkItemMaybe);
    const attachments = arrangeItemAttachments(store, asAttachmentsItem(displayItem).computed_attachments, parentItemSizeBl, itemGeometry.boundsPx, currentVePath, itemGeometry.attachmentBlockSizePx, itemGeometry.attachmentAnchorRightPx);
    itemRelationships.attachmentsPaths = attachments.paths;
    itemVisualElementSpec.attachmentsOverflowMarkerPx = attachments.overflowMarkerPx;
  } else {
    itemRelationships.attachmentsPaths = [];
  }
  if (!shallowTrashLink && isQueryItem(displayItem) && showsQueryWorkspace(itemVisualElementSpec)) {
    itemVisualElementSpec.viewportBoundsPx = itemGeometry.viewportBoundsPx ?? undefined;
    if (flags & ArrangeItemFlags.IsPopupRoot && store.history.getFocusItem().id == displayItem.id) {
      itemVisualElementSpec.flags! |= VisualElementFlags.HasToolbarFocus;
    }
    const arrangeWorkspace = displayItem.id == SEARCH_WORKSPACE_UID ? arrangeSearchResultsPathMaybe : arrangeChatTranscriptPath;
    const workspacePath = arrangeWorkspace(store, asQueryItem(displayItem), currentVePath, itemGeometry);
    itemRelationships.childrenPaths = workspacePath == null ? [] : [workspacePath];
  }

  const itemVisualElementSignal = VesCache.arrange.writeVisualElementSignal(itemVisualElementSpec, itemRelationships, currentVePath);
  return itemVisualElementSignal;
}

export const arrangeItemNoChildrenPath = (
  store: StoreContextModel,
  parentVePath: VisualElementPath,
  displayItem: Item,
  linkItemMaybe: StandInItem | null,
  actualLinkItemMaybe: StandInItem | null,
  itemGeometry: ItemGeometry,
  flags: ArrangeItemFlags): VisualElementPath => {

  return VeFns.veToPath(arrangeItemNoChildren(
    store,
    parentVePath,
    displayItem,
    linkItemMaybe,
    actualLinkItemMaybe,
    itemGeometry,
    flags,
  ).get());
}
