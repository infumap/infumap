## Tables and fields

In a table or a page with "layout":"table", each direct child is a row. The first heading labels the row item. Later headings name fields.

Create a table with infumap_add. Include "x" and "y" only on spatial pages.

Table "w" and "h" default to 11×6 blocks. Set "h" to show short tables in full and let long tables scroll. Allow for wrapped rows. The title and header each take one block when visible.

Set column widths in blocks with "w". The last column fills the remaining space.

Rows default to "sort":"title" (first column ascending). Set "sort" to "title_desc" for descending order, "type" to sort by item type, or "manual" to keep rows in the order supplied.

{"additions":[{"at":{"into":"infumap://<page_id>"},"items":[
  {"type":"table","x":2,"y":3,"w":20,"h":8,"title":"Companies",
   "columns":[{"name":"Company","w":5},{"name":"Country","w":4},{"name":"Rating","w":3},"Summary"],
   "items":[
     {"type":"note","text":"Toyota","attachments":[
       {"field":"Country","type":"note","text":"Japan"},
       {"field":"Rating","type":"rating","value":4}]}]}]}]}

To add a row, use "at":{"into":"infumap://<table_id>"} with the new row in "items". To fill Toyota's missing Summary, use its row link.

{"additions":[{"at":{"attachTo":"infumap://<row_id>","field":"Summary"},"items":[{"type":"note","text":"Toyota makes cars."}]}]}

Omit missing field values. To change an existing value, read with "blockLinks":true and use infumap_update on the value's link. Attachment order is independent of column order. Unnamed attachments appear beside the row title.

### Changing the view with infumap_update

- To change a table or table-layout page without changing row values, use "set". For example, {"hideColumn":"Summary","showColumn":"Evidence"} hides Summary and shows Evidence. Showing a field restores its saved width and alignment or adds a new column. {"removeColumn":"Summary"} forgets the column settings. {"rowHeading":"Company"} edits the first heading.
- To reorder or resize, give "columns" as for a new table, row heading first. Each column takes a name or an object with "name", optional "w" and optional "align" ("left", "center" or "right"). Omitted fields become hidden. A sort follows its field or resets to the row if hidden. Include "hiddenColumns" only to replace the complete hidden list, as in an undo.
- At creation or in "set", sort by a visible column with {"sort":{"column":"Rating","descending":true}}. A number is a column index from 0. A quoted number is a name. If the row heading matches a field, the name selects the field. Use 0 for the row itself.

### Renaming a field

To rename a field and its attachments on direct rows, use "renameField" alone in a call. This includes work outputs. Add "includeLinks":true only to include linked items you own and can edit. A row with both fields blocks the rename. Other views and work inputs keep their names. There is no automatic undo.

{"changes":[{"item":"infumap://<table_id>","renameField":{"from":"Summary","to":"Overview"}}]}
