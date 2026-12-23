## Creating items with infumap_add

infumap_add takes a list of "additions". Each addition specifies a destination ("at") and the "items" to create there. Each item needs a "type". See topic "placement" for ordering, stacking items and page layouts.

Example of creating a document page with a paragraph and a bullet.

{"additions":[{"at":{"into":"infumap://<container_id>"},"items":[
  {"type":"page","title":"Project review","layout":"document","items":[
    {"type":"note","text":"The **draft** is ready for review."},
    {"type":"note","text":"Send feedback by Friday.","style":"bullet"}]}]}]}

### Item properties

- A "note" needs "text". Use one note per paragraph, heading, list item or code block. Set "style" to "paragraph" (default), "heading1" through "heading4", "bullet", "numbered" or "code". Use "indent" from 0 to 3 for list nesting. Except in code, use inline Markdown for **bold**, *italic* and [links](https://example.com).
- A "page" needs "title" and "layout". It can contain "items". Use a page for something the user opens on its own.
- A "composite" stacks its "items" into one movable card. Use "title" and "showTitle":true for a heading bar. Composites cannot nest.
- A "table" needs "title" and "columns", with rows in "items". See topic "tables" for an example.
- A "rating" needs "value" from 0 to 5. Its "display" can be "stars" (default), "number", "horizontal_bar" or "vertical_bar".
- A "divider" is horizontal by default. On spatial pages, set "direction":"vertical" for a vertical divider.
- A "link" needs "target" set to the existing item's `infumap://<item_id>` link.
- Use a "text" item to store a report or other long document as a single file. Give "title" ending in .md or .txt and "text" containing the full Markdown or plain text. Limits are 256 KiB per file and 2 MiB per call. Contents are fixed once created.
- A "work" item or "recipe" takes an "instruction" and optional "inputs", "tools", "answer" and "title". See topic "recipes".

### Attachments

Notes, pages, tables, files, images and text items can have attachments. When creating an item, you can include an "attachments" list. Put "field" on each named attachment.

{"type":"note","text":"Toyota","attachments":[{"type":"note","field":"Country","text":"Japan"}]}

To attach to an existing item, use "at":{"attachTo":"infumap://<toyota_id>","field":"Country"} and give one item. Omit "field" for unnamed attachments. Field names ignore surrounding spaces and ASCII case. Each item can have only one value per field.

Check "created" for each item's path and link. Validation problems prevent the entire addition.
