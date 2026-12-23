/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

type ButtonBounds = Pick<DOMRect, "left" | "right" | "top" | "bottom">;

/** Keep the buttons still during a drag. Moving them under the pointer can change where a long name wraps. */
export function profileDropTarget(buttons: readonly ButtonBounds[], from: number, x: number, y: number) {
  // Include the gaps between buttons, but let a drop outside the profile rows cancel the move.
  const index = buttons.findIndex(rect =>
    y >= rect.top - 3 && y <= rect.bottom + 3 && x >= rect.left - 8 && x <= rect.right + 8);
  if (index < 0 || index == from) { return null; }

  const rect = buttons[index];
  // Near the center of a neighbor, favor moving into its place in either direction.
  const middle = (rect.left + rect.right) / 2;
  const after = Math.abs(x - middle) <= 2 ? index > from : x > middle;
  const gap = after ? index + 1 : index;
  const to = gap > from ? gap - 1 : gap;
  return to == from ? null : { to, index, after };
}
