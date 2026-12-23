## Saving documents with infumap_import

infumap_import saves documents directly to the workspace without sending their full contents through chat.

Read the destination to check its layout and contents and, for tables, the column headings. Use one "at" per call and follow the placement rules for infumap_add (see topic "placement").

In a table, the desired column determines "at".

- To add documents as rows, use "at":{"into":"infumap://<table_id>"}. Each document's filename appears in the first column.
- To fill a later column, use the row's link and the column heading, as in "at":{"attachTo":"infumap://<row_id>","field":"PDF"}. Example: for a new row with "Date" first and "PDF" second, use infumap_add to add a note containing the date, then import the PDF using the returned row link.

Give each item an HTTP or HTTPS "url", a "format" and a filename in "title".

{"at":{"into":"infumap://<container_id>"},"items":[
  {"url":"https://example.org/report.pdf","format":"pdf","title":"Report.pdf"}]}

Use "format":"markdown" with a .md filename to save a web page as Markdown. Check "start" (the first 300 characters) to verify the content.

"created" lists each imported document's link and "source". Use infumap_update to rename a document.

Validation errors prevent the entire import. A failed download skips that document and its attachments. Check "notAdded" for paths and reasons, and retry only failed items.

Downloads can take minutes. Send one document per call for a named field. Otherwise, send about 20 at a time and check each result before continuing.
