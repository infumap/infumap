## Changing items with infumap_update

Give up to 500 changes in order, one per item. Read with infumap_get_fragment and "fields":true for editable properties. Use a normal read for attachments. Copy the item link and send only what changes.

{"changes":[{"item":"infumap://<item_id>","set":{"title":"New title"}}]}

### Editing properties

- "set" replaces the supplied properties. Omitted and null properties stay unchanged. See help topics "items" and "appearance" for properties and "tables" for column edits and field renames.
- Replacing a note's "text" replaces all its inline formatting and links. Include any [links](https://example.com) you want to keep. To remove a link, replace it with its label.
- A file, image or text item's "title" is its filename. Its contents are fixed.
- Use "clear" for a note's fixed "h", a composite's "title" or a calendar item's "endDate". For example, "clear":["h"] restores automatic note height.
- For a "link" item, edit the original to change content everywhere. Use the [↗ link] item to move or resize that placement.
- Use infumap_work for work items. Moving or trashing a holder takes its attachments, including work, with it.

### Moving, converting and trashing

- "moveTo" takes the same destination as "at" in infumap_add. For a spatial page include "x" and "y" in "set". For a calendar page include "date". See topic "placement" for ordering. Moves keep size unless changed in "set". Leaving a container unpins the item.
- To attach a value to Toyota, use "moveTo":{"attachTo":"infumap://<toyota_id>","field":"Summary"}. That field must be empty. Omit "field" to retain its name or use "field":"" for an unnamed attachment. Moving an attachment into a container as a child clears its name.
- A composite left with one item becomes that item. An empty composite disappears. Move a whole group to the same page in one call to keep it grouped.
- "convertTo" works on items directly on a page. Convert between a table and a table-layout page, or between a composite and a document page. Set a page's layout in an earlier call. Children stay together. "set" in the conversion applies to the new type. Move separately.
- Use "trash":true alone with "item". Home, trash, dock, Chats and everything inside Chats are protected from moves and trashing. To restore a trashed item, give only "item" and "moveTo".

Rename a file, style a note, move a page and trash an old note.

{"changes":[
  {"item":"infumap://<file_id>","set":{"title":"20240312_Acme expands into Europe.pdf"}},
  {"item":"infumap://<note_id>","set":{"text":"Kyoto options","style":"heading2"}},
  {"item":"infumap://<page_id>","moveTo":{"into":"infumap://<spatial_page_id>"},"set":{"x":2,"y":14}},
  {"item":"infumap://<old_note_id>","trash":true}]}

### Results and undo

Validation errors prevent the entire call. Use the problem paths to correct it. Results show "in" after a move and "trashed":true after trashing. Check warnings before undoing. Send the returned "undo" changes in reverse order in one call. Keep any "before" anchor that restores attachment order. Field renames have no automatic undo.
