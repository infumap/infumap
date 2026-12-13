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

import { ATTACH_AREA_SIZE_PX, COMPOSITE_MOVE_OUT_AREA_ADDITIONAL_RIGHT_MARGIN_PX, COMPOSITE_MOVE_OUT_AREA_MARGIN_PX, COMPOSITE_MOVE_OUT_AREA_SIZE_PX, CONTAINER_IN_COMPOSITE_PADDING_PX, GRID_SIZE, ITEM_BORDER_WIDTH_PX, LINE_HEIGHT_PX, LIST_PAGE_TOP_PADDING_PX, NOTE_LINE_ITEM_TEXT_PADDING_RIGHT_PX, PADDING_PROP, RESIZE_BOX_SIZE_PX } from '../constants';
import { Hitbox, HitboxFlags, HitboxFns } from '../layout/hitbox';
import { compositeMoveOutHitboxBoundsPx } from '../layout/composite-move-out';
import { BoundingBox, cloneBoundingBox, Dimensions, zeroBoundingBoxTopLeft } from '../util/geometry';
import { currentUnixTimeSeconds, panic } from '../util/lang';
import { EMPTY_UID, newUid, Uid } from '../util/uid';
import { AttachmentsItem, AttachmentsMixin, calcGeometryOfAttachmentItemImpl, calcSpatialAttachmentHitboxBoundsPx } from './base/attachments-item';
import { itemCanEdit, normalizeItemCapabilities } from './base/capabilities-item';
import { ItemType, ItemTypeMixin } from './base/item';
import { TitledItem, TitledMixin } from './base/titled-item';
import { XSizableItem, XSizableMixin } from './base/x-sizeable-item';
import { YSizableItem, YSizableMixin } from './base/y-sizeable-item';
import { ItemGeometry } from '../layout/item-geometry';
import { PositionalMixin } from './base/positional-item';
import { FlagsItem, FlagsMixin, NOTE_ALIGN_FLAGS, NoteFlags, noteHasListStyle } from './base/flags-item';
import { VeFns, VisualElement } from '../layout/visual-element';
import { StoreContextModel } from '../store/StoreProvider';
import { calcBoundsInCell, calcBoundsInCellFromSizeBl, handleListPageLineItemClickMaybe, isInsidePopupHierarchy, isInsideReadOnlyDocumentPage } from './base/item-common-fns';
import { ItemFns } from './base/item-polymorphism';
import { desktopPopupIconTextIndentPx, getTextStyleForNote, type InlineTextMeasureSegment, measureDocumentNoteHeightBl, measureLineCount, measureLineItemTextHeightBl, noteTextInsetPx } from '../layout/text';
import { arrangeNow, requestArrange } from '../layout/arrange';
import { itemIdFromInfumapUrl, navigateToInfumapItemUrl } from '../layout/navigation';
import { closestCaretPositionToClientPx, setCaretPosition } from '../util/caret';
import { ClickState, CursorEventState } from '../input/state';
import { VesCache } from '../layout/ves-cache';
import { IconMixin, ItemIconMode, ItemIconRenderContext, iconRenderContextFromVisualElement, itemIconKind, itemIconModeFromObject, listItemIconRenderContext } from './base/icon-item';
import { isUrl } from '../util/string';


export interface NoteItem extends NoteMeasurable, XSizableItem, YSizableItem, AttachmentsItem, TitledItem {}

export interface NoteMeasurable extends ItemTypeMixin, PositionalMixin, XSizableMixin, YSizableMixin, TitledMixin, FlagsMixin, AttachmentsMixin, IconMixin {
  inlineMarks: Array<NoteInlineMark>,
  urls: Array<NoteUrl>,
}

export { ItemIconMode, ItemIconRenderContext };

export enum NoteInlineMarkFlags {
  Bold = 0x001,
  Italic = 0x002,
}

export interface NoteInlineMark {
  start: number,
  end: number,
  flags: number,
}

export interface NoteUrl {
  start: number,
  end: number,
  url: string,
}

export interface NoteInlineTextSegment {
  text: string,
  flags: number,
  url: string | null,
}

export function safeNoteLinkUrl(url: string | null | undefined): string | null {
  if (url == null) { return null; }
  const trimmed = url.trim();
  if (trimmed == "" || /[\u0000-\u001f\u007f]/.test(trimmed)) { return null; }

  try {
    const parsed = new URL(trimmed);
    if (parsed.protocol == "http:" || parsed.protocol == "https:") { return trimmed; }
    if (parsed.protocol == "infumap:" && itemIdFromInfumapUrl(trimmed) != null) { return trimmed; }
  } catch (_e) {
    // Relative and malformed destinations are not actionable note links.
  }
  return null;
}

export const NoteTextStyle = {
  Normal: "normal",
  Heading1: "h1",
  Heading2: "h2",
  Heading3: "h3",
  Heading4: "h4",
  Bullet: "bullet",
  Numbered: "numbered",
  Code: "code",
} as const;

export type NoteTextStyle = typeof NoteTextStyle[keyof typeof NoteTextStyle];

export const NOTE_INLINE_MARK_ALLOWED_FLAGS = NoteInlineMarkFlags.Bold | NoteInlineMarkFlags.Italic;
const NOTE_LIST_CONTINUATION_FLAGS = NoteFlags.Bullet1 | NoteFlags.Numbered | NoteFlags.Indent1 | NoteFlags.Indent2;

export function normalizeNoteInlineMarks(inlineMarks: Array<NoteInlineMark>, text: string): Array<NoteInlineMark> {
  const textLen = text.length;
  const normalized = inlineMarks
    .map(mark => ({
      start: Math.trunc(mark.start),
      end: Math.trunc(mark.end),
      flags: Math.trunc(mark.flags),
    }))
    .filter(mark =>
      Number.isFinite(mark.start) &&
      Number.isFinite(mark.end) &&
      Number.isFinite(mark.flags) &&
      mark.start >= 0 &&
      mark.start < mark.end &&
      mark.end <= textLen &&
      mark.flags != 0 &&
      (mark.flags & ~NOTE_INLINE_MARK_ALLOWED_FLAGS) == 0)
    .sort((a, b) => a.start - b.start || a.end - b.end || a.flags - b.flags);

  const result: Array<NoteInlineMark> = [];
  for (const mark of normalized) {
    const last = result[result.length - 1];
    if (last && mark.start < last.end) { continue; }
    if (last && mark.start == last.end && mark.flags == last.flags) {
      last.end = mark.end;
    } else {
      result.push(mark);
    }
  }
  return result;
}

function unpackNoteInlineMarks(value: unknown, text: string): Array<NoteInlineMark> {
  if (!Array.isArray(value) || value.length % 3 != 0) { return []; }
  const marks: Array<NoteInlineMark> = [];
  for (let i = 0; i < value.length; i += 3) {
    const start = value[i];
    const end = value[i + 1];
    const flags = value[i + 2];
    if (typeof start != "number" || typeof end != "number" || typeof flags != "number") { return []; }
    marks.push({ start, end, flags });
  }
  return normalizeNoteInlineMarks(marks, text);
}

function packNoteInlineMarks(inlineMarks: Array<NoteInlineMark>, text: string): Array<number> {
  return normalizeNoteInlineMarks(inlineMarks, text).flatMap(mark => [mark.start, mark.end, mark.flags]);
}

export function normalizeNoteUrls(urls: Array<NoteUrl>, text: string): Array<NoteUrl> {
  const textLen = text.length;
  const normalized = urls
    .map(url => ({
      start: Math.trunc(url.start),
      end: Math.trunc(url.end),
      url: `${url.url ?? ""}`,
    }))
    .filter(url =>
      Number.isFinite(url.start) &&
      Number.isFinite(url.end) &&
      url.start >= 0 &&
      url.start < url.end &&
      url.end <= textLen &&
      url.url.trim() != "")
    .sort((a, b) => a.start - b.start || a.end - b.end || a.url.localeCompare(b.url));

  const result: Array<NoteUrl> = [];
  for (const url of normalized) {
    const last = result[result.length - 1];
    if (last && url.start < last.end) { continue; }
    if (last && url.start == last.end && last.url == url.url) {
      last.end = url.end;
    } else {
      result.push(url);
    }
  }
  return result;
}

function unpackNoteUrls(value: unknown, text: string, legacyUrl?: unknown): Array<NoteUrl> {
  if (Array.isArray(value)) {
    const urls: Array<NoteUrl> = [];
    for (const entry of value) {
      if (entry == null || typeof entry != "object") { return []; }
      const start = (entry as any).start;
      const end = (entry as any).end;
      const url = (entry as any).url;
      if (typeof start != "number" || typeof end != "number" || typeof url != "string") { return []; }
      urls.push({ start, end, url });
    }
    return normalizeNoteUrls(urls, text);
  }

  if (typeof legacyUrl == "string" && legacyUrl.trim() != "" && text.length > 0) {
    return [{ start: 0, end: text.length, url: legacyUrl }];
  }

  return [];
}

function packNoteUrls(urls: Array<NoteUrl>, text: string): Array<{ start: number, end: number, url: string }> {
  return normalizeNoteUrls(urls, text).map(url => ({ ...url }));
}

function clampTextOffset(text: string, offset: number): number {
  return Math.max(0, Math.min(Math.trunc(offset), text.length));
}

function flagsForInlineMarkInterval(inlineMarks: Array<NoteInlineMark>, start: number, end: number): number {
  for (const mark of inlineMarks) {
    if (mark.start <= start && mark.end >= end) {
      return mark.flags;
    }
    if (mark.start > start) {
      return 0;
    }
  }
  return 0;
}

function urlForInterval(urls: Array<NoteUrl>, start: number, end: number): string | null {
  for (const url of urls) {
    if (url.start <= start && url.end >= end) {
      return url.url;
    }
    if (url.start > start) {
      return null;
    }
  }
  return null;
}

export function noteUrlForInsertedText(urls: Array<NoteUrl>, text: string, start: number, end: number): string | null {
  const normalized = normalizeNoteUrls(urls, text);
  if (start == end) {
    // Text inserted at either edge of a link is not part of the link.
    for (const url of normalized) {
      if (url.start < start && start < url.end) { return url.url; }
    }
    return null;
  }
  return urlForInterval(normalized, start, end);
}

export function noteInlineFlagsAtPosition(inlineMarks: Array<NoteInlineMark>, text: string, position: number): number {
  const normalized = normalizeNoteInlineMarks(inlineMarks, text);
  const pos = clampTextOffset(text, position);

  for (const mark of normalized) {
    if (mark.start <= pos && pos < mark.end) {
      return mark.flags;
    }
  }

  if (pos > 0) {
    for (const mark of normalized) {
      if (mark.start < pos && pos <= mark.end) {
        return mark.flags;
      }
    }
  }

  return 0;
}

export function noteInlineFlagsForRange(
  inlineMarks: Array<NoteInlineMark>,
  text: string,
  start: number,
  end: number,
): number {
  const normalized = normalizeNoteInlineMarks(inlineMarks, text);
  const rangeStart = clampTextOffset(text, Math.min(start, end));
  const rangeEnd = clampTextOffset(text, Math.max(start, end));
  if (rangeStart == rangeEnd) {
    return noteInlineFlagsAtPosition(normalized, text, rangeStart);
  }

  let result = NOTE_INLINE_MARK_ALLOWED_FLAGS;
  let pos = rangeStart;
  while (pos < rangeEnd) {
    const coveringMark = normalized.find(mark => mark.start <= pos && pos < mark.end);
    if (coveringMark == null) {
      return 0;
    }
    result &= coveringMark.flags;
    if (result == 0) {
      return 0;
    }
    pos = Math.min(rangeEnd, coveringMark.end);
  }
  return result;
}

export function setNoteInlineMarkFlag(
  inlineMarks: Array<NoteInlineMark>,
  text: string,
  start: number,
  end: number,
  flag: NoteInlineMarkFlags,
  enabled: boolean,
): Array<NoteInlineMark> {
  if ((flag & NOTE_INLINE_MARK_ALLOWED_FLAGS) == 0) {
    return normalizeNoteInlineMarks(inlineMarks, text);
  }

  const normalized = normalizeNoteInlineMarks(inlineMarks, text);
  const rangeStart = clampTextOffset(text, Math.min(start, end));
  const rangeEnd = clampTextOffset(text, Math.max(start, end));
  if (rangeStart == rangeEnd) {
    return normalized;
  }

  const boundaries = new Set<number>([0, text.length, rangeStart, rangeEnd]);
  for (const mark of normalized) {
    boundaries.add(mark.start);
    boundaries.add(mark.end);
  }
  const sortedBoundaries = Array.from(boundaries).sort((a, b) => a - b);

  const result: Array<NoteInlineMark> = [];
  for (let i = 0; i < sortedBoundaries.length - 1; ++i) {
    const intervalStart = sortedBoundaries[i];
    const intervalEnd = sortedBoundaries[i + 1];
    if (intervalStart == intervalEnd) { continue; }

    let flags = flagsForInlineMarkInterval(normalized, intervalStart, intervalEnd);
    if (intervalStart >= rangeStart && intervalEnd <= rangeEnd) {
      flags = enabled ? flags | flag : flags & ~flag;
    }
    if (flags != 0) {
      result.push({ start: intervalStart, end: intervalEnd, flags });
    }
  }

  return normalizeNoteInlineMarks(result, text);
}

export function toggleNoteInlineMarkFlag(
  inlineMarks: Array<NoteInlineMark>,
  text: string,
  start: number,
  end: number,
  flag: NoteInlineMarkFlags,
): Array<NoteInlineMark> {
  const rangeFlags = noteInlineFlagsForRange(inlineMarks, text, start, end);
  return setNoteInlineMarkFlag(inlineMarks, text, start, end, flag, (rangeFlags & flag) == 0);
}

export function updateNoteInlineMarksForTextChange(
  inlineMarks: Array<NoteInlineMark>,
  oldText: string,
  newText: string,
  insertedFlags: number,
): Array<NoteInlineMark> {
  const normalized = normalizeNoteInlineMarks(inlineMarks, oldText);

  let prefixLength = 0;
  while (
    prefixLength < oldText.length &&
    prefixLength < newText.length &&
    oldText[prefixLength] == newText[prefixLength]
  ) {
    ++prefixLength;
  }

  let oldSuffixStart = oldText.length;
  let newSuffixStart = newText.length;
  while (
    oldSuffixStart > prefixLength &&
    newSuffixStart > prefixLength &&
    oldText[oldSuffixStart - 1] == newText[newSuffixStart - 1]
  ) {
    --oldSuffixStart;
    --newSuffixStart;
  }

  const oldRangeStart = prefixLength;
  const oldRangeEnd = oldSuffixStart;
  const newRangeStart = prefixLength;
  const newRangeEnd = newSuffixStart;
  const delta = (newRangeEnd - newRangeStart) - (oldRangeEnd - oldRangeStart);

  const result: Array<NoteInlineMark> = [];
  for (const mark of normalized) {
    if (mark.end <= oldRangeStart) {
      result.push({ ...mark });
    } else if (mark.start >= oldRangeEnd) {
      result.push({ start: mark.start + delta, end: mark.end + delta, flags: mark.flags });
    } else {
      if (mark.start < oldRangeStart) {
        result.push({ start: mark.start, end: oldRangeStart, flags: mark.flags });
      }
      if (mark.end > oldRangeEnd) {
        result.push({ start: newRangeEnd, end: mark.end + delta, flags: mark.flags });
      }
    }
  }

  const insertedLength = newRangeEnd - newRangeStart;
  const appliedInsertedFlags = insertedFlags & NOTE_INLINE_MARK_ALLOWED_FLAGS;
  if (insertedLength > 0 && appliedInsertedFlags != 0) {
    result.push({ start: newRangeStart, end: newRangeEnd, flags: appliedInsertedFlags });
  }

  return normalizeNoteInlineMarks(result, newText);
}

export function splitNoteInlineMarks(
  inlineMarks: Array<NoteInlineMark>,
  text: string,
  splitOffset: number,
): [Array<NoteInlineMark>, Array<NoteInlineMark>] {
  const split = clampTextOffset(text, splitOffset);
  const left: Array<NoteInlineMark> = [];
  const right: Array<NoteInlineMark> = [];
  for (const mark of normalizeNoteInlineMarks(inlineMarks, text)) {
    if (mark.end <= split) {
      left.push({ ...mark });
    } else if (mark.start >= split) {
      right.push({ start: mark.start - split, end: mark.end - split, flags: mark.flags });
    } else {
      left.push({ start: mark.start, end: split, flags: mark.flags });
      right.push({ start: 0, end: mark.end - split, flags: mark.flags });
    }
  }
  return [
    normalizeNoteInlineMarks(left, text.substring(0, split)),
    normalizeNoteInlineMarks(right, text.substring(split)),
  ];
}

export function concatNoteInlineMarks(
  leftMarks: Array<NoteInlineMark>,
  leftText: string,
  rightMarks: Array<NoteInlineMark>,
  rightText: string,
): Array<NoteInlineMark> {
  const shiftedRightMarks = normalizeNoteInlineMarks(rightMarks, rightText)
    .map(mark => ({ start: mark.start + leftText.length, end: mark.end + leftText.length, flags: mark.flags }));
  return normalizeNoteInlineMarks([...normalizeNoteInlineMarks(leftMarks, leftText), ...shiftedRightMarks], leftText + rightText);
}

type NoteTextChangeRange = {
  oldStart: number,
  oldEnd: number,
  newStart: number,
  newEnd: number,
};

function noteTextChangeRange(oldText: string, newText: string, maxPrefixLength: number): NoteTextChangeRange {
  let prefixLength = 0;
  while (
    prefixLength < maxPrefixLength &&
    prefixLength < oldText.length &&
    prefixLength < newText.length &&
    oldText[prefixLength] == newText[prefixLength]
  ) {
    ++prefixLength;
  }

  let oldSuffixStart = oldText.length;
  let newSuffixStart = newText.length;
  while (
    oldSuffixStart > prefixLength &&
    newSuffixStart > prefixLength &&
    oldText[oldSuffixStart - 1] == newText[newSuffixStart - 1]
  ) {
    --oldSuffixStart;
    --newSuffixStart;
  }

  return { oldStart: prefixLength, oldEnd: oldSuffixStart, newStart: prefixLength, newEnd: newSuffixStart };
}

/**
 * A text diff cannot place an edit within a run of repeated characters, e.g. typing "a" inside
 * or after the link "aa" gives the same text. The caret after the edit resolves this, so typing
 * inside a link extends it and typing after it does not. The caret is only trusted when it
 * yields a pure insertion or deletion.
 */
function noteTextChangeRangeWithCaret(oldText: string, newText: string, caretAfter: number | null): NoteTextChangeRange {
  const unconstrained = noteTextChangeRange(oldText, newText, Number.MAX_SAFE_INTEGER);
  if (caretAfter == null || caretAfter < 0 || caretAfter > newText.length) { return unconstrained; }
  const insertedLength = Math.max(0, newText.length - oldText.length);
  const constrained = noteTextChangeRange(oldText, newText, caretAfter - insertedLength);
  const pure = constrained.oldStart == constrained.oldEnd || constrained.newStart == constrained.newEnd;
  return pure ? constrained : unconstrained;
}

export function updateNoteUrlsForTextChange(
  urls: Array<NoteUrl>,
  oldText: string,
  newText: string,
  caretAfter: number | null = null,
): Array<NoteUrl> {
  const normalized = normalizeNoteUrls(urls, oldText);

  const range = noteTextChangeRangeWithCaret(oldText, newText, caretAfter);
  const oldRangeStart = range.oldStart;
  const oldRangeEnd = range.oldEnd;
  const newRangeStart = range.newStart;
  const newRangeEnd = range.newEnd;
  const delta = (newRangeEnd - newRangeStart) - (oldRangeEnd - oldRangeStart);

  const result: Array<NoteUrl> = [];
  for (const url of normalized) {
    if (url.end <= oldRangeStart) {
      result.push({ ...url });
    } else if (url.start >= oldRangeEnd) {
      result.push({ start: url.start + delta, end: url.end + delta, url: url.url });
    } else {
      if (url.start < oldRangeStart) {
        result.push({ start: url.start, end: oldRangeStart, url: url.url });
      }
      if (url.end > oldRangeEnd) {
        result.push({ start: newRangeEnd, end: url.end + delta, url: url.url });
      }
    }
  }

  const insertedUrl = noteUrlForInsertedText(normalized, oldText, oldRangeStart, oldRangeEnd);
  if (insertedUrl != null && newRangeStart < newRangeEnd) {
    result.push({ start: newRangeStart, end: newRangeEnd, url: insertedUrl });
  }

  return normalizeNoteUrls(result, newText);
}

export function splitNoteUrls(
  urls: Array<NoteUrl>,
  text: string,
  splitOffset: number,
): [Array<NoteUrl>, Array<NoteUrl>] {
  const split = clampTextOffset(text, splitOffset);
  const left: Array<NoteUrl> = [];
  const right: Array<NoteUrl> = [];
  for (const url of normalizeNoteUrls(urls, text)) {
    if (url.end <= split) {
      left.push({ ...url });
    } else if (url.start >= split) {
      right.push({ start: url.start - split, end: url.end - split, url: url.url });
    } else {
      left.push({ start: url.start, end: split, url: url.url });
      right.push({ start: 0, end: url.end - split, url: url.url });
    }
  }
  return [
    normalizeNoteUrls(left, text.substring(0, split)),
    normalizeNoteUrls(right, text.substring(split)),
  ];
}

export function concatNoteUrls(
  leftUrls: Array<NoteUrl>,
  leftText: string,
  rightUrls: Array<NoteUrl>,
  rightText: string,
): Array<NoteUrl> {
  const shiftedRightUrls = normalizeNoteUrls(rightUrls, rightText)
    .map(url => ({ start: url.start + leftText.length, end: url.end + leftText.length, url: url.url }));
  return normalizeNoteUrls([...normalizeNoteUrls(leftUrls, leftText), ...shiftedRightUrls], leftText + rightText);
}

export function noteInlineTextSegments(
  inlineMarks: Array<NoteInlineMark>,
  urls: Array<NoteUrl>,
  text: string,
): Array<NoteInlineTextSegment> {
  const segments: Array<NoteInlineTextSegment> = [];
  if (text == "") { return segments; }

  const normalizedMarks = normalizeNoteInlineMarks(inlineMarks, text);
  const normalizedUrls = normalizeNoteUrls(urls, text);
  const boundaries = new Set<number>([0, text.length]);
  for (const mark of normalizedMarks) {
    boundaries.add(mark.start);
    boundaries.add(mark.end);
  }
  for (const url of normalizedUrls) {
    boundaries.add(url.start);
    boundaries.add(url.end);
  }

  const sortedBoundaries = Array.from(boundaries).sort((a, b) => a - b);
  for (let i = 0; i < sortedBoundaries.length - 1; ++i) {
    const start = sortedBoundaries[i];
    const end = sortedBoundaries[i + 1];
    if (start == end) { continue; }
    segments.push({
      text: text.substring(start, end),
      flags: flagsForInlineMarkInterval(normalizedMarks, start, end),
      url: urlForInterval(normalizedUrls, start, end),
    });
  }
  return segments;
}

function noteInlineTextMeasureSegments(note: NoteMeasurable): Array<InlineTextMeasureSegment> | null {
  if (note.inlineMarks.length == 0) { return null; }
  return noteInlineTextSegments(note.inlineMarks, note.urls, note.title).map(segment => ({
    text: segment.text,
    isBold: !!(segment.flags & NoteInlineMarkFlags.Bold),
    isItalic: !!(segment.flags & NoteInlineMarkFlags.Italic),
  }));
}

function noteFaviconUrl(note: NoteMeasurable): string | null {
  const firstUrl = normalizeNoteUrls(note.urls, note.title)[0];
  if (firstUrl == null || firstUrl.start != 0) { return null; }
  return safeNoteLinkUrl(firstUrl.url);
}

function noteIconKind(note: NoteMeasurable, context: ItemIconRenderContext): ItemIconMode.None | ItemIconMode.Symbol | ItemIconMode.Favicon {
  const hasFaviconUrl = noteFaviconUrl(note) != null;
  // A link at the start of the text brings in a favicon, which sits before the text. On a bullet or numbered note
  // it would land before the list marker, and moving it after the marker would misalign the text of list items with
  // and without a leading link, so leave it out. Line items keep it: there it fills the icon column every row has.
  if (note.iconMode == ItemIconMode.Auto && hasFaviconUrl && context != ItemIconRenderContext.TableAttachment &&
      !noteHasListStyle(note.flags)) {
    return ItemIconMode.Favicon;
  }
  return itemIconKind(note.iconMode, context, hasFaviconUrl);
}

type NoteUrlEditSelection = {
  start: number,
  end: number,
};

type NoteUrlEditTarget = {
  start: number,
  end: number,
  value: string,
};

function noteUrlAtPosition(urls: Array<NoteUrl>, text: string, position: number): NoteUrl | null {
  const pos = clampTextOffset(text, position);
  for (const url of normalizeNoteUrls(urls, text)) {
    if (url.start <= pos && pos < url.end) { return url; }
    if (pos > 0 && url.start < pos && pos <= url.end) { return url; }
  }
  return null;
}

/**
 * A link is edited as a unit: a caret or selection within one link targets the whole link, so
 * changing or removing it never splits it. A selection extending beyond a link targets exactly
 * the selection, prefilled with the link's url so that applying it extends the link.
 */
function noteUrlEditTarget(note: NoteItem, selection: NoteUrlEditSelection | null | undefined): NoteUrlEditTarget {
  const normalized = normalizeNoteUrls(note.urls, note.title);
  if (selection != null) {
    const start = clampTextOffset(note.title, Math.min(selection.start, selection.end));
    const end = clampTextOffset(note.title, Math.max(selection.start, selection.end));
    if (start != end) {
      const containing = normalized.find(url => url.start <= start && url.end >= end);
      if (containing != null) {
        return { start: containing.start, end: containing.end, value: containing.url };
      }
      const overlappingUrls = new Set(normalized.filter(url => url.start < end && url.end > start).map(url => url.url));
      return { start, end, value: overlappingUrls.size == 1 ? [...overlappingUrls][0] : "" };
    }

    const containing = noteUrlAtPosition(normalized, note.title, start);
    if (containing != null) {
      return { start: containing.start, end: containing.end, value: containing.url };
    }
  }

  const fullTitleUrl = normalized.find(url => url.start == 0 && url.end == note.title.length);
  return { start: 0, end: note.title.length, value: fullTitleUrl?.url ?? "" };
}

function setNoteUrlForRange(
  urls: Array<NoteUrl>,
  text: string,
  start: number,
  end: number,
  url: string,
): Array<NoteUrl> {
  const rangeStart = clampTextOffset(text, Math.min(start, end));
  const rangeEnd = clampTextOffset(text, Math.max(start, end));
  const trimmedUrl = url.trim();
  const result: Array<NoteUrl> = [];
  for (const existing of normalizeNoteUrls(urls, text)) {
    if (existing.end <= rangeStart || existing.start >= rangeEnd) {
      result.push(existing);
      continue;
    }
    if (existing.start < rangeStart) {
      result.push({ start: existing.start, end: rangeStart, url: existing.url });
    }
    if (existing.end > rangeEnd) {
      result.push({ start: rangeEnd, end: existing.end, url: existing.url });
    }
  }
  if (rangeStart < rangeEnd && trimmedUrl != "") {
    result.push({ start: rangeStart, end: rangeEnd, url: trimmedUrl });
  }
  return normalizeNoteUrls(result, text);
}

function removeNoteUrlsOverlappingRange(urls: Array<NoteUrl>, text: string, start: number, end: number): Array<NoteUrl> {
  const rangeStart = clampTextOffset(text, Math.min(start, end));
  const rangeEnd = clampTextOffset(text, Math.max(start, end));
  return normalizeNoteUrls(urls, text).filter(url => url.end <= rangeStart || url.start >= rangeEnd);
}


export const NoteFns = {
  create: (ownerId: Uid, parentId: Uid, relationshipToParent: string, title: string, ordering: Uint8Array): NoteItem => {
    if (parentId == EMPTY_UID) { panic("NoteFns.create: parent is empty."); }
    return {
      origin: null,
      itemType: ItemType.Note,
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
      title,
      spatialPositionGr: { x: 0.0, y: 0.0 },

      spatialWidthGr: 10.0 * GRID_SIZE,
      spatialHeightGr: 0,

      flags: NoteFlags.None,

      urls: [],
      emoji: null,
      iconMode: ItemIconMode.Auto,
      inlineMarks: [],

      computed_attachments: [],
    };
  },

  fromObject: (o: any, origin: string | null): NoteItem => {
    // TODO (LOW): dynamic type check of o.
    // TODO (LOW): check flags field.
    return ({
      origin,
      capabilities: normalizeItemCapabilities(o.capabilities),
      itemType: o.itemType,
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
      title: o.title,
      spatialPositionGr: o.spatialPositionGr,

      spatialWidthGr: o.spatialWidthGr,
      spatialHeightGr: o.spatialHeightGr || 0,

      flags: o.flags,

      urls: unpackNoteUrls(o.urls, o.title, o.url),
      emoji: o.emoji || null,
      iconMode: itemIconModeFromObject(o, true),
      inlineMarks: unpackNoteInlineMarks(o.inlineMarks ?? [], o.title),

      computed_attachments: [],
    });
  },

  toObject: (n: NoteItem): object => {
    return ({
      itemType: n.itemType,
      ownerId: n.ownerId,
      id: n.id,
      parentId: n.parentId,
      relationshipToParent: n.relationshipToParent,
      field: n.field,
      groupId: n.groupId,
      pinnedTo: n.pinnedTo,
      creationDate: n.creationDate,
      lastModifiedDate: n.lastModifiedDate,
      dateTime: n.dateTime,
      endDateTime: n.endDateTime,
      ordering: Array.from(n.ordering),
      title: n.title,
      spatialPositionGr: n.spatialPositionGr,

      spatialWidthGr: n.spatialWidthGr,
      spatialHeightGr: n.spatialHeightGr,

      flags: n.flags,

      urls: packNoteUrls(n.urls, n.title),
      emoji: n.emoji,
      iconMode: n.iconMode,
      inlineMarks: packNoteInlineMarks(n.inlineMarks, n.title),
    });
  },

  /**
   * The height in blocks of a note's text wrapped in a table cell cellWidthBl wide. Mirrors the text box of
   * Note_LineItem: a leading block when it shows an icon or link marker (otherwise PADDING_PROP of one), most of a
   * block for the copy icon, and the right padding.
   */
  calcTableCellHeightBl: (note: NoteMeasurable, cellWidthBl: number, isTableAttachment: boolean, hasLinkMarking: boolean, tileWidthBl = 1): number => {
    const iconContext = isTableAttachment ? ItemIconRenderContext.TableAttachment : ItemIconRenderContext.Line;
    const reservesLeadingBlock = NoteFns.showsIcon(note, iconContext) || (hasLinkMarking && !isTableAttachment);
    // Icons use horizontal blocks. Text and its padding scale with the line height,
    // which can differ from the block width when a table has a width override.
    const availableBl = cellWidthBl - (reservesLeadingBlock ? 1 : PADDING_PROP)
      - ((note.flags & NoteFlags.ShowCopyIcon) ? 0.9 : 0);
    const textWidthBl = availableBl / tileWidthBl - NOTE_LINE_ITEM_TEXT_PADDING_RIGHT_PX / LINE_HEIGHT_PX;
    if (textWidthBl <= 0) { return 1; }
    return measureLineItemTextHeightBl(note.title, textWidthBl, note.flags, noteInlineTextMeasureSegments(note));
  },

  calcSpatialDimensionsBl: (note: NoteMeasurable, ignoreExplicitHeight: boolean = false, iconContext: ItemIconRenderContext = ItemIconRenderContext.Spatial): Dimensions => {
    if (!ignoreExplicitHeight && (note.flags & NoteFlags.ExplicitHeight) && note.spatialHeightGr > 0) {
      return { w: note.spatialWidthGr / GRID_SIZE, h: note.spatialHeightGr / GRID_SIZE };
    }
    const widthBl = note.spatialWidthGr / GRID_SIZE;
    const textIndentPx = NoteFns.showsIcon(note, iconContext)
      ? desktopPopupIconTextIndentPx(widthBl, getTextStyleForNote(note.flags).lineHeightMultiplier, noteTextInsetPx(note.flags))
      : 0;
    let measuredHeightBl = measureLineCount(note.title, widthBl, note.flags, textIndentPx, noteInlineTextMeasureSegments(note));
    if (measuredHeightBl < 1) { measuredHeightBl = 1; }

    // measureLineCount already measures using the style's actual line-height,
    // so headings should not be scaled a second time here.
    return { w: note.spatialWidthGr / GRID_SIZE, h: measuredHeightBl };
  },

  calcDocumentSpatialDimensionsBl: (note: NoteMeasurable, iconContext: ItemIconRenderContext = ItemIconRenderContext.Spatial): Dimensions => {
    const widthBl = note.spatialWidthGr / GRID_SIZE;
    const textIndentPx = NoteFns.showsIcon(note, iconContext)
      ? desktopPopupIconTextIndentPx(widthBl, getTextStyleForNote(note.flags).lineHeightMultiplier)
      : 0;
    return {
      w: widthBl,
      h: measureDocumentNoteHeightBl(note.title, widthBl, note.flags, textIndentPx, noteInlineTextMeasureSegments(note)),
    };
  },

  calcGeometry_Spatial: (note: NoteMeasurable, containerBoundsPx: BoundingBox, containerInnerSizeBl: Dimensions, _parentIsPopup: boolean, emitHitboxes: boolean, isPopup: boolean): ItemGeometry => {
    const ignoreExplicitHeight = isPopup && !(note.flags & NoteFlags.ExplicitHeight);
    const sizeBl = NoteFns.calcSpatialDimensionsBl(note, ignoreExplicitHeight);
    const blockSizePx = {
      w: containerBoundsPx.w / containerInnerSizeBl.w,
      h: containerBoundsPx.h / containerInnerSizeBl.h
    };
    const boundsPx = {
      x: (note.spatialPositionGr.x / GRID_SIZE) * blockSizePx.w + containerBoundsPx.x,
      y: (note.spatialPositionGr.y / GRID_SIZE) * blockSizePx.h + containerBoundsPx.y,
      w: sizeBl.w * blockSizePx.w + ITEM_BORDER_WIDTH_PX,
      h: sizeBl.h * blockSizePx.h + ITEM_BORDER_WIDTH_PX,
    };
    const innerBoundsPx = zeroBoundingBoxTopLeft(boundsPx);
    const hitboxes: Array<Hitbox> = [];
    if (emitHitboxes && NoteFns.showsIcon(note, ItemIconRenderContext.Spatial)) {
      const iconSizeMultiplier = getTextStyleForNote(note.flags).lineHeightMultiplier;
      hitboxes.push(HitboxFns.create(HitboxFlags.OpenPopup, {
        x: 0,
        y: 0,
        w: blockSizePx.w * iconSizeMultiplier,
        h: blockSizePx.h * iconSizeMultiplier,
      }));
    }
    if (emitHitboxes) {
      hitboxes.push(
        HitboxFns.create(HitboxFlags.Click, innerBoundsPx),
        HitboxFns.create(HitboxFlags.Move, innerBoundsPx),
        HitboxFns.create(HitboxFlags.ContentEditable, innerBoundsPx),
        HitboxFns.create(
          HitboxFlags.Attach,
          calcSpatialAttachmentHitboxBoundsPx(innerBoundsPx, blockSizePx.w, blockSizePx.h, note.computed_attachments.length),
        ),
        HitboxFns.create(HitboxFlags.AttachComposite, {
          x: 0,
          y: innerBoundsPx.h - ATTACH_AREA_SIZE_PX,
          w: innerBoundsPx.w,
          h: ATTACH_AREA_SIZE_PX,
        }),
        HitboxFns.create(HitboxFlags.Resize, { x: innerBoundsPx.w - RESIZE_BOX_SIZE_PX, y: innerBoundsPx.h - RESIZE_BOX_SIZE_PX, w: RESIZE_BOX_SIZE_PX, h: RESIZE_BOX_SIZE_PX }),
      );
    }
    return {
      boundsPx,
      viewportBoundsPx: null,
      blockSizePx,
      hitboxes,
    }
  },

  calcGeometry_InComposite: (measurable: NoteMeasurable, blockSizePx: Dimensions, compositeWidthBl: number, leftMarginBl: number, topPx: number): ItemGeometry => {
    let cloned = NoteFns.asNoteMeasurable(ItemFns.cloneMeasurableFields(measurable));
    cloned.spatialWidthGr = compositeWidthBl * GRID_SIZE;
    cloned.flags &= ~NoteFlags.HideBorder;
    const sizeBl = NoteFns.calcSpatialDimensionsBl(cloned, true);
    const boundsPx = {
      x: leftMarginBl * blockSizePx.w,
      y: topPx,
      w: compositeWidthBl * blockSizePx.w,
      h: sizeBl.h * blockSizePx.h
    };
    const innerBoundsPx = zeroBoundingBoxTopLeft(boundsPx);
    const moveAreaBoundsPx = {
      x: innerBoundsPx.w
        - COMPOSITE_MOVE_OUT_AREA_SIZE_PX
        - COMPOSITE_MOVE_OUT_AREA_MARGIN_PX
        - CONTAINER_IN_COMPOSITE_PADDING_PX
        - COMPOSITE_MOVE_OUT_AREA_ADDITIONAL_RIGHT_MARGIN_PX,
      y: innerBoundsPx.y + COMPOSITE_MOVE_OUT_AREA_MARGIN_PX,
      w: COMPOSITE_MOVE_OUT_AREA_SIZE_PX,
      h: innerBoundsPx.h - (COMPOSITE_MOVE_OUT_AREA_MARGIN_PX * 2)
    };
    const moveBoundsPx = compositeMoveOutHitboxBoundsPx(moveAreaBoundsPx);
    return {
      boundsPx,
      viewportBoundsPx: null,
      blockSizePx,
      hitboxes: [
        HitboxFns.create(HitboxFlags.Click, innerBoundsPx),
        HitboxFns.create(HitboxFlags.Move | HitboxFlags.ShowPointer, moveBoundsPx, { compositeMoveOut: true }),
        HitboxFns.create(
          HitboxFlags.Attach,
          calcSpatialAttachmentHitboxBoundsPx(innerBoundsPx, blockSizePx.w, blockSizePx.h, measurable.computed_attachments.length),
        ),
        HitboxFns.create(HitboxFlags.AttachComposite, {
          x: 0,
          y: innerBoundsPx.h - ATTACH_AREA_SIZE_PX,
          w: innerBoundsPx.w,
          h: ATTACH_AREA_SIZE_PX,
        }),
      ]
    };
  },

  calcGeometry_InDocument: (measurable: NoteMeasurable, blockSizePx: Dimensions, documentWidthBl: number, leftMarginBl: number, topPx: number): ItemGeometry => {
    let cloned = NoteFns.asNoteMeasurable(ItemFns.cloneMeasurableFields(measurable));
    cloned.spatialWidthGr = documentWidthBl * GRID_SIZE;
    const sizeBl = NoteFns.calcDocumentSpatialDimensionsBl(cloned);
    const boundsPx = {
      x: leftMarginBl * blockSizePx.w,
      y: topPx,
      w: documentWidthBl * blockSizePx.w,
      h: sizeBl.h * blockSizePx.h
    };
    const innerBoundsPx = zeroBoundingBoxTopLeft(boundsPx);
    const moveAreaBoundsPx = {
      x: innerBoundsPx.w
        - COMPOSITE_MOVE_OUT_AREA_SIZE_PX
        - COMPOSITE_MOVE_OUT_AREA_MARGIN_PX
        - CONTAINER_IN_COMPOSITE_PADDING_PX
        - COMPOSITE_MOVE_OUT_AREA_ADDITIONAL_RIGHT_MARGIN_PX,
      y: innerBoundsPx.y + COMPOSITE_MOVE_OUT_AREA_MARGIN_PX,
      w: COMPOSITE_MOVE_OUT_AREA_SIZE_PX,
      h: innerBoundsPx.h - (COMPOSITE_MOVE_OUT_AREA_MARGIN_PX * 2)
    };
    const moveBoundsPx = compositeMoveOutHitboxBoundsPx(moveAreaBoundsPx);
    return {
      boundsPx,
      viewportBoundsPx: null,
      blockSizePx,
      hitboxes: [
        HitboxFns.create(HitboxFlags.Click, innerBoundsPx),
        HitboxFns.create(HitboxFlags.Move | HitboxFlags.ShowPointer, moveBoundsPx, { compositeMoveOut: true }),
        HitboxFns.create(
          HitboxFlags.Attach,
          calcSpatialAttachmentHitboxBoundsPx(innerBoundsPx, blockSizePx.w, blockSizePx.h, measurable.computed_attachments.length),
        ),
        HitboxFns.create(HitboxFlags.AttachComposite, {
          x: 0,
          y: innerBoundsPx.h - ATTACH_AREA_SIZE_PX,
          w: innerBoundsPx.w,
          h: ATTACH_AREA_SIZE_PX,
        }),
      ]
    };
  },

  calcGeometry_Attachment: (note: NoteMeasurable, parentBoundsPx: BoundingBox, parentInnerSizeBl: Dimensions, index: number, isSelected: boolean): ItemGeometry => {
    return calcGeometryOfAttachmentItemImpl(note, parentBoundsPx, parentInnerSizeBl, index, isSelected, true);
  },

  calcGeometry_ListItem: (note: NoteMeasurable, blockSizePx: Dimensions, row: number, col: number, widthBl: number, padTop: boolean, expandable: boolean, inTable: boolean, isTableAttachment: boolean = false): ItemGeometry => {
    const scale = blockSizePx.h / LINE_HEIGHT_PX;
    const boundsPx = {
      x: blockSizePx.w * col,
      y: blockSizePx.h * row + (padTop ? LIST_PAGE_TOP_PADDING_PX * scale : 0),
      w: blockSizePx.w * widthBl,
      h: blockSizePx.h
    };
    const iconContext = listItemIconRenderContext(inTable, isTableAttachment);
    const showsIcon = NoteFns.showsIcon(note, iconContext);
    const clickAreaBoundsPx = {
      x: showsIcon ? blockSizePx.w : 0.0,
      y: 0.0,
      w: blockSizePx.w * (showsIcon ? widthBl - 1 : widthBl),
      h: blockSizePx.h
    };
    const popupClickAreaBoundsPx = { x: 0.0, y: 0.0, w: blockSizePx.w, h: blockSizePx.h };
    const innerBoundsPx = zeroBoundingBoxTopLeft(boundsPx);
    const hitboxes = [
      HitboxFns.create(HitboxFlags.Click, clickAreaBoundsPx),
      HitboxFns.create(HitboxFlags.Move, innerBoundsPx)
    ];
    if (showsIcon) {
      hitboxes.splice(1, 0, HitboxFns.create(HitboxFlags.OpenPopup, popupClickAreaBoundsPx));
    }
    return {
      boundsPx,
      viewportBoundsPx: null,
      blockSizePx,
      hitboxes
    };
  },

  calcGeometry_InCell: (note: NoteMeasurable, cellBoundsPx: BoundingBox, maximize: boolean): ItemGeometry => {
    const sizeBl = NoteFns.calcSpatialDimensionsBl(note);
    const boundsPx = maximize ? calcBoundsInCell(sizeBl, cellBoundsPx) : calcBoundsInCellFromSizeBl(sizeBl, cellBoundsPx);
    const blockSizePx = {
      w: boundsPx.w / sizeBl.w,
      h: boundsPx.h / sizeBl.h,
    };
    const innerBoundsPx = zeroBoundingBoxTopLeft(boundsPx);
    const hitboxes: Array<Hitbox> = [];
    if (NoteFns.showsIcon(note, ItemIconRenderContext.Spatial)) {
      hitboxes.push(HitboxFns.create(HitboxFlags.OpenPopup, { x: 0, y: 0, w: blockSizePx.w, h: blockSizePx.h }));
    }
    hitboxes.push(
      HitboxFns.create(HitboxFlags.Move, innerBoundsPx),
      HitboxFns.create(HitboxFlags.Click, innerBoundsPx),
      HitboxFns.create(HitboxFlags.Resize, { x: innerBoundsPx.w - RESIZE_BOX_SIZE_PX, y: innerBoundsPx.h - RESIZE_BOX_SIZE_PX, w: RESIZE_BOX_SIZE_PX, h: RESIZE_BOX_SIZE_PX }),
    );
    return ({
      boundsPx: cloneBoundingBox(boundsPx)!,
      blockSizePx,
      viewportBoundsPx: null,
      hitboxes,
    });
  },

  asNoteMeasurable: (item: ItemTypeMixin): NoteMeasurable => {
    if (item.itemType == ItemType.Note) { return item as NoteMeasurable; }
    panic("not note measurable");
  },

  handleLinkClick: (visualElement: VisualElement, store: StoreContextModel): void => {
    const clickedUrl = ClickState.getLinkClickUrl();
    if (clickedUrl != null && clickedUrl.trim() != "") {
      const safeUrl = safeNoteLinkUrl(clickedUrl);
      if (safeUrl == null) { return; }
      if (itemIdFromInfumapUrl(safeUrl) != null) {
        void navigateToInfumapItemUrl(store, safeUrl);
      } else {
        window.open(safeUrl, '_blank', 'noopener');
      }
      return;
    }
    const fallbackUrl = noteFaviconUrl(asNoteItem(visualElement.displayItem));
    if (fallbackUrl != null) {
      window.open(fallbackUrl, '_blank', 'noopener');
    }
  },

  handleClick: (visualElement: VisualElement, store: StoreContextModel, forceEdit: boolean = false, caretAtEnd: boolean = false): void => {
    const handledByList = handleListPageLineItemClickMaybe(visualElement, store);
    if (!forceEdit && handledByList) { return; }
    const itemPath = VeFns.veToPath(visualElement);
    if (!itemCanEdit(visualElement.displayItem)) {
      if (!handledByList && (forceEdit || !isInsideReadOnlyDocumentPage(visualElement))) {
        store.history.setFocus(itemPath);
        arrangeNow(store, "note-focus-only");
      }
      return;
    }
    store.overlay.setTextEditInfo(store.history, { itemPath, itemType: ItemType.Note });
    const editingDomId = itemPath + ":title";
    const el = document.getElementById(editingDomId);
    const closestIdx = el instanceof HTMLElement
      ? (caretAtEnd ? el.innerText.length : closestCaretPositionToClientPx(el, CursorEventState.getLatestClientPx()))
      : 0;
    const clampedClosestIdx = Math.max(0, Math.min(closestIdx, asNoteItem(visualElement.displayItem).title.length));
    arrangeNow(store, "note-enter-edit-mode");
    const freshEl = document.getElementById(editingDomId);
    if (freshEl instanceof HTMLElement) {
      // A fixed height note's editor is taller than the note and scrolls within it. focus() would scroll the
      // editor's top into view, away from the scrolled position the click was made at, so it's left where it is,
      // except that a caret placed at the end is scrolled to.
      const scrollClipEl = freshEl.closest("[data-edit-clip]") as HTMLElement | null;
      freshEl.focus({ preventScroll: scrollClipEl != null });
      const caretPosition = caretAtEnd ? asNoteItem(visualElement.displayItem).title.length : clampedClosestIdx;
      setCaretPosition(freshEl, caretPosition);
      if (scrollClipEl != null && caretAtEnd) {
        scrollClipEl.scrollTop = scrollClipEl.scrollHeight;
      }
      store.overlay.noteTextSelectionInfo.set({
        itemPath,
        start: caretPosition,
        end: caretPosition,
        typingFlags: noteInlineFlagsAtPosition(asNoteItem(visualElement.displayItem).inlineMarks, asNoteItem(visualElement.displayItem).title, caretPosition),
      });
      store.touchToolbar();
    } else {
      console.warn("Could not enter note edit mode because the text element no longer exists", { itemPath });
      store.overlay.setTextEditInfo(store.history, null);
    }
  },

  handlePopupClick: (visualElement: VisualElement, store: StoreContextModel, _isFromAttachment?: boolean): void => {
    if (handleListPageLineItemClickMaybe(visualElement, store)) { return; }
    if (isInsidePopupHierarchy(visualElement)) {
      store.history.pushPopup({ actualVeid: VeFns.actualVeidFromVe(visualElement), vePath: VeFns.veToPath(visualElement) });
    } else {
      store.history.replacePopup({ actualVeid: VeFns.actualVeidFromVe(visualElement), vePath: VeFns.veToPath(visualElement) });
    }
    requestArrange(store, "item-popup-open");
  },

  cloneMeasurableFields: (note: NoteMeasurable): NoteMeasurable => {
    return ({
      itemType: note.itemType,
      spatialPositionGr: note.spatialPositionGr,
      spatialWidthGr: note.spatialWidthGr,
      spatialHeightGr: note.spatialHeightGr,
      title: note.title,
      computed_attachments: note.computed_attachments,
      flags: note.flags,
      inlineMarks: normalizeNoteInlineMarks(note.inlineMarks, note.title),
      urls: normalizeNoteUrls(note.urls, note.title),
      emoji: note.emoji,
      iconMode: note.iconMode,
    });
  },

  debugSummary: (noteItem: NoteItem) => {
    return "[note] " + noteItem.title;
  },

  getFingerprint: (noteItem: NoteItem): string => {
    return noteItem.title + "~~~!@#~~~" + noteItem.flags +
      "~~~!@#~~~" + packNoteInlineMarks(noteItem.inlineMarks, noteItem.title).join(",") +
      "~~~!@#~~~" + packNoteUrls(noteItem.urls, noteItem.title).map(url => `${url.start},${url.end},${url.url}`).join(",") +
      "~~~!@#~~~" + (noteItem.emoji || "") + "~~~!@#~~~" + noteItem.iconMode;
  },

  isStyleNormalText: (flagsItem: FlagsItem): boolean => {
    return (
      !(flagsItem.flags & NoteFlags.Heading1) &&
      !(flagsItem.flags & NoteFlags.Heading2) &&
      !(flagsItem.flags & NoteFlags.Heading3) &&
      !(flagsItem.flags & NoteFlags.Heading4) &&
      !(flagsItem.flags & NoteFlags.Bullet1) &&
      !(flagsItem.flags & NoteFlags.Numbered) &&
      !(flagsItem.flags & NoteFlags.Code)
    );
  },

  textStyle: (flagsItem: FlagsItem): NoteTextStyle => {
    if (flagsItem.flags & NoteFlags.Heading1) { return NoteTextStyle.Heading1; }
    if (flagsItem.flags & NoteFlags.Heading2) { return NoteTextStyle.Heading2; }
    if (flagsItem.flags & NoteFlags.Heading3) { return NoteTextStyle.Heading3; }
    if (flagsItem.flags & NoteFlags.Heading4) { return NoteTextStyle.Heading4; }
    if (flagsItem.flags & NoteFlags.Bullet1) { return NoteTextStyle.Bullet; }
    if (flagsItem.flags & NoteFlags.Numbered) { return NoteTextStyle.Numbered; }
    if (flagsItem.flags & NoteFlags.Code) { return NoteTextStyle.Code; }
    return NoteTextStyle.Normal;
  },

  setTextStyle: (flagsItem: FlagsItem, textStyle: NoteTextStyle): void => {
    NoteFns.clearTextStyleFlags(flagsItem);
    if (textStyle == NoteTextStyle.Heading1) {
      flagsItem.flags |= NoteFlags.Heading1;
    } else if (textStyle == NoteTextStyle.Heading2) {
      flagsItem.flags |= NoteFlags.Heading2;
    } else if (textStyle == NoteTextStyle.Heading3) {
      flagsItem.flags |= NoteFlags.Heading3;
    } else if (textStyle == NoteTextStyle.Heading4) {
      flagsItem.flags |= NoteFlags.Heading4;
    } else if (textStyle == NoteTextStyle.Bullet) {
      flagsItem.flags |= NoteFlags.Bullet1;
    } else if (textStyle == NoteTextStyle.Numbered) {
      flagsItem.flags |= NoteFlags.Numbered;
    } else if (textStyle == NoteTextStyle.Code) {
      flagsItem.flags |= NoteFlags.Code;
    }
  },

  listContinuationFlagsForEnter: (noteItem: NoteItem): number => {
    if ((noteItem.flags & (NoteFlags.Bullet1 | NoteFlags.Numbered)) == 0) { return NoteFlags.None; }
    // Splitting in the middle of a list item continues the list too.
    return noteItem.flags & NOTE_LIST_CONTINUATION_FLAGS;
  },

  iconRenderContextFromVisualElement,

  showsIcon: (note: NoteMeasurable, context: ItemIconRenderContext = ItemIconRenderContext.Spatial): boolean => {
    return noteIconKind(note, context) != ItemIconMode.None;
  },

  emoji: (note: NoteMeasurable, context: ItemIconRenderContext = ItemIconRenderContext.Spatial): string | null => {
    if (noteIconKind(note, context) != ItemIconMode.Symbol) { return null; }
    const emoji = note.emoji?.trim();
    return emoji && emoji != "" ? emoji : null;
  },

  faviconPath: (note: NoteItem, context: ItemIconRenderContext = ItemIconRenderContext.Spatial): string | null => {
    if (noteIconKind(note, context) != ItemIconMode.Favicon) { return null; }
    const url = noteFaviconUrl(note)?.trim();
    if (!url) { return null; }
    return `/favicons/${note.id}?u=${encodeURIComponent(url)}`;
  },

  clearTextStyleFlags: (flagsItem: FlagsItem): void => {
    flagsItem.flags &= ~NoteFlags.Heading1;
    flagsItem.flags &= ~NoteFlags.Heading2;
    flagsItem.flags &= ~NoteFlags.Heading3;
    flagsItem.flags &= ~NoteFlags.Heading4;
    flagsItem.flags &= ~NoteFlags.Bullet1;
    flagsItem.flags &= ~NoteFlags.Numbered;
    flagsItem.flags &= ~NoteFlags.Code;
  },

  clearAlignmentFlags: (flagsItem: FlagsItem): void => {
    flagsItem.flags &= ~NOTE_ALIGN_FLAGS;
  },

  hasUrls: (noteItem: NoteItem): boolean => {
    return normalizeNoteUrls(noteItem.urls, noteItem.title).length > 0;
  },

  hasFaviconUrl: (noteItem: NoteItem): boolean => noteFaviconUrl(noteItem) != null,

  wholeTitleUrl: (noteItem: NoteItem): string | null => {
    const whole = normalizeNoteUrls(noteItem.urls, noteItem.title)
      .find(url => url.start == 0 && url.end == noteItem.title.length);
    return whole?.url ?? null;
  },

  ensureTitleUrl: (noteItem: NoteItem): void => {
    if (!isUrl(noteItem.title) || normalizeNoteUrls(noteItem.urls, noteItem.title).length != 0) { return; }
    noteItem.urls = [{ start: 0, end: noteItem.title.length, url: noteItem.title }];
  },

  urlForToolbarEdit: (noteItem: NoteItem, selection: NoteUrlEditSelection | null | undefined): string => {
    return noteUrlEditTarget(noteItem, selection).value;
  },

  /** An empty url removes every link the target touches, whole. */
  setUrlForToolbarEdit: (noteItem: NoteItem, selection: NoteUrlEditSelection | null | undefined, url: string): void => {
    const target = noteUrlEditTarget(noteItem, selection);
    noteItem.urls = url.trim() == ""
      ? removeNoteUrlsOverlappingRange(noteItem.urls, noteItem.title, target.start, target.end)
      : setNoteUrlForRange(noteItem.urls, noteItem.title, target.start, target.end, url);
  },
};


export function isNote(item: ItemTypeMixin | null): boolean {
  if (item == null) { return false; }
  return item.itemType == ItemType.Note;
}

export function asNoteItem(item: ItemTypeMixin): NoteItem {
  if (item.itemType == ItemType.Note) { return item as NoteItem; }
  const item_any: any = item;
  const id = item_any["id"] ? item_any["id"] : "[unknown]";
  panic(`item (id: ${id}) is a '${item.itemType}', not a note.`);
}
