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

import type { TableColumn } from "./tabular-item";
import type { Uid } from "../../util/uid";


export interface RowAttachment {
  id: Uid;
  field: string | null;
  placeholder: boolean;
}

export type EmptyCell = { kind: "field"; name: string };

export type RowCell =
  | { kind: "row"; id: Uid }
  | { kind: "attachment"; id: Uid }
  | EmptyCell;

export interface TableRow {
  /** The holder can differ from the row placement in column zero when the row is a link. */
  holderId: Uid;
  cells: RowCell[];
  /** Unnamed placements in attachment order. */
  inline: Uid[];
  /** Named placements outside the visible columns, including hidden fields. */
  overflow: Uid[];
}

// Match Rust str::trim and to_ascii_lowercase. JavaScript trim differs on U+0085 and U+FEFF.
export function fieldName(field: string | null): string {
  return field?.replace(/^\p{White_Space}+|\p{White_Space}+$/gu, "") ?? "";
}

export function fieldKey(name: string): string {
  return name.replace(/[A-Z]/g, c => c.toLowerCase());
}

/**
 * Columns include the row heading and hidden fields. Map ordered placements before following links
 * or substituting work answers. The caller checks access before displaying or editing the result.
 */
export function resolveTableRow(
  rowId: Uid,
  holderId: Uid,
  columns: readonly TableColumn[],
  visibleColumns: number,
  attachments: Iterable<RowAttachment>,
): TableRow {
  const cells: RowCell[] = [{ kind: "row", id: rowId }];
  const named = new Map<string, number>();
  for (let column = 1; column < columns.length; ++column) {
    const name = fieldName(columns[column].name);
    const key = fieldKey(name);
    if (!name || named.has(key)) { throw new Error("Expected unique, nonempty column field names."); }
    named.set(key, column);
    cells.push({ kind: "field", name });
  }

  const inline: Uid[] = [];
  const overflow: Uid[] = [];
  const seen = new Set<string>();
  for (const attachment of attachments) {
    const name = fieldName(attachment.field);
    if (!name) {
      if (!attachment.placeholder) { inline.push(attachment.id); }
      continue;
    }
    if (attachment.placeholder) { throw new Error("A placeholder cannot have a field name."); }
    const key = fieldKey(name);
    if (seen.has(key)) { throw new Error(`Duplicate attachment field: ${name}.`); }
    seen.add(key);
    const column = named.get(key);
    if (column != null) { cells[column] = { kind: "attachment", id: attachment.id }; }
    if (column == null || column >= visibleColumns) { overflow.push(attachment.id); }
  }
  return { holderId, cells, inline, overflow };
}
