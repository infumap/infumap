# Chat page context and write grants

See the [remaining checks](../todo/chat_page_context.md) for the browser and cancelled turns.

Implemented 2026-12-09, uncommitted. Steps 1–3 done. Step 4 was checked over HTTP against a throwaway server, not in a
browser.

## What changes for the user

- A message sent from any page other than the Queries page tells the model which page it was sent from. This
  happens even when the page chip was removed. The chip now decides only whether the page's contents go with the
  message.
- The chat can read and change the page a message was sent from, whatever the chat's scope.
- The chat can read and change items handed to it: dropped on the panel, or pasted as an item ID.
- The chat can change what it created itself, for example filling a page it made in an earlier call or turn.
- All of these last for the rest of the chat.
- A chat's scope only limits what the model finds on its own, by searching and reading. It no longer lets the
  model write anywhere, and it never stops the model writing to something it was given.

## Concepts

Two separate records, which one user action can create together:

| Action | Content (model reads it in the message) | Write grant | Request context |
| --- | --- | --- | --- |
| Send from a page | – | the page | the page |
| Page chip (left on) | the page's contents | – (sending from the page already grants it) | – |
| Drop an item / paste its ID | its contents | the item | – |
| Paste long text | the text | – | – |
| The chat creates an item | – | the item | – |
| Scope item attached by the server (chosen-items scope) | its contents | – | – |

**Reach** is the same for reads and writes. A grant covers the granted item and what is in it or attached to it,
down to the next page: its items, tables, rows, cells, composites and attachments, but not the contents of pages
inside it. The `reach` function in `grant.rs` does this already. A page created by the chat is its own grant, so a
page the chat made inside another page it made can be filled too.

## Server

### 1. Page context in the user message

- Chat request: new optional field `sentFromPageId`.
- Checked when the turn starts. It is ignored, and nothing is recorded, unless the item:
  - exists,
  - is a page,
  - is readable by the user,
  - is not in the trash,
  - is not the user's Queries page.
  A crafted request therefore can't grant access to another user's page.
- It is recorded only when it is useful: the chat has `infumap_data` or `infumap_write`, or the page is already
  attached in this chat, in which case its contents are in the history even without tools.
- Transcript: `UserRecord` gets `sent_from: Option<SentFrom { item_id, title }>`, stored as `sentFrom` and skipped
  when absent. The title is the one the page had at send time. Older transcripts read it as absent. Their stored
  message content is unchanged, so their prompt cache still hits.
- `render_user_content` adds one line, after the attachments and directly before the user's text:
  `The user sent this message from the page [Title](infumap://<id>).`
  It goes into `content`, which is stored exactly as the model got it, so the transcript stays an exact record of
  what the model saw.
- Load chat: `LoadChatTurn` gets `sentFrom: { itemId, title } | null`.

### 2. Grants replace "attached" and scope in the write rule

- `InfumapData.attached` becomes `granted`, built from every turn in the transcript (the running turn included,
  and incomplete turns too):
  - `user.sent_from`,
  - attachments with `attached_by_user` and an `item_id`. Attachments the server added from a chosen-items scope no
    longer grant writes, which they do today because the set is built from every attachment with an `item_id`.
  - items the chat created (step 3).
- `grant.rs`:
  - `Grant.attached` becomes `granted`.
  - Remove `in_chosen_scope` and `writes_only_attached`.
  - `writable` = `reach` meets `granted`, and nothing else.
  - `visible` (naming link targets and anchors) stays: in scope, or under a granted item at any depth.
  - `unwritable_message` gives one reason: the item isn't on anything this chat was given (a page a message was
    sent from, an item the user attached, or something this chat made), and the user can send a message from that
    page or attach it.
- Reads: `container_fragments::Access` gets the granted set. `can_read` = readable, not in the trash, and (in scope,
  or `reach` meets `granted`). There are 7 places that build an `Access`. Those outside chat runs pass an empty set.
  - A nested page on a granted page is listed as a link, as an attached page's listing shows it. Reading it gives
    the existing "outside this chat's scope" error unless it is in scope or granted.
  - Search is unchanged: limited to the scope. Searching is the model looking on its own; a grant is the user
    pointing at something.
- System prompt: `WRITE_WHERE_ATTACHED` and `WRITE_WHERE_SCOPE` become one text, roughly:
  "Besides this chat's scope, you can read and change what is directly on what the chat has been given: the page
  each user message was sent from (named at the end of the message), items the user attached, and items you created
  in this chat. That is their items, tables, rows, cells, composites and attachments, not the pages inside them.
  Search covers only the scope. To change anything else, ask the user to send a message from that page or attach
  it."
  A chat's system prompt is fixed at its first turn, so chats started before this change keep the old wording while
  following the new rule. I'm accepting that mismatch rather than rewriting history.
- Other model-facing messages that say "the user can attach it" also mention sending a message from the page:
  - `unreadable_item_error` in `chat/mod.rs`,
  - the `OutsideScope` problem in `add/plan.rs`.

### 3. Items the chat created are grants

- `MessageRecord` (a tool result) gets `created: Vec<Uid>`, skipped when empty. It is written for successful
  `infumap_add` and `infumap_update` calls. The grant check doesn't parse the model-facing result text.
- `created` covers:
  - new items from add,
  - items update creates (the `below` composite, and anything else in `plan.created`),
  - items that `convertTo` turns into a page (composite to document page, table to table page). Their contents were
    in reach before the conversion and would drop out of it afterwards.
- During a run, each write call's created IDs are also added to the in-memory `granted` set, so a later call in the
  same turn can fill what an earlier call made.

## Client

- `items/chat-panel.ts`:
  - `submitChatPanelMessage` captures `currentPageId(store)` as its first step, before any `await`, so moving away
    while the page is being read can't change it.
  - It sends nothing when that page is the Queries page.
  - The value is passed through `submitQueryChatMessage` and `submitQueryChatTurn` into the request as
    `sentFromPageId`.
  - The Queries page composer never sends it.
- `components/ChatPanel.tsx`: the chip's title and aria-label change from "Don't send this page" to "Don't send this
  page's contents".
- The "You" turn in the Queries chat view, and in the panel if it shows turns the same way, shows a small "from
  <page title>" that opens the page. It uses `LoadChatTurn.sentFrom` and is hidden when absent.
- The header comment in `chat-panel.ts` that says "The chat is not told where the user is" is rewritten. It gives
  the reason: after using the panel, a chat opened on a page is expected to know the page. It also records why the
  earlier version was dropped (a second context channel, and scope blocking reads) and what is different now (one
  turn field, and the page is granted, so scope doesn't block it).

## Tests

- Transcript round trip with and without `sentFrom`. An old record without it loads unchanged.
- Request checks: another user's page, a trashed page, a non-page item and the Queries page are all ignored.
- Gating:
  - a chat with no Infumap tools records nothing,
  - with no tools but the page already attached, the page is recorded,
  - with `infumap_data` only, the page is recorded.
- Writes:
  - the sent-from page is writable in an Everything chat and outside a collection scope,
  - a collection-scoped chat can't write to an item that is in scope but not granted,
  - scope attachments don't grant,
  - a page sent from in turn 1 is still writable in turn 2 sent from elsewhere,
  - a nested page on a granted page is not writable.
- Created items:
  - a page made by one add call is filled by a later call in the same turn, and in a later turn,
  - a composite converted to a document page can be added to.
- Reads: the granted page is readable outside scope, a nested page is not, and search within it still follows the
  scope.

## Order

1. Page context: request field, checks, transcript, message line, load, client send, chip wording, "from" label.
   Usable alone: the model knows the page, and writes follow the old rule.
2. Grants: sent-from and handed-over items grant reads and writes, scope leaves the write rule, one system-prompt
   text, messages updated.
3. Created and converted items as grants.
4. [End-to-end check](../todo/chat_page_context.md#browser-check).

## Not doing

- No selection context, only the page.
- A collection page doesn't grant its members' targets. Add this when a collection-wide "do X to each" is needed.
- No "Can change" list in the Context dropdown. Add it if it isn't clear what the chat may change.
- No extra approval for trash or move-out on sent-from pages.
- Chats in the Queries page with a whole-workspace scope can write only to handed-over items. This is accepted.
