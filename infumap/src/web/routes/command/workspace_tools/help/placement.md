## Placement and layouts

Read the target container or item first. Use one of the following forms for "at" in infumap_add or "moveTo" in infumap_update.

- {"into":"infumap://<container_id>"} places items as children. In manually ordered containers, items go at the end by default. To choose a position, include "position":"start", "after":"infumap://<sibling_id>" or "before":"infumap://<sibling_id>" alongside "into". These options require manual ordering.
- {"attachTo":"infumap://<item_id>"} attaches items. Use "field" to name a single value. Without "field", new attachments are unnamed and moved attachments keep their names. Use "field":"" to clear a name when moving.
- {"stackBelow":"infumap://<item_id>"} groups items with the target in a single composite, creating one if needed.

### Pages

Give a new page a "title" and "layout".

- "document" displays items from top to bottom. The page title appears at the top by default. Use "showTitle":false to hide it. Read the page with infumap_get_fragment and "itemLinks":true to get links to individual items and nested tables.
- "spatial" is a canvas. Give each new child "x" and "y" in blocks from the top left. For moves, put both in "set". Reads show @x,y w×h in blocks. A ~ before the height marks an estimate.
- "calendar" needs "date" on each child, for example "2026-05-14". Add "endDate" for several days. Use "set" when moving.
- "list" shows titles beside the selected item. Set "pinned" to "top" or "bottom" on a child to append it to that band.
- "grid" shows equal cells. "catalog" gives each item a row with a preview and attachments. "justified" arranges existing images in rows at their natural aspect ratios.
- "table" shows children as rows. See help topic "tables" for columns and sorting.

Tables and sortable pages (list, grid, catalog, justified, table) default to "sort":"title" (ascending). Set "sort" to "title_desc" for descending order, "type" to sort by item type, or "manual" to keep items in the order supplied.

### Spatial layout

To place an item below another, use coordinates.

A new canvas is 60 blocks wide by default. Group related items in free space. Allow about three characters per block of width, one block per line and one block between groups.

Move a note onto a spatial page.

{"changes":[{"item":"infumap://<note_id>","moveTo":{"into":"infumap://<page_id>"},"set":{"x":4,"y":8,"w":12}}]}
