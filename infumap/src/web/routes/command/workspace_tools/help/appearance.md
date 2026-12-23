## Appearance and size

Specify these properties directly on new items or inside "set" for infumap_update. Use infumap_get_fragment with "fields":true to see the item's current settings in infumap_update format. On new items, omit appearance properties unless needed to meet the user's request or match the style of nearby items.

- Notes, files and text items take "icon" ("auto", "none" or one emoji).
- Notes also take "align" ("left", "center", "right" or "justify"), "border":false to hide the border and "copyButton":true to show a copy button.
- For existing images, use infumap_update with "border":false to hide the border or "crop":false to show the whole image.
- On composites, "border":false hides the border and "showTitle":true displays the title above the items.
- Ratings take "display" ("stars", "number", "horizontal_bar" or "vertical_bar").
- Pages take "color" from 0 to 7 and "aspect" (width divided by height for embedding and popups). "embedded":true shows the page in place. "showEmbeddedTitle":false hides its embedded page title.
- Tables take "showTitle":false to hide the title. On tables and table-layout pages, "showHeader":false hides column headings and "wrapRows":false keeps rows to one line.

### Item sizes

You can set size in any layout. "w" sets width and "h" sets height in blocks (1 to 200). The layout may scale an item to fit or ignore a dimension. Only spatial pages use "x" and "y".

- All items except ratings and vertical dividers take "w". Ratings are always one block square.
- Tables and links also take "h". A link has its own size. Its height applies when it shows a table, a fixed-height note or a divider.
- Notes grow with their text unless you set "h". To restore automatic height, put "clear":["h"] alongside "set" in infumap_update.
- Use "w" for a horizontal divider's length. On a spatial page you can set "direction":"vertical" and use "h" for length.

{"changes":[{"item":"infumap://<note_id>","set":{"w":12},"clear":["h"]}]}

### Page settings by layout

- Spatial pages take "canvasWidth" in blocks.
- Document pages take "docWidth" in blocks and "showTitle":false to hide the page title.
- Grid pages take "gridColumns". Use "cellAspect" (width divided by height) for grid cells or catalog previews.
- On justified pages, "rowAspect" is the page width divided by the target row height. Larger values give shorter rows.
- List pages take "listWidth" in blocks.
