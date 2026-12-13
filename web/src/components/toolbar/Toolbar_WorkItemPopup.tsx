/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { Component, For, JSX, Show, createMemo, createResource, createSignal, onCleanup, onMount } from "solid-js";
import { useStore } from "../../store/StoreProvider";
import { asWorkItem, WorkAnswer, WorkAnswerType, WorkItem, workItemIsPending, workItemStatusLabel, WorkModel, workRecipeUseLabel } from "../../items/work-item";
import {
  applyRecipe, detachAllOfRecipe, isTabularContainer, runRecipeInstances, runStaleWorkItems, runWorkItem, stopWorkItem,
  workItemRunStaleLabel,
} from "../../items/work-actions";
import { RelationshipToParent } from "../../layout/relationship-to-parent";
import { asContainerItem, isContainer } from "../../items/base/container-item";
import { asTabularItem } from "../../items/base/tabular-item";
import { Item, ItemType } from "../../items/base/item";
import { asAttachmentsItem, isAttachmentsItem } from "../../items/base/attachments-item";
import { fieldKey, fieldName } from "../../items/base/table-row";
import { navigateToContainingPageOfItemAndFocus } from "../../layout/navigation";
import { asTableItem, isTable } from "../../items/table-item";
import { itemState } from "../../store/ItemState";
import { asTitledItem, isTitledItem } from "../../items/base/titled-item";
import { requestArrange } from "../../layout/arrange";
import { ApplyRecipeTarget, server, serverOrRemote, WorkItemInfo } from "../../server";
import { isUid, Uid } from "../../util/uid";
import { Z_INDEX_GLOBAL_TOOLBAR_OVERLAY } from "../../constants";
import { getToolbarFocusItem } from "./toolbarFocus";
import { toolbarDialogContentRef } from "./toolbarDialog";
import { TOOLBAR_POPUP_CLASS } from "./toolbarPopupStyle";
import { ItemCandidatesPopup, createItemCandidateSearch } from "../library/ItemCandidates";
import {
  DIALOG_INPUT_CLASS, DIALOG_LABEL_CLASS, DIALOG_LINK_CLASS, DIALOG_NOTE_CLASS, DialogHeader, dialogButtonClass,
  dialogIconButtonClass,
} from "../library/dialogStyle";


/** Room kept below the dialog: it scrolls rather than run off the bottom of the window. */
const BOTTOM_MARGIN_PX = 16;

type RecipeField = "instruction" | "answer" | "inputs" | "model";

type InputReference =
  { field: string, children?: Uid } | { attached: true } | { parent: true } | { cell: string } | { item: Uid } | { children: Uid } | { column: Uid, index: number } |
  { column: Uid, index: number, deleted: string };

type TargetKind = "item" | "children" | "column" | "childrenField";

const SECTION_CLASS = "border-t border-chrome-line px-3 py-2";
const READ_ONLY_CLASS = "rounded-control border border-chrome-line bg-neutral-50 px-[6px] py-[3px] text-[13px] text-neutral-700";

function sameReference(a: object, b: object): boolean {
  return JSON.stringify(a) == JSON.stringify(b);
}

function formatTokens(tokens: number): string {
  return tokens >= 10_000 ? `${Math.round(tokens / 1000)}k` : tokens >= 1000 ? `${(tokens / 1000).toFixed(1)}k` : String(tokens);
}

/** A box to find an item by its title, or take a pasted id. */
const ItemPicker: Component<{
  placeholder: string,
  itemType?: string,
  autofocus?: boolean,
  onPick: (id: Uid, title: string | null, itemType: string | null) => void,
  onCancel?: () => void,
}> = (props) => {
  let input: HTMLInputElement | undefined;
  const search = createItemCandidateSearch({
    anchor: () => input,
    itemType: props.itemType,
    onPick: candidate => { input!.value = ""; props.onPick(candidate.id, candidate.title, candidate.itemType); },
  });
  const keyDown = (ev: KeyboardEvent) => {
    if (search.keyDown(ev)) { return; }
    if (ev.key == "Enter") {
      const text = input!.value.trim();
      if (isUid(text)) {
        ev.preventDefault();
        input!.value = "";
        props.onPick(text, null, null);
      }
    } else if (ev.key == "Escape" && props.onCancel != null) {
      ev.preventDefault();
      props.onCancel();
    }
  };
  onMount(() => { if (props.autofocus) { input?.focus(); } });
  return (
    <>
      <input ref={input} class={`w-full ${DIALOG_INPUT_CLASS}`} type="text" spellcheck={false} autocomplete="off"
        placeholder={props.placeholder}
        onInput={ev => search.search(ev.currentTarget.value)}
        onBlur={search.close}
        onKeyDown={keyDown} />
      <ItemCandidatesPopup search={search}
        class={`${TOOLBAR_POPUP_CLASS} py-[3px] overflow-hidden`}
        style={`position: fixed; left: ${search.anchorBoundsPx()?.x ?? 0}px; top: ${(search.anchorBoundsPx()?.bottom ?? 0) + 2}px; ` +
          `width: ${search.anchorBoundsPx()?.width ?? 0}px; z-index: ${Z_INDEX_GLOBAL_TOOLBAR_OVERLAY + 1};`} />
    </>
  );
};

/** A field's label, and where its value comes from: this work item (with a way back to the inherited one) or an archetype. */
const FieldHeading: Component<{
  label: string,
  own: boolean,
  inheritedFrom: string | null,
  canRevert: boolean,
  onOverride: () => void,
  onRevert: () => void,
}> = (props) => (
  <div class="mb-[4px] flex items-baseline gap-2">
    <div class={DIALOG_LABEL_CLASS}>{props.label}</div>
    <Show when={!props.own && props.inheritedFrom != null}>
      <div class={`truncate ${DIALOG_NOTE_CLASS}`}>from {props.inheritedFrom}</div>
      <button type="button" class={`ml-auto shrink-0 ${DIALOG_LINK_CLASS}`} onClick={props.onOverride}>Override</button>
    </Show>
    <Show when={props.own && props.canRevert}>
      <button type="button" class={`ml-auto shrink-0 ${DIALOG_LINK_CLASS}`} onClick={props.onRevert}>Revert to inherited</button>
    </Show>
  </div>
);


/**
 * Edits the focused work item's recipe. A field it doesn't set is inherited from its archetype and shown read-only,
 * with where it comes from; Override copies it here to change it, and Revert clears it so it's inherited again. What
 * an archetype gives, and what the inputs resolve to, come from the server (`work-item-info`), read again after each
 * change is saved.
 */
export const Toolbar_WorkItemPopup: Component = () => {
  const store = useStore();

  // The item's fields aren't reactive: a change bumps this. The item is read from the store each time, because
  // container sync can replace it while the dialog is open (a run finishing, say).
  const [revision, setRevision] = createSignal(0);
  const workItem = (): WorkItem => { revision(); return asWorkItem(getToolbarFocusItem(store)); };
  const [infoRevision, setInfoRevision] = createSignal(0);
  const [info] = createResource(
    () => ({ id: asWorkItem(getToolbarFocusItem(store)).id, revision: infoRevision() }),
    ({ id }) => server.workItemInfo(id));
  const current = (): WorkItemInfo | undefined => info.latest;
  const [saveError, setSaveError] = createSignal<string | null>(null);
  const [archetypeError, setArchetypeError] = createSignal<string | null>(null);
  const [changingArchetype, setChangingArchetype] = createSignal(false);
  const [addingKind, setAddingKind] = createSignal<TargetKind | "cell" | "field" | null>(null);
  const [cellName, setCellName] = createSignal("");
  const [fieldContainer, setFieldContainer] = createSignal<Uid | null>(null);
  // Titles of items picked in this dialog, before the server's answer names them.
  const pickedTitles = new Map<Uid, string>();

  onMount(() => { void store.general.retrieveChatBackends(); });

  const save = async (reason: string) => {
    const item = asWorkItem(getToolbarFocusItem(store));
    setRevision(revision() + 1);
    store.touchToolbar();
    requestArrange(store, reason);
    try {
      await serverOrRemote.updateItem(item);
      setSaveError(null);
    } catch (e) {
      setSaveError("Could not save the change.");
      console.error("Could not save work item:", e);
    }
    setInfoRevision(infoRevision() + 1);
  };

  const change = (reason: string, apply: (item: WorkItem) => void) => {
    apply(asWorkItem(getToolbarFocusItem(store)));
    void save(reason);
  };

  const ownValue = (field: RecipeField): unknown => {
    const item = workItem();
    return field == "instruction" ? item.instruction
      : field == "answer" ? item.workAnswer
        : field == "inputs" ? item.workInputs
          : item.workModel;
  };
  const setOwnValue = (item: WorkItem, field: RecipeField, value: any) => {
    if (field == "instruction") { item.instruction = value; }
    else if (field == "answer") { item.workAnswer = value; }
    else if (field == "inputs") { item.workInputs = value; }
    else { item.workModel = value; }
  };
  const nameOf = (id: Uid): string => current()?.chain.find(entry => entry.id == id)?.title ?? "an archetype";
  /** Where an inherited value comes from, when the field isn't set here and an archetype sets it. */
  const inheritedFrom = (field: RecipeField): string | null => {
    if (ownValue(field) != null) { return null; }
    const sourced = current()?.recipe[field];
    if (sourced == null || sourced.from == workItem().id) { return null; }
    return nameOf(sourced.from);
  };
  const inheritedValue = (field: RecipeField): any => inheritedFrom(field) == null ? null : current()!.recipe[field]!.value;
  const heading = (field: RecipeField, label: string): JSX.Element =>
    <FieldHeading label={label} own={ownValue(field) != null} inheritedFrom={inheritedFrom(field)}
      canRevert={workItem().archetypeId != null}
      onOverride={() => change("work-item-override", item => setOwnValue(item, field, structuredClone(current()!.recipe[field]!.value)))}
      onRevert={() => change("work-item-revert", item => setOwnValue(item, field, null))} />;

  // Run -----------------------------------------------------------------------------------------------------------

  // What the corner triangle of its answer shows, and what to do about it: the triangle opens this dialog.
  const pending = () => workItemIsPending(workItem());
  const error = () => workItem().workRun?.status == "failed" ? workItem().workRun?.error ?? null : null;
  const runStaleLabel = () => workItem().workStale && !pending() ? workItemRunStaleLabel(workItem()) : null;
  const runSection = () =>
    <div class="px-3 py-2">
      <div class="flex items-center gap-2">
        <div class="min-w-0 grow text-[13px] text-neutral-800">{workItemStatusLabel(workItem())}</div>
        <Show when={runStaleLabel()}>{label =>
          <button type="button" class={dialogButtonClass()} title={label()}
            onClick={() => void runStaleWorkItems(store, workItem())}>Run all out of date</button>
        }</Show>
        <Show when={pending()} fallback={
          <button type="button" class={dialogButtonClass()} onClick={() => void runWorkItem(store, workItem())}>Run</button>
        }>
          <button type="button" class={dialogButtonClass()} onClick={() => void stopWorkItem(store, workItem())}>Stop</button>
        </Show>
      </div>
      <Show when={ranOnLabel()}>{label =>
        <div class="mt-[2px] text-[11px] leading-[16px] text-neutral-500">{label()}</div>
      }</Show>
      <Show when={error()}>{message =>
        <div class="mt-[4px] whitespace-pre-wrap break-words text-[11px] leading-[16px] text-red-700">{message()}</div>
      }</Show>
      <Show when={canBecomeRecipe()}>
        <button type="button" class={`mt-[4px] ${DIALOG_LINK_CLASS}`}
          title="A recipe never runs: other work items use it, and a change to it changes what they do"
          onClick={() => change("work-item-make-recipe", item => { item.workRecipe = true; item.workRun = null; })}>
          Make this a recipe
        </button>
      </Show>
    </div>;

  /**
   * Which model gave the answer shown, and when: "Answer from Qwen3 32B (llama-server), 12 Dec 2026, 14:03". Not for runs
   * recorded before the model was.
   */
  const ranOnLabel = (): string | null => {
    const run = workItem().workRun;
    if (run?.model == null) { return null; }
    const when = run.ranAt == null ? "" : `, ${new Date(run.ranAt * 1000).toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" })}`;
    const what = workItem().computed_answerId == null ? "Ran on" : "Answer from";
    return `${what} ${modelLabel(run.model)}${when}`;
  };

  /** Only a work item without an answer, and not running, can become a recipe, which never has one. */
  const canBecomeRecipe = () => workItem().computed_answerId == null && !pending();

  // Recipe --------------------------------------------------------------------------------------------------------

  const counts = () => current()?.recipeCounts ?? null;
  const refreshSoon = () => setTimeout(() => setInfoRevision(infoRevision() + 1), 1000);
  const recipeSection = () =>
    <div class="px-3 py-2">
      <div class="text-[13px] text-neutral-800">{recipeCountsLabel()}</div>
      <div class="mt-[6px] flex flex-wrap items-center gap-2">
        <Show when={(counts()?.unrun ?? 0) > 0}>
          <button type="button" class={dialogButtonClass()}
            onClick={() => { void runRecipeInstances(store, workItem().id, "unrun").then(refreshSoon); }}>Run {counts()!.unrun} not run</button>
        </Show>
        <Show when={(counts()?.stale ?? 0) > 0}>
          <button type="button" class={dialogButtonClass()}
            onClick={() => { void runRecipeInstances(store, workItem().id, "stale").then(refreshSoon); }}>Run {counts()!.stale} out of date</button>
        </Show>
        <Show when={(counts()?.failed ?? 0) > 0}>
          <button type="button" class={dialogButtonClass()}
            onClick={() => { void runRecipeInstances(store, workItem().id, "failed").then(refreshSoon); }}>Run {counts()!.failed} failed</button>
        </Show>
        <Show when={(counts()?.answered ?? 0) > 0}>
          <button type="button" class={dialogButtonClass()}
            title="Replace each work item using this recipe with its answer, wherever it is. The recipe stays."
            onClick={() => { void detachAllOfRecipe(store, workItem().id).then(refreshSoon); }}>Detach all</button>
        </Show>
        <Show when={counts() != null && counts()!.instances == 0}>
          <button type="button" class={`ml-auto ${DIALOG_LINK_CLASS}`} title="Make it a work item that runs"
            onClick={() => change("work-item-unmake-recipe", item => { item.workRecipe = false; })}>Stop being a recipe</button>
        </Show>
      </div>
    </div>;

  const recipeCountsLabel = (): string => {
    const c = counts();
    if (c == null) { return `Recipe, ${workRecipeUseLabel(workItem())}`; }
    if (c.instances == 0) { return "Recipe, used by no work items yet. Apply it below."; }
    const parts = ([[c.answered, "answered"], [c.unrun, "not run"], [c.pending, "queued or running"], [c.failed, "failed"], [c.stale, "out of date"]] as Array<[number, string]>)
      .filter(([count]) => count > 0).map(([count, what]) => `${count} ${what}`);
    return `Recipe, used by ${c.instances} work item${c.instances == 1 ? "" : "s"}: ${parts.join(", ")}`;
  };

  // Where it's applied: picked here, else the table or page it's attached to, as recipes usually are. A table's column
  // is chosen, and optionally one row of it, which is how a recipe is tried before it's applied to every row.
  const [pickedTarget, setPickedTarget] = createSignal<{ id: Uid, title: string, itemType: string | null } | null>(null);
  const [pickingTarget, setPickingTarget] = createSignal(false);
  const [applyColumn, setApplyColumn] = createSignal<number | null>(null);
  const [applyRow, setApplyRow] = createSignal<Uid>("");
  const [applyMode, setApplyMode] = createSignal<"default" | "field" | "one">("default");
  const [created, setCreated] = createSignal<Uid[]>([]);
  const [output, setOutput] = createSignal("");
  const outputField = () => fieldName(output());
  const canApplyToChildren = () => {
    const item = applyHolder()?.item;
    const type = pickedTarget()?.itemType;
    return item ? isContainer(item) : !type || type == ItemType.Page || type == ItemType.Table || type == ItemType.Composite;
  };
  const oneItem = () => applyMode() == "one" || !canApplyToChildren();
  const namedOutput = () => oneItem() || applyMode() == "field";
  const needsDestination = () => namedOutput() ? !outputField() : applyHolder()?.tabular && applyColumn() == null;
  const titleOfItem = (item: Item | null, fallback: string): string =>
    item != null && isTitledItem(item) && asTitledItem(item).title.trim() != "" ? asTitledItem(item).title.trim() : fallback;
  const applyHolder = (): { id: Uid, title: string, tabular: boolean, item: Item | null } | null => {
    const picked = pickedTarget();
    if (picked != null) {
      const item = itemState.get(picked.id);
      return { id: picked.id, title: titleOfItem(item, picked.title), item, tabular: item != null ? isTabularContainer(item) : picked.itemType == "table" };
    }
    const w = workItem();
    if (w.relationshipToParent != RelationshipToParent.Attachment) { return null; }
    const holder = itemState.get(w.parentId);
    if (holder == null || (!isContainer(holder) && !isAttachmentsItem(holder))) { return null; }
    return { id: holder.id, title: titleOfItem(holder, "this"), item: holder, tabular: isTabularContainer(holder) };
  };
  const columnChoices = (): Array<[number, string]> | null => {
    const holder = applyHolder();
    if (holder?.item == null || !holder.tabular) { return null; }
    const tabular = asTabularItem(holder.item);
    return tabular.tableColumns.slice(1, tabular.numberOfVisibleColumns)
      .map((column, index) => [index + 1, (column.name.trim() || `Column ${index + 2}`) +
        (column.field ? ` · field “${column.field}”` : "")]);
  };
  const rowChoices = (): Array<[Uid, string]> => {
    const holder = applyHolder();
    if (holder?.item == null || !isContainer(holder.item)) { return []; }
    return asContainerItem(holder.item).computed_children.slice(0, 200)
      .filter(id => !namedOutput() || isAttachmentsItem(itemState.get(id)))
      .map(id => [id, titleOfItem(itemState.get(id), "Untitled item")]);
  };
  const apply = async (run: boolean) => {
    const holder = applyHolder();
    if (holder == null) { return; }
    let target: ApplyRecipeTarget;
    if (namedOutput()) {
      const field = outputField();
      if (!field) { return; }
      const id = oneItem() ? holder.id : applyRow();
      target = id ? { itemIds: [id], field } : { containerId: holder.id, field };
    } else if (holder.tabular) {
      const column = applyColumn();
      if (column == null) { return; }
      target = applyRow() == "" ? { tableId: holder.id, column } : { tableId: holder.id, column, rowIds: [applyRow()] };
    } else {
      target = { containerId: holder.id };
    }
    const ids = await applyRecipe(store, workItem().id, target, run);
    setCreated(ids ?? []);
    if (ids) { refreshSoon(); setInfoRevision(infoRevision() + 1); }
  };

  const applySection = () =>
    <div class={SECTION_CLASS}>
      <div class={`mb-[4px] ${DIALOG_LABEL_CLASS}`}>Apply</div>
      <Show when={!pickingTarget() && applyHolder()} fallback={
        <div class="flex items-center gap-2">
          <div class="min-w-0 grow">
            <ItemPicker placeholder="Find a container or one item by name or ID" autofocus={pickingTarget()}
              onPick={(id, title, itemType) => { setPickedTarget({ id, title: title ?? id, itemType }); setCreated([]); setApplyMode("default"); setPickingTarget(false); setApplyColumn(null); setApplyRow(""); }}
              onCancel={applyHolder() == null ? undefined : () => setPickingTarget(false)} />
          </div>
          <Show when={pickingTarget()}>
            <button type="button" class={dialogButtonClass()} onClick={() => setPickingTarget(false)}>Cancel</button>
          </Show>
        </div>
      }>{holder => <>
        <div class="flex items-baseline gap-2">
          <div class="min-w-0 grow truncate text-[13px] text-neutral-800">
            {holder().title}
          </div>
          <button type="button" class={`shrink-0 ${DIALOG_LINK_CLASS}`} onClick={() => setPickingTarget(true)}>Elsewhere…</button>
        </div>
        <Show when={canApplyToChildren()} fallback={<div class={DIALOG_NOTE_CLASS}>One field on this item</div>}>
          <select class={`mt-1 w-full ${DIALOG_INPUT_CLASS}`} aria-label="Where to put the answer"
            onChange={ev => { setApplyMode(ev.currentTarget.value as ReturnType<typeof applyMode>); setApplyRow(""); }}>
            <option value="default" selected={applyMode() == "default"}>{holder().tabular ? "A table column" : "An attachment on each child"}</option>
            <option value="field" selected={applyMode() == "field"}>A named field on each child</option>
            <Show when={!holder().item || isAttachmentsItem(holder().item)}>
              <option value="one" selected={applyMode() == "one"}>A named field on this item</option>
            </Show>
          </select>
        </Show>
        <Show when={namedOutput()}>
          <div class="mt-1 flex gap-2">
            <input class={`min-w-0 flex-1 ${DIALOG_INPUT_CLASS}`} aria-label="Output field" placeholder="Field name, e.g. Summary"
              value={output()} list="work-output-fields" onInput={ev => setOutput(ev.currentTarget.value)} />
            <datalist id="work-output-fields">
              <For each={fieldNames(holder().item, !oneItem())}>{name => <option value={name} />}</For>
            </datalist>
            <Show when={!oneItem() && rowChoices().length}>
              <select class={`min-w-0 flex-1 ${DIALOG_INPUT_CLASS}`} aria-label="Items to fill"
                onChange={ev => setApplyRow(ev.currentTarget.value)}>
                <option value="" selected={!applyRow()}>All missing</option>
                <For each={rowChoices()}>{([id, title]) =>
                  <option value={id} selected={applyRow() == id}>Only {title}</option>
                }</For>
              </select>
            </Show>
          </div>
          <div class={DIALOG_NOTE_CLASS}>Existing values are kept, including detached answers.</div>
        </Show>
        <Show when={holder().tabular && !namedOutput()}>
          <div class="mt-[4px] flex items-center gap-2">
            <Show when={columnChoices()} fallback={
              <input class={`w-[90px] ${DIALOG_INPUT_CLASS}`} type="number" min="1" placeholder="Column"
                aria-label="Column number, the row items' column being 0"
                onChange={ev => { const n = parseInt(ev.currentTarget.value); setApplyColumn(Number.isFinite(n) && n > 0 ? n : null); }} />
            }>{choices =>
              <select class={`min-w-0 grow ${DIALOG_INPUT_CLASS}`} aria-label="Column"
                onChange={ev => setApplyColumn(ev.currentTarget.value == "" ? null : parseInt(ev.currentTarget.value))}>
                <option value="" selected={applyColumn() == null}>Choose a column…</option>
                <For each={choices()}>{([index, name]) =>
                  <option value={index} selected={applyColumn() == index}>{name}</option>
                }</For>
              </select>
            }</Show>
            <select class={`min-w-0 grow ${DIALOG_INPUT_CLASS}`} aria-label="Rows"
              title="One row tries the recipe before it's applied to every row"
              onChange={ev => setApplyRow(ev.currentTarget.value)}>
              <option value="" selected={applyRow() == ""}>Every empty cell</option>
              <For each={rowChoices()}>{([id, title]) =>
                <option value={id} selected={applyRow() == id}>Only: {title}</option>
              }</For>
            </select>
          </div>
        </Show>
        <div class="mt-[6px] flex items-center justify-end gap-2">
          <Show when={created().length}>
            <button type="button" class={`mr-auto ${DIALOG_LINK_CLASS}`} onClick={() => {
              const id = created()[0];
              store.overlay.toolbarPopupInfoMaybe.set(null);
              void navigateToContainingPageOfItemAndFocus(store, id);
            }}>{created().length == 1 ? "Open new work item" : `Open first of ${created().length}`}</button>
          </Show>
          <button type="button" class={dialogButtonClass()} disabled={needsDestination()}
            title="Add a work item using this recipe to each empty place, without running them"
            onClick={() => void apply(false)}>Apply</button>
          <button type="button" class={dialogButtonClass(true)} disabled={needsDestination()}
            onClick={() => void apply(true)}>Apply and run</button>
        </div>
      </>}</Show>
    </div>;

  // Name ----------------------------------------------------------------------------------------------------------

  const nameInput = () =>
    <div class={SECTION_CLASS}>
      <div class={`mb-[4px] ${DIALOG_LABEL_CLASS}`}>Name</div>
      <input class={`w-full ${DIALOG_INPUT_CLASS}`} type="text" value={workItem().title}
        placeholder={workItem().workRecipe ? "Shown where it's applied, and where work items use it" : "A name for this work item"}
        onChange={ev => change("work-item-title", item => { item.title = ev.currentTarget.value.trim(); })} />
    </div>;

  // Archetype -----------------------------------------------------------------------------------------------------

  const setArchetype = async (id: Uid) => {
    setArchetypeError(null);
    const item = asWorkItem(getToolbarFocusItem(store));
    try {
      const check = await server.checkWorkItemArchetype(item.id, id);
      if (check.error != null) { setArchetypeError(check.error); return; }
    } catch (e) {
      setArchetypeError("Could not check that work item.");
      return;
    }
    setChangingArchetype(false);
    change("work-item-archetype", item => { item.archetypeId = id; });
  };

  /** Copies the effective recipe here and stops inheriting. */
  const detach = () => {
    const recipe = current()?.recipe;
    if (recipe == null) { return; }
    change("work-item-detach", item => {
      item.instruction = item.instruction ?? recipe.instruction?.value ?? null;
      item.workAnswer = item.workAnswer ?? (recipe.answer == null ? null : structuredClone(recipe.answer.value));
      item.workInputs = item.workInputs ?? (recipe.inputs == null ? null : structuredClone(recipe.inputs.value));
      item.workModel = item.workModel ?? (recipe.model == null ? null : structuredClone(recipe.model.value));
      item.archetypeId = null;
    });
  };

  const archetypeSection = () =>
    <div class={SECTION_CLASS}>
      <div class={`mb-[4px] ${DIALOG_LABEL_CLASS}`}>{workItem().workRecipe ? "Inherits from" : "Recipe"}</div>
      <Show when={workItem().archetypeId != null && !changingArchetype()} fallback={
        <div class="flex items-center gap-2">
          <div class="min-w-0 grow">
            <ItemPicker placeholder="A recipe: find it by name, or paste its id" itemType="work"
              autofocus={changingArchetype()} onPick={id => void setArchetype(id)}
              onCancel={workItem().archetypeId == null ? undefined : () => { setChangingArchetype(false); setArchetypeError(null); }} />
          </div>
          <Show when={changingArchetype()}>
            <button type="button" class={dialogButtonClass()} onClick={() => { setChangingArchetype(false); setArchetypeError(null); }}>Cancel</button>
          </Show>
        </div>
      }>
        <div class="flex items-baseline gap-2">
          <div class="min-w-0 grow truncate text-[13px] text-neutral-800"
            title={current()?.chain.map(entry => entry.title).join(", then ")}>
            {current()?.chain.map(entry => entry.title).join(" ← ") || "…"}
          </div>
          <button type="button" class={`shrink-0 ${DIALOG_LINK_CLASS}`} title="Go to the recipe"
            onClick={() => { const id = workItem().archetypeId; store.overlay.toolbarPopupInfoMaybe.set(null); if (id != null) { void navigateToContainingPageOfItemAndFocus(store, id); } }}>Show</button>
          <button type="button" class={`shrink-0 ${DIALOG_LINK_CLASS}`} onClick={() => setChangingArchetype(true)}>Change</button>
          <button type="button" class={`shrink-0 ${DIALOG_LINK_CLASS}`} disabled={current() == null}
            title="Copy what it inherits into this work item, and stop inheriting" onClick={detach}>Detach recipe</button>
        </div>
      </Show>
      <Show when={archetypeError() ?? current()?.broken}>{message =>
        <div class="mt-[4px] text-[11px] leading-[16px] text-red-700">{message()}</div>
      }</Show>
    </div>;

  // Instruction ---------------------------------------------------------------------------------------------------

  let instructionArea: HTMLTextAreaElement | undefined;
  let instructionDirty = false;
  const instructionValue = (text: string): string | null => text.trim() == "" ? null : text;
  const applyInstruction = (reason: string) => {
    if (!instructionDirty || instructionArea == null) { return; }
    instructionDirty = false;
    change(reason, item => { item.instruction = instructionValue(instructionArea!.value); });
  };
  // A press outside the dialog closes it and saves the item, but the textarea may not get a change event first.
  onCleanup(() => applyInstruction("work-item-instruction-close"));

  const instructionSection = () =>
    <div class={SECTION_CLASS}>
      {heading("instruction", "Instruction")}
      <Show when={inheritedFrom("instruction") == null} fallback={
        <div class={`whitespace-pre-wrap max-h-[120px] overflow-y-auto ${READ_ONLY_CLASS}`}>{inheritedValue("instruction")}</div>
      }>
        <textarea ref={instructionArea} rows={4}
          class={`w-full h-auto py-[4px] resize-y leading-[18px] ${DIALOG_INPUT_CLASS}`}
          placeholder="What to do. It must stand alone: the model sees only this and the inputs."
          value={workItem().instruction ?? ""}
          onInput={ev => {
            instructionDirty = true;
            // Shown at once in the item, which is drawn from this field while the instruction is all it has.
            asWorkItem(getToolbarFocusItem(store)).instruction = instructionValue(ev.currentTarget.value);
            requestArrange(store, "work-item-instruction-input");
          }}
          onChange={() => applyInstruction("work-item-instruction")} />
      </Show>
    </div>;

  // Answer ----------------------------------------------------------------------------------------------------------

  const ANSWER_TYPES: Array<[WorkAnswerType, string, string]> = [
    ["note", "Note", "One paragraph"],
    ["composite", "Composite", "Notes: headings, paragraphs, bullet points. For a list of things, or anything longer"],
    ["table", "Table", "Rows, with a cell per column"],
    ["rating", "Rating", "A whole number from 0 to 5: say in the instruction what the scale means"],
  ];
  // Unset all the way up, a work item answers with a note.
  const answer = (): WorkAnswer =>
    (ownValue("answer") as WorkAnswer | null) ?? inheritedValue("answer") ?? { type: "note" };
  const setAnswer = (next: WorkAnswer) => change("work-item-answer", item => { item.workAnswer = next; });
  const setAnswerType = (type: WorkAnswerType) => {
    const { columns, ...rest } = answer();
    setAnswer(type == "table" && columns != null ? { ...rest, type, columns } : { ...rest, type });
  };

  // Column names, one per line, as names are one line each. None: the model names them.
  let columnsArea: HTMLTextAreaElement | undefined;
  let columnsDirty = false;
  const [columnsError, setColumnsError] = createSignal<string | null>(null);
  const applyColumns = (reason: string) => {
    if (!columnsDirty || columnsArea == null) { return; }
    columnsDirty = false;
    const names = columnsArea.value.split("\n").map(name => name.trim()).filter(name => name != "");
    const repeated = names.find((name, index) => names.indexOf(name) != index);
    if (repeated != null) {
      setColumnsError(`“${repeated}” is given twice.`);
      return;
    }
    setColumnsError(null);
    const { columns: _, ...rest } = answer();
    change(reason, item => { item.workAnswer = names.length == 0 ? rest : { ...rest, columns: names }; });
  };
  onCleanup(() => applyColumns("work-item-columns-close"));

  const answerLabel = (value: WorkAnswer): string => {
    const name = ANSWER_TYPES.find(([type]) => type == value.type)?.[1] ?? value.type;
    const columns = value.columns == null ? "" : ` (${value.columns.join(", ")})`;
    return name + columns + (value.allowIrrelevant ? ", or “not relevant”" : "");
  };

  const answerSection = () =>
    <div class={SECTION_CLASS}>
      {heading("answer", "Answer")}
      <Show when={inheritedFrom("answer") == null} fallback={<div class={READ_ONLY_CLASS}>{answerLabel(answer())}</div>}>
        <div class="flex flex-wrap items-center gap-2">
          <For each={ANSWER_TYPES}>{([type, label, title]) =>
            <button type="button" class={dialogButtonClass(answer().type == type)} title={title}
              onClick={() => setAnswerType(type)}>{label}</button>
          }</For>
          <label class={`ml-2 flex items-center gap-[6px] ${DIALOG_LABEL_CLASS}`}
            title="The model may say the question doesn't apply to these inputs, instead of answering">
            <input type="checkbox" class="accent-neutral-700" checked={answer().allowIrrelevant == true}
              onChange={ev => setAnswer({ ...answer(), allowIrrelevant: ev.currentTarget.checked })} />
            May answer “not relevant”
          </label>
        </div>
        <Show when={answer().type == "table"}>
          <div class={`mt-[8px] mb-[4px] ${DIALOG_LABEL_CLASS}`}>Columns</div>
          <textarea ref={columnsArea} rows={3}
            class={`w-full h-auto py-[4px] resize-y leading-[18px] ${DIALOG_INPUT_CLASS}`}
            placeholder="One name per line, first column first. Leave empty to let the model name them."
            value={(answer().columns ?? []).join("\n")}
            onInput={() => { columnsDirty = true; }}
            onChange={() => applyColumns("work-item-columns")} />
          <Show when={columnsError()}>{message =>
            <div class="mt-[4px] text-[11px] leading-[16px] text-red-700">{message()}</div>
          }</Show>
        </Show>
      </Show>
    </div>;

  // Inputs --------------------------------------------------------------------------------------------------------

  const references = (): Array<InputReference> =>
    ((ownValue("inputs") as Array<object> | null) ?? inheritedValue("inputs") ?? []) as Array<InputReference>;
  const inputsEditable = () => inheritedFrom("inputs") == null;
  const setReferences = (next: Array<InputReference>) =>
    change("work-item-inputs", item => { item.workInputs = next.length == 0 ? null : next; });

  const titleOf = (id: Uid): string => {
    const loaded = itemState.get(id);
    const known = pickedTitles.get(id) ?? (loaded != null && isTitledItem(loaded) ? asTitledItem(loaded).title : null);
    if (known != null && known.trim() != "") { return known; }
    const fromInfo = current()?.inputs.flatMap(input => input.items).find(item => item.id == id)?.title;
    return fromInfo ?? id;
  };
  const columnName = (tableId: Uid, index: number): string => {
    const table = itemState.get(tableId);
    const name = table != null && isTable(table) ? asTableItem(table).tableColumns[index]?.name?.trim() : null;
    return name ? `“${name}”` : `${index + 1}`;
  };
  const describe = (reference: InputReference): string => {
    if ("attached" in reference) { return "What it's attached to (a table cell's row)"; }
    if ("field" in reference) {
      return reference.children ? `“${reference.field}” on children of ${titleOf(reference.children)}` : `Field “${reference.field}” on the same item`;
    }
    if ("cell" in reference) { return `“${reference.cell}” in the same row`; }
    if ("parent" in reference) { return "The container it's in"; }
    if ("item" in reference) { return titleOf(reference.item); }
    if ("children" in reference) { return `Everything in ${titleOf(reference.children)}`; }
    // A deleted column's input keeps the name it had; choosing a column with the stepper makes it an ordinary one.
    if ("deleted" in reference) {
      const name = reference.deleted.trim() == "" ? `${reference.index + 1}` : `“${reference.deleted.trim()}”`;
      return `Column ${name} of ${titleOf(reference.column)}, deleted`;
    }
    return `Column ${columnName(reference.column, reference.index)} of ${titleOf(reference.column)}`;
  };
  const resolution = (index: number, reference: InputReference) => {
    const input = current()?.inputs[index];
    return input != null && sameReference(input.reference, reference) ? input : null;
  };
  const summary = (index: number, reference: InputReference): JSX.Element => {
    const input = resolution(index, reference);
    if (input == null) { return null; }
    if (input.error != null) { return <span class="text-red-700">{input.error}</span>; }
    const read = input.items.filter(item => item.leftOut == null);
    const leftOut = input.items.filter(item => item.leftOut != null);
    const tokens = read.reduce((sum, item) => sum + item.estimatedTokens, 0);
    if ("field" in reference && reference.children) {
      const earlier = read.filter(item => item.previous).length;
      if (!input.items.length) { return "No children to read"; }
      return <details>
        <summary class="cursor-pointer">Read {read.length} of {input.items.length} · ~{formatTokens(tokens)} tokens
          {earlier ? ` · ${earlier} earlier after failure` : ""}</summary>
        <div class="max-h-36 overflow-auto">
          <For each={input.items}>{value =>
            <div class="flex justify-between gap-2">
              <button type="button" class={`truncate ${DIALOG_LINK_CLASS}`} title={value.source}
                onClick={() => {
                  store.overlay.toolbarPopupInfoMaybe.set(null);
                  void navigateToContainingPageOfItemAndFocus(store, value.attachedTo ?? value.id);
                }}>{value.source ?? value.title}</button>
              <span class="shrink-0">{value.leftOut ?? (value.previous ? "Earlier answer after failure" : "Read")}</span>
            </div>
          }</For>
        </div>
      </details>;
    }
    if ("field" in reference && leftOut.length) { return <span class="text-red-700">{leftOut[0].leftOut}</span>; }
    const parts = [
      input.items.length == 0 ? "Nothing to read" : `${read.length} item${read.length == 1 ? "" : "s"}, ~${formatTokens(tokens)} tokens`,
    ];
    if (leftOut.length > 0) { parts.push(`${leftOut.length} left out: ${leftOut[0].leftOut}`); }
    if (read.some(item => item.previous)) { parts.push("Using an earlier answer after a failed run"); }
    return parts.join(" · ");
  };

  const addReference = (reference: InputReference) => {
    setAddingKind(null);
    setReferences([...references(), reference]);
  };
  const pickTarget = (kind: TargetKind, id: Uid, title: string | null) => {
    if (title != null) { pickedTitles.set(id, title); }
    if (kind == "childrenField") { setFieldContainer(id); return; }
    addReference(kind == "item" ? { item: id } : kind == "children" ? { children: id } : { column: id, index: 1 });
  };
  // Suggest actual field names, including bindings with no values yet. Typing a
  // name must also work before a remote or collapsed container has been loaded.
  function fieldNames(item: Item | null, children: boolean): string[] {
    if (!item) { return []; }
    const names = new Map<string, string>();
    const self = workItem().id;
    const include = (name?: string | null) => { if (name) { names.set(fieldKey(name), name); } };
    const collect = (holder: Item | null) => {
      if (!holder || !isAttachmentsItem(holder)) { return; }
      for (const id of asAttachmentsItem(holder).computed_attachments) {
        if (id != self) { include(itemState.get(id)?.field); }
      }
    };
    if (children && isContainer(item)) {
      for (const id of asContainerItem(item).computed_children) { collect(itemState.get(id)); }
      if (isTabularContainer(item)) { asTabularItem(item).tableColumns.forEach(c => include(c.field)); }
    } else { collect(item); }
    return [...names.values()];
  }
  const suggestions = () => {
    if (addingKind() == "cell") { return cellColumns(); }
    if (fieldContainer()) { return fieldNames(itemState.get(fieldContainer()!), true); }
    if (workItem().workRecipe) { return fieldNames(applyHolder()?.item ?? null, !oneItem()); }
    return fieldNames(itemState.get(workItem().parentId), false);
  };
  const inputName = () => addingKind() == "cell" ? cellName().trim() : fieldName(cellName());
  const cellColumns = (): string[] => {
    const work = workItem();
    const row = work.relationshipToParent == RelationshipToParent.Attachment ? itemState.get(work.parentId) : null;
    const table = work.workRecipe ? applyHolder()?.item : row == null ? null : itemState.get(row.parentId);
    if (table == null || !isTabularContainer(table)) { return []; }
    const names = asTabularItem(table).tableColumns.slice(1).map(column => column.name.trim());
    return names.filter(name => name != "" && names.indexOf(name) == names.lastIndexOf(name));
  };
  const chooseAdd = (value: string) => {
    setFieldContainer(null);
    if (value == "attached") { addReference({ attached: true }); }
    else if (value == "cell" || value == "field" || value == "childrenField") {
      setCellName("");
      setAddingKind(value);
    }
    else if (value == "parent") { addReference({ parent: true }); }
    else if (value == "item" || value == "children" || value == "column") { setAddingKind(value); }
  };
  const setColumnIndex = (position: number, index: number) => {
    const next = references().slice();
    const reference = next[position];
    if (!("column" in reference) || index < 0) { return; }
    next[position] = { column: reference.column, index };
    setReferences(next);
  };

  const totalTokens = () => current()?.estimatedInputTokens ?? 0;

  const inputsSection = () =>
    <div class={SECTION_CLASS}>
      {heading("inputs", "Inputs")}
      <div class="flex flex-col gap-[6px]">
        <For each={references()}>{(reference, index) =>
          <div class={inputsEditable() ? "" : READ_ONLY_CLASS}>
            <div class="flex items-center gap-2">
              <div class="min-w-0 grow truncate text-[13px] text-neutral-800" title={describe(reference)}>{describe(reference)}</div>
              <Show when={inputsEditable() && "column" in reference}>
                <div class={DIALOG_LABEL_CLASS}>column</div>
                <button type="button" class={dialogIconButtonClass()} aria-label="Previous column"
                  disabled={"column" in reference && reference.index <= 0}
                  onClick={() => "column" in reference && setColumnIndex(index(), reference.index - 1)}><i class="bi-dash" /></button>
                <div class="w-[18px] text-center text-[13px]">{"column" in reference ? reference.index + 1 : ""}</div>
                <button type="button" class={dialogIconButtonClass()} aria-label="Next column"
                  onClick={() => "column" in reference && setColumnIndex(index(), reference.index + 1)}><i class="bi-plus" /></button>
              </Show>
              <Show when={inputsEditable()}>
                <button type="button" class={dialogIconButtonClass()} aria-label="Remove input" title="Remove input"
                  onClick={() => setReferences(references().filter((_, i) => i != index()))}><i class="bi-x" /></button>
              </Show>
            </div>
            <div class={DIALOG_NOTE_CLASS}>{summary(index(), reference)}</div>
          </div>
        }</For>
        <Show when={references().length == 0}>
          <div class={DIALOG_NOTE_CLASS}>None: the model sees only the instruction.</div>
        </Show>
        <Show when={inputsEditable()}>
          <Show when={addingKind()} fallback={
            <select class={`w-[180px] ${DIALOG_INPUT_CLASS}`} aria-label="Add an input"
              onChange={ev => { chooseAdd(ev.currentTarget.value); ev.currentTarget.value = ""; }}>
              <option value="" selected>Add an input…</option>
              <option value="attached">What it's attached to</option>
              <option value="field">A field on the same item</option>
              <option value="childrenField">A field across children</option>
              <option value="cell">A cell in the same row</option>
              <option value="parent">The container it's in</option>
              <option value="item">An item</option>
              <option value="children">Everything in a container</option>
              <option value="column">A column of a table</option>
            </select>
          }>{kind =>
            <div class="flex items-center gap-2">
              <div class="min-w-0 grow">
                <Show when={kind() != "cell" && kind() != "field" && !fieldContainer()} fallback={
                  <>
                    <Show when={fieldContainer()}>{id =>
                      <div class={DIALOG_NOTE_CLASS}>Field on each child of {titleOf(id())}</div>
                    }</Show>
                    <form class="flex gap-2" onSubmit={ev => {
                      ev.preventDefault();
                      const name = inputName();
                      if (!name) { return; }
                      if (kind() == "cell") { addReference({ cell: name }); }
                      else if (fieldContainer()) { addReference({ children: fieldContainer()!, field: name }); }
                      else { addReference({ field: name }); }
                    }}>
                      <input class={`min-w-0 grow ${DIALOG_INPUT_CLASS}`} autofocus
                        aria-label={kind() == "cell" ? "Column name" : "Field name"}
                        placeholder={kind() == "cell" ? "Column name" : "Field name, e.g. Evidence"}
                        list="work-input-names" value={cellName()} onInput={ev => setCellName(ev.currentTarget.value)} />
                      <datalist id="work-input-names">
                        <For each={suggestions()}>{name => <option value={name} />}</For>
                      </datalist>
                      <button type="submit" class={dialogButtonClass()} disabled={!inputName()}>Add</button>
                    </form>
                  </>
                }>
                  <ItemPicker autofocus
                    placeholder={kind() == "item" ? "Find an item by title, or paste its id"
                      : kind() == "children" || kind() == "childrenField" ? "Find a page or table by title, or paste its id"
                        : "Find a table by title, or paste its id"}
                    itemType={kind() == "column" ? "table" : undefined}
                    onPick={(id, title) => pickTarget(kind() as TargetKind, id, title)}
                    onCancel={() => setAddingKind(null)} />
                </Show>
              </div>
              <button type="button" class={dialogButtonClass()} onClick={() => setAddingKind(null)}>Cancel</button>
            </div>
          }</Show>
        </Show>
        <Show when={current() != null && references().length > 0}>
          <div class={DIALOG_NOTE_CLASS}>~{formatTokens(totalTokens())} tokens</div>
        </Show>
      </div>
    </div>;

  // Model ---------------------------------------------------------------------------------------------------------

  const backends = () => store.general.chatBackends()?.backends ?? [];
  const modelKey = (model: { backend: string, model: string }) => `${model.backend}\u0000${model.model}`;
  const model = (): WorkModel | null => (ownValue("model") as WorkModel | null) ?? inheritedValue("model");
  const modelInfo = (selection: WorkModel | null) =>
    selection == null ? null : backends().find(b => b.id == selection.backend)?.models.find(m => m.id == selection.model) ?? null;
  const modelLabel = (selection: WorkModel | null): string => {
    if (selection == null) { return "Default"; }
    const backend = backends().find(b => b.id == selection.backend);
    const name = modelInfo(selection)?.name ?? selection.model;
    const effort = selection.reasoningEffort == null ? "" : `, ${selection.reasoningEffort} effort`;
    return `${name} (${backend?.label ?? selection.backend})${effort}`;
  };
  const knownModel = createMemo(() => {
    const selection = model();
    return selection == null || modelInfo(selection) != null;
  });
  const chooseModel = (key: string) => {
    if (key == "") { change("work-item-model", item => { item.workModel = null; }); return; }
    const [backend, modelId] = key.split("\u0000");
    change("work-item-model", item => { item.workModel = { backend, model: modelId }; });
  };
  const chooseEffort = (effort: string) => {
    const selection = model();
    if (selection == null) { return; }
    change("work-item-effort", item => {
      item.workModel = effort == "" ? { backend: selection.backend, model: selection.model }
        : { backend: selection.backend, model: selection.model, reasoningEffort: effort };
    });
  };

  const modelSection = () =>
    <div class={SECTION_CLASS}>
      {heading("model", "Model")}
      <Show when={inheritedFrom("model") == null} fallback={<div class={READ_ONLY_CLASS}>{modelLabel(model())}</div>}>
        <div class="flex items-center gap-2">
          <select class={`min-w-0 grow ${DIALOG_INPUT_CLASS}`} aria-label="Model"
            value={model() == null ? "" : modelKey(model()!)}
            onChange={ev => chooseModel(ev.currentTarget.value)}>
            <option value="">Default (your default chat model)</option>
            <Show when={!knownModel()}>
              <option value={modelKey(model()!)} selected>{modelLabel(model())}, not available</option>
            </Show>
            <For each={backends()}>{backend =>
              <optgroup label={backend.available ? backend.label : `${backend.label} (unavailable)`}>
                <For each={backend.models}>{m =>
                  <option value={modelKey({ backend: backend.id, model: m.id })}
                    selected={model() != null && modelKey(model()!) == modelKey({ backend: backend.id, model: m.id })}>
                    {m.name}
                  </option>
                }</For>
              </optgroup>
            }</For>
          </select>
          <Show when={(modelInfo(model())?.reasoningEfforts.length ?? 0) > 0}>
            <select class={`w-[110px] ${DIALOG_INPUT_CLASS}`} aria-label="Reasoning effort"
              value={model()?.reasoningEffort ?? ""}
              onChange={ev => chooseEffort(ev.currentTarget.value)}>
              <option value="">Default effort</option>
              <For each={modelInfo(model())!.reasoningEfforts}>{effort =>
                <option value={effort} selected={model()?.reasoningEffort == effort}>{effort}</option>
              }</For>
            </select>
          </Show>
        </div>
      </Show>
    </div>;

  // ---------------------------------------------------------------------------------------------------------------

  const usedBy = () => current()?.usedBy ?? 0;
  const maxHeightPx = () => Math.max(160, window.innerHeight - (store.topToolbarHeightPx() + 5) - BOTTOM_MARGIN_PX);

  return (
    <div ref={el => toolbarDialogContentRef(el)} class="flex shrink-0 flex-col overflow-y-auto"
      style={`max-height: ${maxHeightPx()}px;`}>
      <DialogHeader title={workItem().workRecipe ? "Recipe" : "Work item"}
        description={usedBy() > 0
          ? usedBy() == 1 ? "Used by 1 work item: a change here changes what it does too."
            : `Used by ${usedBy()} work items: a change here changes what they do too.`
          : undefined}>
        <Show when={saveError()}>{message => <div class="mt-[2px] text-[11px] text-red-700">{message()}</div>}</Show>
      </DialogHeader>
      <Show when={workItem().workRecipe} fallback={runSection()}>
        {recipeSection()}
        {applySection()}
      </Show>
      <Show when={!workItem().workRecipe && workItem().field}>{field =>
        <div class={`${SECTION_CLASS} ${DIALOG_NOTE_CLASS}`}>Output field “{field()}”</div>
      }</Show>
      {nameInput()}
      {archetypeSection()}
      {instructionSection()}
      {answerSection()}
      {inputsSection()}
      {modelSection()}
    </div>
  );
}
