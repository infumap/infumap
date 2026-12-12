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

import type { Uid } from "../../util/uid";


export interface RowAttachment {
  id: Uid;
  field: string | null;
  placeholder: boolean;
}

export type EmptyCell =
  | { kind: "replace"; id: Uid }
  | { kind: "append"; gaps: number }
  | { kind: "field"; name: string };

export type RowCell =
  | { kind: "row"; id: Uid }
  | { kind: "attachment"; id: Uid }
  | EmptyCell;

export interface TableRow {
  /** The holder can differ from the row placement in column zero when the row is a link. */
  holderId: Uid;
  cells: RowCell[];
  /** Includes real values in hidden columns, in attachment order. */
  leftovers: Uid[];
}

// Match Rust str::trim and to_ascii_lowercase. JavaScript trim differs on U+0085 and U+FEFF.
export function fieldName(field: string | null): string {
  return field?.replace(/^\p{White_Space}+|\p{White_Space}+$/gu, "") ?? "";
}

export function fieldKey(name: string): string {
  return name.replace(/[A-Z]/g, c => c.toLowerCase());
}

/**
 * Bindings include column zero and hidden columns. Map ordered placements before following links
 * or substituting work answers. The caller checks access before displaying or editing the result.
 */
export function resolveTableRow(
  rowId: Uid,
  holderId: Uid,
  bindings: readonly (string | null)[],
  visibleColumns: number,
  attachments: Iterable<RowAttachment>,
): TableRow {
  const cells: RowCell[] = [{ kind: "row", id: rowId }];
  const named = new Map<string, number>();
  const positional: number[] = [];
  for (let column = 0; column < bindings.length; ++column) {
    const name = fieldName(bindings[column]);
    if (column == 0) {
      if (name) { throw new Error("The row column cannot have a field binding."); }
    } else if (name) {
      const key = fieldKey(name);
      if (named.has(key)) { throw new Error(`Duplicate column binding: ${name}.`); }
      named.set(key, column);
      cells.push({ kind: "field", name });
    } else {
      positional.push(column);
      cells.push({ kind: "append", gaps: 0 });
    }
  }

  const leftovers: Uid[] = [];
  const seen = new Set<string>();
  let position = 0;
  for (const attachment of attachments) {
    const name = fieldName(attachment.field);
    let column: number | undefined;
    if (name) {
      if (attachment.placeholder) { throw new Error("A placeholder cannot have a field name."); }
      const key = fieldKey(name);
      if (seen.has(key)) { throw new Error(`Duplicate attachment field: ${name}.`); }
      seen.add(key);
      column = named.get(key);
    } else {
      column = positional[position++];
    }
    if (column != null) {
      cells[column] = attachment.placeholder
        ? { kind: "replace", id: attachment.id }
        : { kind: "attachment", id: attachment.id };
    }
    if (!attachment.placeholder && (column == null || column >= visibleColumns)) {
      leftovers.push(attachment.id);
    }
  }
  for (let i = position; i < positional.length; ++i) {
    cells[positional[i]] = { kind: "append", gaps: i - position };
  }
  return { holderId, cells, leftovers };
}
