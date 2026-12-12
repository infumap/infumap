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

import { collectionModeActive } from "../items/collection-mode";
import { CollectionMark, collectionMarkable } from "./library/CollectionMark";
import { Component, Match, Show, Switch } from "solid-js";
import { isFile } from "../items/file-item";
import { isText } from "../items/text-item";
import { isImage } from "../items/image-item";
import { isNote } from "../items/note-item";
import { isPage } from "../items/page-item";
import { isRating } from "../items/rating-item";
import { isTable } from "../items/table-item";
import { Note_Desktop } from "./items/Note";
import { Page_Desktop } from "./items/Page";
import { Rating_Desktop } from "./items/Rating";
import { Table_Desktop } from "./items/Table";
import { Image_Desktop } from "./items/Image";
import { File } from "./items/File";
import { Text } from "./items/Text";
import { AttachmentFieldButton } from "./items/HiddenAttachmentsMarker";
import { VisualElement, VisualElementFlags } from "../layout/visual-element";
import { Placeholder_Desktop } from "./items/Placeholder";
import { Page_LineItem } from "./items/Page_LineItem";
import { LineItemOutline, lineItemHasTextOutline } from "./items/LineItemOutline";
import { EMPTY_ITEM, isEmptyItem } from "../items/base/item";
import { isPlaceholder } from "../items/placeholder-item";
import { LinkDefault_Desktop } from "./items/LinkDefault";
import { isLink } from "../items/link-item";
import { isPassword } from "../items/password-item";
import { Password } from "./items/Password";
import { Composite_Desktop } from "./items/Composite";
import { isComposite } from "../items/composite-item";
import { PasswordLineItem } from "./items/Password_LineItem";
import { Placeholder_LineItem } from "./items/Placeholder_LineItem";
import { Rating_LineItem } from "./items/Rating_LineItem";
import { Table_LineItem } from "./items/Table_LineItem";
import { Note_LineItem } from "./items/Note_LineItem";
import { LinkDefault_LineItem } from "./items/LinkDefault_LineItem";
import { Image_LineItem } from "./items/Image_LineItem";
import { FileLineItem } from "./items/File_LineItem";
import { TextLineItem } from "./items/Text_LineItem";
import { Composite_LineItem } from "./items/Composite_LineItem";
import { deferredQueryComponent } from "./deferred";
import { Query_LineItem } from "./items/Query_LineItem";
import { isQueryItem } from "../items/query-item";
import { Divider_Desktop } from "./items/Divider";
import { Divider_LineItem } from "./items/Divider_LineItem";
import { isDivider } from "../items/divider-item";
import { WorkItem_Desktop } from "./items/WorkItem";
import { WorkItem_LineItem } from "./items/WorkItem_LineItem";
import { isWork } from "../items/work-item";
import { TrashLink_Desktop, TrashLink_LineItem } from "./items/TrashLink";
import { isLinkInTrash } from "../items/trash-link";
import { useStore } from "../store/StoreProvider";
import { createHighlightBoundsPxFn, desktopStackRootStyle, highlightStyle } from "./items/helper";
import { Z_INDEX_LOCAL_HIGHLIGHT } from "../constants";


export interface VisualElementProps {
  visualElement: VisualElement,
  suppressLocalShadow?: boolean,
}

const Query_Desktop = deferredQueryComponent((status, props) => (
  <div class="absolute overflow-hidden"
    style={`left: ${props.visualElement.boundsPx.x}px; top: ${props.visualElement.boundsPx.y}px; ` +
      `width: ${props.visualElement.boundsPx.w}px; height: ${props.visualElement.boundsPx.h}px; ` +
      desktopStackRootStyle(props.visualElement)}>
    {status}
  </div>
));

export const VisualElement_Desktop: Component<VisualElementProps> = (props: VisualElementProps) => {
  const store = useStore();
  const isTrashLink = () =>
    !(props.visualElement.flags & (VisualElementFlags.Popup | VisualElementFlags.TopLevelRoot)) &&
    isLinkInTrash(props.visualElement.actualLinkItemMaybe ??
      (props.visualElement.flags & VisualElementFlags.ListPageRoot ? null : props.visualElement.linkItemMaybe),
      store.user.getUserMaybe()?.trashPageId);
  const markable = () => collectionModeActive() && collectionMarkable(props.visualElement) &&
    !isEmptyItem(props.visualElement.displayItem) && !isPlaceholder(props.visualElement.displayItem) && !isTrashLink();
  const item = (
    <Switch fallback={<div>VisualElement_Desktop: unknown display item type: '{props.visualElement.displayItem != null ? props.visualElement.displayItem.itemType : "N/A"}'</div>}>
      <Match when={isEmptyItem(props.visualElement.displayItem)}><></></Match>
      <Match when={isTrashLink()}><TrashLink_Desktop {...props} /></Match>
      <Match when={isLink(props.visualElement.displayItem)}><LinkDefault_Desktop {...props} /></Match>
      <Match when={isPage(props.visualElement.displayItem)}><Page_Desktop {...props} /></Match>
      <Match when={isComposite(props.visualElement.displayItem)}><Composite_Desktop {...props} /></Match>
      <Match when={isNote(props.visualElement.displayItem)}><Note_Desktop {...props} /></Match>
      <Match when={isTable(props.visualElement.displayItem)}><Table_Desktop {...props} /></Match>
      <Match when={isImage(props.visualElement.displayItem)}><Image_Desktop {...props} /></Match>
      <Match when={isFile(props.visualElement.displayItem)}><File {...props} /></Match>
      <Match when={isText(props.visualElement.displayItem)}><Text {...props} /></Match>
      <Match when={isPassword(props.visualElement.displayItem)}><Password {...props} /></Match>
      <Match when={isRating(props.visualElement.displayItem)}><Rating_Desktop {...props} /></Match>
      <Match when={isQueryItem(props.visualElement.displayItem)}><Query_Desktop {...props} /></Match>
      <Match when={isDivider(props.visualElement.displayItem)}><Divider_Desktop {...props} /></Match>
      <Match when={isWork(props.visualElement.displayItem)}><WorkItem_Desktop {...props} /></Match>
      <Match when={isPlaceholder(props.visualElement.displayItem)}><Placeholder_Desktop {...props} /></Match>
    </Switch>
  );
  return (
    <>
      {item}
      <Show when={props.visualElement.flags & VisualElementFlags.Attachment}>
        <AttachmentFieldButton visualElement={props.visualElement} />
      </Show>
      <Show when={markable()}>
        <CollectionMark visualElement={props.visualElement} boundsPx={props.visualElement.boundsPx} lineItem={false} />
      </Show>
    </>
  );
}

export const VisualElement_LineItem: Component<VisualElementProps> = (props: VisualElementProps) => {
  const store = useStore();
  const isTrashLink = () =>
    !(props.visualElement.flags & VisualElementFlags.Popup) &&
    isLinkInTrash(props.visualElement.actualLinkItemMaybe ?? props.visualElement.linkItemMaybe,
      store.user.getUserMaybe()?.trashPageId);
  const lineItem = (
    <Switch fallback={<div>VisualElement_LineItem: unknown display item type '{props.visualElement.displayItem != null ? props.visualElement.displayItem.itemType : "N/A"}'</div>}>
      <Match when={isEmptyItem(props.visualElement.displayItem)}><></></Match>
      <Match when={(props.visualElement.flags & VisualElementFlags.LineItemOutline) && lineItemHasTextOutline(props.visualElement.displayItem)}>
        <LineItemOutline {...props} />
      </Match>
      <Match when={isTrashLink()}><TrashLink_LineItem {...props} /></Match>
      <Match when={isLink(props.visualElement.displayItem)}><LinkDefault_LineItem {...props} /></Match>
      <Match when={isPage(props.visualElement.displayItem)}><Page_LineItem {...props} /></Match>
      <Match when={isTable(props.visualElement.displayItem)}><Table_LineItem {...props} /></Match>
      <Match when={isComposite(props.visualElement.displayItem)}><Composite_LineItem {...props} /></Match>
      <Match when={isNote(props.visualElement.displayItem)}><Note_LineItem {...props} /></Match>
      <Match when={isImage(props.visualElement.displayItem)}><Image_LineItem {...props} /></Match>
      <Match when={isFile(props.visualElement.displayItem)}><FileLineItem {...props} /></Match>
      <Match when={isText(props.visualElement.displayItem)}><TextLineItem {...props} /></Match>
      <Match when={isPassword(props.visualElement.displayItem)}><PasswordLineItem {...props} /></Match>
      <Match when={isRating(props.visualElement.displayItem)}><Rating_LineItem {...props} /></Match>
      <Match when={isQueryItem(props.visualElement.displayItem)}><Query_LineItem {...props} /></Match>
      <Match when={isDivider(props.visualElement.displayItem)}><Divider_LineItem {...props} /></Match>
      <Match when={isWork(props.visualElement.displayItem)}><WorkItem_LineItem {...props} /></Match>
      <Match when={isPlaceholder(props.visualElement.displayItem)}><Placeholder_LineItem {...props} /></Match>
      <Match when={props.visualElement.displayItem == EMPTY_ITEM()}><></></Match> {/* generated only for the hitboxes. */}
    </Switch>
  );
  // Rows selected together (shift + up/down) in a list page or table. A trash link draws its own.
  const selectionHighlightBoundsPx = createHighlightBoundsPxFn(() => props.visualElement);
  return (
    <>
      {lineItem}
      <Show when={collectionModeActive() && collectionMarkable(props.visualElement) && !isTrashLink() &&
        !isEmptyItem(props.visualElement.displayItem) && !isPlaceholder(props.visualElement.displayItem)}>
        <CollectionMark visualElement={props.visualElement} boundsPx={selectionHighlightBoundsPx()} lineItem={true} />
      </Show>
      <Show when={(props.visualElement.flags & VisualElementFlags.SelectionHighlighted) && !isTrashLink()}>
        <div class="absolute pointer-events-none"
          style={`left: ${selectionHighlightBoundsPx().x}px; top: ${selectionHighlightBoundsPx().y}px; ` +
            `width: ${selectionHighlightBoundsPx().w}px; height: ${selectionHighlightBoundsPx().h}px; ` +
            `${highlightStyle(props.visualElement.flags)}` +
            `z-index: ${Z_INDEX_LOCAL_HIGHLIGHT};`} />
      </Show>
    </>
  );
}
