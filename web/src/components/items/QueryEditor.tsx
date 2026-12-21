/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { createEffect, createSignal, onCleanup, type JSX } from "solid-js";
import { MOUSE_RIGHT } from "../../input/mouse_down";
import { itemCanEdit } from "../../items/base/capabilities-item";
import { ItemType } from "../../items/base/item";
import {
  QUERY_MAX_INPUT_HEIGHT_PX, QUERY_WORKSPACE_CONTROLS_HEIGHT_PX, QUERY_WORKSPACE_SETTINGS_ROW_GAP_PX,
  QUERY_WORKSPACE_SETTINGS_ROW_HEIGHT_PX, setQueryText,
} from "../../items/query-workspace";
import { arrangeNow } from "../../layout/arrange";
import { VeFns } from "../../layout/visual-element";
import { useStore } from "../../store/StoreProvider";
import type { VisualElementProps } from "../VisualElement";

const QUERY_WORKSPACE_SEND_BUTTON_WIDTH_PX = 34;

export const normalizeQueryText = (text: string) => text.replace(/\u200B/g, "").trim();

export function resizeComposer(el: HTMLTextAreaElement): number {
  el.style.height = "0px";
  const height = Math.min(QUERY_MAX_INPUT_HEIGHT_PX, Math.max(QUERY_WORKSPACE_CONTROLS_HEIGHT_PX, el.scrollHeight));
  el.style.height = `${height}px`;
  el.style.overflowY = el.scrollHeight > QUERY_MAX_INPUT_HEIGHT_PX ? "auto" : "hidden";
  return height;
}

interface EditorOptions {
  text: () => string,
  controls?: readonly string[],
  settings?: () => HTMLElement | undefined,
  enabled?: () => boolean,
  onEdit?: () => void,
  onFocusHandled?: () => void,
}

/** Shared desktop text-edit session for Search and the initial New Chat input. */
export function createQueryEditor(props: VisualElementProps, options: EditorOptions) {
  const store = useStore();
  const queryText = options.text;
  const canEdit = () => options.enabled?.() !== false && itemCanEdit(props.visualElement.displayItem);
  const vePath = () => VeFns.veToPath(props.visualElement);
  const [height, setHeight] = createSignal(QUERY_WORKSPACE_CONTROLS_HEIGHT_PX);
  const resize = () => { if (queryInput) { setHeight(resizeComposer(queryInput)); } };
  const [pendingInputFocus, setPendingInputFocus] = createSignal<{ caretIdx: number, selectAll: boolean } | null>(null);
  const [forceNonEditing, setForceNonEditing] = createSignal(false);
  let queryInput: HTMLTextAreaElement | undefined;
  let queryInputShell: HTMLDivElement | undefined;
  const isEditing = () => canEdit() && store.overlay.textEditInfo()?.itemPath == vePath() && !forceNonEditing();
  const editingDomId = () => vePath() + ":title";
  const exitEditMode = () => {
    if (!isEditing()) { return; }
    setForceNonEditing(true);
    setPendingInputFocus(null);
    options.onFocusHandled?.();
    window.getSelection()?.removeAllRanges();
    if (queryInput) {
      queryInput.value = queryText();
      queryInput.blur();
    }
    store.overlay.setTextEditInfo(store.history, null, true);
    arrangeNow(store, "query-exit-edit");
  };

  const save = () => {
    const text = queryInput ? normalizeQueryText(queryInput.value) : queryText();
    setQueryText(store, props.visualElement.displayItem.id, text);
    return text;
  };
  const commit = () => {
    const text = isEditing() ? save() : queryText();
    exitEditMode();
    return text;
  };
  const requestEditMode = (caretIdx: number, selectAll: boolean = false, focusInput: boolean = true) => {
    if (!canEdit()) {
      return;
    }
    setForceNonEditing(false);
    setPendingInputFocus(focusInput ? { caretIdx, selectAll } : null);
    options.onEdit?.();
    if (!isEditing()) {
      store.overlay.setTextEditInfo(store.history, { itemPath: vePath(), itemType: ItemType.Query });
    }
  };

  const buttons = new Map<string, HTMLButtonElement>();
  const tab = (ev: KeyboardEvent) => {
    ev.preventDefault();
    ev.stopPropagation();
    // New Chat can add or remove controls as profiles, models and tools change. Tab follows the
    // rendered order, with just the selected radio as a stop within a native radio group.
    const settings = options.settings?.()?.querySelectorAll<HTMLElement>("button, select, input:not([type=radio]), input:checked");
    const order = [queryInput, buttons.get("send"), ...(options.controls ?? []).map(name => buttons.get(name)),
      ...Array.from(settings ?? [])].filter((el): el is HTMLElement => !!el?.isConnected && !el.matches(":disabled"));
    if (order.length == 0) { return; }
    const index = Math.max(0, order.indexOf(ev.target as HTMLElement));
    const next = order[(index + (ev.shiftKey ? -1 : 1) + order.length) % order.length];
    if (next != queryInput) { next.focus(); return; }
    if (!isEditing()) { requestEditMode(queryText().length, false, false); }
    requestAnimationFrame(() => {
      queryInput?.focus();
      queryInput?.setSelectionRange(queryInput.value.length, queryInput.value.length);
    });
  };
  const control = (name: string) => ({
    buttonRef: (el: HTMLButtonElement) => { buttons.set(name, el); },
    onTabKey: tab,
  });

  const queryInputMouseDown = (ev: MouseEvent) => {
    if (ev.button == MOUSE_RIGHT) {
      return;
    }
    if (!canEdit()) {
      ev.preventDefault();
      ev.stopPropagation();
      store.history.setFocus(vePath());
      arrangeNow(store, "query-focus-only");
      return;
    }
    ev.stopPropagation();
    if (ev.detail >= 3) {
      ev.preventDefault();
      if (isEditing()) {
        queryInput?.focus();
        queryInput?.select();
      } else {
        requestEditMode(queryText().length, true);
      }
      return;
    }
    if (!isEditing()) {
      requestEditMode(queryText().length, false, !(ev.target instanceof HTMLTextAreaElement));
    }
  };

  createEffect(() => {
    queryText();
    props.visualElement.boundsPx.w;
    const raf = requestAnimationFrame(resize);
    onCleanup(() => cancelAnimationFrame(raf));
  });

  createEffect(() => {
    const pending = pendingInputFocus();
    if (!pending) { return; }
    if (options.enabled?.() === false) { setPendingInputFocus(null); return; }
    if (!isEditing()) { return; }
    const raf = requestAnimationFrame(() => {
      const el = queryInput;
      if (el?.isConnected) {
        el.focus();
        if (pending.selectAll && normalizeQueryText(el.value)) {
          // Focus or a click can move the caret after the first selection.
          const select = () => { if (el.isConnected && document.activeElement === el) { el.select(); } };
          select();
          requestAnimationFrame(select);
          window.setTimeout(select, 0);
        } else {
          el.setSelectionRange(pending.caretIdx, pending.caretIdx);
        }
      }
      setPendingInputFocus(null);
      options.onFocusHandled?.();
    });
    onCleanup(() => cancelAnimationFrame(raf));
  });

  const initialTopPx = (aboveInputPx = 0) => {
    const h = props.visualElement.boundsPx.h;
    const group = aboveInputPx + height() + QUERY_WORKSPACE_SETTINGS_ROW_GAP_PX + QUERY_WORKSPACE_SETTINGS_ROW_HEIGHT_PX;
    return Math.max(0, Math.min(h - group - 24, Math.round(h * 0.45 - aboveInputPx - height() / 2)));
  };

  function Input(input: {
    width: number,
    placeholder: string,
    label: string,
    icon: string,
    disabled?: boolean,
    title?: string,
    submit: () => void,
    onKey?: (ev: KeyboardEvent) => boolean,
    onInput?: (el: HTMLTextAreaElement) => void,
    events?: JSX.TextareaHTMLAttributes<HTMLTextAreaElement>,
    children?: JSX.Element,
  }) {
    const keyDownHandler = (ev: KeyboardEvent) => {
      if (ev.isComposing || input.onKey?.(ev)) { ev.stopPropagation(); return; }
      if (ev.key == "Tab") { tab(ev); return; }
      if (ev.key == "Escape" || (ev.key == "Enter" && !ev.shiftKey)) {
        ev.preventDefault();
        ev.stopPropagation();
        if (ev.key == "Escape") { exitEditMode(); } else { input.submit(); }
      }
    };
    return (
      <div ref={queryInputShell}
        class="border border-[#999] rounded-xs bg-white overflow-hidden"
        style={`width: ${input.width}px; height: ${height()}px;`}
        onMouseDown={queryInputMouseDown}>
        <div class="relative flex items-end h-full overflow-hidden pl-2.5 pr-[4px]"
          style="font-size: 16px;">
          {input.children}
          <textarea id={editingDomId()}
            ref={queryInput}
            class="block min-w-0 grow resize-none border-0 bg-transparent py-[9px] pl-0 pr-0 text-black outline-hidden"
            style={`height: ${height()}px; font-size: 16px; line-height: 24px; user-select: text;`}
            value={queryText()}
            rows={1}
            placeholder={input.placeholder}
            readOnly={!canEdit() || !isEditing()}
            spellcheck={canEdit() && isEditing()}
            onMouseDown={queryInputMouseDown}
            onKeyDown={keyDownHandler}
            {...input.events}
            onInput={ev => {
              input.onInput?.(ev.currentTarget);
              resize();
            }} />
          <button
            ref={control("send").buttonRef}
            class="mb-[4px] ml-[6px] flex shrink-0 cursor-pointer items-center justify-center rounded-xs border border-[#999] bg-white text-black disabled:cursor-default disabled:opacity-40"
            style={`width: ${QUERY_WORKSPACE_SEND_BUTTON_WIDTH_PX}px; height: ${QUERY_WORKSPACE_SEND_BUTTON_WIDTH_PX}px;`}
            type="button"
            title={input.title ?? input.label}
            aria-label={input.label}
            disabled={input.disabled}
            onMouseDown={(ev) => {
              ev.preventDefault();
              ev.stopPropagation();
              input.submit();
            }}
            onMouseUp={(ev) => {
              ev.preventDefault();
              ev.stopPropagation();
            }}
            onKeyDown={(ev) => {
              ev.stopPropagation();
              if (ev.key == "Tab") {
                tab(ev);
                return;
              }
              if (ev.key == "Enter") {
                ev.preventDefault();
                input.submit();
              }
            }}>
            <i class={input.icon} />
          </button>
        </div>
      </div>
    );
  }

  return {
    Input, control, tab, initialTopPx, commit, save, exitEditMode, requestEditMode, isEditing, resize,
    input: () => queryInput, shell: () => queryInputShell, focusPending: () => pendingInputFocus() != null,
  };
}

export function QuerySettingsRow(props: { paddingRight?: number, children: JSX.Element }) {
  return (
    <div
      class="flex w-full items-center justify-end gap-2 text-control-text"
      style={`height: ${QUERY_WORKSPACE_SETTINGS_ROW_HEIGHT_PX}px; margin-top: ${QUERY_WORKSPACE_SETTINGS_ROW_GAP_PX}px; ` +
        `padding-right: ${props.paddingRight ?? 0}px; ` +
        `font-size: 13px; line-height: 20px;`}
      onMouseDown={(ev) => ev.stopPropagation()}
      onMouseUp={(ev) => ev.stopPropagation()}
      onClick={(ev) => ev.stopPropagation()}>
      {props.children}
    </div>
  );
}
