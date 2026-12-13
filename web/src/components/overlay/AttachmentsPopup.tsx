/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { Component, createMemo, createSignal, For, onCleanup, onMount, Show } from "solid-js";
import { LINE_HEIGHT_PX } from "../../constants";
import {
  attachmentHolder, attachmentIds, attachmentTables, canChangeAttachment,
  fieldConflict, fieldPreview, loadNestedAttachments, renameAttachment,
} from "../../input/attachments";
import { Item } from "../../items/base/item";
import { fieldName } from "../../items/base/table-row";
import { asTitledItem, isTitledItem } from "../../items/base/titled-item";
import { asRatingItem, isRating } from "../../items/rating-item";
import { asWorkItem, isWork, workItemStatusLabel, workItemText } from "../../items/work-item";
import { getVePropertiesForItem } from "../../layout/arrange/util";
import { VeFns, VisualElementFlags } from "../../layout/visual-element";
import { itemState } from "../../store/ItemState";
import { useStore } from "../../store/StoreProvider";
import { EMPTY_UID } from "../../util/uid";
import { DIALOG_INPUT_CLASS, DIALOG_LINK_CLASS, DIALOG_NOTE_CLASS, dialogButtonClass } from "../library/dialogStyle";
import { AttachmentsPopupFrame } from "./AttachmentsPopupFrame";
import { VisualElement_LineItem } from "../VisualElement";

function label(item: Item): string {
  if (isRating(item)) { return `Rating ${asRatingItem(item).rating} out of 5`; }
  if (isWork(item)) { return workItemText(asWorkItem(item)).text; }
  return (isTitledItem(item) && asTitledItem(item).title.trim()) || item.itemType;
}

/** Reuse the actual line renderer. This ephemeral path never enters the scene or item store. */
const AttachmentValue: Component<{ item: Item }> = props => {
  const store = useStore();
  let box!: HTMLDivElement;
  const [width, setWidth] = createSignal(200);
  onMount(() => {
    const observer = new ResizeObserver(() => setWidth(box.clientWidth));
    observer.observe(box);
    onCleanup(() => observer.disconnect());
  });
  const ve = createMemo(() => {
    store.umbrellaVisualElement.get();
    const { displayItem, linkItemMaybe } = getVePropertiesForItem(store, props.item);
    return VeFns.create({
      displayItem, linkItemMaybe, actualLinkItemMaybe: linkItemMaybe,
      parentPath: props.item.parentId + "-" + EMPTY_UID,
      boundsPx: { x: 0, y: 0, w: width(), h: LINE_HEIGHT_PX },
      blockSizePx: { w: LINE_HEIGHT_PX, h: LINE_HEIGHT_PX },
      flags: VisualElementFlags.LineItem | VisualElementFlags.InsideTable | VisualElementFlags.Attachment,
      col: 1, row: 0,
    });
  });
  const description = () => label(ve().displayItem) +
    (isWork(props.item) ? " · " + workItemStatusLabel(asWorkItem(props.item)) : "");
  return (
    <div ref={box} class="relative min-w-0 flex-1 overflow-hidden" style={{ height: LINE_HEIGHT_PX + "px" }}
      title={description()}>
      <div inert class="pointer-events-none"><VisualElement_LineItem visualElement={ve()} /></div>
      <a class="absolute inset-0 focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-focus"
        aria-label={`Open ${description()} in a new tab`} target="_blank" rel="noopener noreferrer" draggable="false"
        href={`${props.item.origin ?? ""}/${props.item.id}`} />
    </div>
  );
};

interface Edit {
  id: string;
  original: string | null;
}

export const AttachmentsPopup: Component = () => {
  const store = useStore();
  const info = store.overlay.attachmentsPopup.get()!;
  let nameInput: HTMLInputElement | undefined;
  const filterName = info.view?.filter == "inline" ? "Unnamed" : "Hidden fields";
  const [filtered, setFiltered] = createSignal(!!info.view);
  const [loading, setLoading] = createSignal(true);
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal("");
  const [edit, setEdit] = createSignal<Edit | null>(null);
  const [name, setName] = createSignal("");
  const holder = createMemo(() => {
    store.touchToolbarDependency();
    return attachmentHolder(info.holderId);
  }, null, { equals: false });
  const tables = createMemo(() => edit() && holder() ? attachmentTables(holder()!, info.view) : []);
  const ids = createMemo(() => holder() ? attachmentIds(holder()!, filtered() ? info.view : undefined) : []);
  const field = () => fieldName(name()) || null;
  const conflict = () => holder() && edit() && fieldConflict(holder()!, field(), edit()!.id);
  const preview = createMemo(() => {
    const draft = edit();
    if (!holder() || !draft || conflict() || field() == draft.original) { return []; }
    return fieldPreview(holder()!, tables(), draft.id, field(), info.view);
  });

  function cancelEdit() {
    setEdit(null);
    setError("");
  }
  function begin(item: Item) {
    setName(item.field ?? "");
    setError("");
    setEdit({ id: item.id, original: item.field ?? null });
    queueMicrotask(() => { nameInput?.focus(); nameInput?.select(); });
  }
  async function submit() {
    const draft = edit();
    const parent = holder();
    if (!draft || !parent || busy() || conflict()) { return; }
    setError("");
    setBusy(true);
    try {
      const item = itemState.get(draft.id);
      if (!item || item.field != draft.original) { throw new Error("This attachment changed. Reopen the field to edit it."); }
      await renameAttachment(store, parent, item, name());
      cancelEdit();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  }

  function onOpen() {
    const parent = holder();
    if (!parent) { store.overlay.attachmentsPopup.set(null); return; }
    void loadNestedAttachments(store, parent).then(() => setLoading(false), () => {
      setError("Could not load attachments. Close and reopen to try again.");
    });
  }

  return (
    <AttachmentsPopupFrame busy={busy()} onOpen={onOpen} onEscape={edit() ? cancelEdit : undefined}>
      <div class="flex flex-col max-h-[inherit] overflow-hidden">
        <div class="overflow-y-auto overscroll-contain min-h-0 px-3 pb-1">
          <Show when={ids().length || info.view}>
            <div class="sticky top-0 z-10 bg-white flex items-center gap-2 text-[11px] text-neutral-500 py-2">
              <span class="w-[35%] px-1">Field</span><span class="grow">Value</span>
              <Show when={info.view}>
                <Show when={filtered()}><span>{filterName}</span></Show>
                <button type="button" class={DIALOG_LINK_CLASS} disabled={busy() || !!edit()}
                  onClick={() => setFiltered(!filtered())}>{filtered() ? "Show all" : filterName}</button>
              </Show>
            </div>
          </Show>
          <Show when={ids().length} fallback={<p class="text-center text-xs py-5 text-neutral-500" role="status">
            {!holder() ? "This item is no longer available." : loading() ? (error() ? "" : "Loading…") :
              !filtered() ? "No attachments yet." : info.view?.filter == "inline" ? "No unnamed attachments." : "No hidden fields."}</p>}>
            <For each={ids()}>{id => {
              const item = () => { holder(); return itemState.get(id)!; };
              return (
                <div class="flex items-center gap-2 py-1 border-t border-chrome-line"
                  classList={{ "bg-control-selected": edit()?.id == id }}>
                  <button type="button" class="text-left shrink-0 w-[35%] text-[13px] truncate rounded-control px-1 py-1 enabled:hover:bg-control-hover enabled:cursor-pointer"
                    classList={{ "text-neutral-400": !item().field }}
                    aria-label={`Edit field ${item().field || "Unnamed"} for ${label(item())}`}
                    title={item().field ?? "Name this attachment"}
                    disabled={busy() || !!edit() || !canChangeAttachment(store, holder()!, item())}
                    onClick={() => begin(item())}>{item().field || "Unnamed"}</button>
                  <AttachmentValue item={item()} />
                </div>
              );
            }}</For>
          </Show>
        </div>
        <Show when={edit()}>
          <form class="border-t border-chrome-line p-3 space-y-2 overflow-auto" onSubmit={ev => { ev.preventDefault(); void submit(); }}>
            <div class="flex items-center gap-2">
              <label class="text-xs" for="attachment-name">Field</label>
              <input ref={nameInput} id="attachment-name" class={`${DIALOG_INPUT_CLASS} grow min-w-0`} disabled={busy()}
                placeholder="Unnamed" list="attachment-fields" value={name()} onInput={ev => setName(ev.currentTarget.value)} />
              <datalist id="attachment-fields">
                <For each={[...new Set(tables().flatMap(t => t.tableColumns.slice(1).map(c => c.name)))]}>
                  {field => <option value={field} />}
                </For>
              </datalist>
              <button type="button" class={dialogButtonClass()} disabled={!name() || busy()} onClick={() => setName("")}>Clear</button>
            </div>
            <Show when={conflict()}><p class="text-red-700 text-xs" role="alert">{conflict()}</p></Show>
            <For each={preview()}>{line => <p class={DIALOG_NOTE_CLASS}>{line}</p>}</For>
            <div class="flex gap-2 justify-end">
              <button type="button" class={dialogButtonClass()} disabled={busy()} onClick={cancelEdit}>Cancel</button>
              <button type="submit" class={dialogButtonClass(true)} disabled={busy() || !!conflict()}>
                {busy() ? "Saving…" : "Save field"}
              </button>
            </div>
          </form>
        </Show>
        <Show when={error()}><p class="text-red-700 text-xs px-3 py-2" role="alert">{error()}</p></Show>
      </div>
    </AttachmentsPopupFrame>
  );
};
