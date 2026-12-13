/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { Component, createMemo, createSignal, For, onCleanup, onMount, Show } from "solid-js";
import { LINE_HEIGHT_PX } from "../../constants";
import {
  attachmentHolder, attachmentPopupRows, canChangeAttachment, fieldConflict,
  loadNestedAttachments, renameAttachment, workInputWarnings,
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
import { DIALOG_INPUT_CLASS, DIALOG_LINK_CLASS, DIALOG_NOTE_CLASS } from "../library/dialogStyle";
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
    <div ref={box} class="relative min-w-0 flex-1 overflow-hidden" style={{ height: LINE_HEIGHT_PX + "px" }}>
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
  const [unnamedOnly, setUnnamedOnly] = createSignal(!!info.unnamedOnly);
  const [loading, setLoading] = createSignal(true);
  const [saving, setSaving] = createSignal<Promise<void> | null>(null);
  const [error, setError] = createSignal("");
  const [edit, setEdit] = createSignal<Edit | null>(null);
  const [name, setName] = createSignal("");
  const holder = createMemo(() => {
    store.touchToolbarDependency();
    return attachmentHolder(info.holderId);
  }, null, { equals: false });
  const rows = createMemo(() => attachmentPopupRows(holder(), info.view));
  const ids = () => unnamedOnly() ? rows().inline : rows().ids;
  const field = () => fieldName(name()) || null;
  const conflict = () => holder() && edit() && fieldConflict(holder()!, field(), edit()!.id);
  const warnings = createMemo(() => {
    const draft = edit();
    if (!holder() || !draft?.original || conflict()) { return []; }
    return workInputWarnings(holder()!, draft.original, field());
  });

  function endEdit() {
    setEdit(null);
    setError("");
  }

  function begin(item: Item) {
    setName(item.field ?? "");
    setError("");
    setEdit({ id: item.id, original: item.field ?? null });
    queueMicrotask(() => { nameInput?.focus(); nameInput?.select(); });
  }

  function save() {
    if (saving()) { return saving(); }
    const draft = edit();
    const parent = holder();
    if (!draft || !parent || conflict()) { return; }
    if (field() == draft.original) { endEdit(); return; }
    const item = itemState.get(draft.id);
    if (!item || item.field != draft.original) {
      setError("This attachment changed. Reopen the field to edit it.");
      return;
    }
    setError("");
    setSaving(renameAttachment(store, parent, item, name())
      .then(endEdit, e => { setError(e instanceof Error ? e.message : String(e)); })
      .finally(() => setSaving(null)));
    return saving();
  }

  // A click can blur the input and request another action while the same save is in flight.
  async function afterEdit(action: () => void) {
    if (edit()) {
      await save();
      if (edit()) { nameInput?.focus(); return; }
    }
    action();
  }

  function onOpen() {
    const parent = holder();
    if (!parent) { store.overlay.attachmentsPopup.set(null); return; }
    void loadNestedAttachments(store, parent).then(() => setLoading(false), () => {
      setError("Could not load attachments. Close and reopen to try again.");
    });
  }

  return (
    <AttachmentsPopupFrame onOpen={onOpen} onClose={() => afterEdit(() => store.overlay.attachmentsPopup.set(null))}
      onRightClick={edit() ? () => nameInput?.blur() : undefined}
      onEscape={edit() ? () => { if (!saving()) { endEdit(); } } : undefined}>
      <div class="flex flex-col max-h-[inherit] overflow-hidden">
        <div class="overflow-y-auto overscroll-contain min-h-0 px-3 pb-1">
          <Show when={ids().length || info.unnamedOnly}>
            <div class="sticky top-0 z-10 bg-white flex items-center gap-2 text-[11px] text-neutral-500 py-2">
              <span class="w-[35%] px-1">Field</span><span class="grow">Value</span>
              <Show when={info.unnamedOnly}>
                <Show when={unnamedOnly()}><span>Unnamed</span></Show>
                <button type="button" class={DIALOG_LINK_CLASS}
                  onClick={() => afterEdit(() => setUnnamedOnly(!unnamedOnly()))}>{unnamedOnly() ? "Show all" : "Unnamed"}</button>
              </Show>
            </div>
          </Show>
          <Show when={ids().length} fallback={<p class="text-center text-xs py-5 text-neutral-500" role="status">
            {!holder() ? "This item is no longer available." : loading() ? (error() ? "" : "Loading…") :
              unnamedOnly() ? "No unnamed attachments." : "No attachments yet."}</p>}>
            <For each={ids()}>{id => {
              const item = () => { holder(); return itemState.get(id)!; };
              const editing = () => edit()?.id == id;
              const editLabel = () => `Edit field ${item().field || "Unnamed"} for ${label(item())}`;
              return (
                <div class="py-1 border-t border-chrome-line">
                  <div class="flex items-center gap-2">
                    <Show when={editing()} fallback={
                      <button type="button" class="text-left shrink-0 w-[35%] h-[24px] text-[13px] truncate rounded-control px-1 enabled:hover:bg-control-hover enabled:cursor-pointer"
                        classList={{ "text-neutral-400": !item().field }} aria-label={editLabel()}
                        disabled={!canChangeAttachment(store, holder()!, item())}
                        on:mousedown={ev => { if (edit()) { ev.preventDefault(); } }}
                        onClick={() => afterEdit(() => begin(item()))}>{item().field || "Unnamed"}</button>
                    }>
                      <input ref={nameInput} class={`${DIALOG_INPUT_CLASS} shrink-0 w-[35%] min-w-0`} readOnly={!!saving()}
                        aria-label={editLabel()} placeholder="Unnamed" autocomplete="off" value={name()}
                        onInput={ev => { setName(ev.currentTarget.value); setError(""); }}
                        onBlur={() => void save()}
                        on:keydown={ev => {
                          if (ev.key == "Enter" && !ev.isComposing) { ev.preventDefault(); void save(); }
                        }} />
                    </Show>
                    <AttachmentValue item={item()} />
                    <Show when={rows().hidden.has(id)}>
                      <span class="shrink-0 rounded-control bg-neutral-100 px-1.5 text-[11px] text-neutral-600">Hidden</span>
                    </Show>
                  </div>
                  <Show when={editing()}>
                    <Show when={conflict()}><p class="text-red-700 text-xs" role="alert">{conflict()}</p></Show>
                    <For each={warnings()}>{line => <p class={DIALOG_NOTE_CLASS}>{line}</p>}</For>
                  </Show>
                </div>
              );
            }}</For>
          </Show>
        </div>
        <Show when={error()}><p class="text-red-700 text-xs px-3 py-2" role="alert">{error()}</p></Show>
      </div>
    </AttachmentsPopupFrame>
  );
};
