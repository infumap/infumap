## Saving documents with infumap_import

Use one destination per call. Infumap downloads the documents directly into the workspace without sending their full contents through chat. Give each item an HTTP or HTTPS "url", a "format" and a file name in "title".

{"version":2,"at":{"into":"infumap://<page>"},"items":[
  {"url":"https://example.org/news","format":"markdown","title":"News.md"},
  {"url":"https://example.org/report.pdf","format":"pdf","title":"Report.pdf"}]}

Use "markdown" with a .md title for the extracted text of a web page or PDF. Each successful import returns a link and "source" in "created". For Markdown, check "start" (the first 300 characters) to verify the document. Use infumap_update to rename it.

Read the destination first. Use the same "at" and placement fields as infumap_add, including "x" and "y" on spatial pages or "date" on calendars. See help topic "placement". To attach a document to a new row, create the row first and use its returned link in "at" with {"attachTo":"infumap://<row>","field":"Report"}. A named field takes one document. A document can carry ordinary "attachments" as in the items topic.

Validation errors prevent the entire import. A failed download skips that document and its attachments. Check "notAdded" for paths and reasons, and retry only failed items. Downloads can take minutes. Send about 20 at a time and check each result before continuing.
