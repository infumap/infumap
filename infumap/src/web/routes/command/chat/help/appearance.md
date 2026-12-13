## Appearance and size

Give toolbar properties on a new item or inside "set" for infumap_update. Read the item with "fields":true to see current settings. Keep existing defaults unless the user requests a change or nearby items follow a pattern.

- Notes take "align" ("left", "center", "right" or "justify"), "border":false to hide the border, "copyButton":true to offer copying and "icon" ("auto", "none" or one emoji). Text files also take "icon".
- Pages take "color" from 0 to 7 and "aspect" (width divided by height for embedding and popups). "embedded":true shows the page in place. "showEmbeddedTitle":false hides its embedded title.
- Tables take "showHeader":false to hide headings, "showTitle":false to hide their title and "wrapRows":false for single-line rows. Table-layout pages also take "showHeader" and "wrapRows".
- Composites take "border":false and "showTitle":true to show the title above the items.
- On a spatial page, "w" is width in blocks. Tables and notes can take "h". For notes this fixes the height. Use "clear":["h"] to restore automatic height. A divider with "direction":"vertical" uses "h" for length and requires a spatial page.

### Page settings by layout

- Spatial pages take "canvasWidth" in blocks.
- Document pages take "docWidth" in blocks and "showTitle":false to hide the page title.
- Grid pages take "gridColumns" and "cellAspect". Catalog pages also take "cellAspect".
- Justified pages take "rowAspect".
- List pages take "listWidth" in blocks.

{"version":2,"changes":[{"item":"infumap://<note>","set":{"align":"center","border":false}}]}
