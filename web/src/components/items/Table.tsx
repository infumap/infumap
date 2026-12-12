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

import { edit_inputListener, edit_tableColumnHeaderTabKeyHandler } from "../../input/edit";
import { Component, createMemo, For, Match, onMount, Show, Switch, createEffect, onCleanup } from "solid-js";
import { ATTACH_AREA_SIZE_PX, COMPOSITE_MOVE_OUT_AREA_MARGIN_PX, COMPOSITE_MOVE_OUT_AREA_SIZE_PX, GRID_SIZE, LINE_HEIGHT_PX, PADDING_PROP, TABLE_COL_HEADER_HEIGHT_BL, TABLE_TITLE_HEADER_HEIGHT_BL, Z_INDEX_LOCAL_HIGHLIGHT, Z_INDEX_LOCAL_OVERLAY } from "../../constants";
import { itemCanEdit } from "../../items/base/capabilities-item";
import { FOCUS_RING_BOX_SHADOW, tableHeaderBackgroundColor } from "../../style";
import { TableFns, asTableItem, tableColHeaderHeightBl, tableHeaderHeightBl, tableTitleHeaderHeightBl } from "../../items/table-item";
import { VisualElement_LineItem, VisualElement_Desktop, VisualElementProps } from "../VisualElement";
import { VesCache } from "../../layout/ves-cache";
import { compositeMoveOutHitboxBoundsPx } from "../../layout/composite-move-out";
import { BoundingBox } from "../../util/geometry";
import { useStore } from "../../store/StoreProvider";
import { MoveSourceOutlines } from "./MoveSourceOutlines";
import { VisualElementFlags, VeFns } from "../../layout/visual-element";
import { linkHasTriangle } from "../../layout/link-triangle";
import { rearrangeTableAfterScroll } from "../../layout/arrange/table";
import { tabularColumnLayouts } from "../../layout/tabular";
import { InfuLinkTriangle } from "../library/InfuLinkTriangle";
import { itemState } from "../../store/ItemState";
import { asCompositeItem, isComposite } from "../../items/composite-item";
import { InfuResizeTriangle } from "../library/InfuResizeTriangle";
import { arrangeNow } from "../../layout/arrange";
import { CompositeMoveOutHandle } from "./CompositeMoveOutHandle";
import { AttachmentsOverflowMarker, HiddenAttachmentsMarker } from "./HiddenAttachmentsMarker";
import { TableCellAttachments } from "./TableCellAttachments";
import { autoMovedIntoViewWarningStyle, desktopStackRootStyle, documentPageMoveOutBoxPxMaybe, effectiveFlowItemWidthGrMaybe, shouldShowFocusRingForVisualElement, highlightStyle, shouldShowMoveOutHandle } from "./helper";
import { TableHeaderMarks } from "./TableHeaderMarks";


// REMINDER: it is not valid to access VesCache in the item components (will result in heisenbugs)

export const Table_Desktop: Component<VisualElementProps> = (props: VisualElementProps) => {
  const store = useStore();

  const tableItem = () => asTableItem(props.visualElement.displayItem);
  const canEdit = () => itemCanEdit(tableItem());
  // The title sits in a pointer-events-none layer. While editing it must take pointer events itself, or clicks land
  // on the item below: the caret is lost on a second click, double-click can't select a word, and Shift+right-click
  // gets no native menu.
  const isEditingTitle = () =>
    canEdit() && store.overlay.textEditInfo()?.itemPath == vePath() && store.overlay.textEditInfo()?.colNum == null;
  let titleDiv: HTMLDivElement | undefined;
  // Editing a long title scrolls it horizontally to follow the caret. The ellipsis is laid out against the unscrolled
  // box, so a leftover scroll offset after editing shifts the truncated text out of view.
  createEffect(() => {
    if (!isEditingTitle() && titleDiv != null) { titleDiv.scrollLeft = 0; }
  });
  const isPopup = () => !(!(props.visualElement.flags & VisualElementFlags.Popup));
  const vePath = () => VeFns.veToPath(props.visualElement);
  const showTitle = () => tableTitleHeaderHeightBl(tableItem()) > 0;
  const showColHeader = () => tableColHeaderHeightBl(tableItem()) > 0;
  const boundsPx = () => props.visualElement.boundsPx;
  const viewportBoundsPx = () => {
    if (props.visualElement.viewportBoundsPx == null) {
      throw "Table_Desktop: viewportBoundsPx is null " + VeFns.veToPath(props.visualElement);
    }
    return props.visualElement.viewportBoundsPx;
  }
  const spatialWidthGr = () => {
    const effectiveWidthGr = effectiveFlowItemWidthGrMaybe(props.visualElement);
    if (effectiveWidthGr != null) {
      return effectiveWidthGr;
    }
    if (props.visualElement.linkItemMaybe != null) {
      const parent = itemState.get(props.visualElement.linkItemMaybe.parentId)!;
      if (isComposite(parent)) {
        return asCompositeItem(parent).spatialWidthGr;
      }
      return props.visualElement.linkItemMaybe.spatialWidthGr;
    }
    const parent = itemState.get(tableItem().parentId)!;
    if (isComposite(parent)) {
      return asCompositeItem(parent).spatialWidthGr;
    }
    return tableItem().spatialWidthGr;
  }
  const spatialHeightGr = () => {
    if (props.visualElement.linkItemMaybe != null) {
      return props.visualElement.linkItemMaybe.spatialHeightGr;
    }
    return tableItem().spatialHeightGr;
  }
  const blockSizePx = () => {
    if (props.visualElement.blockSizePx != null) {
      return props.visualElement.blockSizePx;
    }
    const sizeBl = { w: spatialWidthGr() / GRID_SIZE, h: spatialHeightGr() / GRID_SIZE };
    return { w: boundsPx().w / sizeBl.w, h: boundsPx().h / sizeBl.h };
  }
  const displayWidthBl = () => boundsPx().w / blockSizePx().w;
  const rootTopPx = () => boundsPx().y + ((props.visualElement.flags & VisualElementFlags.Fixed) ? store.topToolbarHeightPx() : 0);
  const viewportBoundsLocalPx = (): BoundingBox => ({
    x: viewportBoundsPx().x - boundsPx().x,
    y: viewportBoundsPx().y - boundsPx().y,
    w: viewportBoundsPx().w,
    h: viewportBoundsPx().h,
  });
  const showTriangleDetail = () => (blockSizePx().h / LINE_HEIGHT_PX) > 0.5;
  const positionClass = () => (props.visualElement.flags & VisualElementFlags.Fixed) ? 'fixed' : 'absolute';
  const titleHeaderHeightPx = () => blockSizePx().h * tableTitleHeaderHeightBl(tableItem());
  const colHeaderHeightPx = () => blockSizePx().h * tableColHeaderHeightBl(tableItem());
  const scale = () => blockSizePx().h / LINE_HEIGHT_PX;
  const overRowSpanBl = () =>
    TableFns.tableRowSpanBl(store, props.visualElement, Math.max(0, store.perVe.getMoveOverRowNumber(vePath())));
  const overPosRowPx = (): number => {
    const rowBl = overRowSpanBl().offsetBl - store.perItem.getTableScrollYPos(VeFns.veidFromVe(props.visualElement)) + tableHeaderHeightBl(tableItem());
    return rowBl * blockSizePx().h;
  };
  // The row insertion line, which is midway across rows kept empty for the items being moved.
  const overLineRowPx = (): number => {
    const lineBl = TableFns.tableInsertionLineOffsetBl(store, props.visualElement, Math.max(0, store.perVe.getMoveOverRowNumber(vePath())));
    return (lineBl - store.perItem.getTableScrollYPos(VeFns.veidFromVe(props.visualElement)) + tableHeaderHeightBl(tableItem())) * blockSizePx().h;
  };
  const insertBoundsPx = (): BoundingBox => {
    const colNum = store.perVe.getMoveOverColAttachmentNumber(vePath());
    const columns = tabularColumnLayouts(tableItem(), displayWidthBl());
    const offsetBl = columns[Math.min(colNum, columns.length - 1)]?.endBl ?? displayWidthBl();
    return {
      x: blockSizePx().w * offsetBl,
      y: overPosRowPx(),
      w: 4,
      h: overRowSpanBl().heightBl * blockSizePx().h
    };
  }
  const attachBoundsPx = (): BoundingBox => {
    return {
      x: boundsPx().w - ATTACH_AREA_SIZE_PX - 2,
      y: 0,
      w: ATTACH_AREA_SIZE_PX,
      h: ATTACH_AREA_SIZE_PX,
    }
  }
  const attachInsertBarPx = (): BoundingBox => {
    const insertIndex = store.perVe.getMoveOverAttachmentIndex(vePath());
    const attachmentBlockSizePx = props.visualElement.attachmentBlockSizePx ?? blockSizePx().w;
    const xOffset = insertIndex === 0 ? -4 : -2;
    return {
      x: boundsPx().w - insertIndex * attachmentBlockSizePx + xOffset,
      y: -attachmentBlockSizePx / 2,
      w: 4,
      h: attachmentBlockSizePx,
    };
  }
  const attachCompositeBoundsPx = (): BoundingBox => {
    return {
      x: 0,
      y: boundsPx().h - 1,
      w: boundsPx().w - 2,
      h: 1,
    };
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
  const moveOverIndicator = () => {
    store.touchToolbarDependency();
    return TableFns.tableMoveOverIndicator(store, props.visualElement, Math.max(0, store.perVe.getMoveOverRowNumber(vePath())));
  };
  // The shaded area for a drop in a sorted container: the table body, or the visible part of an expanded container's rows.
  const moveOverShadeBoundsPx = (): BoundingBox => {
    const indicator = moveOverIndicator();
    const viewport = viewportBoundsLocalPx();
    const bodyTopPx = viewport.y + 1;
    const bodyBottomPx = viewport.y + viewport.h - 1;
    if (indicator.kind != "shade-rows") {
      return { x: viewport.x + 1, y: bodyTopPx, w: viewport.w - 2, h: bodyBottomPx - bodyTopPx };
    }
    const rowsTopBl = tableHeaderHeightBl(tableItem()) - store.perItem.getTableScrollYPos(VeFns.veidFromVe(props.visualElement));
    const topPx = Math.max(bodyTopPx, (rowsTopBl + indicator.offsetBl) * blockSizePx().h);
    const bottomPx = Math.min(bodyBottomPx, (rowsTopBl + indicator.offsetBl + indicator.heightBl) * blockSizePx().h);
    return { x: viewport.x + 1, y: topPx, w: viewport.w - 2, h: Math.max(0, bottomPx - topPx) };
  };
  const moveOverChildContainerPath = () => store.perVe.getMoveOverChildContainerPath(vePath());

  const columnSpecs = createMemo(() => {
    return tabularColumnLayouts(tableItem(), displayWidthBl()).map(column => ({
      idx: column.index,
      startPosPx: column.startBl * blockSizePx().w,
      endPosPx: column.endBl * blockSizePx().w,
      name: column.name,
      isLast: column.isLast,
    }));
  });

  const showMoveOutOfCompositeArea = () => shouldShowMoveOutHandle(store, props.visualElement);

  const keyDownHandler = (ev: KeyboardEvent) => {
    if (edit_tableColumnHeaderTabKeyHandler(store, ev)) { return; }
    if (ev.key === "Escape") {
      ev.preventDefault();
      ev.stopPropagation();
      store.overlay.setTextEditInfo(store.history, null, true);
      arrangeNow(store, "table-escape-exit-edit");
    }
  };

  // Check if this table is currently focused (via focusPath or textEditInfo)
  const isFocused = () => {
    const focusPath = store.history.getFocusPath();
    const textEditInfo = store.overlay.textEditInfo();
    return focusPath === vePath() || (textEditInfo != null && textEditInfo.itemPath === vePath());
  };

  const shadowClass = () => {
    if (isPopup()) {
      return `absolute border border-transparent rounded-item shadow-xl blur-md bg-neutral-700`;
    }
    return `absolute border border-transparent rounded-item shadow-xl`;
  };

  const renderShadowMaybe = () =>
    <Show when={!(props.visualElement.flags & VisualElementFlags.InsideCompositeOrDoc) &&
      !(props.visualElement.flags & VisualElementFlags.DockItem)}>
      <>
        <Show when={!props.suppressLocalShadow}>
          <div class={`${shadowClass()}`}
            style={`left: 0px; top: ${titleHeaderHeightPx()}px; width: ${boundsPx().w}px; height: ${boundsPx().h - titleHeaderHeightPx()}px; z-index: 0;`} />
        </Show>
        {/* Inset 1px and rounded so it sits inside the border drawn above: at the same bounds, fractional
            geometry can snap this fill half a device pixel past the border, and square corners show outside
            the rounded border. */}
        <div class="absolute bg-white rounded-item pointer-events-none"
          style={`left: 1px; top: ${titleHeaderHeightPx() + 1}px; width: ${boundsPx().w - 2}px; height: ${boundsPx().h - titleHeaderHeightPx() - 2}px; z-index: 0;`} />
      </>
    </Show>;

  const renderFocusRingMaybe = () =>
    <Show when={isFocused() && shouldShowFocusRingForVisualElement(store, () => props.visualElement)}>
      <div class="absolute pointer-events-none rounded-item"
        style={`left: 0px; top: ${titleHeaderHeightPx()}px; width: ${boundsPx().w}px; height: ${boundsPx().h - titleHeaderHeightPx()}px; ` +
          `box-shadow: ${FOCUS_RING_BOX_SHADOW}; z-index: ${Z_INDEX_LOCAL_HIGHLIGHT};`} />
    </Show>;

  const renderNotDetailed = () =>
    <div class={`absolute border border-item-border rounded-item bg-white ${props.suppressLocalShadow ? "" : "hover:shadow-md"}`}
      style={`left: 0px; top: ${titleHeaderHeightPx()}px; width: ${boundsPx().w}px; height: ${boundsPx().h - titleHeaderHeightPx()}px; z-index: 1;`} />;

  const renderDetailed = () =>
    <>
      <Show when={showTitle() && ((props.visualElement.flags & VisualElementFlags.FindHighlighted) || (props.visualElement.flags & VisualElementFlags.SelectionHighlighted))}>
        <div class="absolute pointer-events-none rounded-item"
          style={`left: 0px; top: 0px; ` +
            `width: ${boundsPx().w}px; height: ${titleHeaderHeightPx()}px; ` +
            `${highlightStyle(props.visualElement.flags)}` +
            `z-index: ${Z_INDEX_LOCAL_HIGHLIGHT};`} />
      </Show>
      <Show when={(props.visualElement.flags & VisualElementFlags.FindHighlighted) || (props.visualElement.flags & VisualElementFlags.SelectionHighlighted)}>
        <div class="absolute pointer-events-none rounded-item"
          style={`left: ${viewportBoundsLocalPx().x}px; top: ${viewportBoundsLocalPx().y}px; ` +
            `width: ${viewportBoundsLocalPx().w}px; height: ${viewportBoundsLocalPx().h}px; ` +
            `${highlightStyle(props.visualElement.flags)}` +
            `z-index: ${Z_INDEX_LOCAL_HIGHLIGHT};`} />
      </Show>
      <TableChildArea visualElement={props.visualElement} />
      <div class={`absolute pointer-events-none ${!props.suppressLocalShadow && store.perVe.getMouseIsOver(vePath()) ? 'shadow-md' : ''}`}
        style={`left: 0px; top: 0px; width: ${boundsPx().w}px; height: ${boundsPx().h}px; z-index: 2;`}>
        <Show when={showTitle()}>
          <div ref={titleDiv} id={VeFns.veToPath(props.visualElement) + ":title"}
            class={`absolute font-bold overflow-hidden whitespace-nowrap ` +
              (isEditingTitle() ? "pointer-events-auto select-text cursor-text" : "text-ellipsis")}
            style={`left: 0px; top: 0px; ` +
              `width: ${boundsPx().w / scale()}px; height: ${titleHeaderHeightPx() / scale()}px; ` +
              `line-height: ${LINE_HEIGHT_PX * TABLE_TITLE_HEADER_HEIGHT_BL}px; ` +
              `transform: scale(${scale()}); transform-origin: top left; ` +
              `outline: 0px solid transparent;`}
            contentEditable={isEditingTitle()}
            spellcheck={isEditingTitle()}
            onKeyDown={keyDownHandler}
            onInput={ev => { ev.stopPropagation(); edit_inputListener(store, ev); }}>
            {tableItem().title}
          </div>
        </Show>
        <div class={`absolute border border-item-border rounded-item pointer-events-none`}
          style={`left: 0px; top: ${titleHeaderHeightPx()}px; width: ${boundsPx().w}px; height: ${boundsPx().h - titleHeaderHeightPx()}px;`} />
        <Show when={showColHeader()}>
          {/* A table has no color of its own, so uses the default page color. */}
          <div class={`absolute border border-item-border rounded-t-item`}
            style={`left: 0px; top: ${titleHeaderHeightPx()}px; width: ${boundsPx().w}px; height: ${colHeaderHeightPx()}px; ` +
              `background-color: ${tableHeaderBackgroundColor(0)};`} />
        </Show>

        <For each={VesCache.render.getAttachments(VeFns.veToPath(props.visualElement))()}>{attachmentVe =>
          <VisualElement_Desktop visualElement={attachmentVe.get()} suppressLocalShadow={props.suppressLocalShadow} />
        }</For>
        <AttachmentsOverflowMarker visualElement={props.visualElement} />
        <Show when={showMoveOutOfCompositeArea()}>
          <CompositeMoveOutHandle boundsPx={moveOutOfCompositeBox()} active={store.perVe.getMouseIsOverCompositeMoveOut(vePath())} vePath={vePath()} />
        </Show>
        <Show when={linkHasTriangle(props.visualElement.linkItemMaybe) &&
          !(isPopup() && (props.visualElement.actualLinkItemMaybe == null)) &&
          showTriangleDetail()}>
          <InfuLinkTriangle visualElement={props.visualElement} />
        </Show>
        <Show when={showTriangleDetail()}>
          <InfuResizeTriangle />
        </Show>
      </div>
      <Show when={showColHeader()}>
        <div class="absolute"
          style={`left: ${viewportBoundsLocalPx().x}px; top: ${viewportBoundsLocalPx().y - colHeaderHeightPx()}px; ` +
            `width: ${viewportBoundsLocalPx().w}px; height: ${colHeaderHeightPx()}px; z-index: 2;`}>
          <For each={columnSpecs()}>{spec =>
            <div id={VeFns.veToPath(props.visualElement) + ":col" + spec.idx}
              title={tableItem().tableColumns[spec.idx]?.field ? `Field “${tableItem().tableColumns[spec.idx].field}”` : undefined}
              class={`absolute whitespace-nowrap overflow-hidden`}
              style={`left: ${spec.startPosPx + PADDING_PROP * blockSizePx().w}px; top: 0px; ` +
                `width: ${(spec.endPosPx - spec.startPosPx - PADDING_PROP * blockSizePx().w) / scale()}px; height: ${colHeaderHeightPx() / scale()}px; ` +
                `line-height: ${LINE_HEIGHT_PX * TABLE_COL_HEADER_HEIGHT_BL}px; ` +
                `transform: scale(${scale()}); transform-origin: top left;` +
                `outline: 0px solid transparent;`}
              contentEditable={canEdit() && store.overlay.textEditInfo()?.itemPath == vePath() && store.overlay.textEditInfo()?.colNum == spec.idx}
              spellcheck={canEdit() && store.overlay.textEditInfo()?.itemPath == vePath() && store.overlay.textEditInfo()?.colNum == spec.idx}
              onKeyDown={keyDownHandler}
              onInput={ev => { ev.stopPropagation(); edit_inputListener(store, ev, false); }}>
              {spec.name}
              <TableHeaderMarks menu={!canEdit() || !store.perVe.getMouseIsOver(vePath()) ? "none"
                  : store.mouseOverTableHeader.get()?.path == vePath() &&
                    store.mouseOverTableHeader.get()?.menuColNum == spec.idx ? "full" : "faint"}
                editing={store.overlay.textEditInfo()?.itemPath == vePath() && store.overlay.textEditInfo()?.colNum == spec.idx} />
            </div>
          }</For>
        </div>
      </Show>
      <div class="absolute pointer-events-none"
        style={`left: ${viewportBoundsLocalPx().x}px; top: ${viewportBoundsLocalPx().y - colHeaderHeightPx()}px; ` +
          `width: ${viewportBoundsLocalPx().w}px; height: ${viewportBoundsLocalPx().h + colHeaderHeightPx()}px; z-index: 2;`}>
        <For each={columnSpecs()}>{spec =>
          <Show when={!spec.isLast}>
            <div class="absolute"
              style={`background-color: var(--color-item-border); left: ${spec.endPosPx}px; width: 1px; top: 0px; height: ${viewportBoundsLocalPx().h + colHeaderHeightPx()}px`} />
          </Show>
        }</For>
      </div>
      <div class="absolute pointer-events-none overflow-hidden"
        style={`left: ${viewportBoundsLocalPx().x}px; top: ${tableHeaderHeightBl(tableItem()) * blockSizePx().h}px; ` +
          `width: ${viewportBoundsLocalPx().w}px; ` +
          `height: ${Math.max(0, viewportBoundsLocalPx().y + viewportBoundsLocalPx().h - tableHeaderHeightBl(tableItem()) * blockSizePx().h)}px; ` +
          `z-index: ${Z_INDEX_LOCAL_OVERLAY};`}>
        <MoveSourceOutlines outlines={props.visualElement.moveSourceOutlines}
          offsetYPx={-store.perItem.getTableScrollYPos(VeFns.veidFromVe(props.visualElement)) * blockSizePx().h} />
      </div>
      <Show when={store.perVe.getMovingItemIsOverAttach(vePath()) &&
        store.perVe.getMoveOverAttachmentIndex(vePath()) >= 0}>
        <div class="absolute bg-black pointer-events-none"
          style={`left: ${attachInsertBarPx().x}px; top: ${attachInsertBarPx().y}px; width: ${attachInsertBarPx().w}px; height: ${attachInsertBarPx().h}px; z-index: ${Z_INDEX_LOCAL_OVERLAY};`} />
      </Show>
      <Show when={store.perVe.getMovingItemIsOver(vePath()) &&
        store.perVe.getMoveOverRowNumber(vePath()) > -1 &&
        store.perVe.getMoveOverColAttachmentNumber(vePath()) < 0 &&
        moveOverChildContainerPath() == null &&
        !store.perVe.getMovingItemIsOverAttach(vePath()) &&
        !store.perVe.getMovingItemIsOverAttachComposite(vePath()) &&
        moveOverIndicator().kind == "line"}>
        <div class="absolute border border-black"
          style={`left: 0px; top: ${overLineRowPx()}px; width: ${boundsPx().w}px; height: 1px; z-index: ${Z_INDEX_LOCAL_OVERLAY};`} />
      </Show>
      <Show when={store.perVe.getMovingItemIsOver(vePath()) &&
        store.perVe.getMoveOverColAttachmentNumber(vePath()) >= 0 &&
        moveOverChildContainerPath() == null &&
        !store.perVe.getMovingItemIsOverAttach(vePath()) &&
        !store.perVe.getMovingItemIsOverAttachComposite(vePath())}>
        <div class="absolute border border-black bg-black"
          style={`left: ${insertBoundsPx().x}px; top: ${insertBoundsPx().y}px; width: ${insertBoundsPx().w}px; height: ${insertBoundsPx().h}px; z-index: ${Z_INDEX_LOCAL_OVERLAY};`} />
      </Show>
      <Show when={store.perVe.getMovingItemIsOver(vePath()) &&
        store.perVe.getMoveOverColAttachmentNumber(vePath()) < 0 &&
        moveOverChildContainerPath() == null &&
        !store.perVe.getMovingItemIsOverAttach(vePath()) &&
        !store.perVe.getMovingItemIsOverAttachComposite(vePath()) &&
        moveOverIndicator().kind != "line"}>
        <div class="absolute pointer-events-none"
          style={`background-color: #0044ff0a; ` +
            `left: ${moveOverShadeBoundsPx().x}px; top: ${moveOverShadeBoundsPx().y}px; ` +
            `width: ${moveOverShadeBoundsPx().w}px; height: ${moveOverShadeBoundsPx().h}px; z-index: ${Z_INDEX_LOCAL_OVERLAY};`} />
      </Show>
      <Show when={store.perVe.getMovingItemIsOverAttachComposite(vePath())}>
        <div class="absolute border border-black pointer-events-none"
          style={`left: ${attachCompositeBoundsPx().x}px; top: ${attachCompositeBoundsPx().y}px; width: ${attachCompositeBoundsPx().w}px; height: ${attachCompositeBoundsPx().h}px; z-index: ${Z_INDEX_LOCAL_OVERLAY};`} />
      </Show>
    </>;

  return (
    <div class={positionClass()}
      style={`left: ${boundsPx().x}px; top: ${rootTopPx()}px; width: ${boundsPx().w}px; height: ${boundsPx().h}px; ${desktopStackRootStyle(props.visualElement)}`}>
      <Switch>
        <Match when={!(props.visualElement.flags & VisualElementFlags.Detailed)}>
          {renderShadowMaybe()}
          {renderNotDetailed()}
          {renderFocusRingMaybe()}
        </Match>
        <Match when={props.visualElement.flags & VisualElementFlags.Detailed}>
          {renderShadowMaybe()}
          {renderDetailed()}
          {renderFocusRingMaybe()}
        </Match>
      </Switch>
      <Show when={store.perVe.getAutoMovedIntoView(vePath())}>
        <div class="absolute pointer-events-none rounded-item"
          style={autoMovedIntoViewWarningStyle(boundsPx().w, boundsPx().h)} />
      </Show>
    </div>
  );
}


const TableChildArea: Component<VisualElementProps> = (props: VisualElementProps) => {
  const store = useStore();

  let outerDiv: HTMLDivElement | undefined;

  const QUANTIZE_SCROLL_TIMEOUT_MS = 600;

  let scrollDoneTimer: any = null;
  let pendingProgrammaticScrollTop: number | null = null;
  let syncScrollFrame: number | null = null;
  let syncScrollTimeout: any = null;

  const veid = () => VeFns.veidFromVe(props.visualElement);

  function syncScrollTopFromStore() {
    if (!outerDiv) { return; }
    const scrollTop = store.perItem.getTableScrollYPos(veid()) * blockHeightPx();
    if (Math.abs(outerDiv.scrollTop - scrollTop) > 0.5) {
      pendingProgrammaticScrollTop = scrollTop;
      outerDiv.scrollTop = scrollTop;
    }
  }

  function scheduleScrollTopSync(_dependencyKey?: string) {
    syncScrollTopFromStore();
    queueMicrotask(syncScrollTopFromStore);
    if (syncScrollFrame != null) {
      cancelAnimationFrame(syncScrollFrame);
    }
    syncScrollFrame = requestAnimationFrame(() => {
      syncScrollTopFromStore();
      syncScrollFrame = requestAnimationFrame(() => {
        syncScrollFrame = null;
        syncScrollTopFromStore();
      });
    });
    if (syncScrollTimeout != null) {
      clearTimeout(syncScrollTimeout);
    }
    syncScrollTimeout = setTimeout(() => {
      syncScrollTimeout = null;
      syncScrollTopFromStore();
    }, 0);
  }

  function scrollDoneHandler() {
    const prevScrollYPos = store.perItem.getTableScrollYPos(veid());
    const maxScrollTop = Math.max(0, outerDiv!.scrollHeight - outerDiv!.clientHeight);
    // Keep the partial first row at the bottom and respect browser scroll limits.
    outerDiv!.scrollTop = maxScrollTop - outerDiv!.scrollTop < 1
      ? maxScrollTop
      : Math.round(prevScrollYPos) * blockHeightPx();
    const newScrollYPos = outerDiv!.scrollTop / blockHeightPx();
    store.perItem.setTableScrollYPos(veid(), newScrollYPos);
    scrollDoneTimer = null;
    rearrangeTableAfterScroll(store, props.visualElement.parentPath!, veid(), prevScrollYPos);
  }

  const blockHeightPx = () => props.visualElement.blockSizePx!.h;
  const viewportBoundsPx = () => {
    if (props.visualElement.viewportBoundsPx == null) {
      throw "TableChildArea: viewportBoundsPx is null " + VeFns.veToPath(props.visualElement);
    }
    return props.visualElement.viewportBoundsPx;
  }
  const viewportBoundsLocalPx = (): BoundingBox => ({
    x: viewportBoundsPx().x - props.visualElement.boundsPx.x,
    y: viewportBoundsPx().y - props.visualElement.boundsPx.y,
    w: viewportBoundsPx().w,
    h: viewportBoundsPx().h,
  });

  const scrollHandler = (_ev: Event) => {
    if (pendingProgrammaticScrollTop != null &&
      Math.abs((outerDiv!)!.scrollTop - pendingProgrammaticScrollTop) < 0.5) {
      pendingProgrammaticScrollTop = null;
      return;
    }
    if (VesCache.arrange.isInProgress() ||
      store.anItemIsMoving.get() ||
      (props.visualElement.flags & VisualElementFlags.Moving)) {
      if (scrollDoneTimer != null) {
        clearTimeout(scrollDoneTimer);
        scrollDoneTimer = null;
      }
      scheduleScrollTopSync();
      return;
    }
    if (scrollDoneTimer != null) { clearTimeout(scrollDoneTimer); }
    scrollDoneTimer = setTimeout(scrollDoneHandler, QUANTIZE_SCROLL_TIMEOUT_MS);
    const prevScrollYPos = store.perItem.getTableScrollYPos(veid());
    store.perItem.setTableScrollYPos(veid(), (outerDiv!)!.scrollTop / blockHeightPx());
    rearrangeTableAfterScroll(store, props.visualElement.parentPath!, veid(), prevScrollYPos);
  }

  onMount(() => {
    scheduleScrollTopSync();
  });

  createEffect(() => {
    const bounds = props.visualElement.boundsPx;
    const viewport = viewportBoundsPx();
    const childAreaHeight = props.visualElement.childAreaBoundsPx!.h;
    const blockHeight = blockHeightPx();
    const flags = props.visualElement.flags;
    const scrollYPos = store.perItem.getTableScrollYPos(veid());
    const anItemIsMoving = store.anItemIsMoving.get();
    scheduleScrollTopSync([
      bounds.x, bounds.y, bounds.w, bounds.h,
      viewport.x, viewport.y, viewport.w, viewport.h,
      childAreaHeight, blockHeight, flags, scrollYPos, anItemIsMoving,
    ].join(":"));
  });

  onCleanup(() => {
    if (scrollDoneTimer != null) {
      clearTimeout(scrollDoneTimer);
      scrollDoneTimer = null;
    }
    if (syncScrollFrame != null) {
      cancelAnimationFrame(syncScrollFrame);
      syncScrollFrame = null;
    }
    if (syncScrollTimeout != null) {
      clearTimeout(syncScrollTimeout);
      syncScrollTimeout = null;
    }
  });

  const renderVisibleItems = () =>
    <For each={VesCache.render.getChildren(VeFns.veToPath(props.visualElement))()}>{childVes =>

      <>
        <VisualElement_LineItem visualElement={childVes.get()} />
        <For each={VesCache.render.getAttachments(VeFns.veToPath(childVes.get()))()}>{attachment =>
          <>
            <VisualElement_LineItem visualElement={attachment.get()} />
            <TableCellAttachments cellVe={attachment.get()} />
          </>
        }</For>
        <HiddenAttachmentsMarker tableVe={props.visualElement} rowVe={childVes.get()} rowWidthPx={viewportBoundsLocalPx().w} />
      </>
    }</For>;

  return (
    <div ref={outerDiv}
      id={props.visualElement.displayItem.id}
      class="absolute"
      style={`left: ${viewportBoundsLocalPx().x}px; top: ${viewportBoundsLocalPx().y}px; ` +
        `width: ${viewportBoundsLocalPx().w}px; height: ${viewportBoundsLocalPx().h}px; overflow-y: auto; z-index: 1;`}
      onscroll={scrollHandler}>
      <div class='absolute' style={`width: ${viewportBoundsLocalPx().w}px; height: ${props.visualElement.childAreaBoundsPx!.h}px;`}>
        {renderVisibleItems()}
      </div>
    </div>
  );
}
