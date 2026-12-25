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

import type { StoreContextModel } from "../store/StoreProvider";
import type { ItemPathSegment } from "../util/item-path";
import type { SearchResult } from "../server";
import type { Uid } from "../util/uid";
import { asContainerItem, isContainer } from "../items/base/container-item";
import { Item } from "../items/base/item";
import { asFileItem, isFile } from "../items/file-item";
import { asImageItem, isImage } from "../items/image-item";
import {
  SEARCH_WORKSPACE_ARRANGE_SELECTOR_RESULTS_GAP_PX,
  SEARCH_WORKSPACE_ARRANGE_SELECTOR_RESULTS_OVERLAP_PX,
  SEARCH_WORKSPACE_MORE_SECTION_GAP_PX,
  calcSearchWorkspaceResultsFooterHeightPx,
  isQuerySearchResultsPage,
  searchResultsFooterHostId,
} from "../items/search-results";
import { PageItem, asPageItem } from "../items/page-item";
import { asTextItem, isText } from "../items/text-item";
import { calculateChildrenStats, formatBytes } from "../util/item-metadata";
import { itemPathSegmentsFromItem, resolvedPathTargetItemForItem } from "../util/item-path";
import { Vector } from "../util/geometry";
import { CATALOG_VERTICAL_MARGIN_PX } from "./catalog";
import { VeFns, VisualElement } from "./visual-element";

interface ChildrenStatsLike {
  totalChildren: number,
  imageFileChildren: number,
  totalBytes: number,
}

export interface CatalogRowDisplay {
  pathSegments: Array<ItemPathSegment>,
  metadataLines: Array<string>,
  result?: SearchResult,
}

export interface CatalogPageDisplayContext {
  resultControlsTopInsetPx: () => number | null,
  footerGapPx: () => number,
  footerHeightPx: () => number,
  footerHostId: () => string,
  rowDisplay: (rowIndex: number, item: Item) => CatalogRowDisplay,
}

function catalogChildrenStatsMetadataLines(stats: ChildrenStatsLike, compact = false): Array<string> {
  if (compact) {
    const items = `${stats.totalChildren} ${stats.totalChildren == 1 ? "item" : "items"}`;
    return stats.totalBytes ? [items, formatBytes(stats.totalBytes)] : [items];
  }
  return [
    `Children: ${stats.totalChildren}`,
    `Images, Text & Files: ${stats.imageFileChildren}`,
    `Total Size: ${formatBytes(stats.totalBytes)}`,
  ];
}

function catalogSourceItem(item: Item): Item {
  return resolvedPathTargetItemForItem(item) ?? item;
}

function catalogMetadataLines(item: Item, compact = false): Array<string> {
  const targetItem = catalogSourceItem(item);
  const size = (bytes: number) => (compact ? "" : "Size: ") + formatBytes(bytes || 0);
  if (isImage(targetItem)) {
    const imageItem = asImageItem(targetItem);
    const result = [size(imageItem.fileSizeBytes)];
    if (imageItem.imageSizePx.w > 0 && imageItem.imageSizePx.h > 0) {
      result.push((compact ? "" : "Image Size: ") + `${imageItem.imageSizePx.w} × ${imageItem.imageSizePx.h}`);
    }
    return result;
  }
  if (isFile(targetItem)) {
    return [size(asFileItem(targetItem).fileSizeBytes)];
  }
  if (isText(targetItem)) {
    return [size(asTextItem(targetItem).fileSizeBytes)];
  }
  if (isContainer(targetItem)) {
    return catalogChildrenStatsMetadataLines(calculateChildrenStats(asContainerItem(targetItem)), compact);
  }
  return [];
}

function catalogItemRowDisplay(item: Item): CatalogRowDisplay {
  return {
    pathSegments: itemPathSegmentsFromItem(item),
    metadataLines: catalogMetadataLines(item),
  };
}

function queryResultRowDisplay(store: StoreContextModel, rowIndex: number, fallbackItem: Item): CatalogRowDisplay {
  const result = store.search.session()?.results[rowIndex];
  if (!result) { return catalogItemRowDisplay(fallbackItem); }
  return {
    result,
    pathSegments: [],
    metadataLines: result.stats ? catalogChildrenStatsMetadataLines(result.stats, true) : catalogMetadataLines(fallbackItem, true),
  };
}

function queryResultsSourceItemId(pageItem: PageItem): Uid | null {
  return isQuerySearchResultsPage(pageItem) ? pageItem.parentId : null;
}

export function hasCatalogResultContext(pageItem: PageItem): boolean {
  return queryResultsSourceItemId(pageItem) != null;
}

export function catalogResultControlsTopInsetPx(pageItem: PageItem): number | null {
  return hasCatalogResultContext(pageItem)
    ? SEARCH_WORKSPACE_ARRANGE_SELECTOR_RESULTS_OVERLAP_PX + SEARCH_WORKSPACE_ARRANGE_SELECTOR_RESULTS_GAP_PX
    : null;
}

/**
 * Index of the row boundary nearest the pointer. Rows have a fixed height but the items in them are fitted and centered,
 * so the boundary can't be derived from neighbouring item bounds as it is for other stacked layouts.
 */
export function catalogInsertionIndexFromDesktopPx(
  store: StoreContextModel,
  catalogPageVe: VisualElement,
  numRows: number,
  desktopPx: Vector,
): number {
  const rowHeightPx = catalogPageVe.cellSizePx?.h ?? 0;
  if (rowHeightPx <= 0 || !catalogPageVe.childAreaBoundsPx || !catalogPageVe.viewportBoundsPx) {
    return numRows;
  }
  const viewportBoundsPx = VeFns.veViewportBoundsRelativeToDesktopPx(store, catalogPageVe);
  const scrollYPx = store.perItem.getPageScrollYProp(VeFns.actualVeidFromVe(catalogPageVe)) *
    Math.max(0, catalogPageVe.childAreaBoundsPx.h - catalogPageVe.viewportBoundsPx.h);
  const localYPx = desktopPx.y - viewportBoundsPx.y + scrollYPx;
  const rowsTopPx = catalogResultControlsTopInsetPx(asPageItem(catalogPageVe.displayItem)) ??
    CATALOG_VERTICAL_MARGIN_PX * (catalogPageVe.catalogScale ?? 1.0);
  return Math.max(0, Math.min(numRows, Math.round((localYPx - rowsTopPx) / rowHeightPx)));
}

export function catalogResultFooterGapPx(): number {
  return SEARCH_WORKSPACE_MORE_SECTION_GAP_PX;
}

export function catalogResultFooterHeightPx(store: StoreContextModel, pageItem: PageItem): number {
  const queryItemId = queryResultsSourceItemId(pageItem);
  return queryItemId == null ? 0 : calcSearchWorkspaceResultsFooterHeightPx(store.search.session()?.hasMore ?? false);
}

export function catalogResultFooterHostId(pageItem: PageItem): string {
  const queryItemId = queryResultsSourceItemId(pageItem);
  return queryItemId == null ? "" : searchResultsFooterHostId(queryItemId);
}

export function catalogPageDisplayContext(store: StoreContextModel, pageItem: PageItem): CatalogPageDisplayContext {
  return {
    resultControlsTopInsetPx: () => catalogResultControlsTopInsetPx(pageItem),
    footerGapPx: () => catalogResultFooterGapPx(),
    footerHeightPx: () => catalogResultFooterHeightPx(store, pageItem),
    footerHostId: () => catalogResultFooterHostId(pageItem),
    rowDisplay: (rowIndex: number, item: Item) => {
      const queryItemId = queryResultsSourceItemId(pageItem);
      return queryItemId == null
        ? catalogItemRowDisplay(item)
        : queryResultRowDisplay(store, rowIndex, item);
    },
  };
}
