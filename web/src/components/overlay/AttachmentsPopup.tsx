/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { Component, createMemo, createSignal, For, onCleanup, onMount, Show } from "solid-js";
import { LINE_HEIGHT_PX } from "../../constants";
import {
  addAttachmentNote, attachmentHolder, attachmentIds, attachmentTables, canChangeAttachment, canChangeAttachments,
  dropProblem, fieldConflict, fieldPreview, loadNestedAttachments, moveAttachment, renameAttachment, reorderAttachment,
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
import { attachmentDropTarget } from "../../upload";
import { desktopPxFromMouseEvent } from "../../util/geometry";
import { DIALOG_INPUT_CLASS, DIALOG_NOTE_CLASS, DialogHeader, dialogButtonClass, dialogIconButtonClass,
  FLOATING_DIALOG_SURFACE_CLASS } from "../library/dialogStyle";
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
        aria-label={`Open ${description()} in a new tab`} target="_blank" rel="noopener noreferrer"
        href={`${props.item.origin ?? ""}/${props.item.id}`} />
    </div>
  );
};

interface Edit {
  id: string | null;
  original: string | null;
}

export const AttachmentsPopup: Component = () => {
  const store = useStore();
  const info = store.overlay.attachmentsPopup.get()!;
  let dialog!: HTMLDialogElement;
  let nameInput: HTMLInputElement | undefined;
  const [filtered, setFiltered] = createSignal(!!info.view);
  const [loading, setLoading] = createSignal(true);
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal("");
  const [edit, setEdit] = createSignal<Edit | null>(null);
  const [name, setName] = createSignal("");
  const [text, setText] = createSignal("");
  const [drag, setDrag] = createSignal<{ id: string, x: number, y: number, hint: string } | null>(null);
  const holder = createMemo(() => {
    store.touchToolbarDependency();
    return attachmentHolder(info.holderId);
  }, null, { equals: false });
  const tables = createMemo(() => edit() && holder() ? attachmentTables(holder()!, info.view) : []);
  const ids = createMemo(() => holder() ? attachmentIds(holder()!, filtered() ? info.view : undefined) : []);
  const editable = () => !!holder() && canChangeAttachments(store, holder()!);
  const field = () => fieldName(name()) || null;
  const conflict = () => holder() && fieldConflict(holder()!, field(), edit()?.id ?? undefined);
  const preview = createMemo(() => {
    const draft = edit();
    if (!holder() || !draft || conflict() || (draft.id && field() == draft.original)) { return []; }
    return fieldPreview(holder()!, tables(), draft.id, field(), info.view);
  });

  function close() {
    if (busy()) { return; }
    dialog.close();
    store.overlay.attachmentsPopup.set(null);
  }
  function cancelEdit() {
    setEdit(null);
    setError("");
  }
  function begin(item?: Item) {
    setName(item?.field ?? "");
    setText("");
    setError("");
    setEdit({ id: item?.id ?? null, original: item?.field ?? null });
    queueMicrotask(() => { nameInput?.focus(); nameInput?.select(); });
  }
  async function save(action: () => Promise<void>) {
    if (busy() || !holder()) { return; }
    setError("");
    setBusy(true);
    try {
      await action();
      cancelEdit();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  }
  function submit() {
    const draft = edit();
    if (!draft || conflict()) { return; }
    void save(async () => {
      if (draft.id == null) {
        const id = await addAttachmentNote(store, holder()!, name(), text());
        if (!ids().includes(id)) { setFiltered(false); }
        queueMicrotask(() => document.getElementById("attachment-" + id)?.scrollIntoView({ block: "nearest" }));
      } else {
        const item = itemState.get(draft.id);
        if (!item || item.field != draft.original) { throw new Error("This attachment changed. Reopen the field to edit it."); }
        await renameAttachment(store, holder()!, item, name());
      }
    });
  }

  // Pointer capture lets a drag leave the dialog without starting a second canvas gesture.
  // Nothing moves until release. The hint announces the destination and loss of a field name first.
  function dropAt(ev: PointerEvent) {
    const desktop = desktopPxFromMouseEvent(ev, store);
    const bounds = dialog.getBoundingClientRect();
    if (desktop.y < 0 || ev.clientX < 0 || ev.clientX >= window.innerWidth || ev.clientY >= window.innerHeight ||
      (ev.clientX >= bounds.left && ev.clientX <= bounds.right && ev.clientY >= bounds.top && ev.clientY <= bounds.bottom)) {
      return null;
    }
    return attachmentDropTarget(store, desktop);
  }
  function dragMove(ev: PointerEvent, item: Item) {
    if (drag()?.id != item.id) { return; }
    const target = dropAt(ev);
    const field = target?.cell ? target.cell.kind == "field" ? target.cell.name : null : target?.attachment ? item.field : null;
    const effect = field == item.field ? "" : field ? ` · sets “${field}”` : ` · clears “${item.field}”`;
    const hint = dropProblem(store, item, target) ??
      `${target!.attachment ? "Attach to" : "Move into"} ${label(target!.parent)}${effect}`;
    setDrag({ id: item.id, x: ev.clientX, y: ev.clientY, hint });
  }
  function drop(ev: PointerEvent, item: Item) {
    if (drag()?.id != item.id) { return; }
    setDrag(null);
    const target = dropAt(ev);
    if (target) { void save(() => moveAttachment(store, holder()!, item, target)); }
  }

  onMount(() => {
    dialog.showModal();
    const parent = holder();
    if (!parent) { close(); return; }
    void loadNestedAttachments(store, parent).then(() => setLoading(false), () => {
      setError("Could not load attachments. Close and reopen to try again.");
    });
    const id = info.focusId;
    if (id && ids().includes(id)) {
      document.getElementById("attachment-" + id)?.scrollIntoView({ block: "nearest" });
      const item = itemState.get(id);
      if (item && canChangeAttachment(store, holder()!, item, false)) { begin(item); }
    }
  });
  onCleanup(() => dialog.close());

  return (
    <dialog ref={dialog} aria-label="Attachments" class={`fixed inset-0 m-auto p-0 backdrop:bg-black/20 ${FLOATING_DIALOG_SURFACE_CLASS}`}
      style="width:min(550px, 96vw); max-width:96vw; max-height:90dvh; overflow:visible"
      on:mousedown={ev => ev.stopPropagation()} on:mouseup={ev => ev.stopPropagation()}
      on:mousemove={ev => ev.stopPropagation()} on:dblclick={ev => ev.stopPropagation()}
      on:touchstart={ev => ev.stopPropagation()} on:paste={ev => ev.stopPropagation()}
      on:keydown={ev => {
        ev.stopPropagation();
        if (ev.key != "Escape" || ev.isComposing) { return; }
        ev.preventDefault();
        if (drag()) { setDrag(null); } else if (edit()) { cancelEdit(); } else { close(); }
      }}
      on:cancel={ev => { ev.preventDefault(); close(); }}
      onClick={ev => { if (ev.target === dialog && !drag()) { close(); } }}>
      <div class="flex flex-col max-h-[90dvh] overflow-hidden" classList={{ "opacity-30": !!drag() }}>
        <DialogHeader title="Attachments" onClose={close}
          description={<div class="truncate">{holder() ? label(holder()!) : "This item is no longer available."}</div>} />
        <div class="flex flex-wrap items-center gap-2 px-3 py-2 border-b border-chrome-line">
          <span class="text-xs text-neutral-600 grow" aria-live="polite">
            {ids().length} {filtered() ? "outside the visible columns" : ids().length == 1 ? "attachment" : "attachments"}
          </span>
          <Show when={info.view}>
            <button type="button" class={dialogButtonClass()} disabled={busy() || !!edit()}
              onClick={() => setFiltered(!filtered())}>{filtered() ? "Show all" : "Show extras"}</button>
          </Show>
          <Show when={editable()}>
            <button type="button" class={dialogButtonClass()} disabled={busy() || !!edit() || loading()}
              onClick={() => begin()}><i class="bi-plus" /> Add note</button>
          </Show>
        </div>
        <div class="overflow-y-auto overscroll-contain min-h-0 px-3 py-1">
          <Show when={ids().length} fallback={<p class="text-center text-xs py-5 text-neutral-500">
            {loading() ? (error() ? "" : "Loading…") : filtered() ? "No extra attachments in this view." : "No attachments yet."}</p>}>
            <div class="flex gap-2 text-[11px] text-neutral-500 py-1">
              <span class="w-[35%]">Field</span><span>Value</span>
            </div>
            <For each={ids()}>{(id, index) => {
              const item = () => { holder(); return itemState.get(id)!; };
              const movable = () => canChangeAttachment(store, holder()!, item(), true);
              const disabled = () => busy() || !!edit();
              const reorder = (delta: number) => void save(() =>
                reorderAttachment(store, holder()!, item(), ids()[index() + delta], delta > 0));
              return (
                <div class="flex items-center gap-2 py-1 border-t border-chrome-line" id={"attachment-" + id}
                  classList={{ "bg-control-selected": edit()?.id == id }}>
                  <button type="button" class="text-left shrink-0 w-[35%] text-[13px] truncate rounded-control px-1 py-1 enabled:hover:bg-control-hover enabled:cursor-pointer"
                    classList={{ "text-neutral-400": !item().field }}
                    aria-label={`Edit field ${item().field || "Unnamed"} for ${label(item())}`}
                    title={item().field ?? "Name this attachment"}
                    disabled={disabled() || !canChangeAttachment(store, holder()!, item(), false)}
                    onClick={() => begin(item())}>{item().field || "Unnamed"}</button>
                  <AttachmentValue item={item()} />
                  <Show when={movable()}>
                    <div class="flex gap-1 shrink-0">
                      <button type="button" class={dialogIconButtonClass()} disabled={disabled() || index() == 0}
                        title="Move up" aria-label={`Move ${label(item())} up`} onClick={() => reorder(-1)}><i class="bi-chevron-up" /></button>
                      <button type="button" class={dialogIconButtonClass()} disabled={disabled() || index() == ids().length - 1}
                        title="Move down" aria-label={`Move ${label(item())} down`} onClick={() => reorder(1)}><i class="bi-chevron-down" /></button>
                      <button type="button" class={`${dialogIconButtonClass()} touch-none enabled:cursor-grab`} disabled={disabled()}
                        title="Drag onto a page, attachment strip or empty table cell" aria-label={`Drag ${label(item())} out`}
                        on:pointerdown={ev => {
                          if (ev.button != 0 || drag()) { return; }
                          ev.currentTarget.setPointerCapture(ev.pointerId);
                          setDrag({ id, x: ev.clientX, y: ev.clientY, hint: "Drag outside the popup to move" });
                        }}
                        on:pointermove={ev => dragMove(ev, item())}
                        on:pointerup={ev => drop(ev, item())}
                        on:lostpointercapture={() => setDrag(null)}><i class="bi-grip-vertical" /></button>
                    </div>
                  </Show>
                </div>
              );
            }}</For>
          </Show>
        </div>
        <Show when={edit()}>{draft =>
          <form class="border-t border-chrome-line p-3 space-y-2 overflow-auto" onSubmit={ev => { ev.preventDefault(); submit(); }}>
            <div class="flex items-center gap-2">
              <label class="text-xs" for="attachment-name">Field</label>
              <input ref={nameInput} id="attachment-name" class={`${DIALOG_INPUT_CLASS} grow min-w-0`} disabled={busy()}
                placeholder="Unnamed" list="attachment-fields" value={name()} onInput={ev => setName(ev.currentTarget.value)} />
              <datalist id="attachment-fields">
                <For each={[...new Set(tables().flatMap(t => t.tableColumns.flatMap(c => c.field ? [c.field] : [])))]}>
                  {field => <option value={field} />}
                </For>
              </datalist>
              <button type="button" class={dialogButtonClass()} disabled={!name() || busy()} onClick={() => setName("")}>Clear</button>
            </div>
            <Show when={draft().id == null}>
              <textarea aria-label="Note text" class={`${DIALOG_INPUT_CLASS} py-1 w-full`} style="height:68px"
                placeholder="Note text" value={text()} disabled={busy()} onInput={ev => setText(ev.currentTarget.value)} />
            </Show>
            <Show when={conflict()}><p class="text-red-700 text-xs" role="alert">{conflict()}</p></Show>
            <For each={preview()}>{line => <p class={DIALOG_NOTE_CLASS}>{line}</p>}</For>
            <div class="flex gap-2 justify-end">
              <button type="button" class={dialogButtonClass()} disabled={busy()} onClick={cancelEdit}>Cancel</button>
              <button type="submit" class={dialogButtonClass(true)} disabled={busy() || !!conflict()}>
                {draft().id == null ? "Add note" : "Save field"}</button>
            </div>
          </form>
        }</Show>
        <Show when={error()}><p class="text-red-700 text-xs px-3 py-2" role="alert">{error()}</p></Show>
        <div class={`border-t border-chrome-line px-3 py-2 ${DIALOG_NOTE_CLASS}`}>
          {busy() ? "Saving…" : editable() ? "Select a field to edit its name. Open a value in a new tab." : "Read-only attachments"}
        </div>
      </div>
      <Show when={drag()}>{d => <div class="fixed pointer-events-none rounded-control bg-neutral-800 text-white text-xs px-2 py-1 shadow-popover"
        style={`max-width:min(320px, 92vw); left:${Math.max(4, Math.min(window.innerWidth - 324, d().x + 10))}px; top:${Math.max(4, d().y - 38)}px;`}>
        {d().hint}
      </div>}</Show>
    </dialog>
  );
};
