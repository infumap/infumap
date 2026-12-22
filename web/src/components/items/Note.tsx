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

import { historyCaret } from "../../input/editor_history";
import { Component, createEffect, createRenderEffect, For, Show, untrack } from "solid-js";
import { ItemIconRenderContext } from "../../items/base/icon-item";
import { NoteFns, asNoteItem } from "../../items/note-item";
import { itemCanEdit } from "../../items/base/capabilities-item";
import { ATTACH_AREA_SIZE_PX, CONTAINER_IN_COMPOSITE_PADDING_PX, COMPOSITE_MOVE_OUT_AREA_ADDITIONAL_RIGHT_MARGIN_PX, COMPOSITE_MOVE_OUT_AREA_MARGIN_PX, COMPOSITE_MOVE_OUT_AREA_SIZE_PX, FONT_SIZE_PX, GRID_SIZE, ITEM_BORDER_WIDTH_PX, LINE_HEIGHT_PX, NOTE_PADDING_PX, Z_INDEX_LOCAL_HIGHLIGHT } from "../../constants";
import { FOCUS_RING_BOX_SHADOW, OUTLINE_COLOR } from "../../style";
import { VisualElement_Desktop, VisualElementProps } from "../VisualElement";
import { BoundingBox } from "../../util/geometry";
import { ItemFns } from "../../items/base/item-polymorphism";
import { itemState } from "../../store/ItemState";
import { VeFns, VisualElementFlags } from "../../layout/visual-element";
import { itemCanAcceptManualChildren, NoteFlags } from "../../items/base/flags-item";
import { asXSizableItem } from "../../items/base/x-sizeable-item";
import {
  desktopPopupIconTextIndentPx,
  documentLineHeightPxForNote,
  getTextStyleForNote,
  noteHasListMarker,
  noteHasNumbered,
  noteListMarkerFontSizePx,
  noteListMarkerLeftPx,
  noteListMarkerText,
  noteListTextInsetPx,
  noteTextBlockPaddingLeftPx,
  noteTextBlockTextIndentPx,
} from "../../layout/text";
import { HitboxFlags } from "../../layout/hitbox";
import { useStore } from "../../store/StoreProvider";
import { isComposite } from "../../items/composite-item";
import { ArrangeAlgorithm, asPageItem, isPage } from "../../items/page-item";
import { linkHasTriangle } from "../../layout/link-triangle";
import { VesCache } from "../../layout/ves-cache";
import { InfuLinkTriangle } from "../library/InfuLinkTriangle";
import { arrangeNow } from "../../layout/arrange";
import { InfuResizeTriangle } from "../library/InfuResizeTriangle";
import { CompositeMoveOutHandle } from "./CompositeMoveOutHandle";

import { RelationshipToParent } from "../../layout/relationship-to-parent";
import { panic } from "../../util/lang";
import { ItemType } from "../../items/base/item";
import { isXSizableItem } from "../../items/base/x-sizeable-item";
import { asLinkItem, isLink } from "../../items/link-item";
import { OPAQUE_PAGE_BOX_INSET_PX, autoMovedIntoViewWarningStyle, desktopStackRootStyle, documentPageMoveOutBoxPxMaybe, effectiveFlowItemWidthGrMaybe, isInsideTranslucentPage, parentDocumentPageMaybe, shouldShowFocusRingForVisualElement, highlightStyle, shouldShowMoveOutHandle } from "./helper";
import { NoteIconGlyph } from "./NoteIconGlyph";
import { NoteInlineText } from "./NoteInlineText";
import { ChatSkillText, chatPromptSkills } from "./ChatSkillText";
import { READ_ONLY_DOCUMENT_ROW_END } from "../../input/read_only_document_copy";
import { commitActiveTextEdit, edit_beforeInputHandler, edit_inputListener, edit_keyDownHandler, prepareNoteParagraphSplit } from "../../input/edit";
import { reconcileNoteEditableDom } from "../../input/note_editable_dom";
import { editNoteInNewComposite, wrapNoteInNewComposite } from "../../input/note_composite";
import { AttachmentsOverflowMarker } from "./HiddenAttachmentsMarker";


// REMINDER: it is not valid to access VesCache in the item components (will result in heisenbugs)

export const Note_Desktop: Component<VisualElementProps> = (props: VisualElementProps) => {
  const store = useStore();

  const vePath = () => VeFns.veToPath(props.visualElement);
  const noteItem = () => asNoteItem(props.visualElement.displayItem);
  const canEdit = () => itemCanEdit(noteItem());
  const isPopup = () => !(!(props.visualElement.flags & VisualElementFlags.Popup));
  const parentDocumentPage = () => parentDocumentPageMaybe(props.visualElement);
  const isInDocumentFlow = () => parentDocumentPage() != null;
  const usesDocumentTypography = () => isInDocumentFlow() || !!(props.visualElement.flags & VisualElementFlags.DocumentTypography);
  const boundsPx = () => props.visualElement.boundsPx;
  const positionClass = () => (props.visualElement.flags & VisualElementFlags.Fixed) ? 'fixed' : 'absolute';
  const sizeBl = () => {
    if (props.visualElement.flags & VisualElementFlags.InsideCompositeOrDoc) {
      const cloned = NoteFns.asNoteMeasurable(ItemFns.cloneMeasurableFields(props.visualElement.displayItem));
      cloned.flags &= ~NoteFlags.HideBorder;
      const parentVeid = VeFns.veidFromPath(props.visualElement.parentPath!);
      const parentDisplayItem = itemState.get(parentVeid.itemId)!;

      let parentTreeItem = VeFns.treeItemFromVeid(parentVeid);
      if (parentTreeItem == null) {
        // case where link is virtual (not in itemState). happens in list selected page case.
        parentTreeItem = itemState.get(parentVeid.itemId)!;
      }

      const documentPage = parentDocumentPage();
      if (documentPage != null) {
        cloned.spatialWidthGr = documentPage.docWidthBl * GRID_SIZE;
        return NoteFns.calcDocumentSpatialDimensionsBl(cloned);
      }
      const effectiveWidthGr = effectiveFlowItemWidthGrMaybe(props.visualElement);
      if (effectiveWidthGr != null) {
        cloned.spatialWidthGr = effectiveWidthGr;
        return usesDocumentTypography()
          ? NoteFns.calcDocumentSpatialDimensionsBl(cloned)
          : NoteFns.calcSpatialDimensionsBl(cloned, true);
      }
      if (isPage(parentDisplayItem)) {
        cloned.spatialWidthGr = asPageItem(parentDisplayItem).docWidthBl * GRID_SIZE;
      } else {
        cloned.spatialWidthGr = isXSizableItem(parentTreeItem)
          ? asXSizableItem(parentTreeItem).spatialWidthGr
          : isLink(parentTreeItem)
            ? asLinkItem(parentTreeItem).spatialWidthGr
            : panic(`Note sizeBl: parentTreeItem has unexpected type: ${parentTreeItem.itemType}`);
      }
      return NoteFns.calcSpatialDimensionsBl(cloned, true);
    }
    if (props.visualElement.linkItemMaybe != null) {
      return ItemFns.calcSpatialDimensionsBl(props.visualElement.linkItemMaybe!);
    }
    const ignoreExplicitHeight = isPopup() && !(noteItem().flags & NoteFlags.ExplicitHeight);
    return NoteFns.calcSpatialDimensionsBl(noteItem(), ignoreExplicitHeight);
  };
  // With its border hidden, a note's text fills its bounds and scales with its block size, like an
  // embedded page's title, so a heading made from one lines up with the page titles around it.
  const hasBareText = () =>
    !!(noteItem().flags & NoteFlags.HideBorder) && !(props.visualElement.flags & VisualElementFlags.InsideCompositeOrDoc);
  const textInsetPx = () => hasBareText() ? 0 : NOTE_PADDING_PX;
  const naturalWidthPx = () => sizeBl().w * LINE_HEIGHT_PX - textInsetPx() * 2;
  const naturalHeightPx = () => sizeBl().h * LINE_HEIGHT_PX;
  const widthScale = () => hasBareText()
    ? (boundsPx().w - ITEM_BORDER_WIDTH_PX) / naturalWidthPx()
    : (boundsPx().w - NOTE_PADDING_PX * 2) / naturalWidthPx();
  const heightScale = () => hasBareText()
    ? (boundsPx().h - ITEM_BORDER_WIDTH_PX) / naturalHeightPx()
    : (boundsPx().h - NOTE_PADDING_PX * 2 + (LINE_HEIGHT_PX - FONT_SIZE_PX)) / naturalHeightPx();
  const textBlockScale = () => usesDocumentTypography() && props.visualElement.blockSizePx != null
    ? props.visualElement.blockSizePx.w / LINE_HEIGHT_PX
    : widthScale();
  const lineHeightScale = () => isPopup() || usesDocumentTypography() ? 1.0 : heightScale() / widthScale();
  const titleLineHeightPx = () => usesDocumentTypography()
    ? documentLineHeightPxForNote(noteItem().flags)
    : LINE_HEIGHT_PX * lineHeightScale() * infuTextStyle().lineHeightMultiplier;
  // Text is positioned within the outer div's (possibly transparent) border, so bare text steps back over it.
  // Horizontally it then steps in by the opaque page box inset, to line up with the opaque pages it often heads.
  const textLeftPx = () => hasBareText() ? OPAQUE_PAGE_BOX_INSET_PX - ITEM_BORDER_WIDTH_PX : NOTE_PADDING_PX * textBlockScale();
  const textTopPx = () => hasBareText() ? -ITEM_BORDER_WIDTH_PX : (NOTE_PADDING_PX - LINE_HEIGHT_PX / 4) * textBlockScale();
  const showTriangleDetail = () => (boundsPx().h / naturalHeightPx()) > 0.5;
  const lineClamp = () => isPopup() ? 1000 : Math.floor(sizeBl().h);
  const hasPopupHandle = () => props.visualElement.hitboxes.some(hb => !!(hb.type & HitboxFlags.OpenPopup));
  const isInComposite = () =>
    props.visualElement.parentPath != null &&
    isComposite(itemState.get(VeFns.veidFromPath(props.visualElement.parentPath).itemId));
  const iconContext = () => ItemIconRenderContext.Spatial;
  const reservePopupIconSpace = () =>
    NoteFns.showsIcon(noteItem(), iconContext()) &&
    (hasPopupHandle() || isPopup() || isInComposite());
  const shouldRenderIcon = () => reservePopupIconSpace();
  const popupIconSizeMultiplier = () => infuTextStyle().lineHeightMultiplier;
  const popupIconSizePx = () => ({
    w: blockSize().w * popupIconSizeMultiplier(),
    h: blockSize().h * popupIconSizeMultiplier(),
  });
  const popupIconBoundsPx = (): BoundingBox => ({
    x: 1,
    y: 1,
    w: Math.max(popupIconSizePx().w - 2, 0),
    h: Math.max(popupIconSizePx().h - 2, 0),
  });
  const popupIconScale = () => (popupIconSizePx().h / LINE_HEIGHT_PX) * 0.94;
  const popupIconTopPx = () => -Math.max(popupIconSizePx().h * 0.03, 0.5);
  const popupTextIndentPx = () => {
    if (!reservePopupIconSpace()) { return 0; }
    return desktopPopupIconTextIndentPx(sizeBl().w, popupIconSizeMultiplier(), textInsetPx());
  };
  const hasListMarker = () => noteHasListMarker(noteItem().flags);
  const titlePaddingLeftPx = () => noteTextBlockPaddingLeftPx(noteItem().flags, popupTextIndentPx());
  const titleTextIndentPx = () => noteTextBlockTextIndentPx(noteItem().flags, popupTextIndentPx());
  const listMarkerLeftPx = () => noteListMarkerLeftPx(noteItem().flags, popupTextIndentPx());
  const listMarkerText = () => noteListMarkerText(noteItem().flags, props.visualElement.listItemNumber);
  const listMarkerWidthPx = () => noteListTextInsetPx(noteItem().flags);
  const listMarkerFontSizePx = () => noteListMarkerFontSizePx(noteItem().flags, infuTextStyle().fontSize);

  const blockSize = () => {
    return {
      w: boundsPx().w / sizeBl().w,
      h: boundsPx().h / sizeBl().h
    };
  };

  const attachBoundsPx = (): BoundingBox => {
    return ({
      x: boundsPx().w - ATTACH_AREA_SIZE_PX - 2,
      y: 0,
      w: ATTACH_AREA_SIZE_PX,
      h: ATTACH_AREA_SIZE_PX,
    });
  };
  const attachInsertBarPx = (): BoundingBox => {
    const insertIndex = store.perVe.getMoveOverAttachmentIndex(vePath());
    const attachmentBlockSizePx = props.visualElement.attachmentBlockSizePx ?? blockSize().w;
    // Special case for position 0: align with right edge of parent item
    const xOffset = insertIndex === 0 ? -4 : -2;
    return ({
      x: boundsPx().w - insertIndex * attachmentBlockSizePx + xOffset,
      y: -attachmentBlockSizePx / 2,
      w: 4,
      h: attachmentBlockSizePx,
    });
  };
  const attachCompositeBoundsPx = (): BoundingBox => {
    return ({
      x: 0,
      y: boundsPx().h - 1,
      w: boundsPx().w - 2,
      h: 1,
    });
  };
  const moveOutOfCompositeBox = (): BoundingBox => {
    const documentBox = documentPageMoveOutBoxPxMaybe(props.visualElement);
    if (documentBox != null) { return documentBox; }
    return ({
      x: boundsPx().w
        - COMPOSITE_MOVE_OUT_AREA_SIZE_PX
        - COMPOSITE_MOVE_OUT_AREA_MARGIN_PX
        - COMPOSITE_MOVE_OUT_AREA_ADDITIONAL_RIGHT_MARGIN_PX
        - CONTAINER_IN_COMPOSITE_PADDING_PX,
      y: COMPOSITE_MOVE_OUT_AREA_MARGIN_PX,
      w: COMPOSITE_MOVE_OUT_AREA_SIZE_PX,
      h: boundsPx().h - (COMPOSITE_MOVE_OUT_AREA_MARGIN_PX * 2),
    });
  };

  // Check if this note is currently focused (via focusPath or textEditInfo)
  const isFocused = () => {
    const focusPath = store.history.getFocusPath();
    const textEditInfo = store.overlay.textEditInfo();
    // Focused if: focus path matches this item, OR we're currently editing this item
    return focusPath === vePath() || (textEditInfo != null && textEditInfo.itemPath === vePath());
  };

  const shadowOuterClass = () => {
    if (isPopup()) {
      return `absolute border border-item-border rounded-item shadow-xl blur-md bg-neutral-700 pointer-events-none`;
    }
    if (noteItem().flags & NoteFlags.HideBorder) {
      if (store.perVe.getMouseIsOver(vePath())) {
        return `absolute border border-item-border rounded-item shadow-xl`;
      } else {
        return `absolute border border-transparent rounded-item`;
      }
    }
    return `absolute border border-item-border rounded-item shadow-xl bg-white`;
  };

  const outerClass = () => {
    if (props.visualElement.flags & VisualElementFlags.InsideCompositeOrDoc) {
      return `rounded-item`;
    } else {
      if (noteItem().flags & NoteFlags.HideBorder) {
        if (store.perVe.getMouseIsOver(vePath())) {
          return `border border-item-border rounded-item`;
        } else {
          return `border border-transparent rounded-item`;
        }
      }
      return `border border-item-border rounded-item bg-white ${props.suppressLocalShadow ? "" : "hover:shadow-md"}`;
    }
  };

  const beforeInputListener = (ev: InputEvent) => {
    edit_beforeInputHandler(store, ev);
  }

  const inputListener = (ev: InputEvent) => {
    ev.stopPropagation();
    edit_inputListener(store, ev);
  }

  const parentChainAcceptsManualChildAdd = (parentId: string | null): boolean => {
    let current = parentId != null ? itemState.get(parentId) : null;
    while (current != null) {
      if (isPage(current)) {
        const page = asPageItem(current);
        return page.clientOnly !== true && itemCanAcceptManualChildren(page);
      }
      current = current.parentId != null ? itemState.get(current.parentId) : null;
    }
    return true;
  }

  const keyDownHandler = (ev: KeyboardEvent) => {
    if (!isTextEditTarget()) { return; }
    switch (ev.key) {
      case "Enter":
        if (isInCompositeOrDocument()) {
          edit_keyDownHandler(store, props.visualElement, ev);
          return;
        }
        ev.preventDefault();
        ev.stopPropagation();
        enterKeyHandler();
        return;
      case "Escape":
        ev.preventDefault();
        ev.stopPropagation();
        commitActiveTextEdit(store, true, "note-escape-exit-edit");
        return;
    }
  }

  const enterKeyHandler = () => {
    if (store.user.getUserMaybe() == null || noteItem().ownerId != store.user.getUser().userId) { return; }
    if (!parentChainAcceptsManualChildAdd(props.visualElement.displayItem.parentId)) { return; }

    const ve = props.visualElement;
    const editingDomId = store.overlay.textEditInfo()!.itemPath + ":title";
    const textElement = document.getElementById(editingDomId);
    if (!(textElement instanceof HTMLElement)) { return; }
    const split = prepareNoteParagraphSplit(store, textElement);
    if (split == null) { return; }
    const sourceNote = split.note;

    if (ve.flags & VisualElementFlags.InsideTable || props.visualElement.actualLinkItemMaybe != null) {
      console.log("ve.flags & VisualElementFlags.InsideTable || props.visualElement.actualLinkItemMaybe != null")
    } else {
      const token = store.editorHistory.begin([sourceNote.id, sourceNote.parentId], "Split paragraph");
      // Finish the old edit before moving the note into a new composite.
      store.overlay.setTextEditInfo(store.history, null);
      const composite = wrapNoteInNewComposite(store, sourceNote, token);
      sourceNote.title = split.beforeText;
      sourceNote.inlineMarks = split.beforeInlineMarks;
      sourceNote.urls = split.beforeUrls;
      NoteFns.ensureTitleUrl(sourceNote);

      const ordering = itemState.newOrderingDirectlyAfterChild(composite.id, sourceNote.id);
      const note = NoteFns.create(sourceNote.ownerId, composite.id, RelationshipToParent.Child, split.afterText, ordering);
      note.flags = split.continuationFlags;
      note.inlineMarks = split.afterInlineMarks;
      note.urls = split.afterUrls;
      NoteFns.ensureTitleUrl(note);
      store.editorHistory.include(token, note.id);
      itemState.add(note);
      store.textEdit.saveParagraphEdit({ add: [composite, note], update: sourceNote });

      arrangeNow(store, "note-enter-create-composite");
      const notePath = editNoteInNewComposite(store, ve, composite.id, note.id, 0);
      store.editorHistory.commit(token, historyCaret({ itemPath: notePath, itemType: ItemType.Note }, 0));
    }
  }

  const infuTextStyle = () => getTextStyleForNote(noteItem().flags);

  const showMoveOutOfCompositeArea = () => shouldShowMoveOutHandle(store, props.visualElement);

  const isInCompositeOrDocument = () =>
    (props.visualElement.flags & VisualElementFlags.InsideCompositeOrDoc) != 0;

  const isInDocumentPage = () => {
    if (isInDocumentFlow()) { return true; }
    const seenParentIds = new Set<string>();
    let parentId: string | null = noteItem().parentId;
    while (parentId != null && !seenParentIds.has(parentId)) {
      seenParentIds.add(parentId);
      const parentItem = itemState.get(parentId);
      if (parentItem == null) { return false; }
      // Match the input handler: document selection stops at the nearest page.
      if (isPage(parentItem)) {
        return asPageItem(parentItem).arrangeAlgorithm == ArrangeAlgorithm.Document;
      }
      parentId = parentItem.parentId;
    }
    return false;
  };

  const isSelectableReadOnlyDocumentText = () =>
    isInDocumentPage() && !canEdit() && !isInsideTranslucentPage(props.visualElement);

  const readOnlyDocumentSelectableTextStyle = () =>
    isSelectableReadOnlyDocumentText()
      ? `pointer-events: auto; user-select: text; -webkit-user-select: text; `
      : "";

  const documentTextBottomSelectionGuardHeightPx = () => {
    if (!isInDocumentPage()) { return 0; }
    const visualLineHeightPx = titleLineHeightPx() * textBlockScale();
    const visualFontSizePx = infuTextStyle().fontSize * textBlockScale();
    const visualTextTopPx = textTopPx();
    const visualTextLineBoxBottomPx = visualTextTopPx + sizeBl().h * visualLineHeightPx;
    const bottomSlackPx = Math.max(0, boundsPx().h - visualTextLineBoxBottomPx);
    return Math.max(2, (visualLineHeightPx - visualFontSizePx) / 2 + bottomSlackPx);
  };

  const isTextEditTarget = () =>
    store.overlay.textEditInfo()?.itemPath == vePath();

  // A fixed height note doesn't grow to fit its text, so the text scrolls within it, like a table's rows (other notes
  // let edited text overflow briefly, until the next arrange grows them). It scrolls the same way as a table: no
  // scrollbar styling, and the page takes over at either end. At rest it shows "…" instead, as a marker of hidden
  // text, which a table doesn't have. line-clamp, which draws the "…", hides the lines below it, so a clamped note
  // can't scroll. The clamp is dropped while the mouse is over the note (so the wheel scrolls it natively), while it
  // is edited, and while it is scrolled down, where the scrolled text shows there's more and a "…" would be false.
  const isFixedHeight = () =>
    !!(noteItem().flags & NoteFlags.ExplicitHeight) && !isInCompositeOrDocument();
  const scrollYPos = () => store.perItem.getNoteScrollYPos(VeFns.veidFromVe(props.visualElement));
  const scrollsText = () =>
    isFixedHeight() && (isTextEditTarget() || store.perVe.getMouseIsOver(vePath()) || scrollYPos() > 0);
  const scrollsWhileEditing = () => isTextEditTarget() && isFixedHeight();

  // As with a table, the scroll position is kept in the store, in lines, and put back on the DOM, so it survives
  // re-rendering, resizing and switching between viewing and editing.
  let textClipDiv: HTMLDivElement | undefined;
  const scrollLineHeightPx = () => titleLineHeightPx() * textBlockScale();
  const textScrollHandler = () => {
    if (textClipDiv == null || !scrollsText()) { return; }
    const lineHeightPx = scrollLineHeightPx();
    if (Math.abs(textClipDiv.scrollTop - scrollYPos() * lineHeightPx) > 0.5) {
      store.perItem.setNoteScrollYPos(VeFns.veidFromVe(props.visualElement), textClipDiv.scrollTop / lineHeightPx);
    }
  };
  createEffect(() => {
    if (!scrollsText() || textClipDiv == null) { return; }
    const scrollTopPx = scrollYPos() * scrollLineHeightPx();
    if (Math.abs(textClipDiv.scrollTop - scrollTopPx) > 0.5) {
      textClipDiv.scrollTop = scrollTopPx;
    }
  });

  const renderedTitle = () => noteItem().title;

  const renderedInlineMarks = () => noteItem().inlineMarks;

  const renderedUrls = () => noteItem().urls;
  const promptSkills = () => noteItem().clientOnly && renderedTitle().includes("/") &&
    renderedUrls().length == 0 && !isInsideTranslucentPage(props.visualElement)
    ? chatPromptSkills(store, noteItem().parentId) : null;

  const renderListMarkerMaybe = () =>
    <Show when={hasListMarker()}>
      <span class={`absolute pointer-events-none${infuTextStyle().isCode ? ' font-mono' : ''}`}
        data-list-marker={listMarkerText()}
        style={`left: ${textLeftPx() + listMarkerLeftPx() * textBlockScale()}px; ` +
          `top: ${textTopPx()}px; ` +
          `width: ${listMarkerWidthPx()}px; ` +
          `line-height: ${titleLineHeightPx()}px; ` +
          `transform: scale(${textBlockScale()}); transform-origin: top left; ` +
          `font-size: ${listMarkerFontSizePx()}px; ` +
          `${noteHasNumbered(noteItem().flags) ? 'text-align: right; padding-right: 6px; box-sizing: border-box; ' : ''}` +
          `${infuTextStyle().isBold ? ' font-weight: bold; ' : ""}; `}>
        {/* Generated content (::before), not text: a selection across list items doesn't highlight or include the
            marker. user-select: none doesn't do that inside the contenteditable page body of a document. */}
      </span>
    </Show>;

  const renderShadowMaybe = () =>
    <Show when={!props.suppressLocalShadow &&
      !(props.visualElement.flags & VisualElementFlags.InsideCompositeOrDoc) &&
      !(props.visualElement.flags & VisualElementFlags.DockItem)}>
      <div class={`${shadowOuterClass()}`}
        style={`left: 0px; top: 0px; width: ${boundsPx().w}px; height: ${boundsPx().h}px; z-index: 0;`} />
    </Show>;

  const renderFocusRingMaybe = () =>
    <Show when={isFocused() && shouldShowFocusRingForVisualElement(store, () => props.visualElement)}>
      <div class="absolute pointer-events-none rounded-item"
        style={`left: 0px; top: 0px; width: ${boundsPx().w}px; height: ${boundsPx().h}px; ` +
          `box-shadow: ${FOCUS_RING_BOX_SHADOW}; z-index: 2;`} />
    </Show>;

  const renderTitle = (editing: boolean) => {
    const element =
    <span id={VeFns.veToPath(props.visualElement) + ":title"}
      class={`block${infuTextStyle().isCode ? ' font-mono' : ''} ${infuTextStyle().alignClass} ` +
        `${editing || isSelectableReadOnlyDocumentText() ? ' select-text cursor-text' : ''}`}
      style={`position: absolute; ` +
        `left: ${textLeftPx()}px; ` +
        `top: ${textTopPx()}px; ` +
        `width: ${naturalWidthPx()}px; ` +
        `line-height: ${titleLineHeightPx()}px; ` +
        `transform: scale(${textBlockScale()}); transform-origin: top left; ` +
        `font-size: ${infuTextStyle().fontSize}px; ` +
        `overflow-wrap: break-word; white-space: pre-wrap; ` +
        `box-sizing: border-box; padding-left: ${titlePaddingLeftPx()}px; ` +
        `text-indent: ${titleTextIndentPx()}px; ` +
        `${scrollsText() ? `padding-bottom: ${NOTE_PADDING_PX}px; ` : ""}` +
        `${infuTextStyle().isBold ? ' font-weight: bold; ' : ""}; ` +
        `outline: 0px solid transparent; ` +
        (editing
          ? `user-select: text; -webkit-user-select: text; `
          : isSelectableReadOnlyDocumentText()
            ? readOnlyDocumentSelectableTextStyle()
            : scrollsText()
              ? ""
              : `display: -webkit-box; -webkit-box-orient: vertical; -webkit-line-clamp: ${lineClamp()}; overflow: hidden; text-overflow: ellipsis; `)}
      contentEditable={canEdit() && editing ? "plaintext-only" : undefined}
      data-note-editor={editing ? "" : undefined}
      spellcheck={canEdit() && editing}
      onKeyDown={keyDownHandler}
      onBeforeInput={beforeInputListener}
      onInput={inputListener}>
      {!editing && <Show when={promptSkills()} fallback={<NoteInlineText
        text={renderedTitle()}
        inlineMarks={renderedInlineMarks()}
        urls={renderedUrls()}
        linksEnabled={!isInsideTranslucentPage(props.visualElement)}
        inactiveLinksStyled={isInsideTranslucentPage(props.visualElement)} />}>
        {skills => <ChatSkillText text={renderedTitle()} skills={skills()} />}
      </Show>}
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

  const renderDetailed = () =>
    <>
      <div class={`absolute inset-0 rounded-item ${isTextEditTarget() && !scrollsWhileEditing() ? "overflow-visible" : "overflow-hidden"}`}>
        <Show when={(props.visualElement.flags & VisualElementFlags.FindHighlighted) || (props.visualElement.flags & VisualElementFlags.SelectionHighlighted)}>
          <div class="absolute pointer-events-none rounded-item"
            style={`left: 0px; top: 0px; ` +
              `width: ${boundsPx().w}px; height: ${boundsPx().h}px; ` +
              `${highlightStyle(props.visualElement.flags)}` +
              `z-index: ${Z_INDEX_LOCAL_HIGHLIGHT};`} />
        </Show>
        <Show when={shouldRenderIcon()}>
          <div class="absolute rounded-item pointer-events-none"
            style={`left: ${popupIconBoundsPx().x}px; top: ${popupIconBoundsPx().y}px; ` +
              `width: ${popupIconBoundsPx().w}px; height: ${popupIconBoundsPx().h}px; ` +
              `background-color: ${store.perVe.getMouseIsOverOpenPopup(vePath()) ? '#0044ff0a' : 'transparent'}; ` +
              `border: 1px solid ${store.perVe.getMouseIsOverOpenPopup(vePath()) ? '#cbd5e1' : 'transparent'}; ` +
              `z-index: ${Z_INDEX_LOCAL_HIGHLIGHT}; transition: background-color 0.1s, border-color 0.1s;`} />
          <div class="absolute text-center pointer-events-none"
            style={`left: 0px; top: ${popupIconTopPx()}px; ` +
              `width: ${popupIconSizePx().w / popupIconScale()}px; height: ${popupIconSizePx().h / popupIconScale()}px; ` +
              `transform: scale(${popupIconScale()}); transform-origin: top left; ` +
              `z-index: ${Z_INDEX_LOCAL_HIGHLIGHT};`}>
            <NoteIconGlyph note={noteItem} iconContext={iconContext} highPriority={isPopup} />
          </div>
        </Show>
        {/* Always present (not toggled with Show) so turning on fixed height mid-edit doesn't recreate the
            editor, and so its scroll position carries over between viewing and editing. It has the same bounds as
            its parent, so it doesn't move the text when it isn't scrolling. mouse_down uses data-edit-clip to ignore
            clicks on the scrolled out parts of the editor. */}
        <div ref={textClipDiv} class="absolute inset-0"
          data-edit-clip={scrollsWhileEditing() ? "" : undefined}
          style={scrollsText() ? `overflow-y: auto; overflow-x: hidden;` : ""}
          onScroll={textScrollHandler}>
          {renderListMarkerMaybe()}
          <Show when={isTextEditTarget()} fallback={renderTitle(false)}>
            {renderTitle(true)}
          </Show>
        </div>
        <Show when={isInDocumentPage()}>
          <div
            aria-hidden="true"
            contentEditable={false}
            class="absolute select-none"
            style={`left: 0px; top: ${boundsPx().h - documentTextBottomSelectionGuardHeightPx()}px; ` +
              `width: ${boundsPx().w}px; height: ${documentTextBottomSelectionGuardHeightPx()}px; ` +
              `z-index: ${Z_INDEX_LOCAL_HIGHLIGHT - 1}; pointer-events: auto; ` +
              `cursor: ${isTextEditTarget() || isSelectableReadOnlyDocumentText() ? "text" : "default"}; ` +
              `user-select: none; -webkit-user-select: none;`} />
        </Show>
      </div>
      <For each={VesCache.render.getAttachments(VeFns.veToPath(props.visualElement))()}>{attachment =>
        <VisualElement_Desktop visualElement={attachment.get()} suppressLocalShadow={props.suppressLocalShadow} />
      }</For>
      <AttachmentsOverflowMarker visualElement={props.visualElement} />
      <Show when={showMoveOutOfCompositeArea()}>
        <CompositeMoveOutHandle boundsPx={moveOutOfCompositeBox()} active={store.perVe.getMouseIsOverCompositeMoveOut(vePath())} vePath={vePath()} />
      </Show>
      <Show when={linkHasTriangle(props.visualElement.linkItemMaybe) &&
        (!(noteItem().flags & NoteFlags.HideBorder) || store.perVe.getMouseIsOver(vePath())) &&
        !(isPopup() && (props.visualElement.actualLinkItemMaybe == null)) &&
        showTriangleDetail()}>
        <InfuLinkTriangle visualElement={props.visualElement} />
      </Show>
      <Show when={!isInCompositeOrDocument() &&
        showTriangleDetail() &&
        (!(noteItem().flags & NoteFlags.HideBorder) || store.perVe.getMouseIsOver(vePath()))}>
        <InfuResizeTriangle />
      </Show>
      <Show when={store.perVe.getMovingItemIsOverAttach(vePath()) &&
        store.perVe.getMoveOverAttachmentIndex(vePath()) >= 0}>
        <div class={`absolute bg-black`}
          style={`left: ${attachInsertBarPx().x}px; top: ${attachInsertBarPx().y}px; ` +
            `width: ${attachInsertBarPx().w}px; height: ${attachInsertBarPx().h}px;`} />
      </Show>
      <Show when={store.perVe.getMovingItemIsOverAttachComposite(vePath())}>
        <div class={`absolute border border-black`}
          style={`left: ${attachCompositeBoundsPx().x}px; top: ${attachCompositeBoundsPx().y}px; width: ${attachCompositeBoundsPx().w}px; height: ${attachCompositeBoundsPx().h}px;`} />
      </Show>
    </>;

  return (
    <div class={positionClass()}
      style={`left: ${boundsPx().x}px; top: ${boundsPx().y + ((props.visualElement.flags & VisualElementFlags.Fixed) ? store.topToolbarHeightPx() : 0)}px; width: ${boundsPx().w}px; height: ${boundsPx().h}px; ` +
        `${desktopStackRootStyle(props.visualElement)}`}>
      {renderShadowMaybe()}
      <div class={`absolute ${outerClass()}`}
        style={`left: 0px; top: 0px; width: ${boundsPx().w}px; height: ${boundsPx().h}px; z-index: 1; ` +
          `${!(props.visualElement.flags & VisualElementFlags.Detailed) ? `background-color: ${OUTLINE_COLOR}; ` : ''}`}>
        <Show when={props.visualElement.flags & VisualElementFlags.Detailed}>
          {renderDetailed()}
        </Show>
      </div>
      {renderFocusRingMaybe()}
      <Show when={store.perVe.getAutoMovedIntoView(vePath())}>
        <div class="absolute pointer-events-none rounded-item"
          style={autoMovedIntoViewWarningStyle(boundsPx().w, boundsPx().h)} />
      </Show>
    </div>
  );
}
