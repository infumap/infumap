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

import { Component, For, Show } from "solid-js";
import { VisualElementProps, VisualElement_Desktop } from "../VisualElement";
import { COMPOSITE_MOVE_OUT_AREA_MARGIN_PX, COMPOSITE_MOVE_OUT_AREA_SIZE_PX, GRID_SIZE, LINE_HEIGHT_PX, Z_INDEX_LOCAL_HIGHLIGHT } from "../../constants";
import { BoundingBox } from "../../util/geometry";
import { CompositeFns, asCompositeItem } from "../../items/composite-item";
import { CompositeFlags } from "../../items/base/flags-item";
import { VeFns, VisualElementFlags } from "../../layout/visual-element";
import { VesCache } from "../../layout/ves-cache";
import { isPage } from "../../items/page-item";

import { linkHasTriangle } from "../../layout/link-triangle";
import { InfuLinkTriangle } from "../library/InfuLinkTriangle";
import { useStore } from "../../store/StoreProvider";
import { MoveSourceOutlines } from "./MoveSourceOutlines";
import { InfuResizeTriangle } from "../library/InfuResizeTriangle";
import { edit_inputListener, edit_keyDownHandler, edit_keyUpHandler } from "../../input/edit";
import { MouseAction, MouseActionState } from "../../input/state";
import { FIND_HIGHLIGHT_COLOR, SELECTION_HIGHLIGHT_COLOR, FOCUS_RING_BOX_SHADOW } from "../../style";
import { autoMovedIntoViewWarningStyle, desktopStackRootStyle, documentPageMoveOutBoxPxMaybe, isInsideTranslucentPage, parentDocumentPageMaybe, shouldShowFocusRingForVisualElement, shouldShowMoveOutHandle } from "./helper";
import { stackedInsertionLineBoundsPx } from "../../layout/stacked-insertion";
import { LinearSelectionGapCover, linearSelectionGapAfterBoundsPx } from "./LinearSelectionGapCover";
import { appendNewlineIfEmpty } from "../../util/string";
import { itemCanEdit } from "../../items/base/capabilities-item";
import { CompositeMoveOutHandle } from "./CompositeMoveOutHandle";
import { compositeMoveOutHitboxBoundsPx } from "../../layout/composite-move-out";
import { arrangeNow } from "../../layout/arrange";
import {
  QUERY_CHAT_ACTIVITY_ABOVE_GAP_PX,
  queryChatCompletedActivityPlacementForComposite,
  queryChatCompletedActivityUiRevision,
} from "../../items/query-chat-activity-ui";
import { deleteQueryChatTurns, queryForDeletableTurn } from "../../items/chat";
import { QueryChatCompletedActivityTrace } from "./QueryChatActivity";


// REMINDER: it is not valid to access VesCache in the item components (will result in heisenbugs)

export const Composite_Desktop: Component<VisualElementProps> = (props: VisualElementProps) => {
  const store = useStore();

  const isPopup = () => !(!(props.visualElement.flags & VisualElementFlags.Popup));
  const boundsPx = () => props.visualElement.boundsPx;
  const vePath = () => VeFns.veToPath(props.visualElement);
  const compositeItem = () => asCompositeItem(props.visualElement.displayItem);
  const canEdit = () => itemCanEdit(compositeItem());
  const childVes = () => VesCache.render.getChildren(vePath())();
  const positionClass = () => (props.visualElement.flags & VisualElementFlags.Fixed) ? 'fixed' : 'absolute';
  const showTitle = () => CompositeFns.showTitle(compositeItem());
  const compositeSizeBl = () => CompositeFns.calcSpatialDimensionsBl(compositeItem());
  const blockSizePx = () => props.visualElement.blockSizePx ?? {
    w: boundsPx().w / compositeSizeBl().w,
    h: boundsPx().h / compositeSizeBl().h,
  };
  const titleHeightPx = () => showTitle() ? blockSizePx().h : 0;
  const bodyTopPx = () => titleHeightPx();
  const bodyHeightPx = () => Math.max(0, boundsPx().h - bodyTopPx());
  const titleScale = () => titleHeightPx() / LINE_HEIGHT_PX;
  const collapseControlScale = () => blockSizePx().h / LINE_HEIGHT_PX;
  const titleEditIsActive = () => store.overlay.textEditInfo()?.itemPath == vePath();
  const compositeIsCollapsed = () => store.perItem.getCompositeIsCollapsed(VeFns.veidFromVe(props.visualElement));
  const queryChatActivityPlacement = () => {
    if (compositeIsCollapsed()) {
      return null;
    }
    queryChatCompletedActivityUiRevision();
    return queryChatCompletedActivityPlacementForComposite(
      store,
      compositeItem().id,
      compositeItem().parentId,
    );
  };
  const queryChatActivityBoundsPx = (): BoundingBox => ({
    x: 0,
    y: titleHeightPx() + QUERY_CHAT_ACTIVITY_ABOVE_GAP_PX,
    w: boundsPx().w,
    h: 0,
  });
  const isDirectDocumentChild = () => parentDocumentPageMaybe(props.visualElement) != null;
  const isHighlighted = () =>
    !!(props.visualElement.flags & (VisualElementFlags.FindHighlighted | VisualElementFlags.SelectionHighlighted));
  const highlightColor = () =>
    (props.visualElement.flags & VisualElementFlags.FindHighlighted) ? FIND_HIGHLIGHT_COLOR : SELECTION_HIGHLIGHT_COLOR;
  const linearTextEditIsActive = () => {
    const itemPath = store.overlay.textEditInfo()?.itemPath;
    return itemPath != null && VeFns.parentPath(itemPath) == vePath();
  };
  // A read-only document page's children container is contenteditable so that a text selection can run across rows
  // (document-text-container.ts). There a composite inherits that, rather than being an island
  // (contenteditable=false): Chrome confines a selection that starts inside an island to it, so a drag from one chat
  // turn into the next selected nothing past the first.
  const isInReadOnlyDocument = () => {
    const documentPage = parentDocumentPageMaybe(props.visualElement);
    return documentPage != null && !itemCanEdit(documentPage);
  };

  const attachCompositeBoundsPx = (): BoundingBox => {
    return {
      x: 0,
      y: boundsPx().h - 1,
      w: boundsPx().w - 2,
      h: 1,
    }
  };
  const moveOutOfCompositeBox = (): BoundingBox => {
    const documentBox = documentPageMoveOutBoxPxMaybe(props.visualElement);
    if (documentBox != null) { return documentBox; }
    const fallbackBounds = {
      x: boundsPx().w - COMPOSITE_MOVE_OUT_AREA_SIZE_PX - COMPOSITE_MOVE_OUT_AREA_MARGIN_PX,
      y: COMPOSITE_MOVE_OUT_AREA_MARGIN_PX,
      w: COMPOSITE_MOVE_OUT_AREA_SIZE_PX,
      h: boundsPx().h - (COMPOSITE_MOVE_OUT_AREA_MARGIN_PX * 2),
    };

    const moveHitbox = props.visualElement.hitboxes.find(hitbox => hitbox.meta?.compositeMoveOut);
    if (moveHitbox == null) {
      return fallbackBounds;
    }

    const handleBounds = {
      x: moveHitbox.boundsPx.x,
      y: moveHitbox.boundsPx.y,
      w: COMPOSITE_MOVE_OUT_AREA_SIZE_PX,
      h: moveHitbox.boundsPx.h,
    };
    const handleHitbox = compositeMoveOutHitboxBoundsPx(handleBounds);
    handleBounds.x += moveHitbox.boundsPx.x - handleHitbox.x;
    return handleBounds;
  };

  const moveOverInsertLineBoundsPx = (): BoundingBox | null => {
    const moveOverIndex = store.perVe.getMoveOverIndex(vePath());
    if (moveOverIndex >= 0 && compositeIsCollapsed()) {
      return attachCompositeBoundsPx();
    }
    // By tree item, as in moving_handleOverComposite: a ctrl-drag link's display item is the original, still shown here.
    const activeVe = MouseActionState.isAction(MouseAction.Moving)
      ? MouseActionState.getActiveVisualElement()
      : null;
    const activeTreeItemId = activeVe != null ? VeFns.treeItem(activeVe).id : null;
    const childVes = VesCache.render.getChildren(VeFns.veToPath(props.visualElement))()
      .filter(childVe => VeFns.treeItem(childVe.get()).id !== activeTreeItemId)
      .map(childVe => childVe.get());
    return stackedInsertionLineBoundsPx(childVes, Math.max(0, boundsPx().w - 2), moveOverIndex);
  };

  const showTriangleDetail = () => { return boundsPx().w / LINE_HEIGHT_PX > (0.5 * compositeItem().spatialWidthGr / GRID_SIZE); }
  const showResizeTriangle = () => !isDirectDocumentChild() && showTriangleDetail();
  const showCollapseControl = () => isDirectDocumentChild() && compositeItem().computed_children.length > 0;

  const showBorder = () => !(compositeItem().flags & CompositeFlags.HideBorder);
  const showMoveOutOfCompositeArea = () => shouldShowMoveOutHandle(store, props.visualElement);
  const isFocused = () => {
    const focusPath = store.history.getFocusPathMaybe();
    const textEditInfo = store.overlay.textEditInfo();
    return focusPath === vePath() || textEditInfo?.itemPath === vePath();
  };
  const activeChildPath = () => store.overlay.textEditInfo()?.itemPath ?? store.history.getFocusPathMaybe();
  const childFocusBoundsPx = (childBoundsPx: BoundingBox, isPageInComposite: boolean): BoundingBox =>
    isPageInComposite
      ? { x: 0, y: childBoundsPx.y, w: boundsPx().w, h: childBoundsPx.h }
      : childBoundsPx;

  const shadowClass = () => {
    if (isPopup()) {
      return `absolute border border-transparent rounded-item overflow-hidden blur-md bg-neutral-700 pointer-events-none`;
    }
    return `absolute border border-transparent rounded-item shadow-xl overflow-hidden`;
  };

  const renderShadowMaybe = () =>
    <Show when={!props.suppressLocalShadow &&
      !(props.visualElement.flags & VisualElementFlags.InsideCompositeOrDoc) && showBorder()}>
      {/* The title has no background or border, so the shadow is only for the body (as for tables). */}
      <div class={shadowClass()}
        style={`left: 0px; top: ${bodyTopPx()}px; width: ${boundsPx().w}px; height: ${bodyHeightPx()}px; z-index: 0;`} />
    </Show>;

  const renderFocusRingMaybe = () =>
    <Show when={isFocused() && shouldShowFocusRingForVisualElement(store, () => props.visualElement)}>
      <div class="absolute pointer-events-none rounded-item"
        style={`left: 0px; top: 0px; width: ${boundsPx().w}px; height: ${boundsPx().h}px; ` +
          `box-shadow: ${FOCUS_RING_BOX_SHADOW}; z-index: 2;`} />
    </Show>;

  const keyUpHandler = (ev: KeyboardEvent) => {
    edit_keyUpHandler(store, ev);
  }

  const keyDownHandler = (ev: KeyboardEvent) => {
    edit_keyDownHandler(store, props.visualElement, ev);
  }

  const inputListener = (ev: InputEvent) => {
    edit_inputListener(store, ev);
  }

  const toggleCollapse = (ev: MouseEvent) => {
    if (ev.button != 0 || isInsideTranslucentPage(props.visualElement)) { return; }
    ev.preventDefault();
    ev.stopPropagation();
    const compositeVeid = VeFns.veidFromVe(props.visualElement);
    store.perItem.setCompositeIsCollapsed(
      compositeVeid,
      !store.perItem.getCompositeIsCollapsed(compositeVeid)
    );
    arrangeNow(store, "composite-collapse-control");
  };

  const renderBodyFrame = () =>
    <Show when={isDirectDocumentChild()}
      fallback={
        <div class={`absolute border ` +
          `${showBorder() ? "border-item-border" : "border-transparent"} ` +
          `rounded-item pointer-events-none`}
          style={`left: 0px; top: ${bodyTopPx()}px; width: ${boundsPx().w}px; height: ${bodyHeightPx()}px; ` +
            `background-color: ${!(props.visualElement.flags & VisualElementFlags.Detailed) ? "#eee" : "white"}; ` +
            `outline: 0px solid transparent; z-index: 0;`} />
      }>
      <div class="absolute pointer-events-none"
        style={`left: 0px; top: ${bodyTopPx()}px; width: ${boundsPx().w}px; height: 1px; ` +
          `background-color: var(--color-item-border); outline: 0px solid transparent; z-index: 0;`} />
    </Show>;

  const renderTitleMaybe = () =>
    <Show when={showTitle()}>
      <div id={VeFns.veToPath(props.visualElement) + ":title"}
        class={`absolute font-bold overflow-hidden ${titleEditIsActive() ? "select-text cursor-text" : ""}`}
        style={`left: 0px; top: 0px; width: ${boundsPx().w / titleScale()}px; height: ${titleHeightPx() / titleScale()}px; ` +
          `line-height: ${LINE_HEIGHT_PX}px; transform: scale(${titleScale()}); transform-origin: top left; ` +
          `overflow-wrap: break-word; outline: 0px solid transparent; z-index: ${Z_INDEX_LOCAL_HIGHLIGHT + 2};`}
        contentEditable={canEdit() && titleEditIsActive()}
        spellcheck={canEdit() && titleEditIsActive()}
        onKeyUp={keyUpHandler}
        onKeyDown={keyDownHandler}
        onInput={inputListener}>
        {appendNewlineIfEmpty(compositeItem().title)}
      </div>
    </Show>;

  const renderCollapseControlMaybe = () =>
    <Show when={showCollapseControl()}>
      <div class={`absolute text-center text-neutral-400 select-none ${isInsideTranslucentPage(props.visualElement) ? "" : "cursor-pointer"}`}
        contentEditable={false}
        onmousedown={toggleCollapse}
        style={`left: ${-blockSizePx().w}px; top: 0px; ` +
          `width: ${blockSizePx().w / collapseControlScale()}px; height: ${blockSizePx().h / collapseControlScale()}px; ` +
          `line-height: ${LINE_HEIGHT_PX}px; transform: scale(${collapseControlScale()}); transform-origin: top left; ` +
          `z-index: ${Z_INDEX_LOCAL_HIGHLIGHT + 3};`}>
        <i class={`fas ${compositeIsCollapsed() ? "fa-caret-right" : "fa-caret-down"}`} />
      </div>
    </Show>;

  return (
    <div class={positionClass()}
      style={`left: ${boundsPx().x}px; top: ${boundsPx().y + ((props.visualElement.flags & VisualElementFlags.Fixed) ? store.topToolbarHeightPx() : 0)}px; width: ${boundsPx().w}px; height: ${boundsPx().h}px; ` +
        `${desktopStackRootStyle(props.visualElement)}`}>
      {renderShadowMaybe()}
      <div class={`absolute ${props.suppressLocalShadow ? "" : "hover:shadow-md"}`}
        style={`left: 0px; top: 0px; width: ${boundsPx().w}px; height: ${boundsPx().h}px; z-index: 1; ` +
          `outline: 0px solid transparent; `}
        contentEditable={linearTextEditIsActive() ? true : isInReadOnlyDocument() ? undefined : false}
        onKeyUp={keyUpHandler}
        onKeyDown={keyDownHandler}
        onInput={inputListener}>
        {renderBodyFrame()}
        {renderCollapseControlMaybe()}
        {renderTitleMaybe()}
        <Show when={showTitle() && queryForDeletableTurn(store, compositeItem())}>
          <button type="button" contentEditable={false}
            class="absolute top-0 flex cursor-pointer select-none items-center justify-center rounded text-neutral-400 hover:bg-red-50 hover:text-red-700"
            style={`right: ${blockSizePx().w}px; width: ${titleHeightPx()}px; height: ${titleHeightPx()}px; ` +
              `font-size: ${titleHeightPx() * 0.65}px; z-index: ${Z_INDEX_LOCAL_HIGHLIGHT + 3};`}
            title="Delete this turn and after" aria-label="Delete this turn and after"
            onMouseDown={ev => { ev.preventDefault(); ev.stopPropagation(); }}
            onMouseUp={ev => ev.stopPropagation()}
            onKeyDown={ev => ev.stopPropagation()}
            onKeyUp={ev => ev.stopPropagation()}
            onClick={ev => {
              ev.stopPropagation();
              deleteQueryChatTurns(store, compositeItem());
            }}>
            <i class="bi bi-trash" />
          </button>
        </Show>
        <Show when={showTitle() && isHighlighted()}>
          <div class="absolute pointer-events-none rounded-item"
            style={`left: 0px; top: 0px; ` +
              `width: ${boundsPx().w}px; height: ${titleHeightPx()}px; ` +
              `background-color: ${highlightColor()}; ` +
              `z-index: ${Z_INDEX_LOCAL_HIGHLIGHT};`} />
        </Show>
        <Show when={isHighlighted()}>
          <div class="absolute pointer-events-none rounded-item"
            style={`left: 0px; top: ${bodyTopPx()}px; ` +
              `width: ${boundsPx().w}px; height: ${bodyHeightPx()}px; ` +
              `background-color: ${highlightColor()}; ` +
              `z-index: ${Z_INDEX_LOCAL_HIGHLIGHT};`} />
        </Show>
        <Show when={queryChatActivityPlacement() != null}>
          <QueryChatCompletedActivityTrace
            queryId={queryChatActivityPlacement()!.queryId}
            sectionRootId={compositeItem().id}
            activity={queryChatActivityPlacement()!.activity}
            turnNumber={queryChatActivityPlacement()!.turnNumber}
            boundsPx={queryChatActivityBoundsPx()} />
        </Show>
        <For each={childVes()}>{(childVe, index) => {
          const gapAfterBoundsPx = () => linearSelectionGapAfterBoundsPx(
            childVe.get().boundsPx,
            childVes()[index() + 1]?.get().boundsPx ?? null,
            boundsPx().w,
          );
          return (
            <>
              <VisualElement_Desktop visualElement={childVe.get()} suppressLocalShadow={props.suppressLocalShadow} />
              <Show when={activeChildPath() === VeFns.veToPath(childVe.get()) && shouldShowFocusRingForVisualElement(store, () => childVe.get())}>
                {(() => {
                  const focusBoundsPx = childFocusBoundsPx(childVe.get().boundsPx, isPage(childVe.get().displayItem));
                  return (
                    <div class="absolute pointer-events-none select-none"
                      contentEditable={false}
                      style={`left: ${focusBoundsPx.x}px; top: ${focusBoundsPx.y}px; ` +
                        `width: ${focusBoundsPx.w}px; height: ${focusBoundsPx.h}px; ` +
                        `box-shadow: ${FOCUS_RING_BOX_SHADOW}; z-index: ${Z_INDEX_LOCAL_HIGHLIGHT + 1};`} />
                  );
                })()}
              </Show>
              <LinearSelectionGapCover
                enabled={linearTextEditIsActive}
                boundsPx={gapAfterBoundsPx} />
            </>
          );
        }}</For>
        <Show when={store.perVe.getMovingItemIsOverAttachComposite(vePath())}>
          <div class={`absolute border border-black`}
            style={`left: ${attachCompositeBoundsPx().x}px; top: ${attachCompositeBoundsPx().y}px; width: ${attachCompositeBoundsPx().w}px; height: ${attachCompositeBoundsPx().h}px;`} />
        </Show>
        <Show when={showMoveOutOfCompositeArea()}>
          <CompositeMoveOutHandle boundsPx={moveOutOfCompositeBox()} active={store.perVe.getMouseIsOverCompositeMoveOut(vePath())} vePath={vePath()} />
        </Show>
        <MoveSourceOutlines outlines={props.visualElement.moveSourceOutlines} />
        <Show when={store.perVe.getMovingItemIsOver(vePath()) &&
          moveOverInsertLineBoundsPx()}>
          {lineBoundsPx => (
            <div class="absolute pointer-events-none bg-black"
              style={`left: ${lineBoundsPx().x}px; top: ${lineBoundsPx().y - 1}px; width: ${lineBoundsPx().w}px; height: 2px;`} />
          )}
        </Show>
        <Show when={linkHasTriangle(props.visualElement.linkItemMaybe) &&
          !(isPopup() && (props.visualElement.actualLinkItemMaybe == null)) &&
          showTriangleDetail()}>
          <InfuLinkTriangle visualElement={props.visualElement} />
        </Show>
      </div>
      {renderFocusRingMaybe()}
      <Show when={showResizeTriangle()}>
        <div class="absolute border border-transparent pointer-events-none"
          style={`left: 0px; top: 0px; width: ${boundsPx().w}px; height: ${boundsPx().h}px; z-index: 3; outline: 0px solid transparent;`}>
          <div class="absolute"
            style={"width: 0px; height: 0px; bottom: 0px; right: 0px;"}>
            <InfuResizeTriangle />
          </div>
        </div>
      </Show>
      <Show when={store.perVe.getAutoMovedIntoView(vePath())}>
        <div class="absolute pointer-events-none rounded-item"
          style={autoMovedIntoViewWarningStyle(boundsPx().w, boundsPx().h)} />
      </Show>
    </div>
  );
};
