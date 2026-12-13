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

import { Component, createEffect, createRenderEffect, Match, Show, Switch, untrack } from "solid-js";
import { useStore } from "../../store/StoreProvider";
import { VisualElementProps } from "../VisualElement";
import { asNoteItem, NoteFns } from "../../items/note-item";
import { itemCanEdit } from "../../items/base/capabilities-item";
import { NoteFlags } from "../../items/base/flags-item";
import { VeFns, VisualElementFlags } from "../../layout/visual-element";
import { createHighlightBoundsPxFn, createLineHighlightBoundsPxFn, handleLineItemTitleKeyDown, isInsideTranslucentPage, lineItemControlsRightPx, lineItemTextClippedWidthCssPx, shouldShowFocusRingForVisualElement } from "./helper";
import { isInsideReadOnlyDocumentPage } from "../../items/base/item-common-fns";
import { LINE_HEIGHT_PX, NOTE_LINE_ITEM_TEXT_PADDING_RIGHT_PX, PADDING_PROP, Z_INDEX_LOCAL_OVERLAY, Z_INDEX_LOCAL_HIGHLIGHT } from "../../constants";
import { cloneBoundingBox } from "../../util/geometry";
import { InfuLinkTriangle } from "../library/InfuLinkTriangle";
import { linkHasTriangle } from "../../layout/link-triangle";
import { SELECTED_DARK, SELECTED_LIGHT, FIND_HIGHLIGHT_COLOR, FOCUS_RING_BOX_SHADOW } from "../../style";
import {
  getTextStyleForNote,
  noteHasListMarker,
  noteHasNumbered,
  noteListMarkerFontSizePx,
  noteListMarkerLeftPx,
  noteListMarkerText,
  noteEffectiveAlignClass,
  noteListTextInsetPx,
  noteTextBlockPaddingLeftPx,
} from "../../layout/text";
import { isPage, asPageItem, ArrangeAlgorithm } from "../../items/page-item";
import { itemState } from "../../store/ItemState";
import { NoteIconGlyph } from "./NoteIconGlyph";
import { ItemIconRenderContext } from "../../items/base/icon-item";
import { NoteInlineText } from "./NoteInlineText";
import { READ_ONLY_DOCUMENT_ROW_END } from "../../input/read_only_document_copy";
import { edit_beforeInputHandler, edit_inputListener } from "../../input/edit";
import { reconcileNoteEditableDom } from "../../input/note_editable_dom";


export const Note_LineItem: Component<VisualElementProps> = (props: VisualElementProps) => {
  const store = useStore();

  const noteItem = () => asNoteItem(props.visualElement.displayItem);
  const canEdit = () => itemCanEdit(noteItem());
  const vePath = () => VeFns.veToPath(props.visualElement);
  const boundsPx = () => props.visualElement.boundsPx;
  const highlightBoundsPx = createHighlightBoundsPxFn(() => props.visualElement);
  const lineHighlightBoundsPx = createLineHighlightBoundsPxFn(() => props.visualElement);
  // In a table that wraps the text of its rows, the note can be several lines (blocks) high.
  const lineHeightPx = () =>
    (props.visualElement.flags & VisualElementFlags.InsideTable) && props.visualElement.blockSizePx != null
      ? Math.min(boundsPx().h, props.visualElement.blockSizePx.h)
      : boundsPx().h;
  const numLines = () => Math.max(1, Math.round(boundsPx().h / lineHeightPx()));
  const isMultiLine = () => numLines() > 1;
  const scale = () => lineHeightPx() / LINE_HEIGHT_PX;
  const smallScale = () => scale() * 0.7;
  const oneBlockWidthPx = () => props.visualElement.blockSizePx?.w ?? 0;
  const showCopyIcon = () => (noteItem().flags & NoteFlags.ShowCopyIcon);
  const isInCalendarPage = () => {
    if (props.visualElement.parentPath) {
      try {
        const parentVeid = VeFns.veidFromPath(props.visualElement.parentPath);
        const parentItem = itemState.get(parentVeid.itemId);
        if (parentItem && isPage(parentItem)) {
          return asPageItem(parentItem).arrangeAlgorithm === ArrangeAlgorithm.Calendar;
        }
      } catch (e) {
        // If path parsing fails, continue to fallback
      }
    }
    return false;
  };

  const iconContext = () => isInCalendarPage()
    ? ItemIconRenderContext.TableAttachment
    : NoteFns.iconRenderContextFromVisualElement(props.visualElement);
  const shouldRenderIcon = () => NoteFns.showsIcon(noteItem(), iconContext());
  const shouldShowLinkMarking = () => linkHasTriangle(props.visualElement.linkItemMaybe) &&
    showTriangleDetail();
  const shouldReserveLeadingBlock = () => shouldRenderIcon() ||
    (shouldShowLinkMarking() && iconContext() != ItemIconRenderContext.TableAttachment);

  const leftPx = () => shouldReserveLeadingBlock()
    ? boundsPx().x + oneBlockWidthPx()
    : boundsPx().x + oneBlockWidthPx() * PADDING_PROP;
  const widthPx = () => shouldReserveLeadingBlock()
    ? boundsPx().w - oneBlockWidthPx() - (showCopyIcon() ? oneBlockWidthPx() * 0.9 : 0)
    : boundsPx().w - oneBlockWidthPx() * PADDING_PROP - (showCopyIcon() ? oneBlockWidthPx() * 0.9 : 0);
  const textWidthPx = () => Math.max(0, widthPx());
  const textPaddingRightCssPx = () => Math.min(NOTE_LINE_ITEM_TEXT_PADDING_RIGHT_PX, textWidthPx() / scale());
  const openPopupBoundsPx = () => {
    const r = cloneBoundingBox(boundsPx())!;
    r.w = oneBlockWidthPx();
    r.h = lineHeightPx();
    return r;
  };
  const showTriangleDetail = () => (lineHeightPx() / LINE_HEIGHT_PX) > 0.5;

  const infuTextStyle = () => getTextStyleForNote(noteItem().flags);
  const alignClass = () => noteEffectiveAlignClass(noteItem().flags, props.visualElement.tableColumnAlign);
  const hasListMarker = () => noteHasListMarker(noteItem().flags);
  const listMarkerLeftPx = () => noteListMarkerLeftPx(noteItem().flags);
  const listMarkerText = () => noteListMarkerText(noteItem().flags, props.visualElement.listItemNumber);
  const listMarkerWidthPx = () => noteListTextInsetPx(noteItem().flags);
  const listMarkerFontSizePx = () => noteListMarkerFontSizePx(noteItem().flags, infuTextStyle().fontSize);
  const textPaddingLeftPx = () => noteTextBlockPaddingLeftPx(noteItem().flags);
  const isTextEditTarget = () => store.overlay.textEditInfo()?.itemPath == vePath();
  const renderedTitle = () => noteItem().title;
  const renderedInlineMarks = () => noteItem().inlineMarks;
  const renderedUrls = () => noteItem().urls;

  const isInert = () => isInsideTranslucentPage(props.visualElement);
  // A cell of a table in a read-only document (e.g. a markdown file) is selectable like the document's paragraphs
  // (Note.tsx). mouse_down.ts lets a press on its text start the browser's selection.
  const isSelectableReadOnlyDocumentText = () =>
    !!(props.visualElement.flags & VisualElementFlags.InsideTable) && !canEdit() && !isInert() &&
    isInsideReadOnlyDocumentPage(props.visualElement);
  const eatMouseEvent = (ev: MouseEvent) => { if (!isInert()) { ev.stopPropagation(); } }

  const copyClickHandler = () => {
    if (isInert()) { return; }
    const url = NoteFns.wholeTitleUrl(noteItem());
    if (url == null) {
      navigator.clipboard.writeText(noteItem().title);
    } else {
      navigator.clipboard.writeText("[" + noteItem().title + "](" + url + ")");
    }
  }

  const renderHighlightsMaybe = () =>
    <Switch>
      <Match when={props.visualElement.flags & VisualElementFlags.FindHighlighted}>
        <div class="absolute pointer-events-none"
          style={`left: ${boundsPx().x}px; top: ${boundsPx().y}px; ` +
            `width: ${boundsPx().w}px; height: ${boundsPx().h}px; ` +
            `background-color: ${FIND_HIGHLIGHT_COLOR}; ` +
            `z-index: ${Z_INDEX_LOCAL_HIGHLIGHT};`} />
      </Match>
      <Match when={store.perVe.getMouseIsOverOpenPopup(vePath())}>
        <div class="absolute border border-item-line rounded-xs pointer-events-none"
          style={`left: ${openPopupBoundsPx().x + 2}px; top: ${openPopupBoundsPx().y + 2}px; ` +
            `width: ${openPopupBoundsPx().w - 4}px; height: ${openPopupBoundsPx().h - 4}px;` +
            `z-index: ${Z_INDEX_LOCAL_OVERLAY}; ` +
            `background-color: #0044ff0a;`} />
        <Show when={lineHighlightBoundsPx() != null}>
          <div class="absolute border border-item-line rounded-xs"
            style={`left: ${lineHighlightBoundsPx()!.x + 2}px; top: ${lineHighlightBoundsPx()!.y + 2}px; ` +
              `width: ${lineHighlightBoundsPx()!.w - 4}px; height: ${lineHighlightBoundsPx()!.h - 4}px;`} />
        </Show>
      </Match>
      <Match when={!store.perVe.getMouseIsOverOpenPopup(vePath()) && store.perVe.getMouseIsOver(vePath())}>
        <div class="absolute border border-item-line rounded-xs pointer-events-none"
          style={`left: ${highlightBoundsPx().x + 2}px; top: ${highlightBoundsPx().y + 2}px; ` +
            `width: ${highlightBoundsPx().w - 4}px; height: ${highlightBoundsPx().h - 4}px;` +
            `z-index: ${Z_INDEX_LOCAL_OVERLAY}; ` +
            `background-color: #0044ff0a;`} />
        <Show when={lineHighlightBoundsPx() != null}>
          <div class="absolute border border-item-line rounded-xs"
            style={`left: ${lineHighlightBoundsPx()!.x + 2}px; top: ${lineHighlightBoundsPx()!.y + 2}px; ` +
              `width: ${lineHighlightBoundsPx()!.w - 4}px; height: ${lineHighlightBoundsPx()!.h - 4}px;`} />
        </Show>
      </Match>
      <Match when={props.visualElement.flags & VisualElementFlags.Selected}>
        <div class="absolute"
          style={`left: ${boundsPx().x + 1}px; top: ${boundsPx().y}px; width: ${boundsPx().w - 3}px; height: ${boundsPx().h}px; ` +
            `background-color: ${props.visualElement.flags & VisualElementFlags.FocusPageSelected ? SELECTED_DARK : SELECTED_LIGHT};`} />
      </Match>
    </Switch>;

  const renderIconMaybe = () =>
    <Show when={shouldRenderIcon()}>
      <div class="absolute text-center"
        style={`left: ${boundsPx().x}px; top: ${boundsPx().y}px; ` +
          `width: ${oneBlockWidthPx() / scale()}px; height: ${lineHeightPx() / scale()}px; ` +
          `transform: scale(${scale()}); transform-origin: top left;`}>
        <NoteIconGlyph note={noteItem} iconContext={iconContext} />
      </div>
    </Show>;

  const beforeInputListener = (ev: InputEvent) => {
    edit_beforeInputHandler(store, ev);
  }

  const inputListener = (ev: InputEvent) => {
    ev.stopPropagation();
    edit_inputListener(store, ev);
  }

  const keyDownHandler = (ev: KeyboardEvent) => {
    handleLineItemTitleKeyDown(store, ev);
  }

  const renderListMarkerMaybe = () =>
    <Show when={hasListMarker() && (textWidthPx() > 0 || isTextEditTarget())}>
      <div class={`absolute pointer-events-none${infuTextStyle().isCode ? ' font-mono' : ''}`}
        data-list-marker={listMarkerText()}
        style={`left: ${leftPx() + listMarkerLeftPx()}px; top: ${boundsPx().y}px; ` +
          `width: ${listMarkerWidthPx()}px; height: ${lineHeightPx() / scale()}px; ` +
          `box-sizing: border-box; transform: scale(${scale()}); transform-origin: top left; ` +
          `font-size: ${listMarkerFontSizePx()}px; line-height: ${LINE_HEIGHT_PX * infuTextStyle().lineHeightMultiplier}px; ` +
          `${noteHasNumbered(noteItem().flags) ? 'text-align: right; padding-right: 6px; ' : ''}` +
          `${infuTextStyle().isBold ? ' font-weight: bold; ' : ""}; `}>
        {/* Generated content, so a text selection doesn't include it (see Note.tsx). */}
      </div>
    </Show>;

  const renderTitle = (editing: boolean) => {
    const element =
    <span id={VeFns.veToPath(props.visualElement) + ":title"}
      class={`${infuTextStyle().isCode ? 'font-mono' : ''}`}
      style={`${infuTextStyle().isBold ? ' font-weight: bold; ' : ""}; ` +
        (isMultiLine() ? `white-space: pre-wrap; ` : `display: inline-block; white-space: pre; `) +
        // Chrome keeps the caret inside the line, which an empty title has no width for: it would sit just left of
        // the text area, where it is clipped.
        (editing ? `min-width: 2px; ` : '') +
        (!editing && isSelectableReadOnlyDocumentText()
          ? `pointer-events: auto; user-select: text; -webkit-user-select: text; cursor: text; `
          : '') +
        `outline: 0px solid transparent;`}
      contentEditable={canEdit() && editing ? "plaintext-only" : undefined}
      data-note-editor={editing ? "" : undefined}
      spellcheck={canEdit() && editing}
      onKeyDown={keyDownHandler}
      onBeforeInput={beforeInputListener}
      onInput={inputListener}>
      {!editing && <NoteInlineText
        text={renderedTitle()}
        inlineMarks={renderedInlineMarks()}
        urls={renderedUrls()}
        linksEnabled={!editing && !isInert()}
        inactiveLinksStyled={editing || isInert()}
        // A note with a line break in it is shown on more than one line wherever it can be (see note_line_breaks.ts).
        lineBreakGlyphs={!isMultiLine()} />}
      {!editing && isSelectableReadOnlyDocumentText() && READ_ONLY_DOCUMENT_ROW_END}
    </span>;
    if (editing) {
      createRenderEffect(() => {
        const note = noteItem();
        if (store.textEdit.activeSession()?.isComposing) { return; }
        untrack(() => reconcileNoteEditableDom(element as HTMLElement, note));
      });
    }
    return element;
  };

  // While editing, text beyond the lines of the row scrolls within the cell to keep the caret visible. Scroll back so
  // the clamped text lines up again afterwards.
  let textDiv: HTMLDivElement | undefined;
  createEffect(() => {
    if (!isTextEditTarget() && textDiv != null) { textDiv.scrollTop = 0; }
  });

  const renderText = () =>
    <>
      {renderListMarkerMaybe()}
      <Show when={textWidthPx() > 0 || isTextEditTarget()}>
        <div ref={textDiv} class={`absolute overflow-hidden ` +
          (isMultiLine() ? '' : `whitespace-nowrap `) +
          (isTextEditTarget() || isInCalendarPage() || isMultiLine() ? '' : `text-ellipsis `) +
          `${alignClass()} `}
          style={`left: ${leftPx()}px; top: ${boundsPx().y}px; ` +
            `width: ${lineItemTextClippedWidthCssPx(props.visualElement, textWidthPx(), scale())}px; height: ${boundsPx().h / scale()}px; ` +
            `box-sizing: border-box; transform: scale(${scale()}); transform-origin: top left; ` +
            `padding-left: ${textPaddingLeftPx()}px; padding-right: ${textPaddingRightCssPx()}px;` +
            // Wrapped text, laid out as measured by measureLineItemTextHeightBl, clamped to the lines of the row.
            (isMultiLine()
              ? ` white-space: pre-wrap; overflow-wrap: break-word; line-height: ${LINE_HEIGHT_PX}px;` +
                (isTextEditTarget()
                  // Reveal the whole line of the caret, not just the caret, when the text scrolls.
                  ? ` scroll-padding-block: ${LINE_HEIGHT_PX / 4}px;`
                  : ` display: -webkit-box; -webkit-box-orient: vertical; -webkit-line-clamp: ${numLines()};`)
              : '')}>
          <Show when={isTextEditTarget()} fallback={renderTitle(false)}>
            {renderTitle(true)}
          </Show>
        </div>
      </Show>
    </>;

  const renderCopyIconMaybe = () =>
    <Show when={showCopyIcon()}>
      <div class="absolute text-center text-neutral-600"
        style={`left: ${lineItemControlsRightPx(props.visualElement) - 1 * oneBlockWidthPx()}px; top: ${boundsPx().y + lineHeightPx() * PADDING_PROP}px; ` +
          `width: ${oneBlockWidthPx() / smallScale()}px; height: ${lineHeightPx() / smallScale()}px; ` +
          `transform: scale(${smallScale()}); transform-origin: top left;`}
        onmousedown={eatMouseEvent}
        onmouseup={eatMouseEvent}
        onclick={copyClickHandler}>
        <i class={`fas fa-copy ${isInert() ? "" : "cursor-pointer"}`} />
      </div>
    </Show>;

  const renderLinkMarkingMaybe = () =>
    <Show when={shouldShowLinkMarking()}>
      <div class="absolute text-center text-neutral-600"
        style={`left: ${boundsPx().x}px; top: ${boundsPx().y}px; ` +
          `width: ${oneBlockWidthPx() / scale()}px; height: ${lineHeightPx() / scale()}px; ` +
          `transform: scale(${scale()}); transform-origin: top left;`}>
        <InfuLinkTriangle visualElement={props.visualElement} />
      </div>
    </Show>

  return (
    <>
      {renderHighlightsMaybe()}
      {renderIconMaybe()}
      {renderText()}
      {renderCopyIconMaybe()}
      {renderLinkMarkingMaybe()}
      <Show when={store.history.getFocusPathMaybe() === vePath() && shouldShowFocusRingForVisualElement(store, () => props.visualElement)}>
        <div class="absolute pointer-events-none"
          style={`left: ${boundsPx().x}px; top: ${boundsPx().y}px; width: ${boundsPx().w}px; height: ${boundsPx().h}px; ` +
            `box-shadow: ${FOCUS_RING_BOX_SHADOW}; z-index: ${Z_INDEX_LOCAL_OVERLAY};`} />
      </Show>
    </>
  );
}
