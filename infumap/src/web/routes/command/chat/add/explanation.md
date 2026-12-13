### Adding items

#### Where items go

Each addition has a destination "at":

- {"into": container} adds at the end. Where the container is in manual order, add "position": "start", or "after"/"before" with an item already in it, to put it elsewhere.
- {"attachTo":"infumap://<toyota>","field":"Summary"} adds one value to an existing item. Read with "blockLinks":true to inspect an occupied field before editing the value.
- To give a new row its values, put "field" on the items in "attachments". Leave absent fields out. A note with "text":"" is a real value.
- {"attachTo": item} appends unnamed attachments. On a row these appear beside the row title. Files and images can take attachments too.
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

Add Companies to a document page. Toyota has no Summary yet.

{"version":2,"additions":[{"at":{"into":"infumap://<page>"},"items":[
  {"type":"table","title":"Companies",
   "columns":["Company","Country","Summary","Rating"],
   "items":[
     {"type":"note","text":"Toyota","attachments":[
       {"field":"Country","type":"note","text":"Japan"},
       {"field":"Rating","type":"rating","value":4}]}]}]}]}
