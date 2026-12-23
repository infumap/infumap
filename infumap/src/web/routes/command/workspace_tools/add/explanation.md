## Creating items with infumap_add

infumap_add takes a list of "additions". Each addition specifies a destination ("at") and the "items" to create there. Each item needs a "type". See topic "placement" for ordering, stacking items and page layouts.

Example of creating a document page with a paragraph and a bullet.

{"additions":[{"at":{"into":"infumap://<container_id>"},"items":[
  {"type":"page","title":"Project review","layout":"document","items":[
    {"type":"note","text":"The **draft** is ready for review."},
    {"type":"note","text":"Send feedback by Friday.","style":"bullet"}]}]}]}

### Item properties

- A "note" needs "text". Use a separate note for each paragraph, heading, list item or code block. Inline Markdown supports **bold**, *italic* and [text](https://example.com). Set "style" to "paragraph" (default), "heading1" through "heading4", "bullet", "numbered" or "code". Use "indent" from 0 to 3 for list nesting. An optional "url" links the entire note to a website.
- A "page" needs "title" and "layout". It can contain "items". Use a page for something the user opens on its own.
- A "composite" stacks its "items" into one movable card. Use "title" and "showTitle":true for a heading bar. Composites cannot nest.
- A "table" needs "title" and "columns", with rows in "items". See topic "tables" for an example.
- A "rating" needs "value" from 0 to 5. Its "display" can be "stars" (default), "number", "horizontal_bar" or "vertical_bar".
- A "divider" draws a horizontal line by default.
- A "link" needs "target", the existing item's infumap:// link.
- A "text" item is a file. Give "title" ending in .md or .txt and "text" containing the full Markdown or plain text. Limits are 256 KiB per file and 2 MiB per call. Contents are fixed once created. Choose notes for later editing.
- A "work" item or "recipe" takes an "instruction" and optional "inputs", "tools", "answer" and "title". See topic "recipes".

### Attachments

Notes, pages, tables, files, images and text items can have attachments. When creating an item, you can include an "attachments" list. Put "field" on each named attachment.

{"type":"note","text":"Toyota","attachments":[{"type":"note","field":"Country","text":"Japan"}]}

To attach to an existing item, use "at":{"attachTo":"infumap://<toyota_id>","field":"Country"} and give one item. Omit "field" for unnamed attachments. Field names ignore surrounding spaces and ASCII case. Each item can have only one value per field.

Check "created" for each item's path and link. Validation problems prevent the entire addition.
