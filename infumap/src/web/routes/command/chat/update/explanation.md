### Changing items

infumap_update changes the fields of existing items. A call is a list of changes, one per item:

{"changes": [{"item": "infumap://<item>", "set": {"title": "New title"}}]}

- "set" takes the fields Item fields lists for the item's type, with the same values: "title", "text", "style", "x", "y", "align", "color" and so on. Give only what changes: fields left out stay as they are, and so does a field given as null.
- "clear" lists optional values to remove: a note's "url", or its fixed "h" so its height follows its text again; a composite's "title"; an "endDate" on a calendar page.
- To see an item's fields as a change, read it with infumap_get_fragment and "fields": true: you get {"item": …, "set": {…}} with every field it has and its value. Change the values you mean to change, drop the rest, and send it.
- A note's "text" replaces all of its text, with the same Markdown as a new note. A file's, image's or text item's "title" is its file name; their contents can't change.
- "x", "y", "w" and "h" are for items on spatial pages, "date" and "endDate" for items on calendar pages, and "pinned" for items in list pages.
- An item a page shows through a link item has the link item's place and size: to move or resize it there, change the link item, by the link after [↗ link]. A change to the item itself shows everywhere it appears.
- Changing an item's type, moving it to another container, trashing it and changing a table's columns aren't possible yet. Tell the user so rather than working around it.

Changes apply in order, each to the state the ones before it leave. A call is checked whole: with any problem, nothing changes, and every problem is listed with its path, such as changes[2].set.title. At most 500 changes go in one call.

The result lists each change with its "undo": a change that puts back what this one replaced. To undo a call, send its undo changes, in reverse order, in one call. A warning says what an undo can't restore exactly.

#### Example

Rename a file and make a note a heading:

{"changes": [
  {"item": "infumap://<file>", "set": {"title": "20240312_Acme expands into Europe.pdf"}},
  {"item": "infumap://<note>", "set": {"text": "Kyoto options", "style": "heading2"}}]}
