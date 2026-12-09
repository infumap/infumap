/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { For, Show, createSignal, type JSX } from "solid-js";
import { MOUSE_LEFT } from "../input/mouse_down";
import type { StoreContextModel } from "../store/StoreProvider";

export type ChatPanelCorner = "bottom-right" | "bottom-left" | "top-right" | "top-left";

export const CHAT_PANEL_MARGIN_PX = 12;
const DEFAULT_WIDTH_PX = 420;
const MIN_WIDTH_PX = 320;
const MIN_HEIGHT_PX = 160;
/** Movement before a press on the header becomes a move, so a click on it stays a click. */
const MOVE_THRESHOLD_PX = 4;
const HANDLE_PX = 6;

interface StoredLayout {
  corner: ChatPanelCorner,
  widthPx: number,
  heightPx: number | null,
}

// Per browser, not per user: where the panel fits depends on the screen, not the account.
const STORAGE_KEY = "infumap.chatPanel.layout";
const CORNERS: Array<ChatPanelCorner> = ["bottom-right", "bottom-left", "top-right", "top-left"];

function loadLayout(): StoredLayout {
  const fallback: StoredLayout = { corner: "bottom-right", widthPx: DEFAULT_WIDTH_PX, heightPx: null };
  try {
    const stored = JSON.parse(localStorage.getItem(STORAGE_KEY) ?? "{}") as Partial<StoredLayout>;
    return {
      corner: CORNERS.includes(stored.corner as ChatPanelCorner) ? stored.corner as ChatPanelCorner : fallback.corner,
      widthPx: typeof stored.widthPx == "number" && Number.isFinite(stored.widthPx) ? stored.widthPx : fallback.widthPx,
      heightPx: typeof stored.heightPx == "number" && Number.isFinite(stored.heightPx) ? stored.heightPx : null,
    };
  } catch {
    return fallback;
  }
}

type Edge = "left" | "right" | "top" | "bottom";

type Gesture =
  | { kind: "press", startX: number, startY: number, offsetX: number, offsetY: number }
  | { kind: "move", offsetX: number, offsetY: number, x: number, y: number, w: number, h: number }
  | { kind: "resize", edges: Array<Edge>, startX: number, startY: number, startW: number, startH: number, moved: boolean };

/**
 * Where the chat panel sits and how big it is. It is always anchored to a corner of the window: dragged by its header
 * it follows the pointer, then snaps to the nearest corner. Its edges away from that corner resize it.
 *
 * Height: until the user sets one, the panel grows with its content up to the window's height, as it did before it
 * could be resized. Dragging a top or bottom edge sets a fixed height, and the latest exchange then scrolls inside
 * it. Treating the set height as a cap that the content grows into was rejected: dragging an edge past short content
 * would do nothing, or the panel would jump back on release. Double-clicking a top or bottom edge returns to growing
 * with the content, and double-clicking a side edge restores the default width. A new chat has no body to scroll, so it always takes the composer's own height.
 */
export function createChatPanelGeometry(store: StoreContextModel, panel: () => HTMLElement | undefined, hasBody: () => boolean) {
  const initial = loadLayout();
  const [corner, setCorner] = createSignal<ChatPanelCorner>(initial.corner);
  const [widthPx, setWidthPx] = createSignal(initial.widthPx);
  const [heightPx, setHeightPx] = createSignal<number | null>(initial.heightPx);
  const [gesture, setGesture] = createSignal<Gesture | null>(null);

  const save = () => {
    const layout: StoredLayout = { corner: corner(), widthPx: widthPx(), heightPx: heightPx() };
    try { localStorage.setItem(STORAGE_KEY, JSON.stringify(layout)); } catch { /* storage full or off */ }
  };

  const topInsetPx = () => store.topToolbarHeightPx() + CHAT_PANEL_MARGIN_PX;
  const maxWidthPx = () => Math.max(MIN_WIDTH_PX, store.desktopBoundsPx().w - CHAT_PANEL_MARGIN_PX * 2);
  const maxHeightPx = () => Math.max(MIN_HEIGHT_PX, store.desktopBoundsPx().h - CHAT_PANEL_MARGIN_PX * 2);
  const shownWidthPx = () => Math.min(maxWidthPx(), Math.max(MIN_WIDTH_PX, widthPx()));
  const shownHeightPx = () => {
    const h = heightPx();
    return h == null || !hasBody() ? null : Math.min(maxHeightPx(), Math.max(MIN_HEIGHT_PX, h));
  };
  const isRight = () => corner().endsWith("right");
  const isBottom = () => corner().startsWith("bottom");

  /** The corner nearest the panel's centre. */
  const nearestCorner = (x: number, y: number, w: number, h: number): ChatPanelCorner => {
    const bounds = store.desktopBoundsPx();
    const bottom = y + h / 2 > store.topToolbarHeightPx() + bounds.h / 2;
    const right = x + w / 2 > bounds.w / 2;
    return `${bottom ? "bottom" : "top"}-${right ? "right" : "left"}`;
  };

  const style = (): string => {
    const g = gesture();
    const height = shownHeightPx();
    const size = `width: ${shownWidthPx()}px; max-height: ${maxHeightPx()}px; ${height == null ? "" : `height: ${height}px;`}`;
    if (g?.kind == "move") { return `left: ${g.x}px; top: ${g.y}px; ${size}`; }
    return `${isRight() ? "right" : "left"}: ${CHAT_PANEL_MARGIN_PX}px; ` +
      `${isBottom() ? `bottom: ${CHAT_PANEL_MARGIN_PX}px;` : `top: ${topInsetPx()}px;`} ${size}`;
  };

  const pointerMove = (ev: MouseEvent) => {
    const g = gesture();
    if (g == null) { return; }
    ev.preventDefault();
    ev.stopPropagation();
    if (g.kind == "press") {
      if (Math.abs(ev.clientX - g.startX) < MOVE_THRESHOLD_PX && Math.abs(ev.clientY - g.startY) < MOVE_THRESHOLD_PX) { return; }
      const rect = panel()?.getBoundingClientRect();
      if (rect == null) { return; }
      setGesture({ kind: "move", offsetX: g.offsetX, offsetY: g.offsetY, x: rect.left, y: rect.top, w: rect.width, h: rect.height });
      return;
    }
    if (g.kind == "move") {
      const bounds = store.desktopBoundsPx();
      const x = Math.max(0, Math.min(bounds.w - g.w, ev.clientX - g.offsetX));
      const y = Math.max(store.topToolbarHeightPx(), Math.min(store.topToolbarHeightPx() + bounds.h - g.h, ev.clientY - g.offsetY));
      setGesture({ ...g, x, y });
      return;
    }
    const dx = ev.clientX - g.startX;
    const dy = ev.clientY - g.startY;
    if (!g.moved) { setGesture({ ...g, moved: true }); }
    if (g.edges.includes("left")) { setWidthPx(Math.min(maxWidthPx(), Math.max(MIN_WIDTH_PX, g.startW - dx))); }
    if (g.edges.includes("right")) { setWidthPx(Math.min(maxWidthPx(), Math.max(MIN_WIDTH_PX, g.startW + dx))); }
    if (g.edges.includes("top")) { setHeightPx(Math.min(maxHeightPx(), Math.max(MIN_HEIGHT_PX, g.startH - dy))); }
    if (g.edges.includes("bottom")) { setHeightPx(Math.min(maxHeightPx(), Math.max(MIN_HEIGHT_PX, g.startH + dy))); }
  };

  const pointerUp = (ev: MouseEvent) => {
    const g = gesture();
    window.removeEventListener("mousemove", pointerMove, true);
    window.removeEventListener("mouseup", pointerUp, true);
    setGesture(null);
    // A press on an edge that did not move is left to become a click, so a double-click can reset the size.
    if (g == null || g.kind == "press" || (g.kind == "resize" && !g.moved)) { return; }
    ev.preventDefault();
    ev.stopPropagation();
    if (g.kind == "move") { setCorner(nearestCorner(g.x, g.y, g.w, g.h)); }
    save();
  };

  const listen = () => {
    window.addEventListener("mousemove", pointerMove, true);
    window.addEventListener("mouseup", pointerUp, true);
  };

  /** On the header: a press that moves becomes a move. Its buttons keep their own presses. */
  const headerMouseDown = (ev: MouseEvent) => {
    if (ev.button != MOUSE_LEFT || (ev.target instanceof Element && ev.target.closest("button") != null)) { return; }
    const rect = panel()?.getBoundingClientRect();
    if (rect == null) { return; }
    ev.preventDefault();
    setGesture({ kind: "press", startX: ev.clientX, startY: ev.clientY, offsetX: ev.clientX - rect.left, offsetY: ev.clientY - rect.top });
    listen();
  };

  const startResize = (ev: MouseEvent, edges: Array<Edge>) => {
    if (ev.button != MOUSE_LEFT) { return; }
    const rect = panel()?.getBoundingClientRect();
    if (rect == null) { return; }
    ev.preventDefault();
    ev.stopPropagation();
    setGesture({ kind: "resize", edges, startX: ev.clientX, startY: ev.clientY, startW: rect.width, startH: rect.height, moved: false });
    listen();
  };

  /** The edges away from the anchored corner, and the corner between them. */
  const resizeHandles = (): JSX.Element => {
    const horizontal = (): Edge => isRight() ? "left" : "right";
    const vertical = (): Edge => isBottom() ? "top" : "bottom";
    const cornerCursor = () => (horizontal() == "left") == (vertical() == "top") ? "nwse-resize" : "nesw-resize";
    const fitTitle = "Drag to resize. Double-click to fit the content.";
    const reset = (edges: Array<Edge>) => {
      if (edges.some(edge => edge == "left" || edge == "right")) { setWidthPx(DEFAULT_WIDTH_PX); }
      if (edges.some(edge => edge == "top" || edge == "bottom")) { setHeightPx(null); }
      save();
    };
    const handles = () => [
      { edges: [horizontal()], show: true, cursor: "ew-resize", title: "Drag to resize. Double-click for the default width.",
        style: `${horizontal()}: 0; top: 0; bottom: 0; width: ${HANDLE_PX}px;` },
      { edges: [vertical()], show: hasBody(), cursor: "ns-resize", title: fitTitle,
        style: `${vertical()}: 0; left: 0; right: 0; height: ${HANDLE_PX}px;` },
      { edges: [horizontal(), vertical()], show: hasBody(), cursor: cornerCursor(), title: "Drag to resize. Double-click to reset the size.",
        style: `${horizontal()}: 0; ${vertical()}: 0; width: ${HANDLE_PX * 2}px; height: ${HANDLE_PX * 2}px;` },
    ];
    return <For each={handles()}>{handle =>
      <Show when={handle.show}>
        <div class="absolute z-20" style={`${handle.style} cursor: ${handle.cursor};`} title={handle.title}
          onMouseDown={ev => startResize(ev, handle.edges)}
          onDblClick={ev => { ev.stopPropagation(); reset(handle.edges); }} />
      </Show>
    }</For>;
  };

  /**
   * While a move or resize is under way: a cover that keeps the page from reacting to the pointer and holds the
   * cursor, and, for a move, an outline of where the panel will snap.
   */
  const gestureOverlay = (zIndex: number): JSX.Element => {
    // Not before an edge moves: the cover would take the release of a press, and a double-click would never land.
    const active = () => {
      const g = gesture();
      return g?.kind == "move" || (g?.kind == "resize" && g.moved) ? g : null;
    };
    const target = () => {
      const g = active();
      if (g?.kind != "move") { return null; }
      const c = nearestCorner(g.x, g.y, g.w, g.h);
      return `${c.endsWith("right") ? "right" : "left"}: ${CHAT_PANEL_MARGIN_PX}px; ` +
        `${c.startsWith("bottom") ? `bottom: ${CHAT_PANEL_MARGIN_PX}px;` : `top: ${topInsetPx()}px;`} width: ${g.w}px; height: ${g.h}px;`;
    };
    const cursor = () => {
      const g = active();
      if (g == null || g.kind == "move") { return "default"; }
      if (g.edges.length == 2) { return (g.edges.includes("left")) == (g.edges.includes("top")) ? "nwse-resize" : "nesw-resize"; }
      return g.edges[0] == "left" || g.edges[0] == "right" ? "ew-resize" : "ns-resize";
    };
    return <Show when={active()}>
      <div class="fixed inset-0" style={`z-index: ${zIndex}; cursor: ${cursor()};`} />
      <Show when={target()}>{s =>
        <div class="pointer-events-none fixed rounded-lg border-2 border-dashed border-neutral-400 bg-neutral-500/5"
          style={`${s()} z-index: ${zIndex};`} />
      }</Show>
    </Show>;
  };

  return { style, headerMouseDown, resizeHandles, gestureOverlay };
}
