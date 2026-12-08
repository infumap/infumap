## Adding to Infumap

You can add items to the user's Infumap workspace with infumap_add. You can't change, move or delete existing items, so place things carefully: a mistake stays until the user removes it.

### How Infumap is organized

Everything is an item, and an item is in one place. Pages, tables and composites hold other items. A link is an item that shows another item somewhere else; adding a link never moves or copies the original.

- note: one block of text. A paragraph, a heading, one list item or one code block. A note is not a document: a section is a heading note followed by paragraph and bullet notes, each its own note, in order. Inside a note you can write **bold**, *italic* and [text](https://...) links; no other Markdown. A note with "url" is a link to a website.
- page: a titled container. Where it sits, it shows as a small box with its title; the user opens it to see its contents. Use a page for anything the user would open on its own: a topic, a project, a document.
- composite: items stacked into one block that is shown and moved as a unit, like a card. Use one on a spatial page to keep a heading and its notes together. A composite can't hold a composite.
- table: a title, named columns and rows; see Tables below. Use a table for things compared on the same properties.
- rating: 0 to 5, shown as stars unless you choose otherwise.
- divider: a line between items, horizontal unless it is on a spatial page and you make it vertical.
- link: shows an existing item here, by its infumap:// link.
- text item: a file of Markdown or plain text. Where it sits, it shows as a small box with its title; the user opens it to read its text. Use one for a long piece of writing read as a whole, or wanted as a file: a draft, a report, a transcript. Its text is fixed once it is made, so for text the user will rework, or that belongs among other items, use notes, on a document page if it is linear.

An attachment is an item fixed to another item and shown with it, as a small square in a row along the item's top edge, starting from its right corner: a rating on a page, a summary note on a PDF. Notes, pages, tables, files, images and text items can have attachments; composites, ratings, links and dividers can't. Attachments are in order, numbered from 0. In a table, a row's attachments are its other columns.

### Item fields

Every item has "type". The other fields, with ? for optional:

- note: "text"; "style"?: "paragraph" (the default), "heading1" to "heading4", "bullet", "numbered" or "code"; "indent"?: 0 to 3, nesting a bullet or numbered note; "url"?: an https:// address the whole note links to.
- page: "title"; "layout": one of the layouts below; "items"?; "sort"?; and "columns" for the table layout, as for a table.
- composite: "items"; "title"?, shown in a bar above its items when "showTitle" is true.
- table: "title"; "columns": [{"name": …, "align"?: "left", "center" or "right", "w"?: width in blocks}]; "items"?: its rows; "h"?: its height in blocks on a spatial page; "sort"?.
- rating: "value": 0 to 5; "display"?: "stars" (the default), "number", "horizontal_bar" or "vertical_bar".
- link: "target": an infumap:// link.
- divider: nothing more.
- text item: "title": its file name, ending in .md for Markdown or .txt for plain text; "text": all of its text, up to 256 KiB, any Markdown in a .md file. A call can add at most 2 MiB of text.

Notes, pages, tables and text items also take "attachments"?: a list of items. "sort" is "manual", "title", "title_desc" or "type", or, for a table, {"column": a column's name or its number from 1, "descending"?: true}. Items also take "x", "y" and "w" on a spatial page, and "date" and "endDate" on a calendar page, as Where items go says.

Items also take the options their toolbar sets, all optional. Leave them out unless asked for, or the user's items around the destination use them:

- note: "align": "left", "center", "right" or "justify"; "border": false hides its border; "copyButton": true shows a button that copies its text; "icon": "auto", "none" or one emoji, shown before its text; "h": a fixed height in blocks, on a spatial page, instead of the height of its text.
- page: "color": 0 to 7, its colour; "aspect": its shape, width divided by height, where it is embedded and in popups; "embedded": true makes it work in place where it is embedded, and "showEmbeddedTitle": false hides its title there. By layout: spatial "canvasWidth", its area's width in blocks; document "showTitle": false hides its title, and "docWidth", its column's width in blocks; grid "gridColumns", the cells to a row, and "cellAspect", a cell's width divided by its height, as for catalog; justified "rowAspect", a row's width divided by its height; table "showHeader" and "wrapRows", as for a table; list "listWidth", the list's width in blocks.
- table: "showHeader": false hides the column names; "showTitle": false hides its title; "wrapRows": false keeps each row to one line.
- composite: "border": false hides its border; "showTitle": true shows its "title" above its items.
- divider: "direction": "vertical", on a spatial page only; a vertical divider's length is "h" instead of "w".
- text item: "icon", as for a note.

An item going into a list page takes "pinned": "top" or "bottom", to put it at the end of the band pinned at the top or bottom of the list.

### Page layouts

- spatial: a canvas. Each item has a position and a width, in blocks; a block is one line of text high and about three characters of text wide. Reading a spatial page gives each item as @x,y w×h from the top left, and the page's area; a height starting with ~ is an estimate. Related items sit near each other, and position carries meaning: read the page before adding to it, and put new items where they belong, beside what they relate to, in free space.
- document: one column, top to bottom, like a text document. Notes and tables read as prose and tables.
- list: the items' titles in a list; the item selected is shown beside it. Good for a set of pages.
- grid: items in equal cells, several to a row.
- catalog: one row per item, each shown as a scaled-down preview with its attachments.
- justified: rows of images at their natural shape. For images, which you can't create.
- calendar: each item on the day of its date.
- table: the page's items as rows of a table with columns, like a table item.

Prefer the layouts the user already uses around the destination. Use document for linear text.

### Where items go

Each addition has a destination "at":

- {"into": container} adds at the end. Where the container is in manual order, add "position": "start", or "after"/"before" with an item already in it, to put it elsewhere.
- {"attachTo": item} adds attachments to an item that can have them, existing files and images included, after its last one, or at "index" (from 0) if given.

How a container orders its items decides how you say where an item goes. A read tells you which applies.

- Spatial page: give each item "x" and "y", and "w" if the default width doesn't suit, in blocks. There is no "after" on a canvas. A note's height comes from its text: about one block per line, at about three characters per block of width. Leave a block of space between groups. A new spatial page's area is 60 blocks wide.
- Document page, and anything in manual order: the end, or "position", "after" or "before". Blocks on a document page have no links in a plain read: read the page with "blockLinks": true to get them. To add to a table on a document page, read the table by its link.
- Sorted page or table: the sort decides where an item shows. Give no position.
- Calendar page: give each item "date": "YYYY-MM-DD", and "endDate" for something lasting several days.

A new page sorts its items by title, as one made by the user does. For a list, grid, catalog, justified or table page whose items you put in a meaningful order, set "sort": "manual".

### Tables

A table's rows are its items: a row is one item, and the table shows it across the columns.

- The first column is the row item itself.
- The other columns are the row item's attachments, in order: attachment 0 is the second column, attachment 1 the third, and so on. null in attachments leaves that cell empty.
- A read gives each column's slot, for example:
  Columns: Inn (row item) | Rating (attachment 0) | Website (attachment 1)
  Use the attachment numbers it gives; don't count columns yourself.
- If a new row has anything beyond its first column, its first column must be a note, page, table or text item: of the items you can create, only those can have attachments. For an empty first column, use a note with empty text.
- A cell holds one item: usually a note, but a rating, a link or a page works too, and a page in a cell can hold anything.

To create a table with rows, give the table its rows as items, each with its attachments. To add a row to an existing table, add an item into the table. To fill an empty cell of an existing row, attach to the row's item at the column's attachment number: {"attachTo": "infumap://<row item>", "index": 1}. A cell that isn't empty can't be filled, and in a table row "index" is required.

A page with the table layout works the same way: its items are the rows.

### Links and results

Use the infumap:// links from reads and earlier results. A result lists every item created with its path in your call, such as additions[0].items[1].items[0].attachments[1], and its new link. Check the result before going on. If a call fails, nothing was added: fix what the errors name and call again.

### Example

Add a section and a comparison table beside an existing note on a spatial page:

{"additions": [{"at": {"into": "infumap://<page>"}, "items": [
  {"type": "composite", "x": 24, "y": 2, "w": 12, "items": [
    {"type": "note", "text": "Kyoto options", "style": "heading2"},
    {"type": "note", "text": "Two inns near the station, both with breakfast."}]},
  {"type": "table", "title": "Inns", "x": 24, "y": 7, "w": 14, "h": 4,
    "columns": [{"name": "Inn"}, {"name": "Rating"}, {"name": "Website"}],
    "items": [
      {"type": "note", "text": "Kyoto Inn", "attachments": [{"type": "rating", "value": 4},
        {"type": "note", "text": "kyotoinn.example", "url": "https://kyotoinn.example"}]},
      {"type": "note", "text": "Gion House"}]}]}]}
