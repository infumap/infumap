## Tables and fields

Use infumap_add to put a table on a page. A page with "layout":"table" uses the same columns and rows. The first heading labels the row item. Each later heading names a field, unique across visible and hidden columns.

Add Companies to a document page. Toyota has no Summary yet.

{"version":2,"additions":[{"at":{"into":"infumap://<page>"},"items":[
  {"type":"table","title":"Companies",
   "columns":["Company","Country","Summary","Rating"],
   "items":[
     {"type":"note","text":"Toyota","attachments":[
       {"field":"Country","type":"note","text":"Japan"},
       {"field":"Rating","type":"rating","value":4}]}]}]}]}

To add another row, use "at":{"into":"infumap://<companies>"} and give just the new row in "items". To fill a field on an existing row, use the row link.

{"version":2,"additions":[{"at":{"attachTo":"infumap://<toyota>","field":"Summary"},"items":[{"type":"note","text":"Toyota makes cars."}]}]}

Omit missing values. A blank note occupies its field. To change an existing value, read with "blockLinks":true and use infumap_update on the value's link. Attachment order is independent of column order. Unnamed attachments appear beside the row title. Open ▸N for fields outside the view.

### Changing the view with infumap_update

- To change a table or table-layout page without changing row values, use "set". For example, {"hideColumn":"Summary","showColumn":"Evidence"} hides Summary and shows Evidence. Showing a field restores its saved width and alignment or adds a new column. {"removeColumn":"Summary"} forgets the column settings. {"rowHeading":"Company"} edits the first heading.
- To reorder or resize, give "columns" as for a new table, starting with the row heading. For example, {"columns":["Company","Country",{"name":"Rating","w":3},"Summary"]}. Column settings take "name", optional width "w" in blocks and optional "align" ("left", "center" or "right"). Omitted fields become hidden. A sort follows its field or resets to the row if hidden. Include "hiddenColumns" only to replace the complete hidden list, as in an undo.
- Sort by a visible heading with {"sort":{"column":"Rating","descending":true}}. A number is a column index from 0. A quoted number is a name. If the row heading matches a field, the name selects the field. Use 0 for the row itself.

### Renaming a field

To rename a field and its attachments on direct rows, use "renameField" alone in a call. This includes work outputs. Add "includeLinks":true only to include linked items you own and can edit. A row with both fields blocks the rename. Other views and work inputs keep their names. There is no automatic undo.

{"version":2,"changes":[{"item":"infumap://<companies>","renameField":{"from":"Summary","to":"Overview"}}]}
