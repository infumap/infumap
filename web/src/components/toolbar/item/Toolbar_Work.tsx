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

import { Component, Show } from "solid-js";
import { itemCanEdit } from "../../../items/base/capabilities-item";
import { asWorkItem, workItemIsPending, workItemStatusLabel } from "../../../items/work-item";
import { requestArrange } from "../../../layout/arrange";
import { server } from "../../../server";
import { useStore } from "../../../store/StoreProvider";
import { InfuIconButton } from "../../library/InfuIconButton";
import { getToolbarFocusItem } from "../toolbarFocus";
import { Toolbar_ItemOrdering } from "./Toolbar_ItemOrdering";
import { Toolbar_InfoAndId } from "./Toolbar_InfoAndId";
import { toolbarInfoDividerRightPx } from "../toolbarDividers";
import { ToolbarPopupType } from "../../../store/StoreProvider_Overlay";
import { ClickState } from "../../../input/state";
import { openWorkItemEditor, WORK_ITEM_EDIT_BUTTON_ID } from "../workItemPopupSize";
import {
  detachWorkItemResult, runStaleWorkItems, workItemCanDetachResult, workItemRunStaleLabel,
} from "../../../items/work-actions";


/** Run or stop the focused work item, and its state: why it failed, if it did. */
export const Toolbar_Work: Component = () => {
  const store = useStore();

  const workItem = () => asWorkItem(getToolbarFocusItem(store));
  const canEdit = () => itemCanEdit(workItem());
  const pending = () => workItemIsPending(workItem());
  const error = () => workItem().workRun?.status == "failed" ? workItem().workRun?.error ?? null : null;

  // The server writes the new status, which container sync brings back within seconds. It is shown at once here,
  // so the button doesn't seem to do nothing meanwhile; sync then replaces it with the server's.
  const run = async () => {
    const item = workItem();
    if (pending()) { return; }
    item.workRun = { ...(item.workRun ?? {}), status: "queued", error: undefined };
    requestArrange(store, "work-item-run");
    try {
      await server.runWorkItems({ ids: [item.id] });
    } catch (e) {
      console.error("Could not run work item:", e);
    }
  };

  const stop = async () => {
    const item = workItem();
    if (!pending()) { return; }
    item.workRun = { ...item.workRun!, status: "failed", error: "Cancelled." };
    requestArrange(store, "work-item-stop");
    try {
      await server.cancelWorkItems({ ids: [item.id] });
    } catch (e) {
      console.error("Could not stop work item:", e);
    }
  };

  let editDiv: HTMLDivElement | undefined;
  const editorOpen = () => store.overlay.toolbarPopupInfoMaybe.get()?.type == ToolbarPopupType.WorkItem;
  const handleEditClick = () => {
    if (editorOpen()) { store.overlay.toolbarPopupInfoMaybe.set(null); return; }
    openWorkItemEditor(store);
  };
  // Lets the button close the dialog it opened, instead of the press outside the dialog closing it first.
  const handleEditDown = () => { ClickState.setButtonClickBoundsPx(editDiv!.getBoundingClientRect()); };

  return (
    <div id="toolbarItemOptionsDiv"
      class="grow-0" style="flex-order: 0">
      <div class="inline-block">
        <Show when={canEdit()}>
          <div ref={editDiv} id={WORK_ITEM_EDIT_BUTTON_ID} class="inline-block ml-[10px] align-middle" onMouseDown={handleEditDown}>
            <InfuIconButton icon="bi-sliders" highlighted={editorOpen()} clickHandler={handleEditClick} title="Edit" />
          </div>
          <div class="inline-block ml-[4px] mr-[4px] align-middle">
            <Show when={pending()} fallback={
              <InfuIconButton icon="bi-play-fill" highlighted={false} clickHandler={run} title="Run" />
            }>
              <InfuIconButton icon="bi-stop-fill" highlighted={false} clickHandler={stop} title="Stop" />
            </Show>
          </div>
          <Show when={workItem().workStale && !pending() && workItemRunStaleLabel(workItem())}>
            {label =>
              <div class="inline-block mr-[4px] align-middle">
                <InfuIconButton icon="bi-arrow-repeat" highlighted={false}
                  clickHandler={() => void runStaleWorkItems(store, workItem())} title={label()} />
              </div>}
          </Show>
          <Show when={workItemCanDetachResult(workItem())}>
            <div class="inline-block mr-[4px] align-middle">
              <InfuIconButton icon="bi-clipboard-check" highlighted={false}
                clickHandler={() => void detachWorkItemResult(store, workItem())}
                title={Array.isArray(workItem().workRun?.result)
                  ? "Replace with its answer, as notes"
                  : "Replace with its answer, as a note"} />
            </div>
          </Show>
        </Show>
        <div class="inline-block align-middle ml-[4px] mr-[8px] text-sm text-neutral-600 max-w-[360px] truncate"
          title={error() ?? undefined}>
          {workItemStatusLabel(workItem())}
          <Show when={error()}>{e => <span class="text-red-700">: {e()}</span>}</Show>
        </div>

        <Toolbar_ItemOrdering />

        {/* spacer line. TODO (LOW): don't use fixed layout for this. */}
        <div class="fixed border-r border-chrome-line" style={`height: 25px; right: ${toolbarInfoDividerRightPx(store)}px; top: 7px;`}></div>

        <Toolbar_InfoAndId infoClass="inline-block pl-[18px]" />
      </div>
    </div>
  );
}
