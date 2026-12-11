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

import { BoundingBox, Dimensions, Vector } from '../../util/geometry';
import { assert, panic } from '../../util/lang';
import { VisualElementSignal } from '../../util/signals';
import { StoreContextModel } from '../../store/StoreProvider';
import { ItemGeometry } from '../../layout/item-geometry';
import { VisualElement } from '../../layout/visual-element';
import { asFileItem, isFile, FileFns } from '../file-item';
import { asTextItem, isText, TextFns, TextItem } from '../text-item';
import { asImageItem, isImage, ImageFns } from '../image-item';
import { asLinkItem, isLink, LinkFns } from '../link-item';
import { asNoteItem, isNote, NoteFns } from '../note-item';
import { asPageItem, isPage, PageFns, ArrangeAlgorithm } from '../page-item';
import { asRatingItem, isRating, RatingFns } from '../rating-item';
import { asTableItem, isTable, TableFns } from '../table-item';
import { EMPTY_ITEM, Item, Measurable, isEmptyItem } from './item';
import { asPlaceholderItem, isPlaceholder, PlaceholderFns } from '../placeholder-item';
import { asPasswordItem, isPassword, PasswordFns } from '../password-item';
import { asCompositeItem, isComposite, CompositeFns } from '../composite-item';
import { asQueryItem, chatPersistPreview, isQueryItem, QueryFns } from '../query-item';
import { asDividerItem, isDivider, DividerFns } from '../divider-item';
import { answerHolderMaybe, asWorkItem, isWork, WorkFns, workAnswerMeasurableMaybe } from '../work-item';
import { calcGeometryOfEmptyItem_ListItem, isInsidePopupHierarchy } from './item-common-fns';
import { HitboxFlags, HitboxMeta } from '../../layout/hitbox';
import { linkTriangleHitbox } from '../../layout/link-triangle';
import { LINE_HEIGHT_PX } from '../../constants';
import { arrangeNow, requestArrange } from '../../layout/arrange';
import { navigateToContainingPageOfItem, switchToItem, switchToPage } from '../../layout/navigation';
import { VesCache } from '../../layout/ves-cache';
import { VisualElementFlags, VeFns } from '../../layout/visual-element';
import { CursorEventState } from '../../input/state';
import { offerDetachToClickAt } from '../../input/answer_detach';
import { RelationshipToParent } from '../../layout/relationship-to-parent';


// Poor man's polymorphism

/** The `.chat` text item a query item is measured as while its persist is in flight. A measurable may have no id. */
function chatPersistPreviewMaybe(measurable: Measurable): TextItem | null {
  const id = (measurable as Partial<Item>).id;
  return id == null ? null : chatPersistPreview(id);
}

/** Geometry for an item that can't be interacted with yet. */
function withoutHitboxes(geometry: ItemGeometry): ItemGeometry {
  return { ...geometry, hitboxes: [] };
}

/**
 * What a work item with an answer is measured and laid out as: its answer, at the work item's place and size, as a link
 * is laid out as its target. The work item's own geometry is only for a work item without one.
 */
function answerStandInMaybe(measurable: Measurable): Measurable | null {
  return isWork(measurable) ? workAnswerMeasurableMaybe(WorkFns.asWorkMeasurable(measurable)) : null;
}

/** The corner triangle on an item drawn in another's place, before a trailing resize hitbox, as for a link. */
function withStandInTriangle(geometry: ItemGeometry): ItemGeometry {
  let insertPos = geometry.hitboxes.length;
  if (insertPos > 0 && geometry.hitboxes[insertPos - 1].type == HitboxFlags.Resize) { insertPos -= 1; }
  geometry.hitboxes.splice(insertPos, 0, linkTriangleHitbox());
  return geometry;
}

export const ItemFns = {

  calcSpatialDimensionsBl: (measurable: Measurable, adjustBl?: Dimensions): Dimensions => {
    const answer = answerStandInMaybe(measurable);
    if (answer != null) { return ItemFns.calcSpatialDimensionsBl(answer, adjustBl); }
    if (isPage(measurable)) { return PageFns.calcSpatialDimensionsBl(PageFns.asPageMeasurable(measurable), adjustBl); }
    if (isLink(measurable)) { return LinkFns.calcSpatialDimensionsBl(asLinkItem(measurable), adjustBl); }
    assert(!adjustBl, "spatial dimensions adjustment only expected for page item types");
    if (isTable(measurable)) { return TableFns.calcSpatialDimensionsBl(TableFns.asTableMeasurable(measurable)); }
    if (isComposite(measurable)) { return CompositeFns.calcSpatialDimensionsBl(CompositeFns.asCompositeMeasurable(measurable)); }
    if (isNote(measurable)) { return NoteFns.calcSpatialDimensionsBl(NoteFns.asNoteMeasurable(measurable)); }
    if (isImage(measurable)) { return ImageFns.calcSpatialDimensionsBl(ImageFns.asImageMeasurable(measurable)); }
    if (isFile(measurable)) { return FileFns.calcSpatialDimensionsBl(FileFns.asFileMeasurable(measurable)); }
    if (isText(measurable)) { return TextFns.calcSpatialDimensionsBl(TextFns.asTextMeasurable(measurable)); }
    if (isPassword(measurable)) { return PasswordFns.calcSpatialDimensionsBl(PasswordFns.asPasswordMeasurable(measurable)); }
    if (isRating(measurable)) { return RatingFns.calcSpatialDimensionsBl(RatingFns.asRatingMeasurable(measurable)); }
    if (isQueryItem(measurable)) {
      const preview = chatPersistPreviewMaybe(measurable);
      if (preview != null) { return TextFns.calcSpatialDimensionsBl(preview); }
      return QueryFns.calcSpatialDimensionsBl(QueryFns.asQueryMeasurable(measurable));
    }
    if (isDivider(measurable)) { return DividerFns.calcSpatialDimensionsBl(DividerFns.asDividerMeasurable(measurable)); }
    if (isWork(measurable)) { return WorkFns.calcSpatialDimensionsBl(WorkFns.asWorkMeasurable(measurable)); }
    if (isPlaceholder(measurable)) { return PlaceholderFns.calcSpatialDimensionsBl(PlaceholderFns.asPlaceholderMeasurable(measurable)); }
    panic(`calcSpatialDimensionsBl: unknown item type: ${measurable.itemType}`);
  },

  calcGeometry_Spatial: (
    measurable: Measurable,
    containerBoundsPx: BoundingBox,
    containerInnerSizeBl: Dimensions,
    parentIsPopup: boolean,
    emitHitboxes: boolean,
    isPopup: boolean,
    hasChildChanges: boolean,
    hasDefaultChanges: boolean,
    editing: boolean,
    smallScreenMode: boolean,
    collapsedComposite: boolean = false,
  ): ItemGeometry => {
    const answer = answerStandInMaybe(measurable);
    if (answer != null) {
      return withStandInTriangle(ItemFns.calcGeometry_Spatial(answer, containerBoundsPx, containerInnerSizeBl, parentIsPopup, emitHitboxes, isPopup, hasChildChanges, hasDefaultChanges, editing, smallScreenMode, collapsedComposite));
    }
    if (isPage(measurable)) { return PageFns.calcGeometry_Spatial(PageFns.asPageMeasurable(measurable), containerBoundsPx, containerInnerSizeBl, parentIsPopup, emitHitboxes, isPopup, hasChildChanges, hasDefaultChanges, smallScreenMode); }
    if (isTable(measurable)) { return TableFns.calcGeometry_Spatial(TableFns.asTableMeasurable(measurable), containerBoundsPx, containerInnerSizeBl, parentIsPopup, emitHitboxes); }
    if (isComposite(measurable)) { return CompositeFns.calcGeometry_Spatial(CompositeFns.asCompositeMeasurable(measurable), containerBoundsPx, containerInnerSizeBl, parentIsPopup, emitHitboxes, collapsedComposite); }
    if (isNote(measurable)) { return NoteFns.calcGeometry_Spatial(NoteFns.asNoteMeasurable(measurable), containerBoundsPx, containerInnerSizeBl, parentIsPopup, emitHitboxes, isPopup); }
    if (isImage(measurable)) { return ImageFns.calcGeometry_Spatial(ImageFns.asImageMeasurable(measurable), containerBoundsPx, containerInnerSizeBl, parentIsPopup, emitHitboxes, isPopup, hasChildChanges, hasDefaultChanges); }
    if (isFile(measurable)) { return FileFns.calcGeometry_Spatial(FileFns.asFileMeasurable(measurable), containerBoundsPx, containerInnerSizeBl, parentIsPopup, emitHitboxes); }
    if (isText(measurable)) { return TextFns.calcGeometry_Spatial(TextFns.asTextMeasurable(measurable), containerBoundsPx, containerInnerSizeBl, parentIsPopup, emitHitboxes); }
    if (isPassword(measurable)) { return PasswordFns.calcGeometry_Spatial(PasswordFns.asPasswordMeasurable(measurable), containerBoundsPx, containerInnerSizeBl, parentIsPopup, emitHitboxes); }
    if (isRating(measurable)) { return RatingFns.calcGeometry_Spatial(RatingFns.asRatingMeasurable(measurable), containerBoundsPx, containerInnerSizeBl, parentIsPopup, emitHitboxes); }
    if (isQueryItem(measurable)) {
      const preview = chatPersistPreviewMaybe(measurable);
      if (preview != null) { return withoutHitboxes(TextFns.calcGeometry_Spatial(preview, containerBoundsPx, containerInnerSizeBl, parentIsPopup, emitHitboxes)); }
      return QueryFns.calcGeometry_Spatial(QueryFns.asQueryMeasurable(measurable), containerBoundsPx, containerInnerSizeBl, parentIsPopup, emitHitboxes);
    }
    if (isDivider(measurable)) { return DividerFns.calcGeometry_Spatial(DividerFns.asDividerMeasurable(measurable), containerBoundsPx, containerInnerSizeBl, parentIsPopup, emitHitboxes); }
    if (isWork(measurable)) { return WorkFns.calcGeometry_Spatial(WorkFns.asWorkMeasurable(measurable), containerBoundsPx, containerInnerSizeBl, parentIsPopup, emitHitboxes); }
    if (isLink(measurable)) { return LinkFns.calcGeometry_Spatial(asLinkItem(measurable), containerBoundsPx, containerInnerSizeBl, parentIsPopup, emitHitboxes, isPopup, hasChildChanges, hasDefaultChanges, editing, smallScreenMode, collapsedComposite); }
    if (isPlaceholder(measurable)) { return PlaceholderFns.calcGeometry_Spatial(PlaceholderFns.asPlaceholderMeasurable(measurable), containerBoundsPx, containerInnerSizeBl, parentIsPopup, emitHitboxes); }
    panic(`Unknown item type: ${measurable.itemType}`);
  },

  calcGeometry_Attachment: (
    measurable: Measurable,
    parentBoundsPx: BoundingBox,
    parentSizeBl: Dimensions,
    index: number,
    isSelected: boolean): ItemGeometry => {
    const answer = answerStandInMaybe(measurable);
    if (answer != null) { return ItemFns.calcGeometry_Attachment(answer, parentBoundsPx, parentSizeBl, index, isSelected); }
    if (isPage(measurable)) { return PageFns.calcGeometry_Attachment(PageFns.asPageMeasurable(measurable), parentBoundsPx, parentSizeBl, index, isSelected); }
    if (isTable(measurable)) { return TableFns.calcGeometry_Attachment(TableFns.asTableMeasurable(measurable), parentBoundsPx, parentSizeBl, index, isSelected); }
    if (isComposite(measurable)) { return CompositeFns.calcGeometry_Attachment(CompositeFns.asCompositeMeasurable(measurable), parentBoundsPx, parentSizeBl, index, isSelected); }
    if (isNote(measurable)) { return NoteFns.calcGeometry_Attachment(NoteFns.asNoteMeasurable(measurable), parentBoundsPx, parentSizeBl, index, isSelected); }
    if (isImage(measurable)) { return ImageFns.calcGeometry_Attachment(ImageFns.asImageMeasurable(measurable), parentBoundsPx, parentSizeBl, index, isSelected); }
    if (isFile(measurable)) { return FileFns.calcGeometry_Attachment(FileFns.asFileMeasurable(measurable), parentBoundsPx, parentSizeBl, index, isSelected); }
    if (isText(measurable)) { return TextFns.calcGeometry_Attachment(TextFns.asTextMeasurable(measurable), parentBoundsPx, parentSizeBl, index, isSelected); }
    if (isPassword(measurable)) { return PasswordFns.calcGeometry_Attachment(PasswordFns.asPasswordMeasurable(measurable), parentBoundsPx, parentSizeBl, index, isSelected); }
    if (isRating(measurable)) { return RatingFns.calcGeometry_Attachment(RatingFns.asRatingMeasurable(measurable), parentBoundsPx, parentSizeBl, index, isSelected); }
    if (isQueryItem(measurable)) { return QueryFns.calcGeometry_Attachment(QueryFns.asQueryMeasurable(measurable), parentBoundsPx, parentSizeBl, index, isSelected); }
    if (isDivider(measurable)) { return DividerFns.calcGeometry_Attachment(DividerFns.asDividerMeasurable(measurable), parentBoundsPx, parentSizeBl, index, isSelected); }
    if (isWork(measurable)) { return WorkFns.calcGeometry_Attachment(WorkFns.asWorkMeasurable(measurable), parentBoundsPx, parentSizeBl, index, isSelected); }
    if (isLink(measurable)) { return LinkFns.calcGeometry_Attachment(asLinkItem(measurable), parentBoundsPx, parentSizeBl, index, isSelected); }
    if (isPlaceholder(measurable)) { return PlaceholderFns.calcGeometry_Attachment(PlaceholderFns.asPlaceholderMeasurable(measurable), parentBoundsPx, parentSizeBl, index, isSelected); }
    panic(`Unknown item type: ${measurable.itemType}`);
  },

  calcGeometry_ListItem: (
    measurable: Measurable,
    blockSizePx: Dimensions,
    row: number,
    col: number,
    widthBl: number,
    parentIsPopup: boolean,
    padTop: boolean,
    expandable: boolean,
    inTable: boolean,
    isTableAttachment: boolean = false): ItemGeometry => {
    const answer = answerStandInMaybe(measurable);
    if (answer != null) {
      // Appended, as for a link: a list item's hitboxes are tried in order, and the triangle's is not the last.
      const geometry = ItemFns.calcGeometry_ListItem(answer, blockSizePx, row, col, widthBl, parentIsPopup, padTop, expandable, inTable, isTableAttachment);
      geometry.hitboxes.push(linkTriangleHitbox());
      return geometry;
    }
    if (measurable == EMPTY_ITEM()) { return calcGeometryOfEmptyItem_ListItem(measurable, blockSizePx, row, col, widthBl, padTop, expandable); }
    if (isPage(measurable)) { return PageFns.calcGeometry_ListItem(PageFns.asPageMeasurable(measurable), blockSizePx, row, col, widthBl, parentIsPopup, padTop, expandable, inTable); }
    if (isTable(measurable)) { return TableFns.calcGeometry_ListItem(TableFns.asTableMeasurable(measurable), blockSizePx, row, col, widthBl, padTop, expandable); }
    if (isComposite(measurable)) { return CompositeFns.calcGeometry_ListItem(CompositeFns.asCompositeMeasurable(measurable), blockSizePx, row, col, widthBl, padTop, expandable); }
    if (isNote(measurable)) { return NoteFns.calcGeometry_ListItem(NoteFns.asNoteMeasurable(measurable), blockSizePx, row, col, widthBl, padTop, expandable, inTable, isTableAttachment); }
    if (isImage(measurable)) { return ImageFns.calcGeometry_ListItem(ImageFns.asImageMeasurable(measurable), blockSizePx, row, col, widthBl, padTop, expandable, inTable); }
    if (isFile(measurable)) { return FileFns.calcGeometry_ListItem(FileFns.asFileMeasurable(measurable), blockSizePx, row, col, widthBl, padTop, expandable, inTable, isTableAttachment); }
    if (isText(measurable)) { return TextFns.calcGeometry_ListItem(TextFns.asTextMeasurable(measurable), blockSizePx, row, col, widthBl, padTop, expandable, inTable, isTableAttachment); }
    if (isPassword(measurable)) { return PasswordFns.calcGeometry_ListItem(PasswordFns.asPasswordMeasurable(measurable), blockSizePx, row, col, widthBl, padTop, expandable, inTable, isTableAttachment); }
    if (isRating(measurable)) { return RatingFns.calcGeometry_ListItem(RatingFns.asRatingMeasurable(measurable), blockSizePx, row, col, widthBl, padTop, expandable); }
    if (isQueryItem(measurable)) {
      const geometry = QueryFns.calcGeometry_ListItem(QueryFns.asQueryMeasurable(measurable), blockSizePx, row, col, widthBl, padTop, expandable);
      return chatPersistPreviewMaybe(measurable) != null ? withoutHitboxes(geometry) : geometry;
    }
    if (isDivider(measurable)) { return DividerFns.calcGeometry_ListItem(DividerFns.asDividerMeasurable(measurable), blockSizePx, row, col, widthBl, padTop, expandable); }
    if (isWork(measurable)) { return WorkFns.calcGeometry_ListItem(WorkFns.asWorkMeasurable(measurable), blockSizePx, row, col, widthBl, padTop, expandable); }
    if (isLink(measurable)) { return LinkFns.calcGeometry_ListItem(asLinkItem(measurable), blockSizePx, row, col, widthBl, parentIsPopup, padTop, expandable, inTable, isTableAttachment); }
    if (isPlaceholder(measurable)) { return PlaceholderFns.calcGeometry_ListItem(PlaceholderFns.asPlaceholderMeasurable(measurable), blockSizePx, row, col, widthBl, padTop, expandable); }
    panic(`Unknown item type: ${measurable.itemType}`);
  },

  calcGeometry_InCell: (
    measurable: Measurable,
    cellBoundsPx: BoundingBox,
    expandable: boolean,
    parentIsPopup: boolean,
    parentIsDock: boolean,
    isPopup: boolean,
    hasChildChanges: boolean,
    hasDefaultChanges: boolean,
    maximize: boolean,
    ignoreCellHeight: boolean,
    smallScreenMode: boolean): ItemGeometry => {
    const answer = answerStandInMaybe(measurable);
    if (answer != null) {
      return ItemFns.calcGeometry_InCell(answer, cellBoundsPx, expandable, parentIsPopup, parentIsDock, isPopup, hasChildChanges, hasDefaultChanges, maximize, ignoreCellHeight, smallScreenMode);
    }
    if (isPage(measurable)) { return PageFns.calcGeometry_InCell(PageFns.asPageMeasurable(measurable), cellBoundsPx, expandable, parentIsPopup, parentIsDock, isPopup, hasChildChanges, hasDefaultChanges, ignoreCellHeight, smallScreenMode); }
    if (isTable(measurable)) { return TableFns.calcGeometry_InCell(TableFns.asTableMeasurable(measurable), cellBoundsPx, maximize); }
    if (isComposite(measurable)) { return CompositeFns.calcGeometry_InCell(CompositeFns.asCompositeMeasurable(measurable), cellBoundsPx, maximize); }
    if (isNote(measurable)) { return NoteFns.calcGeometry_InCell(NoteFns.asNoteMeasurable(measurable), cellBoundsPx, maximize); }
    if (isImage(measurable)) { return ImageFns.calcGeometry_InCell(ImageFns.asImageMeasurable(measurable), cellBoundsPx, isPopup, hasChildChanges, hasDefaultChanges, maximize); }
    if (isFile(measurable)) { return FileFns.calcGeometry_InCell(FileFns.asFileMeasurable(measurable), cellBoundsPx, maximize); }
    if (isText(measurable)) { return TextFns.calcGeometry_InCell(TextFns.asTextMeasurable(measurable), cellBoundsPx, maximize); }
    if (isPassword(measurable)) { return PasswordFns.calcGeometry_InCell(PasswordFns.asPasswordMeasurable(measurable), cellBoundsPx, maximize); }
    if (isRating(measurable)) { return RatingFns.calcGeometry_InCell(RatingFns.asRatingMeasurable(measurable), cellBoundsPx, maximize); }
    if (isQueryItem(measurable)) {
      const preview = chatPersistPreviewMaybe(measurable);
      if (preview != null) { return withoutHitboxes(TextFns.calcGeometry_InCell(preview, cellBoundsPx, maximize)); }
      return QueryFns.calcGeometry_InCell(QueryFns.asQueryMeasurable(measurable), cellBoundsPx, maximize);
    }
    if (isDivider(measurable)) { return DividerFns.calcGeometry_InCell(DividerFns.asDividerMeasurable(measurable), cellBoundsPx, parentIsDock); }
    if (isWork(measurable)) { return WorkFns.calcGeometry_InCell(WorkFns.asWorkMeasurable(measurable), cellBoundsPx, maximize); }
    if (isLink(measurable)) { return LinkFns.calcGeometry_InCell(asLinkItem(measurable), cellBoundsPx, expandable, parentIsPopup, parentIsDock, isPopup, hasChildChanges, hasDefaultChanges, maximize, ignoreCellHeight, smallScreenMode); }
    if (isPlaceholder(measurable)) { return PlaceholderFns.calcGeometry_InCell(PlaceholderFns.asPlaceholderMeasurable(measurable), cellBoundsPx); }
    panic(`Unknown item type: ${measurable.itemType}`);
  },

  calcGeometry_Natural: (measurable: Measurable, desktopPx: Vector): ItemGeometry => {
    const sizeBl = ItemFns.calcSpatialDimensionsBl(measurable);
    const blockSizePx = {
      w: LINE_HEIGHT_PX,
      h: LINE_HEIGHT_PX
    };
    const boundsPx = {
      x: desktopPx.x,
      y: desktopPx.y,
      w: sizeBl.w * LINE_HEIGHT_PX,
      h: sizeBl.h * LINE_HEIGHT_PX
    };
    return ({
      boundsPx,
      blockSizePx,
      viewportBoundsPx: boundsPx,
      hitboxes: []
    })
  },

  calcGeometry_InComposite: (
    measurable: Measurable,
    blockSizePx: Dimensions,
    compositeWidthBl: number,
    leftMarginBl: number,
    topPx: number,
    smallScreenMode: boolean): ItemGeometry => {
    const answer = answerStandInMaybe(measurable);
    if (answer != null) {
      return withStandInTriangle(ItemFns.calcGeometry_InComposite(answer, blockSizePx, compositeWidthBl, leftMarginBl, topPx, smallScreenMode));
    }
    if (isPage(measurable)) { return PageFns.calcGeometry_InComposite(PageFns.asPageMeasurable(measurable), blockSizePx, compositeWidthBl, leftMarginBl, topPx, smallScreenMode); }
    if (isTable(measurable)) { return TableFns.calcGeometry_InComposite(TableFns.asTableMeasurable(measurable), blockSizePx, compositeWidthBl, leftMarginBl, topPx); }
    if (isComposite(measurable)) { return CompositeFns.calcGeometry_InComposite(CompositeFns.asCompositeMeasurable(measurable), blockSizePx, compositeWidthBl, leftMarginBl, topPx); }
    if (isNote(measurable)) { return NoteFns.calcGeometry_InComposite(NoteFns.asNoteMeasurable(measurable), blockSizePx, compositeWidthBl, leftMarginBl, topPx); }
    if (isImage(measurable)) { return ImageFns.calcGeometry_InComposite(ImageFns.asImageMeasurable(measurable), blockSizePx, compositeWidthBl, leftMarginBl, topPx); }
    if (isFile(measurable)) { return FileFns.calcGeometry_InComposite(FileFns.asFileMeasurable(measurable), blockSizePx, compositeWidthBl, leftMarginBl, topPx); }
    if (isText(measurable)) { return TextFns.calcGeometry_InComposite(TextFns.asTextMeasurable(measurable), blockSizePx, compositeWidthBl, leftMarginBl, topPx); }
    if (isPassword(measurable)) { return PasswordFns.calcGeometry_InComposite(PasswordFns.asPasswordMeasurable(measurable), blockSizePx, compositeWidthBl, leftMarginBl, topPx); }
    if (isRating(measurable)) { return RatingFns.calcGeometry_InComposite(RatingFns.asRatingMeasurable(measurable), blockSizePx, compositeWidthBl, leftMarginBl, topPx); }
    if (isQueryItem(measurable)) {
      const preview = chatPersistPreviewMaybe(measurable);
      if (preview != null) { return withoutHitboxes(TextFns.calcGeometry_InComposite(preview, blockSizePx, compositeWidthBl, leftMarginBl, topPx)); }
      return QueryFns.calcGeometry_InComposite(QueryFns.asQueryMeasurable(measurable), blockSizePx, compositeWidthBl, leftMarginBl, topPx);
    }
    if (isDivider(measurable)) { return DividerFns.calcGeometry_InComposite(DividerFns.asDividerMeasurable(measurable), blockSizePx, compositeWidthBl, leftMarginBl, topPx); }
    if (isWork(measurable)) { return WorkFns.calcGeometry_InComposite(WorkFns.asWorkMeasurable(measurable), blockSizePx, compositeWidthBl, leftMarginBl, topPx); }
    if (isLink(measurable)) { return LinkFns.calcGeometry_InComposite(asLinkItem(measurable), blockSizePx, compositeWidthBl, leftMarginBl, topPx, smallScreenMode); }
    if (isPlaceholder(measurable)) { return PlaceholderFns.calcGeometry_InComposite(PlaceholderFns.asPlaceholderMeasurable(measurable), blockSizePx, compositeWidthBl, leftMarginBl, topPx); }
    panic(`Unknown item type: ${measurable.itemType}`);
  },

  /**
   * A string that uniquely represents rendered aspects of the item, excluding anything that
   * impacts properties of the visual element itself (i.e. the geometry).
   */
  getFingerprint: (item: Item): string => {
    if (isEmptyItem(item)) { return ""; }
    if (isPage(item)) { return PageFns.getFingerprint(asPageItem(item)); }
    if (isTable(item)) { return TableFns.getFingerprint(asTableItem(item)); }
    if (isComposite(item)) { return CompositeFns.getFingerprint(asCompositeItem(item)); }
    if (isNote(item)) { return NoteFns.getFingerprint(asNoteItem(item)); }
    if (isImage(item)) { return ImageFns.getFingerprint(asImageItem(item)); }
    if (isFile(item)) { return FileFns.getFingerprint(asFileItem(item)); }
    if (isText(item)) { return TextFns.getFingerprint(asTextItem(item)); }
    if (isPassword(item)) { return PasswordFns.getFingerprint(asPasswordItem(item)); }
    if (isRating(item)) { return RatingFns.getFingerprint(asRatingItem(item)); }
    if (isQueryItem(item)) {
      const preview = chatPersistPreview(item.id);
      return QueryFns.getFingerprint(asQueryItem(item)) + (preview == null ? "" : `~~~!@#~~~${preview.title}`);
    }
    if (isDivider(item)) { return DividerFns.getFingerprint(asDividerItem(item)); }
    if (isWork(item)) { return WorkFns.getFingerprint(asWorkItem(item)); }
    if (isLink(item)) { return LinkFns.getFingerprint(asLinkItem(item)); }
    if (isPlaceholder(item)) { return PlaceholderFns.getFingerprint(asPlaceholderItem(item)); }
    panic(`Unknown item type: ${item.itemType}`);
  },

  fromObject: (o: any, origin: string | null): Item => {
    if (isPage(o)) { return PageFns.fromObject(o, origin); }
    if (isTable(o)) { return TableFns.fromObject(o, origin); }
    if (isComposite(o)) { return CompositeFns.fromObject(o, origin); }
    if (isNote(o)) { return NoteFns.fromObject(o, origin); }
    if (isImage(o)) { return ImageFns.fromObject(o, origin); }
    if (isFile(o)) { return FileFns.fromObject(o, origin); }
    if (isText(o)) { return TextFns.fromObject(o, origin); }
    if (isPassword(o)) { return PasswordFns.fromObject(o, origin); }
    if (isRating(o)) { return RatingFns.fromObject(o, origin); }
    if (isLink(o)) { return LinkFns.fromObject(o, origin); }
    if (isQueryItem(o)) { return QueryFns.fromObject(o, origin); }
    if (isDivider(o)) { return DividerFns.fromObject(o, origin); }
    if (isWork(o)) { return WorkFns.fromObject(o, origin); }
    if (isPlaceholder(o)) { return PlaceholderFns.fromObject(o, origin); }
    panic(`fromObject: Unknown item type: ${o.itemType}`);
  },

  toObject: (item: Item): object => {
    if (isPage(item)) { return PageFns.toObject(asPageItem(item)); }
    if (isTable(item)) { return TableFns.toObject(asTableItem(item)); }
    if (isComposite(item)) { return CompositeFns.toObject(asCompositeItem(item)); }
    if (isNote(item)) { return NoteFns.toObject(asNoteItem(item)); }
    if (isImage(item)) { return ImageFns.toObject(asImageItem(item)); }
    if (isFile(item)) { return FileFns.toObject(asFileItem(item)); }
    if (isText(item)) { return TextFns.toObject(asTextItem(item)); }
    if (isPassword(item)) { return PasswordFns.toObject(asPasswordItem(item)); }
    if (isRating(item)) { return RatingFns.toObject(asRatingItem(item)); }
    if (isLink(item)) { return LinkFns.toObject(asLinkItem(item)); }
    if (isQueryItem(item)) { return QueryFns.toObject(asQueryItem(item)); }
    if (isDivider(item)) { return DividerFns.toObject(asDividerItem(item)); }
    if (isWork(item)) { return WorkFns.toObject(asWorkItem(item)); }
    if (isPlaceholder(item)) { return PlaceholderFns.toObject(asPlaceholderItem(item)); }
    panic(`toObject: Unknown item type: ${item.itemType}`);
  },

  handleClick: (visualElementSignal: VisualElementSignal, hitboxMeta: HitboxMeta | null, hitboxFlags: HitboxFlags, store: StoreContextModel, caretAtEnd: boolean = false): void => {
    if (hitboxMeta?.inert) { return; }
    const visualElement = visualElementSignal.get();
    const item = visualElement.displayItem;
    // An answer stands for its work item and is read-only: a click focuses it, with the work item's toolbar, rather
    // than editing it (or, for a rating, changing it). What's in an answer is hit as the answer (answerHitAsAWhole).
    // A click on it once it's focused is one to edit it, as a click is on an item that isn't an answer: that's offered
    // Detach, then made again on what replaces it.
    if (answerHolderMaybe(item) != null) {
      const alreadyFocused = store.history.getFocusPath() == VeFns.veToPath(visualElement);
      if (WorkFns.handleClick(visualElement, store) && alreadyFocused) {
        offerDetachToClickAt(store, visualElement, CursorEventState.getLatestClientPx());
      }
      return;
    }
    if (hitboxMeta?.openActualItem) {
      if (isQueryItem(item)) {
        // A query shows its chat or search only as the selected item of the Queries page; on its own it is drawn as
        // a title. Query items only live there (a chat moved elsewhere becomes a .chat text item).
        void navigateToContainingPageOfItem(store, item.id);
      } else if (isPage(item)) {
        switchToPage(store, { itemId: item.id, linkIdMaybe: null }, true, false, false);
      } else {
        switchToItem(store, item.id, false);
      }
      return;
    }
    if (hitboxMeta?.focusOnly) {
      if (isPage(item)) { PageFns.handleClick(visualElement, hitboxFlags, store, hitboxMeta); }
      else if (isRating(item)) { RatingFns.handleClick(store, visualElementSignal, hitboxMeta); }
      else {
        store.history.setFocus(VeFns.veToPath(visualElement));
        arrangeNow(store, "item-focus-only");
      }
      return;
    }
    if (isPage(item)) { PageFns.handleClick(visualElementSignal.get(), hitboxFlags, store, hitboxMeta); }
    else if (isTable(item)) { TableFns.handleClick(visualElementSignal.get(), hitboxMeta, store); }
    else if (isComposite(item)) { CompositeFns.handleClick(visualElementSignal.get(), store, !!(hitboxFlags & HitboxFlags.ContentEditable)); }
    else if (isNote(item)) { NoteFns.handleClick(visualElementSignal.get(), store, false, caretAtEnd); }
    else if (isImage(item)) { ImageFns.handleClick(visualElementSignal.get(), store); }
    else if (isFile(item)) { FileFns.handleClick(visualElementSignal.get(), store, false, caretAtEnd); }
    else if (isText(item)) { TextFns.handleClick(visualElementSignal.get(), store, false, caretAtEnd); }
    else if (isPassword(item)) { PasswordFns.handleClick(visualElementSignal.get(), store, false, caretAtEnd); }
    else if (isRating(item)) { RatingFns.handleClick(store, visualElementSignal, hitboxMeta); }
    else if (isQueryItem(item)) { QueryFns.handleClick(visualElementSignal.get(), store); }
    else if (isDivider(item)) { DividerFns.handleClick(visualElementSignal.get(), store); }
    else if (isWork(item)) { WorkFns.handleClick(visualElementSignal.get(), store); }
    else if (isLink(item)) { }
    else if (isPlaceholder(item)) { panic("handleClick: placeholder."); }
    else { panic(`Unknown item type: ${item.itemType}`); }
  },

  handleLinkClick: (visualElement: VisualElement, store: StoreContextModel): void => {
    const item = visualElement.displayItem;
    if (isPage(item)) { PageFns.handleLinkClick(visualElement, store); }
    else if (isTable(item)) { panic("handleLinkClick: table"); }
    else if (isComposite(item)) { panic("handleLinkClick: composite"); }
    else if (isNote(item)) { NoteFns.handleLinkClick(visualElement, store); }
    else if (isImage(item)) { ImageFns.handleLinkClick(visualElement, store); }
    else if (isFile(item)) { FileFns.handleLinkClick(visualElement); }
    else if (isText(item)) { TextFns.handleLinkClick(visualElement, store); }
    else if (isPassword(item)) { panic("handleLinkClick: password"); }
    else if (isRating(item)) { panic("handleLinkClick: rating"); }
    else if (isLink(item)) { panic("handleLinkClick: link"); }
    else if (isQueryItem(item)) { QueryFns.handleLinkClick(visualElement); }
    else if (isDivider(item)) { panic("handleLinkClick: divider"); }
    else if (isWork(item)) { panic("handleLinkClick: work item"); }
    else if (isPlaceholder(item)) { panic("handleLinkClick: placeholder"); }
    else { panic(`Unknown item type: ${item.itemType}`); }
  },

  handleOpenPopupClick: (visualElement: VisualElement, store: StoreContextModel, isFromAttachment?: boolean, clickPosPx?: Vector | null): void => {
    const item = visualElement.displayItem;

    // For pages, delegate to PageFns which has its own logic for list pages etc.
    if (isPage(item)) {
      PageFns.handleOpenPopupClick(visualElement, store, false);
      return;
    }

    // Text line items in list and table pages pop up as a (virtual) document page.
    if (isText(item) && !isFromAttachment && TextFns.isPageLineItem(visualElement)) {
      void TextFns.openDocumentPopup(visualElement, store);
      return;
    }

    const isActualAttachment = VeFns.treeItem(visualElement).relationshipToParent == RelationshipToParent.Attachment;
    const treatAsAttachment = !isImage(item) && (isFromAttachment || isActualAttachment);
    const shouldUseSourceTopLeftAnchor = treatAsAttachment ||
      isInSpatialStretchPage(visualElement) ||
      isInCalendarPage(visualElement) ||
      isInPageWithNonSpatialPopupContainer(visualElement);
    const { sourceTopLeftGr, insidePopup } = calcSourceAnchoredPopupContext(visualElement, store, shouldUseSourceTopLeftAnchor, clickPosPx);

    const popupSpec = {
      actualVeid: VeFns.actualVeidFromVe(visualElement),
      vePath: VeFns.veToPath(visualElement),
      isFromAttachment: treatAsAttachment ? true : undefined,
      sourceTopLeftGr: shouldUseSourceTopLeftAnchor ? sourceTopLeftGr : null
    };

    if (insidePopup) {
      store.history.pushPopup(popupSpec);
    } else {
      store.history.replacePopup(popupSpec);
    }
    requestArrange(store, "open-popup");
  },

  cloneMeasurableFields: (measurable: Measurable): Measurable => {
    if (measurable == null) { panic("measurable is null."); }
    if (isPage(measurable)) { return PageFns.cloneMeasurableFields(PageFns.asPageMeasurable(measurable)); }
    else if (isTable(measurable)) { return TableFns.cloneMeasurableFields(TableFns.asTableMeasurable(measurable)); }
    else if (isComposite(measurable)) { return CompositeFns.cloneMeasurableFields(CompositeFns.asCompositeMeasurable(measurable)); }
    else if (isNote(measurable)) { return NoteFns.cloneMeasurableFields(NoteFns.asNoteMeasurable(measurable)); }
    else if (isImage(measurable)) { return ImageFns.cloneMeasurableFields(ImageFns.asImageMeasurable(measurable)); }
    else if (isFile(measurable)) { return FileFns.cloneMeasurableFields(FileFns.asFileMeasurable(measurable)); }
    else if (isText(measurable)) { return TextFns.cloneMeasurableFields(TextFns.asTextMeasurable(measurable)); }
    else if (isPassword(measurable)) { return PasswordFns.cloneMeasurableFields(PasswordFns.asPasswordMeasurable(measurable)); }
    else if (isRating(measurable)) { return RatingFns.cloneMeasurableFields(RatingFns.asRatingMeasurable(measurable)); }
    else if (isQueryItem(measurable)) { return QueryFns.cloneMeasurableFields(QueryFns.asQueryMeasurable(measurable)); }
    else if (isDivider(measurable)) { return DividerFns.cloneMeasurableFields(DividerFns.asDividerMeasurable(measurable)); }
    else if (isWork(measurable)) { return WorkFns.cloneMeasurableFields(WorkFns.asWorkMeasurable(measurable)); }
    else if (isLink(measurable)) { return LinkFns.cloneMeasurableFields(LinkFns.asLinkMeasurable(measurable)); }
    else if (isPlaceholder(measurable)) { return PlaceholderFns.cloneMeasurableFields(PlaceholderFns.asPlaceholderMeasurable(measurable)); }
    else { panic(`cloneMeasurableFields: Unknown item type: ${measurable.itemType}`); }
  },

  debugSummary: (item: Item): string => {
    if (item == null) { return "null"; }
    if (isPage(item)) { return PageFns.debugSummary(asPageItem(item)); }
    if (isTable(item)) { return TableFns.debugSummary(asTableItem(item)); }
    if (isComposite(item)) { return CompositeFns.debugSummary(asCompositeItem(item)); }
    if (isNote(item)) { return NoteFns.debugSummary(asNoteItem(item)); }
    if (isFile(item)) { return FileFns.debugSummary(asFileItem(item)); }
    if (isText(item)) { return TextFns.debugSummary(asTextItem(item)); }
    if (isPassword(item)) { return PasswordFns.debugSummary(asPasswordItem(item)); }
    if (isRating(item)) { return RatingFns.debugSummary(asRatingItem(item)); }
    if (isQueryItem(item)) { return QueryFns.debugSummary(asQueryItem(item)); }
    if (isDivider(item)) { return DividerFns.debugSummary(asDividerItem(item)); }
    if (isWork(item)) { return WorkFns.debugSummary(asWorkItem(item)); }
    if (isImage(item)) { return ImageFns.debugSummary(asImageItem(item)); }
    if (isPlaceholder(item)) { return PlaceholderFns.debugSummary(asPlaceholderItem(item)); }
    if (isLink(item)) { return LinkFns.debugSummary(asLinkItem(item)); }
    return "[unknown]";
  }
};

function calcSourceAnchoredPopupContext(
  visualElement: VisualElement,
  store: StoreContextModel,
  shouldCalculateSourceTopLeftAnchor?: boolean,
  clickPosPx?: Vector | null
): { sourceTopLeftGr: { x: number, y: number } | null, insidePopup: boolean } {
  let sourceTopLeftGr: { x: number, y: number } | null = null;
  const parentVe = visualElement.parentPath ? VesCache.current.readNode(visualElement.parentPath) : null;

  if (shouldCalculateSourceTopLeftAnchor) {
    const boundsPx = VeFns.veBoundsRelativeToDesktopPx(store, visualElement);
    const itemTopLeftDesktopPx = { x: boundsPx.x, y: boundsPx.y };
    sourceTopLeftGr = VeFns.desktopPxToPopupTopLeftAnchorGr(store, itemTopLeftDesktopPx);

    if (sourceTopLeftGr == null && (clickPosPx || parentVe)) {
      // Fallback to the nearest page ancestor if the current-page VE is temporarily unavailable.
      let pageVe = parentVe;
      while (pageVe && !isPage(pageVe.displayItem)) {
        if (!pageVe.parentPath) { break; }
        pageVe = VesCache.current.readNode(pageVe.parentPath)!;
      }

      if (pageVe && isPage(pageVe.displayItem)) {
        sourceTopLeftGr = VeFns.desktopPxToPopupTopLeftAnchorGr(store, itemTopLeftDesktopPx, pageVe);
      }
    }
  }

  const insidePopup = isInsidePopupHierarchy(visualElement);

  return { sourceTopLeftGr, insidePopup };
}

function isInSpatialStretchPage(visualElement: VisualElement): boolean {
  const page = nearestParentPage(visualElement);
  return page != null && asPageItem(page.displayItem).arrangeAlgorithm == ArrangeAlgorithm.SpatialStretch;
}

function isInPageWithNonSpatialPopupContainer(visualElement: VisualElement): boolean {
  const page = nearestParentPage(visualElement);
  return page != null && PageFns.pageHasNonSpatialPopupContainer(asPageItem(page.displayItem));
}

function isInCalendarPage(visualElement: VisualElement): boolean {
  const page = nearestParentPage(visualElement);
  return page != null && asPageItem(page.displayItem).arrangeAlgorithm == ArrangeAlgorithm.Calendar;
}

function nearestParentPage(visualElement: VisualElement): VisualElement | null {
  let parentPath = visualElement.parentPath;
  while (parentPath) {
    const parentVe = VesCache.current.readNode(parentPath);
    if (!parentVe) { return null; }
    if (isPage(parentVe.displayItem)) {
      return parentVe;
    }
    parentPath = parentVe.parentPath;
  }
  return null;
}
