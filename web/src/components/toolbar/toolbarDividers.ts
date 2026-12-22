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

// The toolbar's divider lines are fixed, positioned from the window's right edge. TODO (LOW): don't use fixed layout.

import { createSignal, onCleanup } from "solid-js";
import type { StoreContextModel } from "../../store/StoreProvider";

const ICON_BUTTON_WIDTH_PX = 24; // InfuIconButton: 21px wide, 3px left margin.

const [buttonsWidthPx, setButtonsWidthPx] = createSignal(0);

/** The work badge and collection name can both change width while the toolbar is open. */
export function measureToolbarButtons(el: HTMLElement): void {
  const observer = new ResizeObserver(() => { if (el.isConnected) { setButtonsWidthPx(el.offsetWidth); } });
  observer.observe(el);
  onCleanup(() => observer.disconnect());
}

/** Midway between the icons either side. Estimate the width until the first measurement. */
export function toolbarRightDividerRightPx(store: StoreContextModel): number {
  const iconCount = store.user.getUserMaybe() ? 7 : 4;
  return (buttonsWidthPx() || 8 + iconCount * ICON_BUTTON_WIDTH_PX) + 5;
}

/** Before an item's info and id buttons, midway between the info button and the 16px of space left of it. */
export function toolbarInfoDividerRightPx(store: StoreContextModel): number {
  return toolbarRightDividerRightPx(store) + 63;
}
