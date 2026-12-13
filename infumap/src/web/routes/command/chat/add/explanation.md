### Adding items

#### Where items go

Each addition has a destination "at":

- {"into": container} adds at the end. Where the container is in manual order, add "position": "start", or "after"/"before" with an item already in it, to put it elsewhere.
- {"attachTo": row, "column": "Rating"} fills one empty cell by its heading. In the example below, this stores the attachment in the Rating field.
- {"attachTo": item, "field": "Summary"} adds one named attachment to that item. Omit "column" and "index". An occupied field cannot be filled again.
- A new row or other child has no field of its own. To give it values, use "attachments" as in the example below.
- Outside table rows, {"attachTo": item} appends unnamed attachments. Use "index" (from 0) to insert one. Existing files and images can take attachments too.
- {"below": item} stacks items directly below an item, in a composite: the item's own, if it is in one, or a new one made in the item's place, with the item first in it. The item must be on a spatial, document or other ordered page, or in a composite.

How a container orders its items decides how you say where an item goes. A read tells you which applies.

- Spatial page: give each item "x" and "y", and "w" if the default width doesn't suit, in blocks. There is no "after" on a canvas. A note's height comes from its text: about one block per line, at about three characters per block of width. Leave a block of space between groups. A new spatial page's area is 60 blocks wide.
- Document page, and anything in manual order: the end, or "position", "after" or "before". Blocks on a document page have no links in a plain read: read the page with "blockLinks": true to get them. To add to a table on a document page, read the table by its link.
- Sorted page or table: the sort decides where an item shows. Give no position.
- Calendar page: give each item "date": "YYYY-MM-DD", and "endDate" for something lasting several days.

A new page sorts its items by title, as one made by the user does. For a list, grid, catalog, justified or table page whose items you put in a meaningful order, set "sort": "manual".

#### Links and results

Use the infumap:// links from reads and earlier results. A result lists every item created with its path in your call, such as additions[0].items[1].items[0].attachments[1], and its new link. Check the result before going on. Validation problems prevent the entire addition. If a write fails partway, read the destinations before retrying.

#### Example

Add a section and a comparison table beside an existing note on a spatial page:

{"version":2,"additions": [{"at": {"into": "infumap://<page>"}, "items": [
  {"type": "composite", "x": 24, "y": 2, "w": 12, "items": [
    {"type": "note", "text": "Kyoto options", "style": "heading2"},
    {"type": "note", "text": "Two inns near the station, both with breakfast."}]},
  {"type": "table", "title": "Inns", "x": 24, "y": 7, "w": 14, "h": 4,
    "columns": [{"name": "Inn"}, {"name": "Rating"}, {"name": "Website"}],
    "items": [
      {"type": "note", "text": "Kyoto Inn", "attachments": [
        {"type": "note", "field": "Website", "text": "kyotoinn.example", "url": "https://kyotoinn.example"},
        {"type": "rating", "field": "Rating", "value": 4}]},
      {"type": "note", "text": "Gion House"}]}]}]}
