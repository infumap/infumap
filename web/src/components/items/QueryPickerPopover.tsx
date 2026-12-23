/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { Show, createEffect, createSignal, onCleanup, type JSX } from "solid-js";
import { Portal } from "solid-js/web";
import { Z_INDEX_GLOBAL_APP_OVERLAY } from "../../constants";
import { DIALOG_SURFACE_CLASS } from "../library/dialogStyle";
import type { QueryItem } from "../../items/query-item";

export interface QueryPickerProps {
  queryItem: () => QueryItem,
  disabled?: () => boolean,
  beforeChange?: () => void,
  note?: () => string | null,
  buttonRef?: (el: HTMLButtonElement) => void,
  onTabKey?: (ev: KeyboardEvent) => void,
  /** Full-size field on the New Chat page. */
  expanded?: boolean,
  /** Shorter labels, for the chat panel's narrow row. */
  compact?: boolean,
}

interface PopoverProps {
  expanded?: boolean,
  label: JSX.Element,
  title: string,
  ariaLabel: string,
  buttonClass?: string,
  /** Replaces the pill style, and its chevron, for a button that sits among other buttons rather than pills. */
  buttonAppearance?: { class: string, style?: string },
  width?: number,
  /** Open over the trigger so the controls are close to the pointer. */
  centerOnButton?: boolean,
  /** Fill the visible query workspace instead of opening next to the button. */
  fillWorkspace?: boolean,
  /** No chevron and less padding, for a narrow row such as the chat panel's. The button still reads as a pill. */
  compact?: boolean,
  disabled?: boolean,
  buttonRef?: (el: HTMLButtonElement) => void,
  onTabKey?: (ev: KeyboardEvent) => void,
  onOpen?: () => void,
  children: (close: () => void) => JSX.Element,
}

export const stopQueryPickerEvent = (ev: Event) => ev.stopPropagation();

/** Shared placement, keyboard containment and focus return for query configuration dialogs. */
export function QueryPickerPopover(props: PopoverProps) {
  const [open, setOpen] = createSignal(false);
  const [anchor, setAnchor] = createSignal<DOMRect | null>(null);
  let button: HTMLButtonElement | undefined;
  let panel: HTMLDivElement | undefined;
  const close = () => {
    setOpen(false);
    queueMicrotask(() => { if (button?.isConnected) { button.focus(); } });
  };
  const workspace = () => props.fillWorkspace ? button?.closest("[data-query-workspace]") : null;
  const updateAnchor = () => setAnchor((workspace() ?? button)?.getBoundingClientRect() ?? null);
  // A right click means Back in Infumap, and over a picker it closes it, as a press outside it does. The panel is
  // portalled outside the app's main div, so the app's own handling (and its suppression of the browser menu) does not
  // reach it. Shift+right-click in the filter field keeps the browser's menu, as in the app's text editors.
  const panelMouseDown = (ev: MouseEvent) => {
    ev.stopPropagation();
    if (ev.button == 2 && !(ev.shiftKey && (ev.target instanceof HTMLInputElement || ev.target instanceof HTMLTextAreaElement))) { close(); }
  };
  const suppressContextMenu = (ev: MouseEvent) => {
    if (ev.shiftKey && (ev.target instanceof HTMLInputElement || ev.target instanceof HTMLTextAreaElement)) { return; }
    ev.preventDefault();
  };

  createEffect(() => {
    if (props.disabled && open()) { close(); }
  });
  createEffect(() => {
    if (!open()) { return; }
    queueMicrotask(() => {
      const target = panel?.querySelector<HTMLElement>("[data-picker-autofocus]:not([disabled])")
        ?? panel?.querySelector<HTMLElement>("input:not([disabled]), textarea:not([disabled]), select:not([disabled]), button:not([disabled]), summary, [tabindex='0']") ?? panel;
      target?.focus();
    });
    const escape = (ev: KeyboardEvent) => {
      if (ev.key == "Escape") { ev.preventDefault(); ev.stopImmediatePropagation(); close(); }
    };
    window.addEventListener("keydown", escape, true);
    window.addEventListener("resize", updateAnchor);
    window.addEventListener("scroll", updateAnchor, true);
    const pane = workspace();
    if (pane) {
      const observer = new ResizeObserver(updateAnchor);
      observer.observe(pane);
      onCleanup(() => observer.disconnect());
    }
    onCleanup(() => {
      window.removeEventListener("keydown", escape, true);
      window.removeEventListener("resize", updateAnchor);
      window.removeEventListener("scroll", updateAnchor, true);
    });
  });

  const panelStyle = () => {
    const rect = anchor();
    const margin = 8;
    if (rect && workspace()) {
      const left = Math.max(0, rect.left) + margin;
      const top = Math.max(0, rect.top) + margin;
      const width = Math.max(0, Math.min(window.innerWidth, rect.right) - left - margin);
      const height = Math.max(0, Math.min(window.innerHeight, rect.bottom) - top - margin);
      return `left: ${left}px; top: ${top}px; width: ${width}px; height: ${height}px; z-index: ${Z_INDEX_GLOBAL_APP_OVERLAY + 1};`;
    }
    const width = Math.min(props.width ?? 420, Math.max(0, window.innerWidth - margin * 2));
    const availableHeight = Math.max(0, window.innerHeight - margin * 2);
    const clampLeft = (left: number) => Math.max(margin, Math.min(left, window.innerWidth - width - margin));
    if (rect && props.centerOnButton) {
      const left = clampLeft(rect.left + (rect.width - width) / 2);
      const centerY = rect.top + rect.height / 2 - margin;
      // Translate by a fraction of the panel's own height so it stays centered as fields appear or wrap.
      const offset = `clamp(0px, calc(${centerY}px - 50%), calc(${availableHeight}px - 100%))`;
      return `left: ${left}px; top: ${margin}px; transform: translateY(${offset}); width: ${width}px; max-height: ${Math.min(520, availableHeight)}px; z-index: ${Z_INDEX_GLOBAL_APP_OVERLAY + 1};`;
    }
    const gap = 6;
    const above = rect == null ? 0 : rect.top - margin - gap;
    const below = rect == null ? availableHeight : window.innerHeight - rect.bottom - margin - gap;
    const placeAbove = above > below;
    const height = Math.max(0, Math.min(520, placeAbove ? above : below, availableHeight));
    // Open towards the middle of the window: from the button's left edge when it is in the left half.
    const preferredLeft = rect == null ? margin
      : rect.left + rect.width / 2 < window.innerWidth / 2 ? rect.left : rect.right - width;
    const left = clampLeft(preferredLeft);
    const vertical = rect == null ? `top: ${margin}px;` : placeAbove
      ? `bottom: ${Math.max(margin, window.innerHeight - rect.top + gap)}px;`
      : `top: ${rect.bottom + gap}px;`;
    return `left: ${left}px; ${vertical} width: ${width}px; max-height: ${height}px; z-index: ${Z_INDEX_GLOBAL_APP_OVERLAY + 1};`;
  };
  const panelKeyDown = (ev: KeyboardEvent) => {
    ev.stopPropagation();
    if (panel == null) { return; }
    const target = ev.target instanceof HTMLElement ? ev.target : null;
    if ((ev.key == "ArrowDown" || ev.key == "ArrowUp") && target?.getAttribute("role") == "radio") {
      const group = target.closest("[role='radiogroup']");
      const options = Array.from(group?.querySelectorAll<HTMLElement>("[role='radio']:not([disabled]):not([aria-disabled='true'])") ?? []);
      const index = options.indexOf(target);
      if (index >= 0) {
        ev.preventDefault();
        options[(index + (ev.key == "ArrowDown" ? 1 : -1) + options.length) % options.length]?.focus();
      }
    }
    if (ev.key != "Tab") { return; }
    const elements = Array.from(panel.querySelectorAll<HTMLElement>("button:not([disabled]), input:not([disabled]), textarea:not([disabled]), select:not([disabled]), summary, [tabindex='0']"))
      .filter(el => el.getClientRects().length > 0 && el.getAttribute("aria-disabled") != "true");
    if (elements.length == 0) { ev.preventDefault(); panel.focus(); return; }
    const first = elements[0];
    const last = elements[elements.length - 1];
    // A focused control may disappear or become disabled while a request or save starts.
    if (!elements.includes(document.activeElement as HTMLElement)) {
      ev.preventDefault(); (ev.shiftKey ? last : first)?.focus(); return;
    }
    if (ev.shiftKey && document.activeElement == first) { ev.preventDefault(); last?.focus(); }
    else if (!ev.shiftKey && document.activeElement == last) { ev.preventDefault(); first?.focus(); }
  };

  const buttonClass = () => {
    if (props.buttonAppearance) { return props.buttonAppearance.class; }
    const base = "flex min-w-0 items-center border border-control-border bg-white text-control-text hover:bg-control-hover disabled:cursor-default disabled:opacity-50";
    return props.expanded
      ? `${base} h-8 w-[320px] max-w-full cursor-pointer gap-2 rounded-control px-2.5`
      : `${base} h-[22px] gap-1 overflow-hidden rounded-md ${props.compact ? "px-1.5" : "px-2"} text-[12px] leading-[18px] ${props.buttonClass ?? ""}`;
  };
  return <>
    <button
      ref={el => { button = el; props.buttonRef?.(el); }} type="button" disabled={props.disabled}
      class={buttonClass()} style={props.buttonAppearance?.style} title={props.title}
      aria-label={props.ariaLabel} aria-haspopup="dialog" aria-expanded={open()}
      onMouseDown={stopQueryPickerEvent} onMouseUp={stopQueryPickerEvent}
      onClick={ev => {
        ev.stopPropagation();
        if (open()) { close(); }
        else { updateAnchor(); props.onOpen?.(); setOpen(true); }
      }}
      onKeyDown={ev => { ev.stopPropagation(); if (ev.key == "Tab" && !open()) { props.onTabKey?.(ev); } }}>
      {props.label}<Show when={props.buttonAppearance == null && !props.compact}><i class="bi-chevron-expand ml-auto shrink-0 text-[10px]" /></Show>
    </button>
    <Show when={open()}>
      <Portal mount={document.body}>
        <div class="fixed inset-0" style={`z-index: ${Z_INDEX_GLOBAL_APP_OVERLAY};`}
          onMouseDown={ev => { ev.stopPropagation(); close(); }} onClick={stopQueryPickerEvent}
          onContextMenu={suppressContextMenu} />
        <div ref={panel} tabindex={-1} role="dialog" aria-modal="true" aria-label={props.ariaLabel}
          class={`fixed flex flex-col overflow-hidden ${DIALOG_SURFACE_CLASS}`}
          style={panelStyle()} onMouseDown={panelMouseDown} onMouseUp={stopQueryPickerEvent}
          onContextMenu={suppressContextMenu}
          onClick={stopQueryPickerEvent} onKeyDown={panelKeyDown} onKeyUp={stopQueryPickerEvent}>
          {props.children(close)}
        </div>
      </Portal>
    </Show>
  </>;
}
