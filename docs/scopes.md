# Scopes

A scope limits which of your items search and chat can see. For example, you can
keep a journal out of chat, or search only a project's key sources. A scope is **Everything**, a
[collection](#collections), or everything except a collection.

## Collections

A collection is a page that names a set of items without moving or copying them. Make one with
**Make collection** in a page's **…** (More actions) menu, and turn it back into an ordinary page with
**Make ordinary page**. A collection shows a collection icon by its title.

- **Links** directly inside the collection page are its members. Each member covers the linked item and
  its children at every depth. Linking the same item twice adds it once.
- Anything else in the page, such as a note saying what the collection is for or a subpage, is not a
  member, and neither is anything inside it.
- A collection with no members covers nothing.

To add an item, put a link to it in the collection page. To remove one, delete its link. Deleting a link, or the collection, never deletes the item it
points to.

```
Research
└── Northstar
    ├── Financials
    ├── Interviews
    └── Collections
        └── Key sources        (a collection)
            ├── → Financials   member
            ├── → Industry report (elsewhere)  member
            └── Why these      a note, not a member
```

A collection and its members can live anywhere. You can move or rename them without changing
membership, with one exception for the trash.

If you move a member or a page containing it to the trash, the item drops out of the member count
and the collection's scope. A small trash icon appears beside the red triangle on links to that item,
both in collections and elsewhere. You can still open the link. Restoring the item clears the icon
and brings the item back into scope automatically.

Emptying the trash removes direct links in your collections to the items permanently deleted,
including items inside deleted pages. A link with attachments stays so you can keep its attachments.
Links elsewhere stay in place too.

The rules:

- Attachments are included only when you add them separately. A table includes its row items in the
  first column. Cells in later columns are attachments, so you can choose them individually.
- If you add an attached page, its children are included too. Its own attachments still need to be
  added separately.
- Links inside a member are not followed. Their targets must be covered independently.
- A link must point at an item, not at another link. A broken link covers nothing.
- Adding another collection page covers the page and its children without following its member links.
- Changes take effect on the next search or chat message. There is nothing to save.

## Curating a collection

To add items to a collection from wherever they are, click the collections button in the toolbar, left of the
user button, and choose a collection. It lists collections near the page you are on under **Here**, and every
collection under **All collections**. You stay where you are, in collection mode: the collections button shows the
name of the collection being curated, inside a green border. Hover over it to see how many members the collection
has. Click it to leave collection mode.

In collection mode, items show how the collection covers them:

- A **green** item is a member, wherever it appears, including links to it.
- A **light green** item is covered through a member above it. Expanded containers have a green border
  so you can see which items inside them are covered.

Plain clicks still open and edit items. **Shift-click** and dragging a rectangle select items as usual without
changing collection membership.

**Cmd-click** (Ctrl-click on Windows and Linux) to add or remove just the item you click, even if several items
are selected. A link adds the item it points to. Cmd-clicking an item covered through a member above it makes it
a member itself, so it stays covered if that member is removed. In a composite, Cmd-click adds or removes the part
you click. Attachments, such as the cells in a table's second and later columns, can be added or removed this way too.

To add the page you are on, go up to the page that holds it and Cmd-click it there.

Removing an item covered through a member above it leaves it covered, and a message says which member covers it. To
leave out part of a member, remove the member and add the parts you want.

Each change is saved straight away, and the colour changes as you click. To reverse a change to an item, Cmd-click
it again (Ctrl-click on Windows and Linux). If a change fails, a message appears under the toolbar and the colour
goes back. Repeat the modifier click to retry. Click the collections button, or press Escape when nothing is selected
and no popup is open, to leave collection mode. Right-click goes back as usual and leaves you in collection mode.
Reloading the page leaves it too. If the collection is deleted while you curate it, the button's border turns
amber.

## Choosing a scope

The **Scope** control sits below the query input, on the search results border, and beside the
independent **Model** and **Tools** controls in chat. It lists **Everything**, then your collections:
under **Here**, those nearest the page you were on before opening search, nearest first, and under
**All collections**, every collection by name with the pages above it.

- Choose a collection to search its members and their children. Only attachments you explicitly added
  to the collection are included.
- Click **Except** to hide the members and **all their children and attachments**, at every depth.
  For example, **Everything except Private** also hides files attached to notes inside a private page,
  even if you never added the files to **Private**. A link elsewhere cannot bring them back into scope.

Search remembers the last scope you chose for it, separately for each account in each browser. Until you choose
one, search covers everything. Chats instead copy the scope from the first [query profile](chats.md#query-profiles), and cover
everything when there is none.
A chat's scope is chosen before its first message and fixed after it; to use another scope, start a new chat. On
New Query, switching between Search and Chat switches the scope shown.
Items you add to a chat's context yourself are always sent, whatever the scope. Choosing a collection
does not send its contents to the model; it only limits what the model can find.

In a chat, the Scope control is hidden while Infumap tools are off, and the saved selection is kept.
Turn Infumap on again to show the control and use that scope. Search always uses scope, regardless of chat tool choices.
The scope popup is labelled **Search within Infumap**: it does not constrain web tools or existing chat context.

If a chosen collection is deleted, moved to the trash or made an ordinary page, the control shows it
as unavailable, such as **Key sources (unavailable)**, and it covers nothing. It never falls back to
searching everything. Search finds nothing, and a chat using Infumap tools cannot send until you choose
another scope. Restoring the page from the trash, or making it a collection again, makes it work again.
A failed request for the list of collections is labelled **Unverified**, rather than treated as evidence
that the collection is gone.

### Scopes from earlier versions

Earlier versions defined scopes as pages in a **Scopes** page. Those definitions are no longer used: a
profile, chat or search that used one shows **Old scope (unavailable)** until you choose again. The pages
themselves are kept: the **Scopes** page is now an ordinary page listed in the Queries page, which you can
move or delete. A scope page whose links were all includes can become a collection with **Make
collection**, since its links are already the members. Its **Exclude** page is not a member and is
ignored. For an exclusion, make a separate collection of what to hide and choose **Except** beside it.

### Chats with item limits from earlier versions

If an earlier chat used **Search limited to** with individual items, open **Scope** to see its previous items and
choose a collection before sending with Infumap tools enabled. You can also continue with Infumap tools off and
choose a collection later. Previously attached content stays in the conversation. To include a specific item in a new
message, paste its ID or link into the chat input. See [Attaching text](chats.md#attaching-text).

## What a scope does not do

A scope limits what search and chat tools return. It leaves your access to items unchanged.
Result previews show a page's contents as usual. Titles of the pages that contain an included item
may appear in search result paths.

A chat keeps its earlier answers and the material the model read for them. A later search can find a
[chat](chats.md#search) whose answers quote items outside the search scope. A chat's own
tools cannot retrieve that same chat. Older `.chat` items saved on other pages are excluded from every scope.

[Moving a chat](chats.md#moving-and-sharing-chats) changes which page searches can find it.
The chat keeps its own scope and history. A public page exposes the full transcript to readers,
including results from private items. The original items keep their own permissions.

When an earlier chat appears in search or a tool result, only its user messages and completed
answers are indexed. The index excludes older snapshots, reasoning, attachments and tool exchanges.
