### Changing items

Give infumap_update a list of changes, one per item.

{"version":2,"changes": [{"item": "infumap://<item>", "set": {"title": "New title"}}]}

- "set" takes the properties listed under Item properties for this type. Give only what changes. Omitted properties and those given as null stay unchanged.
- "clear" lists optional values to remove: a note's "url", or its fixed "h" so its height follows its text again; a composite's "title"; an "endDate" on a calendar page.
- Read with infumap_get_fragment and "fields":true to get editable properties as {"item": …, "set": {…}}. Keep only the properties you want to change. To see named attachments, read the item normally.
- A note's "text" replaces all of its text, with the same Markdown as a new note. A file's, image's or text item's "title" is its file name; their contents can't change.
- "x", "y", "w" and "h" are for items on spatial pages, "date" and "endDate" for items on calendar pages, and "pinned" for items in list pages.
- An item a page shows through a link item has the link item's place and size: to move or resize it there, change the link item, by the link after [↗ link]. A change to the item itself shows everywhere it appears.
- "convertTo" changes an item's type, as the UI's conversions do: a page with the table layout to "table" and a table to "page"; a document page to "composite" and a composite to "page". Its items stay in it. Only an item directly on a page converts, and a page needs the layout first, set in an earlier call. "set" in the same change takes the properties of the new type. No other type changes: for those, add an item of the new type and trash the old one.

#### Table columns

- To change a table or table-layout page without changing row values, use "set". For example, {"hideColumn":"Summary","showColumn":"Evidence"} hides Summary and shows Evidence. Showing a field restores its saved width and alignment or adds a new column. {"removeColumn":"Summary"} forgets the column settings. {"rowHeading":"Company"} edits the first heading.
- To reorder or resize, give "columns" as for a new table, starting with the row heading. For example, {"columns":["Company","Country",{"name":"Rating","w":3},"Summary"]}. Omitted fields become hidden. A sort follows its field or resets to the row if hidden. Include "hiddenColumns" only to replace the complete hidden list, as in an undo.
- To rename a field and its attachments on direct rows, use "renameField" alone in a call. This includes work outputs. Add "includeLinks":true only to include linked items you own and can edit. A row with both fields blocks the rename. Other views and work inputs keep their names. There is no automatic undo.

{"version":2,"changes":[{"item":"infumap://<companies>","renameField":{"from":"Summary","to":"Overview"}}]}

#### Moving and trashing

- "moveTo" moves the item and its contents. Use {"into":container} with optional "position", "after" or "before" in manual order, {"below":item} to stack items, or {"attachTo":item} to attach. For a spatial page include "x" and "y" in "set". For a calendar page include "date". Moving keeps the item's width and leaving a container unpins it.
- {"attachTo":"infumap://<toyota>","field":"Summary"} moves a value into Toyota's empty Summary field. Omit "field" to keep the attachment's existing name. Use "field":"" to clear it. Moving an attachment to a child position also clears its name. An undo may include "before" with a sibling link to restore attachment order.
- Moving a row keeps all its attachments and their names. A composite left with one item is replaced by it, and one left empty is deleted. Items in a group stay grouped only if the whole group moves to the same page in one call.
- "trash": true moves an item, with what is in it, to the trash, and a change with it has nothing else. The home, trash and dock pages, and the Queries page and everything in it, can't be moved or trashed.
- An item in the trash can't be changed, but a change with only "moveTo" restores it to where that says: that is what a trash's undo does.
- Use infumap_work to change a work item itself. Moving or trashing an item a work item is attached to, or a table row, takes the work item with it.

Changes apply in order, each to the state the ones before it leave. A call is checked whole: with any problem, nothing changes, and every problem is listed with its path, such as changes[2].set.title. At most 500 changes go in one call.

Reversible changes include an "undo" that restores the previous values. A moved item comes back with "in", where it is now, and a trashed one with "trashed": true. To undo a call, send its undo changes, in reverse order, in one call. A warning says what an undo can't restore exactly.

#### Example

Rename a file, make a note a heading, move a page onto a spatial page and trash an old note:

{"version":2,"changes": [
  {"item": "infumap://<file>", "set": {"title": "20240312_Acme expands into Europe.pdf"}},
  {"item": "infumap://<note>", "set": {"text": "Kyoto options", "style": "heading2"}},
  {"item": "infumap://<page>", "moveTo": {"into": "infumap://<spatial page>"}, "set": {"x": 2, "y": 14}},
  {"item": "infumap://<old note>", "trash": true}]}
