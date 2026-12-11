#### Downloading text items

A text item can take "fromUrl" instead of "text": an https:// or http:// address. Infumap downloads the page or PDF and stores its whole text in the item, as Markdown for a web page or PDF. The text doesn't pass through this chat, so to save documents, such as a site's articles or press releases, give their addresses here rather than reading them and writing their text out. The item still needs its "title", its file name ending in .md, and goes wherever items go.

For each downloaded text item, the result gives "source", where its text came from, and "start", the first 300 characters of it. Check that it is the document you meant, and take what the title needs from it, such as a date. To rename an item, use infumap_update. To read more of it, read it by its link.

A download can fail on its own, for example when the page is gone or the site refuses it. Then that item, and anything attached to it, isn't added; the rest of the call is. The result's "notAdded" gives each one's path and reason. Then decide: try again in a later call, try another address, or tell the user.

Downloads are slow, up to a minute or more each. Put a task's downloads in calls of up to about 20, and check each result before the next.
