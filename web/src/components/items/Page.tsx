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

import { Component, For, Match, Show, Switch } from "solid-js";

import { VesCache } from "../../layout/ves-cache";
import { ArrangeAlgorithm, PageFns, asPageItem, isPage } from "../../items/page-item";
import { CHAT_ICON_CLASS } from "../../items/query-item";
import { ATTACH_AREA_SIZE_PX, COMPOSITE_ITEM_GAP_BL, COMPOSITE_MOVE_OUT_AREA_MARGIN_PX, COMPOSITE_MOVE_OUT_AREA_SIZE_PX, CONTAINER_IN_COMPOSITE_PADDING_PX, FONT_SIZE_PX, GRID_SIZE, LINE_HEIGHT_PX, LIST_PAGE_TOP_PADDING_PX, MIN_DETAILED_CHILD_SCALE, NATURAL_BLOCK_SIZE_PX, PAGE_DOCUMENT_LEFT_MARGIN_BL, PAGE_DOCUMENT_RIGHT_MARGIN_BL, PAGE_DOCUMENT_TOP_MARGIN_PX } from "../../constants";
import { useStore } from "../../store/StoreProvider";
import { MoveSourceOutlines } from "./MoveSourceOutlines";
import { VisualElementProps } from "../VisualElement";
import { HitboxFlags } from "../../layout/hitbox";
import { BoundingBox, zeroBoundingBoxTopLeft } from "../../util/geometry";
import { itemState } from "../../store/ItemState";
import { ContainerItem } from "../../items/base/container-item";
import { Uid } from "../../util/uid";
import { MOUSE_RIGHT } from "../../input/mouse_down";
import { VisualElementFlags, VeFns, VisualElement, type ListPageRowBand } from "../../layout/visual-element";
import { PermissionFlags } from "../../items/base/permission-flags-item";
import { asCompositeItem, isComposite } from "../../items/composite-item";
import { Page_Opaque } from "./Page_Opaque";
import { Page_Trash } from "./Page_Trash";
import { Page_Translucent } from "./Page_Translucent";
import { Page_Root } from "./Page_Root";
import { Page_CalendarPreview } from "./Page_CalendarPreview";
import { Page_EmbeddedInteractive } from "./Page_EmbeddedInteractive";
import { Page_Umbrella } from "./Page_Umbrella";
import { Page_Dock } from "./Page_Dock";
import { Page_Popup } from "./Page_Popup";
import { Page_QueryWorkspace } from "./Page_QueryWorkspace";
import { pageAttachInsertBarBoundsPx } from "./PageAttachments";
import { outlineTextWidthPx } from "./LineItemOutline";
import { calculateCalendarDimensionsForVisualElement, calculateCalendarWindowForPage, decodeCalendarCombinedIndex, getCalendarDayMetrics, getCalendarMonthLeftPx, getCalendarMonthWidthPx } from "../../util/calendar-layout";
import { stackedInsertionLineBoundsPx } from "../../layout/stacked-insertion";
import { DOCUMENT_GAP_16PX_BL } from "../../layout/document-spacing";
import { calcCatalogLayout, CATALOG_DETAIL_COLUMN_PADDING_PX } from "../../layout/catalog";
import { ItemType } from "../../items/base/item";
import { catalogPageDisplayContext, type CatalogRowFragmentDisplay } from "../../layout/catalog-display";
import { documentPageMoveOutBoxPxMaybe, shouldShowMoveOutHandle } from "./helper";
import { OUTLINE_COLOR, SELECTED_LIGHT } from "../../style";
import { calcJustifiedBoxSpacingPx, calcJustifiedPagePaddingPx } from "../../layout/arrange/justified_metrics";
import { justifiedInsertionLineBoundsPx } from "../../layout/justified-insertion";


// REMINDER: it is not valid to access VesCache in the item components (will result in heisenbugs)

const CATALOG_DETAIL_PATH_FONT_SIZE_PX = 15;
const CATALOG_DETAIL_SUPPORT_FONT_SIZE_PX = Math.max(FONT_SIZE_PX - 2, 10);
const CATALOG_DETAIL_LINE_HEIGHT_MULTIPLIER = 1.25;
const CATALOG_DETAIL_TOP_PADDING_PX = 8;
const CATALOG_DETAIL_SECTION_GAP_PX = 4;
const CATALOG_SEARCH_SNIPPET_LINE_CLAMP = 2;
const CATALOG_SEARCH_SNIPPET_AVERAGE_CHAR_WIDTH_EM = 0.58;
const CATALOG_SEARCH_SNIPPET_CONTROL_GAP_PX = 18;
const CATALOG_SEARCH_SNIPPET_LINK_GAP_PX = 8;
const CATALOG_SEARCH_SNIPPET_LINK_SIZE_PX = 15;
const catalogDetailLineHeightPx = (fontSizePx: number): number =>
  fontSizePx * CATALOG_DETAIL_LINE_HEIGHT_MULTIPLIER;

export interface PageVisualElementProps {
  visualElement: VisualElement,
  pageFns: any,
  suppressLocalShadow?: boolean,
}

export const Page_Desktop: Component<VisualElementProps> = (props: VisualElementProps) => {
  const store = useStore();

  const stopTextSelectionMouseEvent = (ev: MouseEvent) => {
    if (ev.button == MOUSE_RIGHT) {
      const selection = window.getSelection();
      if (selection != null && !selection.isCollapsed) {
        selection.removeAllRanges();
      }
    }
    ev.stopPropagation();
  };

  const clampCatalogSnippetText = (text: string, maxChars: number): string => {
    const trimmed = text.trim();
    const chars = [...trimmed];
    if (chars.length <= maxChars) {
      return trimmed;
    }
    if (maxChars <= 3) {
      return "...";
    }

    const rawClamped = chars.slice(0, maxChars - 3).join("").trimEnd();
    const wordClamped = rawClamped.replace(/\s+\S*$/, "").trimEnd();
    const clamped = (wordClamped.length >= Math.floor(maxChars * 0.6) ? wordClamped : rawClamped)
      .replace(/\s*(?:\.\.\.|…)\s*$/, "")
      .replace(/(?:\s*\.)+$/, "");
    return `${clamped}...`;
  };

  /**
   * A bar the approximate size of a line of catalog detail text of the given length and font size, drawn in place of
   * text too small to be legible.
   */
  const catalogTextBar = (numChars: number, fontSizePx: number, maxWidthPx: number, marginTopPx: number) => {
    const lineHeightPx = catalogDetailLineHeightPx(fontSizePx);
    const equivalentRowHeightPx = fontSizePx * LINE_HEIGHT_PX / FONT_SIZE_PX;
    const barHeightPx = equivalentRowHeightPx * 0.4;
    return (
      <div class="relative" style={`height: ${lineHeightPx}px; margin-top: ${marginTopPx}px;`}>
        <div class="absolute"
          style={`left: 0px; top: ${(lineHeightPx - barHeightPx) / 2}px; ` +
            `width: ${Math.min(outlineTextWidthPx(numChars, equivalentRowHeightPx), maxWidthPx)}px; height: ${barHeightPx}px; ` +
            `background-color: ${OUTLINE_COLOR};`} />
      </div>
    );
  };

  const itemTypeIcon = (itemType: string) => {
    return (
      <Switch>
        <Match when={itemType == ItemType.Page}><i class="fa fa-folder" /></Match>
        <Match when={itemType == ItemType.Table}><i class="fa fa-table" /></Match>
        <Match when={itemType == ItemType.Note}><i class="fa fa-sticky-note" /></Match>
        <Match when={itemType == ItemType.File}><i class="fa fa-file" /></Match>
        <Match when={itemType == ItemType.Text}><i class="far fa-file-lines" /></Match>
        <Match when={itemType == ItemType.Image}><i class="fa fa-image" /></Match>
        <Match when={itemType == ItemType.Link}><i class="fa fa-link" /></Match>
        <Match when={itemType == ItemType.Query}><i class={CHAT_ICON_CLASS} /></Match>
        <Match when={itemType == ItemType.Password}><i class="fa fa-eye-slash" /></Match>
        <Match when={itemType == ItemType.Rating}><i class="fa fa-star" /></Match>
        <Match when={itemType == ItemType.Divider}><i class="fa fa-arrows-h" /></Match>
        <Match when={itemType == ItemType.Work}><i class="fa fa-gear" /></Match>
      </Switch>
    );
  };

  const pageFns = {
    pageItem: () => asPageItem(props.visualElement.displayItem),

    isPublic: () => pageFns.pageItem().permissionFlags != PermissionFlags.None,

    vePath: () => VeFns.veToPath(props.visualElement),

    parentPage: () => {
      const parentId = VeFns.itemIdFromPath(props.visualElement.parentPath!);
      const parent = itemState.get(parentId)!;
      if (isPage(parent)) {
        return asPageItem(parent);
      }
      return null;
    },

    parentPageArrangeAlgorithm: () => {
      const pp = pageFns.parentPage();
      if (!pp) { return ArrangeAlgorithm.None; }
      return pp.arrangeAlgorithm;
    },

    boundsPx: () => props.visualElement.boundsPx,

    attachCompositeBoundsPx: (): BoundingBox => {
      return {
        x: 0,
        y: pageFns.boundsPx().h - 1,
        w: pageFns.boundsPx().w - 2,
        h: 1,
      }
    },

    viewportBoundsPx: () => props.visualElement.viewportBoundsPx!,

    innerBoundsPx: () => {
      let r = zeroBoundingBoxTopLeft(props.visualElement.boundsPx);
      r.w = r.w - 2;
      r.h = r.h - 2;
      return r;
    },

    childAreaBoundsPx: () => props.visualElement.childAreaBoundsPx!,

    gridPagePaddingPx: () =>
      pageFns.pageItem().arrangeAlgorithm == ArrangeAlgorithm.Grid
        ? calcJustifiedPagePaddingPx(pageFns.childAreaBoundsPx().w, pageFns.pageItem().justifiedRowAspect)
        : 0,

    gridPageTopPaddingPx: () =>
      pageFns.pageItem().arrangeAlgorithm == ArrangeAlgorithm.Grid && pageFns.catalogResultControlsTopInsetPx() != null
        ? pageFns.catalogResultControlsTopInsetPx()!
        : pageFns.gridPagePaddingPx(),

    gridContentWidthPx: () =>
      Math.max(0, pageFns.childAreaBoundsPx().w - pageFns.gridPagePaddingPx() * 2.0),

    clickBoundsPx: (): BoundingBox | null => props.visualElement.hitboxes.find(hb => hb.type == HitboxFlags.Click || hb.type == HitboxFlags.OpenAttachment)?.boundsPx ?? null,

    popupClickBoundsPx: (): BoundingBox | null => props.visualElement.hitboxes.find(hb => hb.type == HitboxFlags.OpenPopup)!.boundsPx,

    hasPopupClickBoundsPx: (): boolean => props.visualElement.hitboxes.find(hb => hb.type == HitboxFlags.OpenPopup) != undefined,

    hasResizeHitbox: (): boolean => props.visualElement.hitboxes.some(hitbox => (hitbox.type & HitboxFlags.Resize) != 0),

    attachBoundsPx: (): BoundingBox => {
      return {
        x: pageFns.boundsPx().w - ATTACH_AREA_SIZE_PX - 2,
        y: 0,
        w: ATTACH_AREA_SIZE_PX,
        h: ATTACH_AREA_SIZE_PX,
      }
    },

    attachInsertBarPx: (): BoundingBox => pageAttachInsertBarBoundsPx(store, props.visualElement),

    moveOutOfCompositeBox: (): BoundingBox => {
      const documentBox = documentPageMoveOutBoxPxMaybe(props.visualElement);
      if (documentBox != null) { return documentBox; }
      const moveAreaRightPx = (() => {
        if (!(props.visualElement.flags & VisualElementFlags.InsideCompositeOrDoc) || props.visualElement.blockSizePx == null) {
          return pageFns.boundsPx().w;
        }
        const parentItem = itemState.get(VeFns.veidFromPath(props.visualElement.parentPath!).itemId);
        if (parentItem == null) {
          return pageFns.boundsPx().w;
        }
        if (isComposite(parentItem)) {
          return asCompositeItem(parentItem).spatialWidthGr / GRID_SIZE * props.visualElement.blockSizePx.w;
        }
        if (isPage(parentItem) && asPageItem(parentItem).arrangeAlgorithm == ArrangeAlgorithm.Document) {
          return (PAGE_DOCUMENT_LEFT_MARGIN_BL + asPageItem(parentItem).docWidthBl) * props.visualElement.blockSizePx.w;
        }
        return pageFns.boundsPx().w;
      })();
      return ({
        x: moveAreaRightPx
          - pageFns.boundsPx().x
          - COMPOSITE_MOVE_OUT_AREA_SIZE_PX
          - COMPOSITE_MOVE_OUT_AREA_MARGIN_PX
          - CONTAINER_IN_COMPOSITE_PADDING_PX
          - 2,
        y: COMPOSITE_MOVE_OUT_AREA_MARGIN_PX,
        w: COMPOSITE_MOVE_OUT_AREA_SIZE_PX,
        h: pageFns.boundsPx().h - (COMPOSITE_MOVE_OUT_AREA_MARGIN_PX * 2),
      });
    },

    isPoppedUp: () =>
      store.history.currentPopupSpecVeid() != null &&
      VeFns.compareVeids(VeFns.actualVeidFromVe(props.visualElement), store.history.currentPopupSpecVeid()!) == 0,

    isInComposite: () =>
      isComposite(itemState.get(VeFns.veidFromPath(props.visualElement.parentPath!).itemId)),

    isDocumentPage: () =>
      pageFns.pageItem().arrangeAlgorithm == ArrangeAlgorithm.Document,

    documentContentLeftPx: () =>
      pageFns.isDocumentPage()
        ? Math.max((pageFns.viewportBoundsPx().w - pageFns.childAreaBoundsPx().w) / 2, 0)
        : 0,

    documentScale: () => {
      const totalWidthBl = pageFns.pageItem().docWidthBl + PAGE_DOCUMENT_LEFT_MARGIN_BL + PAGE_DOCUMENT_RIGHT_MARGIN_BL;
      if (totalWidthBl <= 0) {
        return 1;
      }
      return pageFns.childAreaBoundsPx().w / (totalWidthBl * NATURAL_BLOCK_SIZE_PX.w);
    },

    documentInsertStartTopPx: () => {
      if (!pageFns.isDocumentPage()) {
        return 0;
      }

      let topPx = PAGE_DOCUMENT_TOP_MARGIN_PX * pageFns.documentScale();
      if (PageFns.showDocumentTitleInDocument(pageFns.pageItem())) {
        topPx += PageFns.calcDocumentTitleHeightBl(pageFns.pageItem()) * NATURAL_BLOCK_SIZE_PX.h * pageFns.documentScale();
        topPx += COMPOSITE_ITEM_GAP_BL * NATURAL_BLOCK_SIZE_PX.h * pageFns.documentScale();
      }
      return topPx;
    },

    documentMoveOverInsertLineBoundsPx: (): BoundingBox | null => {
      const moveOverIndex = store.perVe.getMoveOverIndex(pageFns.vePath());
      if (moveOverIndex < 0) {
        return null;
      }

      // The insertion index skips earlier outlines. Adjacent outlines share an insertion point, so center
      // the line across their full span, independent of the spacing above and below them.
      const outlines = props.visualElement.moveSourceOutlines.filter((outline, i) => outline.slotIndex === moveOverIndex + i);
      if (outlines.length > 0) {
        const first = outlines[0].boundsPx;
        const last = outlines[outlines.length - 1].boundsPx;
        return { x: 0, y: (first.y + last.y + last.h) / 2, w: pageFns.childAreaBoundsPx().w, h: 1 };
      }

      const childVes = pageFns.nonMovingChildren().map(childVe => childVe.get());
      if (childVes.length === 0) {
        return {
          x: 0,
          y: Math.round(pageFns.documentInsertStartTopPx()),
          w: pageFns.childAreaBoundsPx().w,
          h: 1,
        };
      }

      const trailingGapPx = DOCUMENT_GAP_16PX_BL * NATURAL_BLOCK_SIZE_PX.h * pageFns.documentScale();
      return stackedInsertionLineBoundsPx(childVes, pageFns.childAreaBoundsPx().w, moveOverIndex, trailingGapPx);
    },

    listMoveOverInsertLineBoundsPx: (band: ListPageRowBand = "middle"): BoundingBox | null => {
      const moveOverIndex = store.perVe.getMoveOverIndex(pageFns.vePath());
      if (moveOverIndex < 0) {
        return null;
      }

      const childVes = PageFns.listPageInsertionRowVes(props.visualElement, band);
      const widthPx = pageFns.listBandChildAreaBoundsPx(band).w;
      if (childVes.length === 0) {
        return {
          x: 0,
          y: LIST_PAGE_TOP_PADDING_PX,
          w: widthPx,
          h: 1,
        };
      }

      return stackedInsertionLineBoundsPx(childVes, widthPx, moveOverIndex);
    },

    showMoveOutOfCompositeArea: () => shouldShowMoveOutHandle(store, props.visualElement),

    lineChildren: () => VesCache.render.getLineChildren(VeFns.veToPath(props.visualElement))(),

    lineChildrenForListBand: (band: ListPageRowBand) =>
      pageFns.lineChildren().filter(childVe => (childVe.get().listPageRowBand ?? "middle") == band),

    listBandChildAreaBoundsPx: (band: ListPageRowBand): BoundingBox => {
      const base = props.visualElement.listChildAreaBoundsPx ?? zeroBoundingBoxTopLeft(pageFns.viewportBoundsPx());
      if (band == "middle") {
        return base;
      }
      return {
        ...base,
        y: 0,
        h: band == "top"
          ? props.visualElement.listPagePinnedTopContentHeightPx
          : props.visualElement.listPagePinnedBottomContentHeightPx,
      };
    },

    desktopChildren: () => VesCache.render.getDesktopChildren(VeFns.veToPath(props.visualElement))(),

    nonMovingChildren: () => VesCache.render.getNonMovingChildren(VeFns.veToPath(props.visualElement))(),


    showTriangleDetail: () => (pageFns.boundsPx().w / (pageFns.pageItem().spatialWidthGr / GRID_SIZE)) > 0.5,

    calcTitleInBoxScale: (textSize: string) => {
      const outerDiv = document.createElement("div");
      outerDiv.setAttribute("class", "flex items-center justify-center");
      outerDiv.setAttribute("style", `width: ${pageFns.boundsPx().w}px; height: ${pageFns.boundsPx().h}px;`);
      const innerDiv = document.createElement("div");
      innerDiv.setAttribute("class", `flex items-center text-center text-${textSize} font-bold text-white`);
      outerDiv.appendChild(innerDiv);
      const txt = document.createTextNode(pageFns.pageItem().title);
      innerDiv.appendChild(txt);
      document.body.appendChild(outerDiv);
      let scale = 0.85 / Math.max(innerDiv.offsetWidth / pageFns.boundsPx().w, innerDiv.offsetHeight / pageFns.boundsPx().h); // 0.85 -> margin.
      document.body.removeChild(outerDiv);
      return scale > 1.0 ? 1.0 : scale;
    },

    /**
     * Largest font size, up to maxFontSizePx, at which the bold title fits within the page bounds when rendered with
     * padXPx horizontal padding on each side and the given line height. The measurement wraps the text at the font
     * size being tested, so line breaks match what is rendered.
     */
    calcPaddedTitleInBoxFontSizePx: (maxFontSizePx: number, padXPx: number, maxHeightPx: number, lineHeight: number): number => {
      const div = document.createElement("div");
      div.setAttribute("class", "font-bold text-center");
      div.setAttribute("style",
        `position: absolute; left: -10000px; top: 0px; visibility: hidden; box-sizing: content-box; ` +
        `width: ${Math.max(1, pageFns.boundsPx().w - 2 * padXPx)}px; line-height: ${lineHeight};`);
      div.textContent = pageFns.pageItem().title;
      document.body.appendChild(div);
      const fits = (fontSizePx: number) => {
        div.style.fontSize = `${fontSizePx}px`;
        return div.scrollWidth <= div.clientWidth && div.offsetHeight <= maxHeightPx;
      };
      let result = maxFontSizePx;
      if (!fits(maxFontSizePx)) {
        let lo = 0;
        let hi = maxFontSizePx;
        for (let i = 0; i < 8; ++i) {
          const mid = (lo + hi) / 2;
          if (fits(mid)) { lo = mid; } else { hi = mid; }
        }
        result = lo > 0 ? lo : hi;
      }
      document.body.removeChild(div);
      return result;
    },

    listViewScale: () => {
      return props.visualElement.viewportBoundsPx!.w / store.desktopMainAreaBoundsPx().w;
    },

    listColumnWidthBl: () => {
      return asPageItem(props.visualElement.displayItem).listWidthGr / GRID_SIZE;
    },

    listViewportWidthPx: () => {
      return props.visualElement.listViewportBoundsPx?.w ??
        (LINE_HEIGHT_PX * pageFns.listColumnWidthBl() * pageFns.listViewScale());
    },

    renderGridLinesMaybe: () =>
      <Show when={pageFns.pageItem().arrangeAlgorithm == ArrangeAlgorithm.Grid || pageFns.pageItem().arrangeAlgorithm == ArrangeAlgorithm.Catalog}>
        <Switch>
          <Match when={pageFns.pageItem().arrangeAlgorithm == ArrangeAlgorithm.Grid}>
            <For each={[...Array(pageFns.pageItem().gridNumberOfColumns).keys()]}>{i =>
              <Show when={i != 0}>
                <div class="absolute bg-neutral-100"
                  style={`left: ${pageFns.gridPagePaddingPx() + props.visualElement.cellSizePx!.w * i}px; ` +
                    `height: ${props.visualElement.cellSizePx!.h * props.visualElement.numRows!}px; ` +
                    `width: 1px; top: ${pageFns.gridPageTopPaddingPx()}px;`} />
              </Show>
            }</For>
          </Match>
          <Match when={pageFns.pageItem().arrangeAlgorithm == ArrangeAlgorithm.Catalog && pageFns.catalogLayout().showDetailColumn}>
            <div class="absolute bg-neutral-100"
              style={`left: ${pageFns.catalogDividerLeftPx()}px; height: ${pageFns.catalogRowsHeightPx()}px; width: 1px; top: ${pageFns.catalogPageTopPaddingPx()}px;`} />
          </Match>
        </Switch>
        <For each={[...Array(props.visualElement.numRows!).keys()]}>{i =>
          <div class="absolute bg-neutral-100"
            style={`left: ${pageFns.pageItem().arrangeAlgorithm == ArrangeAlgorithm.Catalog ? pageFns.catalogContentLeftPx() : 0}px; ` +
              `${pageFns.pageItem().arrangeAlgorithm == ArrangeAlgorithm.Grid ? `left: ${pageFns.gridPagePaddingPx()}px; ` : ""}` +
              `height: 1px; ` +
              `width: ${pageFns.pageItem().arrangeAlgorithm == ArrangeAlgorithm.Catalog ? pageFns.catalogContentWidthPx() : pageFns.childAreaBoundsPx().w}px; ` +
              `${pageFns.pageItem().arrangeAlgorithm == ArrangeAlgorithm.Grid ? `width: ${pageFns.gridContentWidthPx()}px; ` : ""}` +
              `top: ${props.visualElement.cellSizePx!.h * (i + 1) + (pageFns.pageItem().arrangeAlgorithm == ArrangeAlgorithm.Catalog ? pageFns.catalogPageTopPaddingPx() : pageFns.gridPageTopPaddingPx())}px;`} />
        }</For>
      </Show>,

    catalogDisplayContext: () => catalogPageDisplayContext(store, pageFns.pageItem()),

    catalogResultControlsTopInsetPx: () => pageFns.catalogDisplayContext().resultControlsTopInsetPx(),

    hasCatalogResultContext: () => pageFns.catalogResultControlsTopInsetPx() != null,

    /** Scale at which the catalog page is drawn: less than 1 for a preview (e.g. translucent) page, see arrange_catalog_page. */
    catalogScale: () => props.visualElement.catalogScale ?? 1.0,

    catalogLayout: () => calcCatalogLayout(pageFns.childAreaBoundsPx().w, pageFns.pageItem().gridCellAspect, pageFns.catalogScale()),

    /** Whether the catalog detail text is too small to be legible, so is drawn as bars. */
    catalogTextAsBars: () => pageFns.catalogScale() < MIN_DETAILED_CHILD_SCALE,

    catalogPageTopPaddingPx: () => pageFns.catalogResultControlsTopInsetPx() ?? pageFns.catalogLayout().verticalMarginPx,

    catalogContentLeftPx: () => pageFns.catalogLayout().horizontalMarginPx,

    catalogContentWidthPx: () => pageFns.catalogLayout().contentWidthPx,

    catalogPreviewColumnWidthPx: () =>
      props.visualElement.cellSizePx?.w ??
      pageFns.catalogLayout().previewColumnWidthPx,

    catalogDividerLeftPx: () =>
      pageFns.catalogContentLeftPx() + pageFns.catalogPreviewColumnWidthPx(),

    catalogRowHeightPx: () =>
      props.visualElement.cellSizePx?.h ??
      pageFns.catalogLayout().rowHeightPx,

    catalogRowsHeightPx: () => pageFns.catalogRowHeightPx() * (props.visualElement.numRows ?? 0),

    catalogFooterHeightPx: () => pageFns.catalogDisplayContext().footerHeightPx(),

    catalogFooterTopPx: () =>
      Math.max(0, pageFns.childAreaBoundsPx().h - pageFns.catalogFooterHeightPx()),

    catalogFooterHostId: () => pageFns.catalogDisplayContext().footerHostId(),

    renderCatalogFooterHostMaybe: () =>
      <Show when={pageFns.catalogFooterHeightPx() > 0}>
        <div
          id={pageFns.catalogFooterHostId()}
          class="absolute flex justify-center"
          style={`left: 0px; top: ${pageFns.catalogFooterTopPx()}px; ` +
            `width: ${pageFns.childAreaBoundsPx().w}px; height: ${pageFns.catalogFooterHeightPx()}px; ` +
            `padding-top: ${pageFns.catalogDisplayContext().footerGapPx()}px;`} />
      </Show>,

    renderCatalogResultHoverMaybe: () => {
      if (!pageFns.hasCatalogResultContext()) {
        return <></>;
      }

      const hoveredIndex = () => store.perVe.getMoveOverIndex(pageFns.vePath());
      const resultHoverStyle = () => {
        const numCols = Math.max(1, pageFns.pageItem().gridNumberOfColumns);
        const index = hoveredIndex();
        const row = Math.floor(index / numCols);
        const col = index % numCols;
        return `left: ${pageFns.gridPagePaddingPx() + col * props.visualElement.cellSizePx!.w}px; ` +
          `top: ${pageFns.gridPageTopPaddingPx() + row * props.visualElement.cellSizePx!.h}px; ` +
          `width: ${props.visualElement.cellSizePx!.w}px; ` +
          `height: ${props.visualElement.cellSizePx!.h}px; ` +
          `background-color: #00000007; z-index: 3;`;
      };
      return (
        <Show when={pageFns.pageItem().arrangeAlgorithm == ArrangeAlgorithm.Grid &&
          props.visualElement.cellSizePx &&
          hoveredIndex() >= 0 &&
          !store.anItemIsMoving.get()}>
          <div class="absolute pointer-events-none"
            style={resultHoverStyle()} />
        </Show>
      );
    },

    /** Pass textInteractive = false for translucent pages (other than query results), which must not respond to the mouse beyond opening the page. */
    renderCatalogMetadataMaybe: (textInteractive: boolean = true) => {
      const textClass = textInteractive ? "pointer-events-auto select-text" : "";
      const textStyle = textInteractive ? "cursor: text; user-select: text; " : "";
      const textMouseHandler = textInteractive ? stopTextSelectionMouseEvent : undefined;
      return <Show when={pageFns.pageItem().arrangeAlgorithm == ArrangeAlgorithm.Catalog}>
        <For each={pageFns.nonMovingChildren()}>{childVeSignal => {
          const childVe = () => childVeSignal.get();
          const isMouseOverRow = () =>
            store.perVe.getMoveOverRowNumber(pageFns.vePath()) == rowIndex() &&
            !store.anItemIsMoving.get();
          // The tint ties the focus ring on the result's preview to the details beside it.
          const isFocusedResultRow = () => pageFns.hasCatalogResultContext() &&
            store.history.getFocusPathMaybe() == VeFns.veToPath(childVe());
          const catalogItem = () => childVe().actualLinkItemMaybe ?? childVe().linkItemMaybe ?? childVe().displayItem;
          const rowDisplay = () => pageFns.catalogDisplayContext().rowDisplay(rowIndex(), catalogItem());
          const pathSegments = () => rowDisplay().pathSegments;
          const metadataLines = () => rowDisplay().metadataLines;
          const fragmentMatches = () => rowDisplay().fragmentMatches;
          const visibleFragmentMatches = () => {
            const matches = fragmentMatches();
            if (matches.length == 0) {
              return [];
            }

            const metadataHeightPx = metadataLines().length > 0
              ? CATALOG_DETAIL_SECTION_GAP_PX + catalogDetailLineHeightPx(CATALOG_DETAIL_SUPPORT_FONT_SIZE_PX)
              : 0;
            const availableHeightPx = naturalRowHeightPx() - CATALOG_DETAIL_TOP_PADDING_PX;
            let usedHeightPx = catalogDetailLineHeightPx(CATALOG_DETAIL_PATH_FONT_SIZE_PX) + metadataHeightPx;
            const snippetHeightPx =
              CATALOG_DETAIL_SECTION_GAP_PX +
              catalogDetailLineHeightPx(CATALOG_DETAIL_SUPPORT_FONT_SIZE_PX) * CATALOG_SEARCH_SNIPPET_LINE_CLAMP;

            let visibleCount = 0;
            while (visibleCount < matches.length && usedHeightPx + snippetHeightPx <= availableHeightPx) {
              visibleCount += 1;
              usedHeightPx += snippetHeightPx;
            }
            return matches.slice(0, visibleCount);
          };
          const inlineSnippetText = (match: CatalogRowFragmentDisplay) => {
            const averageCharWidthPx =
              CATALOG_DETAIL_SUPPORT_FONT_SIZE_PX * CATALOG_SEARCH_SNIPPET_AVERAGE_CHAR_WIDTH_EM;
            const pageLabelWidthPx = match.pageLabel
              ? match.pageLabel.length * averageCharWidthPx + 12
              : 0;
            const scoreWidthPx = match.scoreLabel
              ? match.scoreLabel.length * averageCharWidthPx
              : 0;
            const linkWidthPx = match.href
              ? CATALOG_SEARCH_SNIPPET_LINK_GAP_PX + CATALOG_SEARCH_SNIPPET_LINK_SIZE_PX
              : 0;
            const reservedWidthPx =
              pageLabelWidthPx +
              CATALOG_SEARCH_SNIPPET_CONTROL_GAP_PX +
              scoreWidthPx +
              linkWidthPx;
            const maxChars = Math.floor(
              Math.max(0, naturalWidthPx() * CATALOG_SEARCH_SNIPPET_LINE_CLAMP - reservedWidthPx) / averageCharWidthPx,
            );
            return clampCatalogSnippetText(match.text, maxChars);
          };
          const rowIndex = () => childVe().row ??
            Math.max(0, Math.round((childVe().boundsPx.y - pageFns.catalogPageTopPaddingPx()) / pageFns.catalogRowHeightPx()));
          const topPx = () => pageFns.catalogPageTopPaddingPx() + rowIndex() * pageFns.catalogRowHeightPx();
          const leftPx = () => pageFns.catalogDividerLeftPx() + CATALOG_DETAIL_COLUMN_PADDING_PX * pageFns.catalogScale();
          const widthPx = () => Math.max(0, pageFns.catalogContentLeftPx() + pageFns.catalogContentWidthPx() - leftPx() - CATALOG_DETAIL_COLUMN_PADDING_PX * pageFns.catalogScale());
          // The detail text is laid out at natural size, then scaled with the page.
          const naturalWidthPx = () => widthPx() / pageFns.catalogScale();
          const naturalRowHeightPx = () => pageFns.catalogRowHeightPx() / pageFns.catalogScale();
          const scaleStyle = () => pageFns.catalogScale() == 1.0
            ? ""
            : `transform: scale(${pageFns.catalogScale()}); transform-origin: 0 0; `;
          const pathTextLength = () => {
            const segments = pathSegments().filter(segment => segment.itemType != ItemType.Composite);
            // Allow two characters for each icon, and three for each separator.
            return segments.reduce((sum, segment) => sum + segment.title.length + 2, 0) + Math.max(0, segments.length - 1) * 3;
          };
          const metadataTextLength = () =>
            metadataLines().reduce((sum, line) => sum + line.length, 0) + Math.max(0, metadataLines().length - 1) * 3;
          return (
            <>
              <Show when={isFocusedResultRow()}>
                <div class="absolute pointer-events-none"
                  style={`left: ${pageFns.catalogContentLeftPx()}px; top: ${topPx()}px; width: ${pageFns.catalogContentWidthPx()}px; height: ${pageFns.catalogRowHeightPx()}px; ` +
                    `background-color: ${SELECTED_LIGHT};`} />
              </Show>
              <Show when={isMouseOverRow()}>
                <div class="absolute pointer-events-none"
                  style={`left: ${pageFns.catalogContentLeftPx()}px; top: ${topPx()}px; width: ${pageFns.catalogContentWidthPx()}px; height: ${pageFns.catalogRowHeightPx()}px; ` +
                    `background-color: #00000007;`} />
              </Show>
              <Show when={pageFns.catalogLayout().showDetailColumn}>
                <div class="absolute flex items-start pointer-events-none"
                  style={`left: ${leftPx()}px; top: ${topPx()}px; width: ${naturalWidthPx()}px; height: ${naturalRowHeightPx()}px; ` +
                    `${scaleStyle()}font-size: ${FONT_SIZE_PX}px; color: #000; padding-top: ${CATALOG_DETAIL_TOP_PADDING_PX}px;`}>
                  <Show when={!pageFns.catalogTextAsBars()} fallback={
                    <div class="min-w-0 w-full flex flex-col gap-[2px]">
                      {catalogTextBar(pathTextLength(), CATALOG_DETAIL_PATH_FONT_SIZE_PX, naturalWidthPx(), 0)}
                      <Show when={metadataLines().length > 0}>
                        {catalogTextBar(metadataTextLength(), CATALOG_DETAIL_SUPPORT_FONT_SIZE_PX, naturalWidthPx(), CATALOG_DETAIL_SECTION_GAP_PX)}
                      </Show>
                    </div>
                  }>
                    <div class="min-w-0 w-full flex flex-col gap-[2px]">
                      <div class={`min-w-0 ${textClass} truncate whitespace-nowrap`}
                        style={`${textStyle}font-size: ${CATALOG_DETAIL_PATH_FONT_SIZE_PX}px; line-height: ${CATALOG_DETAIL_LINE_HEIGHT_MULTIPLIER};`}
                        onMouseDown={textMouseHandler}
                        onMouseMove={textMouseHandler}
                        onMouseUp={textMouseHandler}
                        onClick={textMouseHandler}>
                        <For each={pathSegments()}>{(segment, idx) =>
                          <Show when={segment.itemType != ItemType.Composite}>
                            <span class="inline-flex items-center">
                              <Show when={idx() != 0}>
                                <span class="mx-2">/</span>
                              </Show>
                              <span>{itemTypeIcon(segment.itemType)}</span>
                              <span class="ml-1">{segment.title}</span>
                            </span>
                          </Show>
                        }</For>
                      </div>
                      <For each={visibleFragmentMatches()}>{match =>
                        <div class={`min-w-0 w-full ${textClass} text-neutral-700`}
                          style={`${textStyle}font-size: ${CATALOG_DETAIL_SUPPORT_FONT_SIZE_PX}px; line-height: ${CATALOG_DETAIL_LINE_HEIGHT_MULTIPLIER}; margin-top: ${CATALOG_DETAIL_SECTION_GAP_PX}px;`}
                          onMouseDown={textMouseHandler}
                          onMouseMove={textMouseHandler}
                          onMouseUp={textMouseHandler}
                          onClick={textMouseHandler}>
                          <Show when={match.pageLabel}>
                            <span style="font-weight: 600; color: #475569; margin-right: 12px;">{match.pageLabel}</span>
                          </Show>
                          <span style="font-style: italic;">{inlineSnippetText(match)}</span>
                          <span style="white-space: nowrap;">
                            <Show when={match.scoreLabel}>
                              <span style={`color: #64748b; font-style: italic; margin-left: ${CATALOG_SEARCH_SNIPPET_CONTROL_GAP_PX}px;`}>{match.scoreLabel}</span>
                            </Show>
                            <Show when={match.href}>
                              <a
                                class={textInteractive ? "pointer-events-auto" : ""}
                                style={`align-items: center; background-color: #fff; border: 1px solid #cbd5e1; border-radius: 3px; color: #2563eb; display: inline-flex; font-size: 12px; font-style: normal; height: ${CATALOG_SEARCH_SNIPPET_LINK_SIZE_PX}px; justify-content: center; line-height: 1; margin-left: ${CATALOG_SEARCH_SNIPPET_LINK_GAP_PX}px; text-decoration: none; vertical-align: -1px; width: ${CATALOG_SEARCH_SNIPPET_LINK_SIZE_PX}px;`}
                                href={match.href ?? ""}
                                target="_blank"
                                rel="noopener"
                                title="Open full fragment"
                                aria-label="Open full fragment"
                                onMouseDown={(ev) => ev.stopPropagation()}
                                onClick={(ev) => ev.stopPropagation()}>
                                ↗
                              </a>
                            </Show>
                          </span>
                        </div>
                      }</For>
                      <Show when={metadataLines().length > 0}>
                        <div class={`min-w-0 ${textClass} flex items-center gap-[18px] overflow-hidden whitespace-nowrap text-neutral-700`}
                          style={`${textStyle}font-size: ${CATALOG_DETAIL_SUPPORT_FONT_SIZE_PX}px; line-height: ${CATALOG_DETAIL_LINE_HEIGHT_MULTIPLIER}; margin-top: ${CATALOG_DETAIL_SECTION_GAP_PX}px;`}
                          onMouseDown={textMouseHandler}
                          onMouseMove={textMouseHandler}
                          onMouseUp={textMouseHandler}
                          onClick={textMouseHandler}>
                          <For each={metadataLines()}>{line =>
                            <span class="shrink-0">{line}</span>
                          }</For>
                        </div>
                      </Show>
                    </div>
                  </Show>
                </div>
              </Show>
            </>
          );
        }}</For>
      </Show>;
    },

    /** Outlines where the items being dragged from this page were. For a list page, band is the band this is drawn in. */
    renderMoveSourceOutlinesMaybe: (band: ListPageRowBand = "middle") =>
      <MoveSourceOutlines outlines={props.visualElement.moveSourceOutlines.filter(outline =>
        outline.listPageRowBand == null || outline.listPageRowBand == band)} />,

    /** For a list page, band is the band this is drawn in. It is drawn there if that is where the item would go. */
    renderMoveOverAnnotationMaybe: (band: ListPageRowBand = "middle") => {
      if (!store.perVe.getMovingItemIsOver(pageFns.vePath())) {
        return <></>;
      }
      if (pageFns.pageItem().arrangeAlgorithm == ArrangeAlgorithm.List) {
        if (store.perVe.getMoveOverListBand(pageFns.vePath()) != band) {
          return <></>;
        }
        // Pinned children are in the order the user put them, so a drop in a pinned band goes where the line is. An
        // empty band is a drop strip, which shows it is the target itself.
        if (band != "middle") {
          if (PageFns.listPageInsertionRowVes(props.visualElement, band).length == 0) { return <></>; }
          return pageFns.renderListMoveOverLineMaybe(band);
        }
      }
      if (store.perVe.getMovingItemIsOver(pageFns.vePath()) && pageFns.moveOverTargetIsOrdered()) {
        return pageFns.renderMoveOverSortedMaybe();
      }
      if (store.perVe.getMovingItemIsOver(pageFns.vePath())) {
        return pageFns.renderMoveOverIndexMaybe();
      }
    },

    // In a list page, the insertion point may be inside an expanded container, whose ordering (not the page's)
    // determines where a drop lands.
    moveOverTargetIsOrdered: (): boolean =>
      !itemState.childrenAreInOrderingOrder(pageFns.moveOverTargetContainer().id),

    moveOverTargetContainer: (): ContainerItem => {
      const page = pageFns.pageItem();
      const moveOverIndex = store.perVe.getMoveOverIndex(pageFns.vePath());
      if (page.arrangeAlgorithm != ArrangeAlgorithm.List || moveOverIndex < 0) {
        return page;
      }
      return PageFns.listPageInsertionTarget(
        props.visualElement, moveOverIndex, [], store.perVe.getMoveOverListBand(pageFns.vePath())).parentContainer;
    },

    // The bounds of the rows of an expanded container in a list page: the container's own row and those of its
    // (possibly nested) children.
    listExpandedContainerRowsBoundsPx: (containerId: Uid): BoundingBox | null => {
      const pageId = pageFns.pageItem().id;
      const isInContainer = (rowVe: VisualElement): boolean => {
        if (rowVe.displayItem.id == containerId) { return true; }
        let parentId: Uid | null = VeFns.treeItem(rowVe).parentId;
        while (parentId != null && parentId != pageId) {
          if (parentId == containerId) { return true; }
          parentId = itemState.get(parentId)?.parentId ?? null;
        }
        return false;
      };
      const rowBoundsPx = pageFns.lineChildrenForListBand("middle")
        .map(childVe => childVe.get())
        .filter(isInContainer)
        .map(rowVe => rowVe.boundsPx);
      if (rowBoundsPx.length == 0) {
        return null;
      }
      const topPx = Math.min(...rowBoundsPx.map(b => b.y));
      const bottomPx = Math.max(...rowBoundsPx.map(b => b.y + b.h));
      return {
        x: 0,
        y: topPx,
        w: props.visualElement.listChildAreaBoundsPx?.w ?? pageFns.listViewportWidthPx(),
        h: bottomPx - topPx,
      };
    },

    renderMoveOverSortedMaybe: () => {
      if (pageFns.pageItem().arrangeAlgorithm == ArrangeAlgorithm.List) {
        const targetContainer = pageFns.moveOverTargetContainer();
        const containerRowsBoundsPx = targetContainer.id != pageFns.pageItem().id
          ? pageFns.listExpandedContainerRowsBoundsPx(targetContainer.id)
          : null;
        const topPx = containerRowsBoundsPx?.y ?? 0;
        const leftPx = 0;
        const widthPx = props.visualElement.listChildAreaBoundsPx?.w ?? pageFns.listViewportWidthPx();
        // Drawn in the scrolling middle band, so it spans that band's child area (at least the viewport height), not
        // just the viewport, which would scroll away with the rows.
        const heightPx = containerRowsBoundsPx?.h ??
          props.visualElement.listChildAreaBoundsPx?.h ?? props.visualElement.viewportBoundsPx!.h;
        return (
          <div class="absolute pointer-events-none"
            style={`background-color: #0044ff0a; ` +
              `left: ${leftPx}px; top: ${topPx}px; ` +
              `width: ${widthPx}px; height: ${heightPx}px; ` +
              `${VeFns.zIndexStyle(props.visualElement)}`} />
        );
      } else if (pageFns.pageItem().arrangeAlgorithm == ArrangeAlgorithm.Grid ||
        pageFns.pageItem().arrangeAlgorithm == ArrangeAlgorithm.Justified) {
        const heightPx = Math.max(pageFns.childAreaBoundsPx().h, pageFns.boundsPx().h);
        return (
          <div class="absolute pointer-events-none"
            style={`background-color: #0044ff0a; ` +
              `left: ${0}px; top: ${0}px; ` +
              `width: ${pageFns.childAreaBoundsPx().w}px; height: ${heightPx}px; ` +
              `${VeFns.zIndexStyle(props.visualElement)}`} />
        );
      } else if (pageFns.pageItem().arrangeAlgorithm == ArrangeAlgorithm.Catalog) {
        const heightPx = Math.max(pageFns.childAreaBoundsPx().h, pageFns.boundsPx().h);
        return (
          <div class="absolute pointer-events-none"
            style={`background-color: #0044ff0a; ` +
              `left: ${pageFns.catalogContentLeftPx()}px; top: ${0}px; ` +
              `width: ${pageFns.catalogContentWidthPx()}px; height: ${heightPx}px; ` +
              `${VeFns.zIndexStyle(props.visualElement)}`} />
        );
      }
      return <></>;
    },

    renderMoveOverIndexMaybe: () => {
      if (pageFns.pageItem().arrangeAlgorithm == ArrangeAlgorithm.Grid) {
        if (store.perVe.getMoveOverIndex(pageFns.vePath()) < 0) { return <></>; }
        const topPx = pageFns.gridPageTopPaddingPx() + props.visualElement.cellSizePx!.h * Math.floor((store.perVe.getMoveOverIndex(pageFns.vePath())) / pageFns.pageItem().gridNumberOfColumns);
        const leftPx = pageFns.gridPagePaddingPx() + props.visualElement.cellSizePx!.w * (store.perVe.getMoveOverIndex(pageFns.vePath()) % pageFns.pageItem().gridNumberOfColumns) + 1;
        const heightPx = props.visualElement.cellSizePx!.h;
        return (
          <div class="absolute border border-black" style={`top: ${topPx}px; left: ${leftPx}px; height: ${heightPx}px; width: 1px;`} />
        );
      } else if (pageFns.pageItem().arrangeAlgorithm == ArrangeAlgorithm.Catalog) {
        const moveOverIndex = store.perVe.getMoveOverIndex(pageFns.vePath());
        if (moveOverIndex < 0) { return <></>; }
        // On the row divider, not between neighbouring items: items are fitted and centered in their rows.
        const topPx = pageFns.catalogPageTopPaddingPx() + moveOverIndex * pageFns.catalogRowHeightPx();
        return (
          <div class="absolute pointer-events-none bg-black"
            style={`left: ${pageFns.catalogContentLeftPx()}px; top: ${topPx - 1}px; width: ${pageFns.catalogContentWidthPx()}px; height: 2px;`} />
        );
      } else if (pageFns.pageItem().arrangeAlgorithm == ArrangeAlgorithm.List) {
        return pageFns.renderListMoveOverLineMaybe("middle");
      } else if (pageFns.pageItem().arrangeAlgorithm == ArrangeAlgorithm.Document) {
        const lineBoundsPx = pageFns.documentMoveOverInsertLineBoundsPx();
        if (!lineBoundsPx) {
          return <></>;
        }
        return (
          <div class="absolute pointer-events-none bg-black"
            style={`left: ${lineBoundsPx.x}px; top: ${lineBoundsPx.y - 1}px; width: ${lineBoundsPx.w}px; height: 2px;`} />
        );
      } else if (pageFns.pageItem().arrangeAlgorithm == ArrangeAlgorithm.Justified) {
        return pageFns.renderJustifiedMoveOverHighlight();
      } else if (pageFns.pageItem().arrangeAlgorithm == ArrangeAlgorithm.Calendar) {
        const combinedIndex = store.perVe.getMoveOverIndex(pageFns.vePath());
        const { month, day } = decodeCalendarCombinedIndex(combinedIndex);
        const calendarWindow = calculateCalendarWindowForPage(store, pageFns.vePath(), pageFns.childAreaBoundsPx().w, pageFns.pageItem());
        if (!calendarWindow.months.some((visibleMonth) => visibleMonth.month === month)) {
          return <></>;
        }
        const monthResizeMaybe = calendarWindow.monthsPerPage == 12
          ? store.perVe.getCalendarMonthResize(pageFns.vePath())
          : null;
        const dimensions = calculateCalendarDimensionsForVisualElement(props.visualElement, monthResizeMaybe, calendarWindow);
        const leftPx = getCalendarMonthLeftPx(dimensions, month);
        const widthPx = getCalendarMonthWidthPx(dimensions, month);
        const dayMetrics = getCalendarDayMetrics(dimensions, props.visualElement.calendarMonthLayouts, month, day);
        return (
          <div class="absolute pointer-events-none"
            style={`left: ${leftPx}px; top: ${dayMetrics.topPx}px; width: ${widthPx}px; height: ${dayMetrics.heightPx}px; ` +
              `background-color: #3b82f633; border: 1px solid #3b82f6;`} />
        );
      } else {
        return <></>;
      }
    },

    renderListMoveOverLineMaybe: (band: ListPageRowBand) => {
      const lineBoundsPx = pageFns.listMoveOverInsertLineBoundsPx(band);
      if (!lineBoundsPx) {
        return <></>;
      }
      return (
        <div class="absolute pointer-events-none bg-black"
          style={`left: ${lineBoundsPx.x}px; top: ${lineBoundsPx.y}px; width: ${lineBoundsPx.w}px; height: 1px;`} />
      );
    },

    renderJustifiedMoveOverHighlight: () => {
      const moveOverIndex = store.perVe.getMoveOverIndex(pageFns.vePath());
      const indexAndPosition = store.perVe.getMoveOverIndexAndPosition(pageFns.vePath());
      const childBoundsPx = pageFns.nonMovingChildren().map(childVe => childVe.get().boundsPx);
      const gapPx = calcJustifiedBoxSpacingPx(pageFns.boundsPx().w, pageFns.pageItem().justifiedRowAspect);
      const lineBoundsPx = justifiedInsertionLineBoundsPx(childBoundsPx, {
        index: moveOverIndex,
        afterPrevious: indexAndPosition.index == moveOverIndex && indexAndPosition.position == 1,
      }, gapPx);
      if (!lineBoundsPx) {
        return <></>;
      }
      return (
        <div class="absolute border border-black"
          style={`left: ${lineBoundsPx.x - 1}px; top: ${lineBoundsPx.y}px; width: 1px; height: ${lineBoundsPx.h}px; ${VeFns.zIndexStyle(props.visualElement)}`} />
      );
    },
  };

  return (
    <Switch>
      <Match when={props.visualElement.flags & VisualElementFlags.UmbrellaPage}>
        <Page_Umbrella visualElement={props.visualElement} pageFns={pageFns} suppressLocalShadow={props.suppressLocalShadow} />
      </Match>
      <Match when={props.visualElement.flags & VisualElementFlags.IsDock}>
        <Page_Dock visualElement={props.visualElement} pageFns={pageFns} suppressLocalShadow={props.suppressLocalShadow} />
      </Match>
      <Match when={props.visualElement.flags & VisualElementFlags.IsTrash}>
        <Page_Trash visualElement={props.visualElement} pageFns={pageFns} suppressLocalShadow={props.suppressLocalShadow} />
      </Match>
      <Match when={props.visualElement.flags & VisualElementFlags.Popup}>
        <Page_Popup visualElement={props.visualElement} pageFns={pageFns} suppressLocalShadow={props.suppressLocalShadow} />
      </Match>
      <Match when={(props.visualElement.flags & VisualElementFlags.Preview) &&
        asPageItem(props.visualElement.displayItem).arrangeAlgorithm == ArrangeAlgorithm.Calendar}>
        <Page_CalendarPreview visualElement={props.visualElement} />
      </Match>
      <Match when={props.visualElement.flags & VisualElementFlags.TopLevelRoot ||
        props.visualElement.flags & VisualElementFlags.ListPageRoot}>
        <Page_Root visualElement={props.visualElement} pageFns={pageFns} suppressLocalShadow={props.suppressLocalShadow} />
      </Match>
      <Match when={props.visualElement.flags & VisualElementFlags.EmbeddedInteractiveRoot}>
        <Page_EmbeddedInteractive visualElement={props.visualElement} pageFns={pageFns} suppressLocalShadow={props.suppressLocalShadow} />
      </Match>
      <Match when={props.visualElement.flags & VisualElementFlags.QueryWorkspaceRoot}>
        <Page_QueryWorkspace visualElement={props.visualElement} pageFns={pageFns} />
      </Match>
      <Match when={!(props.visualElement.flags & VisualElementFlags.Detailed) ||
        !(props.visualElement.flags & VisualElementFlags.ShowChildren)}>
        <Page_Opaque visualElement={props.visualElement} pageFns={pageFns} suppressLocalShadow={props.suppressLocalShadow} />
      </Match>
      <Match when={true}>
        <Page_Translucent visualElement={props.visualElement} pageFns={pageFns} suppressLocalShadow={props.suppressLocalShadow} />
      </Match>
    </Switch>
  );
}
