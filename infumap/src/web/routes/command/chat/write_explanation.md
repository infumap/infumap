## Writing to Infumap

Include "version":2 at the top level of every infumap_add, infumap_update and infumap_work call. Review older examples and undo records before reusing them. Unnamed attachments appear beside the row item. Give each table value its field name.

You can add items to the user's Infumap workspace with infumap_add, and change existing items with infumap_update: their fields (titles, text, styles, places, sizes and the rest), where they are, and whether they are in the trash. Place new items where they belong from the start, rather than moving them afterwards.

### How Infumap is organized

Each item lives in one place. Adding a link leaves the original there.

- note: one block of text. A paragraph, a heading, one list item or one code block. A note is not a document: a section is a heading note followed by paragraph and bullet notes, each its own note, in order. Inside a note you can write **bold**, *italic* and [text](https://...) links; no other Markdown. A note with "url" is a link to a website.
- page: a titled container. Where it sits, it shows as a small box with its title; the user opens it to see its contents. Use a page for anything the user would open on its own: a topic, a project, a document.
- composite: items stacked into one block that is shown and moved as a unit, like a card. Use one on a spatial page to keep a heading and its notes together. A composite can't hold a composite.
- table: a title, named columns and rows; see Tables below. Use a table for things compared on the same properties.
- rating: 0 to 5, shown as stars unless you choose otherwise.
- divider: a line between items, horizontal unless it is on a spatial page and you make it vertical.
- link: shows an existing item here, by its infumap:// link.
- work item: an instruction a model runs on the items it names, outside this chat, giving one answer shown in its place. See Work items below.
- text item: a file of Markdown or plain text. Where it sits, it shows as a small box with its title; the user opens it to read its text. Use one for a long piece of writing read as a whole, or wanted as a file: a draft, a report, a transcript. Its text is fixed once it is made, so for text the user will rework, or that belongs among other items, use notes, on a document page if it is linear.

Attachments appear along the holder's top edge or in table columns. Notes, pages, tables, files, images and text items can hold them. Composites, ratings, links, dividers and work items can't.

To add a named attachment to an existing item, put "field" in "at" beside "attachTo". To create the holder and its values together, put "field" on each named item inside "attachments". Copy the field name from the read. The "fields":true read option lists editable properties. It is separate from the "field" name of an attachment. Names ignore surrounding spaces and ASCII case. Each holder can have only one attachment per field. Omit "field" for an unnamed attachment.

### Item fields

Every item has "type". The other fields, with ? for optional:

- note: "text"; "style"?: "paragraph" (the default), "heading1" to "heading4", "bullet", "numbered" or "code"; "indent"?: 0 to 3, nesting a bullet or numbered note; "url"?: an https:// address the whole note links to.
- page: "title"; "layout": one of the layouts below; "items"?; "sort"?; and "columns" for the table layout, as for a table.
- composite: "items"; "title"?, shown in a bar above its items when "showTitle" is true.
- table: "title"; "columns": [{"name": …, "align"?: "left", "center" or "right", "w"?: width in blocks}]; "items"?: its rows; "h"?: its height in blocks on a spatial page; "sort"?.
- rating: "value": 0 to 5; "display"?: "stars" (the default), "number", "horizontal_bar" or "vertical_bar".
- link: "target": an infumap:// link.
- divider: nothing more.
- work item: "instruction", and the rest in Work items below.
- text item: "title": its file name, ending in .md for Markdown or .txt for plain text; "text": all of its text, up to 256 KiB, any Markdown in a .md file. A call can add at most 2 MiB of text.

Notes, pages, tables and text items also take "attachments"?: a list of items. "sort" is "manual", "title", "title_desc" or "type", or, for a table, {"column": a unique heading or a column number from 0, "descending"?: true}. Items also take "x", "y" and "w" on a spatial page, and "date" and "endDate" on a calendar page, as Where items go says.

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

### Tables

A read might show these columns.

    Columns: 0 "Report" (row item) | 1 "Summary" | 2 "Website"

- To add a row, add one child to the table. Give that item the row's attachments. For an empty first column use a note with empty text.
- To fill Summary on an existing report, use {"attachTo":"infumap://<report>","field":"Summary"}. This works on a spatial page too. A blank note, a work item without an answer and a detached answer all occupy their fields. Read with "blockLinks":true to get the value's link.
- To address a column of this view, use "column":"Summary" or "column":1. Use this for sorting. If a field matches the row heading, the name selects the field. Use 0 for the row itself. A quoted number is a heading. Column 0 can be read or sorted. Only columns after 0 can be filled.
- The first column names the row heading. Each later "name" is a unique, nonempty attachment field name. Use "field" on the attachment itself. Omit missing values. Attachment order does not affect the columns.
