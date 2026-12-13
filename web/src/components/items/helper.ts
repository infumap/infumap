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

import { ArrangeAlgorithm } from "../../items/page-item";
import { itemCanCopy, itemCanEdit, itemCanMove } from "../../items/base/capabilities-item";
import { RelationshipToParent } from "../../layout/relationship-to-parent";
import { isEmptyVeid, isVeTranslucentPage, VeFns, VisualElement, VisualElementFlags } from "../../layout/visual-element";
import { commitActiveTextEdit, edit_inputListener, edit_keyDownHandler, edit_keyUpHandler, edit_tableTabKeyHandler, selectEditedListPageLineItemMaybe } from "../../input/edit";
import { isArrowKey } from "../../input/key";
import { StoreContextModel } from "../../store/StoreProvider";
import { itemState } from "../../store/ItemState";
import { BoundingBox, cloneBoundingBox } from "../../util/geometry";
import { isPage, asPageItem } from "../../items/page-item";
import { isQueryItem } from "../../items/query-item";
import { POPUP_LINK_UID } from "../../util/uid";
import { VesCache } from "../../layout/ves-cache";
import { arrangeNow } from "../../layout/arrange";
import { GRID_SIZE } from "../../constants";
import { LIST_PAGE_MAIN_ITEM_LINK_ITEM } from "../../layout/arrange/page_list";
import { FIND_HIGHLIGHT_COLOR, SELECTION_HIGHLIGHT_COLOR } from "../../style";

const LOCAL_AUTO_MOVED_WARNING_Z_INDEX = 100;

// The visible box of an opaque page is inset within its bounds, so pages placed edge to edge are separated by a thin gap.
export const OPAQUE_PAGE_BOX_INSET_PX = 1;

export const opaquePageBoxInsetPx = (visualElement: VisualElement): number =>
  (visualElement.flags & VisualElementFlags.InsideCompositeOrDoc) ? 0 : OPAQUE_PAGE_BOX_INSET_PX;

/**
 * Style setting the corner radius (rounded-item) of items in a container that shows a page's children as a miniature of
 * the page as it appears when opened, so the radius scales down with them. widthPx is the on screen width of the
 * miniature.
 */
export const miniatureChildItemRadiusStyle = (store: StoreContextModel, widthPx: number): string =>
  `--radius-item: calc(var(--item-radius-base) * ${Math.min(1.0, widthPx / store.desktopMainAreaBoundsPx().w)});`;

/**
 * CSS corner radius of the visible box of an opaque page: the item radius (rounded-item), capped relative to size so
 * small pages do not become pills.
 */
export const opaquePageBoxRadiusCss = (widthPx: number, heightPx: number): string =>
  `min(var(--radius-item), ${Math.min(widthPx, heightPx) / 8}px)`;
const AUTO_MOVED_INTO_VIEW_BACKGROUND_IMAGE = "repeating-linear-gradient(135deg, rgba(245, 158, 11, 0.18), rgba(245, 158, 11, 0.18) 8px, rgba(251, 191, 36, 0.30) 8px, rgba(251, 191, 36, 0.30) 16px)";


export function highlightStyle(flags: VisualElementFlags): string {
  return `background-color: ${(flags & VisualElementFlags.FindHighlighted) ? FIND_HIGHLIGHT_COLOR : SELECTION_HIGHLIGHT_COLOR}; `;
}

export const createHighlightBoundsPxFn = (veFn: () => VisualElement) => {
  return (() => {
    if (veFn().displayItem.relationshipToParent == RelationshipToParent.Child &&
        veFn().tableDimensionsPx &&
        veFn().blockSizePx &&
        veFn().indentBl != null) { // not set if not in table.
      let r = cloneBoundingBox(veFn().boundsPx)!;
      r.w = veFn().tableDimensionsPx!.w - veFn().indentBl! * veFn().blockSizePx!.w;
      return r;
    }
    return veFn().boundsPx;
  })
}

export const createLineHighlightBoundsPxFn = (veFn: () => VisualElement) => {
  return (() => {
    if (veFn().displayItem.relationshipToParent == RelationshipToParent.Attachment &&
        veFn().tableDimensionsPx) { // not set if not in table.
      let r = cloneBoundingBox(veFn().boundsPx)!;
      r.x = 0;
      r.w = veFn().tableDimensionsPx!.w;
      return r;
    }
    return null;
  })
}

/** Trailing table controls sit between the title and the attachment strip. */
export const lineItemControlsRightPx = (ve: VisualElement): number =>
  ve.boundsPx.x + ve.boundsPx.w - ((ve.flags & VisualElementFlags.InsideTable) ? ve.lineItemTextRightPaddingPx : 0);

export const expandableTitleWidthCssPx = (ve: VisualElement, blockWidthPx: number, scale: number): number => {
  const hasExpandControl = ve.col === 0 && (ve.flags & VisualElementFlags.InsideTable);
  return lineItemTextClippedWidthCssPx(ve, ve.boundsPx.w - blockWidthPx * (hasExpandControl ? 2 : 1), scale);
};

export const lineItemTextClippedWidthCssPx = (visualElement: VisualElement, renderedWidthPx: number, scale: number): number =>
  Math.max(0, renderedWidthPx - Math.max(0, visualElement.lineItemTextRightPaddingPx)) / Math.max(0.001, scale);

export const scrollGestureStyleForArrangeAlgorithm = (arrangeAlgorithm: ArrangeAlgorithm): string => {
  if (arrangeAlgorithm != ArrangeAlgorithm.Grid && arrangeAlgorithm != ArrangeAlgorithm.Justified) {
    return "";
  }
  return "overscroll-behavior: contain; touch-action: pan-x pan-y; ";
}

export const shouldShowFocusRingForVisualElement = (
  store: StoreContextModel,
  veFn: () => VisualElement,
): boolean => {
  if (store.printMode.get()) { return false; }
  if (store.history.focusRingIsSuppressed(VeFns.veToPath(veFn()))) { return false; }
  const currentPagePath = store.history.currentPagePath();
  if (currentPagePath && veFn().parentPath == currentPagePath) {
    const currentPage = itemState.get(VeFns.itemIdFromPath(currentPagePath));
    if (currentPage && isPage(currentPage) && asPageItem(currentPage).arrangeAlgorithm == ArrangeAlgorithm.List) {
      const selectedVeid = store.perItem.getSelectedListPageItem(VeFns.veidFromPath(currentPagePath));
      const selectedItem = isEmptyVeid(selectedVeid) ? null : itemState.get(selectedVeid.itemId);
      if (selectedItem && isQueryItem(selectedItem)) {
        return false;
      }
    }
  }
  return store.overlay.textEditInfo()?.itemPath != VeFns.veToPath(veFn());
}

export const pageIsFocusedOpenPopupSource = (
  store: StoreContextModel,
  veFn: () => VisualElement,
): boolean => {
  const popupSpec = store.history.currentPopupSpec();
  const focusPath = store.history.getFocusPathMaybe();
  if (popupSpec == null || focusPath == null) {
    return false;
  }

  const sourceActualVeid = VeFns.actualVeidFromVe(veFn());
  if (VeFns.compareVeids(sourceActualVeid, popupSpec.actualVeid) != 0) {
    return false;
  }

  const focusVeid = VeFns.veidFromPath(focusPath);
  if (focusVeid.itemId != popupSpec.actualVeid.itemId) {
    return false;
  }

  return focusVeid.linkIdMaybe == popupSpec.actualVeid.linkIdMaybe ||
    focusVeid.linkIdMaybe == POPUP_LINK_UID;
}

// Use the item's existing top-level DOM node as its stack root when possible.
// This avoids introducing extra wrapper DOM around desktop items, which helps keep
// contentEditable/caret behavior predictable while still allowing local stacking.
export const desktopStackRootStyle = (visualElement: VisualElement): string => {
  return `${VeFns.opacityStyle(visualElement)} ${VeFns.zIndexStyle(visualElement)} isolation: isolate;`;
}

// This warning now renders only inside item-local stack roots, so a high local z-index
// is safe and won't leak across neighboring items.
export const autoMovedIntoViewWarningStyle = (widthPx: number, heightPx: number): string => {
  return `left: 0px; top: 0px; width: ${widthPx}px; height: ${heightPx}px; ` +
    `border: 2px solid rgba(245, 158, 11, 0.95); ` +
    `background-image: ${AUTO_MOVED_INTO_VIEW_BACKGROUND_IMAGE}; ` +
    `box-shadow: inset 0 0 0 1px rgba(255, 251, 235, 0.8); z-index: ${LOCAL_AUTO_MOVED_WARNING_Z_INDEX};`;
}

export const autoMovedIntoViewBackgroundImage = (): string => AUTO_MOVED_INTO_VIEW_BACKGROUND_IMAGE;

/**
 * True when the visual element is rendered inside a translucent page, whose contents must not respond to the mouse.
 * Query search results and chat pages render as translucent pages but are interactive workspaces.
 */
export const isInsideTranslucentPage = (visualElement: VisualElement): boolean => {
  let parentPath = visualElement.parentPath;
  while (parentPath != null) {
    const parentVe = VesCache.render.getNode(parentPath)?.get();
    if (parentVe == null) { return false; }
    // The selected item of a list page is part of that list page.
    if (isPage(parentVe.displayItem) && !(parentVe.flags & VisualElementFlags.ListPageRoot)) {
      return isVeTranslucentPage(parentVe);
    }
    parentPath = parentVe.parentPath;
  }
  return false;
};

/**
 * True when the visual element is rendered (at any depth) within a popped up item, e.g. it is an item in a popped up page.
 */
export const isInsidePopup = (visualElement: VisualElement): boolean => {
  let parentPath = visualElement.parentPath;
  while (parentPath != null) {
    const parentVe = VesCache.render.getNode(parentPath)?.get();
    if (parentVe == null) { return false; }
    if (parentVe.flags & VisualElementFlags.Popup) { return true; }
    parentPath = parentVe.parentPath;
  }
  return false;
};

export const parentDocumentPageMaybe = (visualElement: VisualElement) => {
  if (!(visualElement.flags & VisualElementFlags.InsideCompositeOrDoc) || visualElement.parentPath == null) {
    return null;
  }
  const parentItem = itemState.get(VeFns.veidFromPath(visualElement.parentPath).itemId);
  if (!parentItem || !isPage(parentItem) || asPageItem(parentItem).arrangeAlgorithm != ArrangeAlgorithm.Document) {
    return null;
  }
  return asPageItem(parentItem);
}

/**
 * Whether a divider is drawn horizontally whatever its direction: in a document page, list page or table it separates
 * rows, so a vertical divider has no meaning there. The stored direction is kept for when it is shown elsewhere.
 */
export const dividerIsAlwaysHorizontal = (visualElement: VisualElement): boolean =>
  (visualElement.flags & (VisualElementFlags.LineItem | VisualElementFlags.InsideTable)) != 0 ||
  visualElement.linkItemMaybe?.id == LIST_PAGE_MAIN_ITEM_LINK_ITEM ||
  parentDocumentPageMaybe(visualElement) != null;

export const effectiveFlowItemWidthGrMaybe = (visualElement: VisualElement): number | null => {
  if (!(visualElement.flags & VisualElementFlags.InsideCompositeOrDoc) ||
    visualElement.blockSizePx == null ||
    visualElement.blockSizePx.w <= 0) {
    return null;
  }
  return (visualElement.boundsPx.w / visualElement.blockSizePx.w) * GRID_SIZE;
}

/**
 * Whether to draw visualElement's move handle: it is in a composite or document page, the pointer is over it (or beside
 * it, see setMouseIsOverDocumentRowSide), and a drag from the handle can do something. An item that can be neither moved
 * nor copied, such as a table in a chat answer, has no handle: a drag from one did nothing, and the hit test drops its
 * hitbox, so the handle hid as the pointer reached it.
 */
export const shouldShowMoveOutHandle = (store: StoreContextModel, visualElement: VisualElement): boolean => {
  if (!(visualElement.flags & VisualElementFlags.InsideCompositeOrDoc)) { return false; }
  const vePath = VeFns.veToPath(visualElement);
  const treeItem = VeFns.treeItem(visualElement);
  return store.user.getUserMaybe() != null &&
    (store.perVe.getMouseIsOver(vePath) || store.perVe.getMouseIsOverDocumentRowSide(vePath)) &&
    !store.anItemIsMoving.get() &&
    store.overlay.textEditInfo() == null &&
    (itemCanMove(treeItem) || itemCanCopy(treeItem));
}

/**
 * The move handle box of a document page row, or of a child of a composite row (in the inner lane, like the other
 * rows; the composite's own handle is in the outer lane), relative to the visual element. Null otherwise.
 * It's the box arrange put on the move hitbox (see HitboxMeta.moveOutHandleBoundsPx), so it is drawn where it's pressed.
 */
export const documentPageMoveOutBoxPxMaybe = (visualElement: VisualElement): BoundingBox | null =>
  visualElement.hitboxes.find(hitbox => hitbox.meta?.moveOutHandleBoundsPx != null)?.meta!.moveOutHandleBoundsPx ?? null;

export const createPageTitleEditHandlers = (
  store: StoreContextModel,
  veFn: () => VisualElement,
  onEscapeMaybe?: () => void,
) => {
  const vePath = () => VeFns.veToPath(veFn());

  const exitTitleEdit = () => {
    commitActiveTextEdit(store, true, "page-title-escape-commit");
    onEscapeMaybe?.();
  };

  return {
    isEditingTitle: () => itemCanEdit(veFn().displayItem) && store.overlay.textEditInfo()?.itemPath == vePath(),
    titleKeyDownHandler: (ev: KeyboardEvent) => {
      if (ev.key == "Enter") {
        ev.preventDefault();
        ev.stopPropagation();
        commitActiveTextEdit(store, false, "page-title-enter-commit");
        return;
      }

      if (ev.key == "Escape") {
        ev.preventDefault();
        ev.stopPropagation();
        exitTitleEdit();
        return;
      }

      if (isArrowKey(ev.key)) {
        edit_keyDownHandler(store, veFn(), ev);
      }
    },
    titleKeyUpHandler: (ev: KeyboardEvent) => {
      edit_keyUpHandler(store, ev);
    },
    titleInputListener: (ev: InputEvent) => {
      edit_inputListener(store, ev);
    },
  };
}

function focusAfterListPageLineItemEnter(store: StoreContextModel, listPagePath: string): void {
  // Enter on a page row opens it: focus moves into the page shown in the main area.
  const selectedVe = VesCache.current.readSelected(listPagePath);
  const focusPath = selectedVe && isPage(selectedVe.displayItem) ? VeFns.veToPath(selectedVe) : null;
  if (focusPath != null) {
    store.history.setFocus(focusPath);
  } else {
    store.history.setFocus(listPagePath, true);
  }
  arrangeNow(store, "line-item-enter-focus-list-page-selection");
}

export const handleLineItemTitleKeyDown = (
  store: StoreContextModel,
  ev: KeyboardEvent,
  visualElementMaybe?: VisualElement,
): boolean => {
  if (edit_tableTabKeyHandler(store, ev)) { return true; }

  if (ev.key == "Enter") {
    ev.preventDefault();
    ev.stopPropagation();
    const itemPath = visualElementMaybe ? VeFns.veToPath(visualElementMaybe) : store.overlay.textEditInfo()?.itemPath;
    const listPagePath = itemPath ? selectEditedListPageLineItemMaybe(store, itemPath) : null;
    if (commitActiveTextEdit(store, false, "line-item-enter-exit-edit") && listPagePath != null) {
      focusAfterListPageLineItemEnter(store, listPagePath);
    }
    return true;
  }

  if (ev.key == "Escape") {
    ev.preventDefault();
    ev.stopPropagation();
    commitActiveTextEdit(store, true, "line-item-escape-exit-edit");
    return true;
  }

  return false;
}
