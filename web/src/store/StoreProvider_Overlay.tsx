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

import { HitInfo } from "../input/hit";
import { VeFns, Veid, VisualElementPath } from "../layout/visual-element";
import { itemState } from "./ItemState";
import { isAnswerOrInAnswer } from "../items/work-item";
import { BoundingBox, Vector } from "../util/geometry";
import { Uid } from "../util/uid";
import { InfuSignal, createInfuSignal } from "../util/signals";
import { HistoryStoreContextModel } from "./StoreProvider_History";


export enum ToolbarPopupType {
  NoteUrl = "url",
  NoteTextStyle = "notetextstyle",
  NoteIndent = "noteindent",
  ItemIcon = "itemicon",
  PageColor = "color",
  PageSize = "size",
  PageGridLayout = "gridlayout",
  PageTableLayout = "tablelayout",
  PageDocumentLayout = "documentlayout",
  PageCatalogLayout = "cataloglayout",
  PageShape = "shape",
  PageJustifiedLayout = "justifiedlayout",
  PageArrangeAlgorithm = "arrangealgorithm",
  ChildSortOrder = "childsortorder",
  PageCalendarDisplayMode = "calendardisplaymode",
  RatingType = "ratingtype",
  TableNumCols = "tablenumcols",
  Info = "info",
  Backlinks = "backlinks",
  Id = "id",
  MoreActions = "moreactions",
  WorkItem = "workitem",
}

export interface AttachmentsPopupInfo {
  holderId: Uid,
  anchorXPx: number,
  /** A row may be displayed through a link, using this view's particular bindings and width. */
  view?: { tableId: Uid, visibleColumns: number, filter: "inline" | "overflow" },
}

export interface ToolbarPopupInfo {
  type: ToolbarPopupType,
  topLeftPx: Vector
}

export interface TextEditInfo {
  itemType: string, // redundant, can be determined via itemPath.
  itemPath: VisualElementPath,
  colNum?: number | null,
  startBl?: number | null,
  endBl?: number | null,
  // A document page that shows its title in the document can also show it in a header (above an embedded
  // interactive page). True when the header is being edited, not the title in the document.
  pageHeaderTitle?: boolean,
}

export interface NoteTextSelectionInfo {
  itemPath: VisualElementPath,
  start: number,
  end: number,
  typingFlags: number,
}

export interface ContextMenuInfo {
  posPx: Vector,
  hitInfo: HitInfo
}

export interface TableColumnContextMenuInfo {
  posPx: Vector,
  tablePath: VisualElementPath,
  colNum: number,
}

export interface EditUserSettingsInfo {
  desktopBoundsPx: BoundingBox,
}

export interface UploadOverlayInfo {
  currentFile: number,
  totalFiles: number,
  currentFileName: string,
}

export interface RemoteLoginInfo {
  host: string,
  linkId: Uid,
  linkPath: string,
}

/** What a gesture that would change an answer was going to do, which Detach then carries on with. */
export type DetachOfferGesture = "edit" | "drop" | "column";

/**
 * A gesture would change a work item's answer, which is read-only: it's offered Detach first (input/answer_detach.ts).
 * Exactly one of accept and cancel is called, once.
 */
export interface DetachOfferInfo {
  workId: Uid,
  gesture: DetachOfferGesture,
  /** The answer's bounds on the desktop, which the offer is shown next to. */
  answerBoundsPx: BoundingBox,
  accept: () => void,
  cancel: () => void,
}

/** What's done first about the work items using a recipe that's dropped into the trash. */
export type RecipeTrashChoice = "detach-all" | "detach-recipe" | "trash";

/**
 * Recipes that work items use were dropped into the trash, where those work items can't use them: the drop is held
 * while what to do about them is offered (input/mouse_up.ts). Exactly one of choose and cancel is called, once.
 */
export interface RecipeTrashOfferInfo {
  recipeIds: Array<Uid>,
  /** How many work items use them, as last sent. */
  instanceCount: number,
  /** Where the drop was let go, in the window. */
  atClientPx: { x: number, y: number },
  choose: (choice: RecipeTrashChoice) => void,
  cancel: () => void,
}

export enum TransientMessageType {
  Error = "error",
  Info = "info"
}

export interface TransientMessage {
  text: string;
  type: TransientMessageType;
}

export interface GroupInspection {
  pageItemId: Uid;
  groupId: Uid;
  ownerId: string;
}

export interface OverlayStoreContextModel {
  // Desktop overlays. TODO (MEDIUM): move all these to Main.
  editUserSettingsInfo: InfuSignal<EditUserSettingsInfo | null>,
  contextMenuInfo: InfuSignal<ContextMenuInfo | null>,
  tableColumnContextMenuInfo: InfuSignal<TableColumnContextMenuInfo | null>,
  selectionMarqueePx: InfuSignal<BoundingBox | null>,
  /** A text file item awaiting a paste that the user tried to type into. Shown only while it is still being edited. */
  pasteTextHintPath: InfuSignal<VisualElementPath | null>,
  selectedVeids: InfuSignal<Array<Veid>>,
  /**
   * The container a marquee selection was made in. selectedVeids alone can't say which rendering of an item was
   * selected when the same page is shown twice (e.g. a translucent dock page that is also open as a popup).
   */
  selectionRootPath: InfuSignal<VisualElementPath | null>,
  hoveredGroup: InfuSignal<GroupInspection | null>,
  focusedGroup: InfuSignal<GroupInspection | null>,
  /** A group shown after navigating to it, cleared after a few seconds. */
  highlightedGroup: InfuSignal<GroupInspection | null>,

  // Main overlays
  attachmentsPopup: InfuSignal<AttachmentsPopupInfo | null>,
  toolbarPopupInfoMaybe: InfuSignal<ToolbarPopupInfo | null>,
  toolbarTransientMessage: InfuSignal<TransientMessage | null>,
  networkOverlayVisible: InfuSignal<boolean>,
  helpOverlayVisible: InfuSignal<boolean>,
  autoFocusSearchInput: InfuSignal<boolean>,
  autoFocusChatInput: InfuSignal<boolean>,
  /**
   * The query item whose search should be discarded, as by its X button, when it next shows as the Queries page's
   * main item. The X also resets state local to the Query component, so the component does the discard.
   */
  discardQuerySearchRequest: InfuSignal<Uid | null>,
  findOverlayVisible: InfuSignal<boolean>,
  uploadOverlayInfo: InfuSignal<UploadOverlayInfo | null>,
  remoteLoginInfo: InfuSignal<RemoteLoginInfo | null>,
  emptyTrashInProgress: InfuSignal<boolean>,
  detachOfferInfo: InfuSignal<DetachOfferInfo | null>,
  recipeTrashOfferInfo: InfuSignal<RecipeTrashOfferInfo | null>,

  textEditInfo: () => TextEditInfo | null,
  setTextEditInfo: (historyStore: HistoryStoreContextModel, info: TextEditInfo | null, preserveFocus?: boolean) => void,
  noteTextSelectionInfo: InfuSignal<NoteTextSelectionInfo | null>,

  isPanicked: InfuSignal<boolean>,

  clear: () => void,

  anOverlayIsVisible: () => boolean,
}


export function makeOverlayStore(onTextEditChange: (info: TextEditInfo | null) => void): OverlayStoreContextModel {
  const textEditInfo_ = createInfuSignal<TextEditInfo | null>(null);
  const noteTextSelectionInfo = createInfuSignal<NoteTextSelectionInfo | null>(null);

  const editUserSettingsInfo = createInfuSignal<EditUserSettingsInfo | null>(null);
  const contextMenuInfo = createInfuSignal<ContextMenuInfo | null>(null);
  const tableColumnContextMenuInfo = createInfuSignal<TableColumnContextMenuInfo | null>(null);
  const selectionMarqueePx = createInfuSignal<BoundingBox | null>(null);
  const pasteTextHintPath = createInfuSignal<VisualElementPath | null>(null);
  const selectedVeids = createInfuSignal<Array<Veid>>([]);
  const selectionRootPath = createInfuSignal<VisualElementPath | null>(null);
  const hoveredGroup = createInfuSignal<GroupInspection | null>(null);
  const focusedGroup = createInfuSignal<GroupInspection | null>(null);
  const highlightedGroup = createInfuSignal<GroupInspection | null>(null);

  const attachmentsPopup = createInfuSignal<AttachmentsPopupInfo | null>(null);
  const toolbarPopupInfoMaybe = createInfuSignal<ToolbarPopupInfo | null>(null);
  const toolbarTransientMessage = createInfuSignal<TransientMessage | null>(null);
  const autoFocusSearchInput = createInfuSignal<boolean>(false);
  const autoFocusChatInput = createInfuSignal<boolean>(false);
  const discardQuerySearchRequest = createInfuSignal<Uid | null>(null);
  const networkOverlayVisible = createInfuSignal<boolean>(false);
  const helpOverlayVisible = createInfuSignal<boolean>(false);
  const findOverlayVisible = createInfuSignal<boolean>(false);
  const uploadOverlayInfo = createInfuSignal<UploadOverlayInfo | null>(null);
  const remoteLoginInfo = createInfuSignal<RemoteLoginInfo | null>(null);
  const emptyTrashInProgress = createInfuSignal<boolean>(false);
  const detachOfferInfo = createInfuSignal<DetachOfferInfo | null>(null);
  const recipeTrashOfferInfo = createInfuSignal<RecipeTrashOfferInfo | null>(null);

  function clear() {
    onTextEditChange(null);
    textEditInfo_.set(null);
    noteTextSelectionInfo.set(null);
    attachmentsPopup.set(null);
    toolbarPopupInfoMaybe.set(null);
    toolbarTransientMessage.set(null);
    editUserSettingsInfo.set(null);
    contextMenuInfo.set(null);
    tableColumnContextMenuInfo.set(null);
    selectionMarqueePx.set(null);
    pasteTextHintPath.set(null);
    selectedVeids.set([]);
    selectionRootPath.set(null);
    hoveredGroup.set(null);
    focusedGroup.set(null);
    highlightedGroup.set(null);
    autoFocusSearchInput.set(false);
    autoFocusChatInput.set(false);
    discardQuerySearchRequest.set(null);
    findOverlayVisible.set(false);
    helpOverlayVisible.set(false);
    uploadOverlayInfo.set(null);
    remoteLoginInfo.set(null);
    emptyTrashInProgress.set(false);
    // Cancelled, not dropped: a drop waiting on it is put back.
    const detachOffer = detachOfferInfo.get();
    detachOfferInfo.set(null);
    detachOffer?.cancel();
    const recipeTrashOffer = recipeTrashOfferInfo.get();
    recipeTrashOfferInfo.set(null);
    recipeTrashOffer?.cancel();
  }

  function anOverlayIsVisible(): boolean {
    return (
      textEditInfo_.get() != null ||
      findOverlayVisible.get() ||
      helpOverlayVisible.get() ||
      editUserSettingsInfo.get() != null ||
      contextMenuInfo.get() != null ||
      tableColumnContextMenuInfo.get() != null ||
      attachmentsPopup.get() != null ||
      toolbarPopupInfoMaybe.get() != null ||
      // networkOverlayVisible.get() ||  // Allow keyboard navigation when network status is visible
      uploadOverlayInfo.get() != null ||
      remoteLoginInfo.get() != null ||
      emptyTrashInProgress.get() ||
      detachOfferInfo.get() != null ||
      recipeTrashOfferInfo.get() != null
    );
  }

  const textEditInfo = (): TextEditInfo | null => textEditInfo_.get();

  const setTextEditInfo = (historyStore: HistoryStoreContextModel, info: TextEditInfo | null, preserveFocus?: boolean) => {
    // Caret restoration can also start an editor. Field names change only through the column menu.
    if (info?.colNum != null && info.colNum > 0) { return; }
    // An answer is read-only (isAnswerOrInAnswer). Hits on one already lose their edit hitboxes, but some gestures start
    // an edit from the item under the pointer or the focused item, not from a hitbox (a press on a document note, for
    // one), and there are many of them: every one ends here, so the answer is focused instead of edited.
    if (info != null && isAnswerOrInAnswer(itemState.get(VeFns.itemIdFromPath(info.itemPath)))) {
      onTextEditChange(null);
      historyStore.setFocus(info.itemPath);
      noteTextSelectionInfo.set(null);
      textEditInfo_.set(null);
      return;
    }
    // Flush the previous editor while its DOM and item path are still available.
    onTextEditChange(info);
    if (info == null) {
      if (preserveFocus && textEditInfo_.get() != null && itemState.get(VeFns.itemIdFromPath(textEditInfo_.get()!.itemPath)) != null) {
        // Keep focus on the item that was being edited
        historyStore.setFocus(textEditInfo_.get()!.itemPath);
      } else if (historyStore.currentPopupSpec()) {
        historyStore.setFocus(historyStore.currentPopupSpec()!.vePath!);
      } else {
        historyStore.setFocus(historyStore.currentPagePath()!);
      }
    }
    else {
      historyStore.setFocus(info.itemPath);
    }
    if (info == null || info.itemType != "note") {
      noteTextSelectionInfo.set(null);
    }
    textEditInfo_.set(info);
  }

  return ({
    textEditInfo,
    setTextEditInfo,
    noteTextSelectionInfo,

    editUserSettingsInfo,
    contextMenuInfo,
    tableColumnContextMenuInfo,
    selectionMarqueePx,
    pasteTextHintPath,
    selectedVeids,
    selectionRootPath,
    hoveredGroup,
    focusedGroup,
    highlightedGroup,

    isPanicked: createInfuSignal<boolean>(false),

    attachmentsPopup,
    toolbarPopupInfoMaybe,
    toolbarTransientMessage,
    autoFocusSearchInput,
    autoFocusChatInput,
    discardQuerySearchRequest,
    networkOverlayVisible,
    helpOverlayVisible,
    findOverlayVisible,
    uploadOverlayInfo,
    remoteLoginInfo,
    emptyTrashInProgress,
    detachOfferInfo,
    recipeTrashOfferInfo,

    clear,
    anOverlayIsVisible,
  });
}
