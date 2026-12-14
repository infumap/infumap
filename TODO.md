# Todo

## Plans and follow-up

- [Records and templates](planning/todo/records_and_templates.md) — deferred contacts trial and bulk field rename.
- [Work items and recipes](planning/todo/work_items.md) — check the stuck spinner, finish the end-to-end checks
  and make answer replacement atomic once `ItemDb` supports transactions.
- [AI writes](planning/todo/ai_writes.md) — evaluate the add tool and check updates in the browser.
- [Chat page context and write grants](planning/todo/chat_page_context.md) — check the browser and cancelled turns.
- [Collections](planning/todo/collections.md) — toolbar trial and deferred features.
- [Email connector](planning/todo/email.md) — proposal.
- [Showing items as text](planning/todo/line_items.md) — parked idea.

## Other tasks

- Large containers: load items progressively so containers with many items remain responsive without fetching
  and rendering all their contents at once.

- Log-file locking: `KVStore` has no mechanism to prevent multiple processes opening the same log. Add exclusive
  locking so a second server or a local CLI command can't write concurrently to the same store
  ([kv_store.rs](infusdk/src/db/kv_store.rs); the server shutdown requirement is documented in [cli.md](docs/cli.md)).

- Runtime validation of item responses: many item `fromObject` functions accept `any` and copy fields without
  checking their types. Validate incoming fields, including flags, and report malformed responses before they
  reach layout or editing code ([note-item.ts](web/src/items/note-item.ts),
  [table-item.ts](web/src/items/table-item.ts), and the other item parsers).

- Column-sorted tables: a link to a row shown elsewhere isn't re-sorted when that row's cells change
  ([sort_order.ts](web/src/input/sort_order.ts)).

- Recovered orphan placement during compaction: unreachable items are currently reparented directly to the home
  page at position `(0, 0)`. Put them in a dedicated recovery page so they can be inspected without piling up over
  existing content ([item_db.rs](infumap/src/storage/db/item_db.rs)).

- Text saves that fail as `not-found` or `client` aren't retried, and stay unsaved with sync paused until "Retry now".
  The network status dialog offers no way to discard them, except when the session has expired
  ([text_edit_session.ts](web/src/input/text_edit_session.ts)).

- `.chat` items of another user (on a public page) or on another server don't render as chats, since `load-chat` only
  reads a persisted chat for its owner ([chat/mod.rs](infumap/src/web/routes/command/chat/mod.rs)).

- Turn activity dropdowns on `.chat` pages: they show text only. The activity is already in the transcript; showing it
  needs activity ownership generalized to document pages, with anchors for unsuccessful turns
  ([query-chat-activity-ui.ts](web/src/items/query-chat-activity-ui.ts)).

## History

The [completed work and decision records](planning/done/) include the original proposals and superseded designs.

- [Named attachments and table migration](planning/done/named_items.md)
- [Work items and recipes](planning/done/work_items.md), including
  [the answer limits](planning/done/work_items.md#keep-the-current-answer-limits)
- [AI add and update tools](planning/done/ai_writes.md)
- [Chat page context and write grants](planning/done/chat_page_context.md)
- [Collections](planning/done/collections.md)
