## Placement and layouts

Read the destination first. Use these destinations in "at" for infumap_add or "moveTo" for infumap_update.

- {"into":"infumap://<container>"} adds a child. Manual order defaults to the end. Add "position":"start", "after":"infumap://<sibling>" or "before":"infumap://<sibling>" inside the destination to place it elsewhere. Sorted containers determine order automatically.
- {"attachTo":"infumap://<item>"} appends unnamed attachments. Include "field" for a named value.
- {"below":"infumap://<item>"} stacks items below an item on a spatial, document or other ordered page, or in a composite. It uses the existing composite or makes one in the item's place.

### Pages

Give a new page a "title" and "layout". Follow the surrounding layout when appropriate.

- "document" displays blocks from top to bottom. Use "blockLinks":true when reading to get links for individual blocks and nested tables.
- "spatial" is a canvas. Read @x,y w×h in blocks from the top left. A ~ height is an estimate. Put related items together in free space. Each new child needs "x" and "y", with optional width "w". For a move, put these in "set". Allow about three characters per block of width, one block per line and one block between groups. A new canvas is 60 blocks wide by default.
- "calendar" needs "date" on each child, for example "2026-05-14". Add "endDate" for several days. Use "set" when moving.
- "list" shows titles beside the selected item. Set "pinned" to "top" or "bottom" on a child to append it to that band.
- "grid" shows equal cells. "catalog" gives each item a row with a preview and attachments. "justified" arranges existing images in rows at their natural aspect ratios.
- "table" shows children as rows. See help topic "tables" for columns and sorting.

Tables and sortable pages (list, grid, catalog, justified, table) default to "sort":"title" (ascending). Set "sort" to "title_desc" for descending order, "type" to sort by item type, or "manual" to keep items in the order supplied.

Move a note onto a spatial page.

{"changes":[{"item":"infumap://<note>","moveTo":{"into":"infumap://<page>"},"set":{"x":4,"y":8,"w":12}}]}
