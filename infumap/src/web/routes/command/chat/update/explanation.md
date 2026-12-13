### Changing items

infumap_update changes existing items: their fields, where they are, and whether they are in the trash. A call is a list of changes, one per item:

{"version":2,"changes": [{"item": "infumap://<item>", "set": {"title": "New title"}}]}

- "set" takes the fields Item fields lists for the item's type, with the same values: "title", "text", "style", "x", "y", "align", "color" and so on. Give only what changes: fields left out stay as they are, and so does a field given as null.
- "clear" lists optional values to remove: a note's "url", or its fixed "h" so its height follows its text again; a composite's "title"; an "endDate" on a calendar page.
- To see an item's fields as a change, read it with infumap_get_fragment and "fields": true: you get {"item": …, "set": {…}} with every field it has and its value. Change the values you mean to change, drop the rest, and send it.
- A note's "text" replaces all of its text, with the same Markdown as a new note. A file's, image's or text item's "title" is its file name; their contents can't change.
- "x", "y", "w" and "h" are for items on spatial pages, "date" and "endDate" for items on calendar pages, and "pinned" for items in list pages.
- An item a page shows through a link item has the link item's place and size: to move or resize it there, change the link item, by the link after [↗ link]. A change to the item itself shows everywhere it appears.
- "convertTo" changes an item's type, as the UI's conversions do: a page with the table layout to "table" and a table to "page"; a document page to "composite" and a composite to "page". Its items stay in it. Only an item directly on a page converts, and a page needs the layout first, set in an earlier call. "set" in the same change takes the fields of the new type. No other type changes: for those, add an item of the new type and trash the old one.

#### Changing the view

- "columns" lists the visible columns in their new order. Hidden columns stay. Read with "fields":true to get the current numbers. Start with {"from":0} for the row item. Identify each retained column with "from". A new field column needs "name".
- "name" edits the heading of column 0. On another column it selects which field to display. For example, {"from":2,"name":"Evidence"} switches Summary to Evidence in Companies. Summary values keep their names. Names must be unique across all field columns, including hidden ones.
- Reordering or removing columns leaves every attachment and work input intact. Open ▸N to see fields outside the visible columns. A sort follows its column. Removing the sorted column resets the sort to column 0.

Move Rating before Summary in Companies and add Evidence.

{"version":2,"changes":[{"item":"infumap://<companies>","set":{"columns":[{"from":0},{"from":1},{"from":3},{"from":2},{"name":"Evidence"}]}}]}

#### Moving and trashing

- "moveTo" moves the item and its contents. Use {"into":container} with optional "position", "after" or "before" in manual order, {"below":item} to stack items, or {"attachTo":item} to attach. For a spatial page include "x" and "y" in "set". For a calendar page include "date". Moving keeps the item's width and leaving a container unpins it.
- {"attachTo":"infumap://<toyota>","field":"Summary"} moves a value into Toyota's empty Summary field. Omit "field" to keep the attachment's existing name. Use "field":"" to clear it. Moving an attachment to a child position also clears its name. An undo may include "before" with a sibling link to restore attachment order.
- Moving a row keeps all its attachments and their names. A composite left with one item is replaced by it, and one left empty is deleted. Items in a group stay grouped only if the whole group moves to the same page in one call.
- "trash": true moves an item, with what is in it, to the trash, and a change with it has nothing else. The home, trash and dock pages, and the Queries page and everything in it, can't be moved or trashed.
- An item in the trash can't be changed, but a change with only "moveTo" restores it to where that says: that is what a trash's undo does.
- A work item can't be changed, moved or trashed here: see Work items for what infumap_work does with one. Moving or trashing an item a work item is attached to, or a table row, takes the work item with it.

Changes apply in order, each to the state the ones before it leave. A call is checked whole: with any problem, nothing changes, and every problem is listed with its path, such as changes[2].set.title. At most 500 changes go in one call.

The result lists each change with its "undo": a change that puts back what this one replaced. A moved item comes back with "in", where it is now, and a trashed one with "trashed": true. To undo a call, send its undo changes, in reverse order, in one call. A warning says what an undo can't restore exactly.

#### Example

Rename a file, make a note a heading, move a page onto a spatial page and trash an old note:

{"version":2,"changes": [
  {"item": "infumap://<file>", "set": {"title": "20240312_Acme expands into Europe.pdf"}},
  {"item": "infumap://<note>", "set": {"text": "Kyoto options", "style": "heading2"}},
  {"item": "infumap://<page>", "moveTo": {"into": "infumap://<spatial page>"}, "set": {"x": 2, "y": 14}},
  {"item": "infumap://<old note>", "trash": true}]}
