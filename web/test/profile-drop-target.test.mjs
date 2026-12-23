/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import assert from "node:assert/strict";
import test from "node:test";
import { profileDropTarget } from "../src/components/items/profileDropTarget.ts";

const buttons = [
  { left: 0, right: 110, top: 0, bottom: 32 },
  { left: 122, right: 200, top: 0, bottom: 32 },
  { left: 0, right: 54, top: 38, bottom: 70 },
  { left: 66, right: 176, top: 38, bottom: 70 },
];

test("dropping on the center of a neighbor moves into its position in either direction", () => {
  assert.deepEqual(profileDropTarget(buttons, 0, 161, 16), { to: 1, index: 1, after: true });
  assert.deepEqual(profileDropTarget(buttons, 1, 55, 16), { to: 0, index: 0, after: false });
});

test("a drop on either side of a wrapped gap has the same saved index and marks the chosen row", () => {
  assert.deepEqual(profileDropTarget(buttons, 0, 198, 16), { to: 1, index: 1, after: true });
  assert.deepEqual(profileDropTarget(buttons, 0, 2, 54), { to: 1, index: 2, after: false });
  assert.deepEqual(profileDropTarget(buttons, 3, 198, 16), { to: 2, index: 1, after: true });
  assert.deepEqual(profileDropTarget(buttons, 3, 2, 54), { to: 2, index: 2, after: false });
});

test("drops in the gaps and beyond the first and last buttons can move to either end", () => {
  assert.equal(profileDropTarget(buttons, 3, 116, 16).to, 1);
  assert.equal(profileDropTarget(buttons, 3, -3, 16).to, 0);
  assert.equal(profileDropTarget(buttons, 0, 181, 54).to, 3);
});

test("the source, both adjacent gaps and drops away from the buttons leave the order alone", () => {
  for (const [x, y] of [[150, 16], [116, 16], [202, 16], [3, 54], [244, 16], [26, 100]]) {
    assert.equal(profileDropTarget(buttons, 1, x, y), null);
  }
});
