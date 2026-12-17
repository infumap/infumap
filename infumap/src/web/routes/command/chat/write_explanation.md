## Writing to Infumap

Use "version":2 in every add, update, apply or work call. Copy infumap:// links from messages and results. Check results for problems, skipped items and new links. After a partial failure, read the destination before retrying.

Use infumap_help for specialized syntax, for example {"topic":"tables"}. Reuse help already in this chat. Simple edits need no lookup.

- infumap_add creates children with "into" or attachments with "attachTo". Read the destination first. Spatial pages need "x" and "y" on each child, calendars need "date". A document page uses one note per paragraph, heading or list item.
- infumap_update edits existing items. Read with "fields":true for editable properties. Send only what changes. Editing the original affects every link. Move or resize a linked placement using its [↗ link].

Add a note to a document page.
{"version":2,"additions":[{"at":{"into":"infumap://<page>"},"items":[{"type":"note","text":"Next steps"}]}]}

To fill an empty field, replace "at" with {"attachTo":"infumap://<row>","field":"Summary"}. To edit an existing note, use its own link.
{"version":2,"changes":[{"item":"infumap://<note>","set":{"text":"Revised text"}}]}

### Background work

For a few items, read them in chat. For repeated tasks, inspect existing recipes first. Propose the question, output field and one trial before a batch. Proceed when the user agrees.

- infumap_add creates a single task with "type":"work" or a reusable definition with "type":"recipe". Instances use one complete recipe. See help topic "recipes" for inputs, optional read-only tools and a worked example.
- infumap_apply creates work in missing fields. Try one holder with "items", then use "children" for direct children. "run":true queues only new work.
- infumap_work manages existing work. Runs are asynchronous. Report what started and avoid repeated polling. Answers are read-only. Detaching permanently replaces work with its answer.
