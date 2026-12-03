# Chats

Chats run in the **Queries** page. Each chat is kept as you go: reloading the page or closing the browser does not
lose it, and you can keep a chat in your item tree, continue it later, or copy parts of it into your pages.

## New Query and earlier chats

**New Query**, pinned at the top of the Queries page, is where you start a search or a chat.

- **Starting a chat** moves it down into the list, as the newest earlier chat, as soon as your first message is
  accepted. The chat stays open while its response runs, and a new, empty New Query takes its place at the top. To
  start another search, chat or research run while the response is still running, select New Query. In **Model**,
  you can choose a different configured provider for the new query.
- **Earlier chats** are listed below New Query, newest first. Select one to read it, and send a message to
  continue it. Earlier chats are only for chatting: their search mode is not offered.
- A chat is named from the first words of its first message. When it becomes an earlier chat, it is given a short
  title describing it, unless you have renamed it.

A chat records every message you send and how each response ended. A response you stop, or that fails, is shown
with a note saying so, and is left out of what the model sees from then on.

## Chat panel

The chat panel keeps a chat on screen while you move between pages. Click the chat button in the toolbar, left of
the collections button, to show or hide it. It sits over the bottom right of the window on every page except Queries,
and stays there as you navigate.

- **It is an ordinary chat.** Its first message starts a chat with New Query's scope, model and tools, your default
  profile unless you changed them there, and the chat is listed with the earlier chats in Queries. Keeping,
  continuing and deleting work as for any other chat.
- **It shows the latest exchange only:** your last message and its answer, or the response as it runs. Links to
  items in the answer open them. **Open the whole chat in Queries** (the arrow in its header) shows the rest and the
  chat's settings. **New chat** (+) leaves the current chat where it is in Queries and starts again.
- **To put an earlier chat in the panel,** select it in Queries and click the toolbar's chat button, which then reads
  "Show … in the chat panel". With a chat in the panel, the button shows the chat's name.
- **Stop** ends a running response, as in the chat view. Tool approvals appear in the panel when a tool needs one;
  **Activity** shows the rest of what the model is doing.

### Where you are

A message sent from the panel tells the model the page you are looking at and the items selected on it, shown above
the input as the page's name and how many are selected. Without a selection, the focused item counts as selected.
The model gets their titles and links, not their content. With the Infumap tools on, it can read them, within the
chat's scope. Up to 32 selected items are sent.

The location is sent again only when it changes. A message from the same page with the same selection leaves it out,
and the model goes on using the last one. Click the location above the input to stop sending it, and again to send it.
Messages sent in Queries never include a location.

### Attaching items

Drag an item from the page onto the panel to attach it to the message you are writing. It isn't moved, and is
attached as pasting its link would attach it (see [Attaching text](#attaching-text)). Dragging a selection attaches
all of the selected items. A Shift-drag makes a copy, which can't be attached. Pasting an item's link or ID into
the panel's input also attaches it.

The draft and its attachments stay as you move between pages, but a reload clears them. Skill mentions (`/`) are
only available in Queries.

## Deep research

Choosing **Deep research** in New Query starts a research run instead of a chat. The model researches your question
with the selected scope and tools, reviews what it found, and writes a report. A run is listed with the earlier
chats, marked with binoculars, and named the same way.

- **A run keeps going without you.** You can leave the page or close the browser; it continues on the server and is
  there when you come back. It stops on its own after an hour. **Stop** ends it early.
- **Its view shows the stages** (Research › Review › Report) and the activity, as for a chat response, then the
  report.
- **A run can't be continued.** Its question, scope, tools and model are fixed. To ask something else, start a new
  run or chat from New Query.

When a run has finished:

- **Keep it** by dragging it out of the Queries page, as you would a chat. It becomes a `.run` item where you drop it,
  which opens as the run: the question, the activity and the report. It holds the run's whole log, a record of
  everything the model was given. Drag it back into the Queries page to move it there again; a run can't be
  continued, so unlike a chat it has no Continue. A run that was stopped or failed has no report to keep; delete it
  instead.
- **Chat about report** opens New Query in Chat with the report attached, for follow-up questions.
- **Run again** fills New Query with the same question, your own attachments, scope, model and tools, ready to change
  and send. Items read from the scope are read again when it runs.

If you send a message in a chat that changed elsewhere since you last loaded it, for example in another tab, the
chat is reloaded and your message is put back in the input for you to send again. Only one response runs in a chat
at a time.

To open a chat's transcript as text, select the chat and click **Open text file** in the toolbar. This works directly
in the Queries page, without keeping the chat as a `.chat` item first. Chat transcripts and research run logs open
as indented JSON arrays in plain text. They show everything the model was sent and returned, request by request.
While a response runs, the view includes only records saved so far. See [Data](data.md#chats) for its records.

In the model activity, expand a web search's **Result** to see each result's title, URL and snippet when
the search provider supplies one. Snippet availability and content vary by provider and result.

## Query profiles

A profile saves **Scope**, **Model** (with its reasoning effort), **Tools** and **Tool approvals** under a
name. Pinned profiles are shortcuts above the input: click one to apply its complete setup. The **Profiles**
menu at the end of the row lists every profile, including shortcuts that do not fit. Selecting a profile
leaves the draft, attachments and Chat / Deep research mode unchanged. Search uses only a scope, and
remembers its own ([Choosing a scope](scopes.md#choosing-a-scope)), so the shortcuts are hidden there.

Profiles are optional. New queries start with your default profile, or, if you have not chosen one, with
the server's settings: every item in scope, the first available model, and Infumap tools plus any tool
sources the server enables by default. Changing Scope, Model or Tools affects only the current
query: the applied profile's shortcut then shows a dot. Click that profile again, in the row or the
**Profiles** menu, to restore its saved settings. To update the saved profile, open **Profiles → Save
changes to “Profile name”**. To keep a setup under a new name, use **Profiles → Save as new…**;
the new profile is pinned. **Profiles → Manage…** orders, renames, pins, duplicates and deletes profiles
and chooses the default; click the default's house icon again to go back to the server's settings.
Deleting the default does the same. Saving or managing profiles leaves other chats and their recorded turns
unchanged.

A chat's **Scope** and **Tools** are fixed by its first message. They shape what the model is told at the start of
every request, and keeping them fixed lets the model's server reuse its work on the earlier conversation instead
of processing it again on each message. To use a different scope or tools, start a new chat. In an existing chat these controls show the chat's setup and can't be changed, and
profiles can be saved from it but not applied to it.

**Model**, reasoning effort and **Tool approvals** can still change in an existing chat, from the next message.
Controls lock while a response runs or the chat loads. If a request is rejected before recording, its draft
keeps the selected mode for retry. Reloading restores the last submitted setup, while unsent changes remain
local.

A chat keeps the tools it started with. If a tool source becomes unavailable later, the chat still works, and
the model is told the source is unavailable when it tries to use it. If a chat's collection is deleted, the chat
can't continue; start a new one.

An unavailable resource, marked with a warning, needs an explicit repair before sending: choose another
scope or model, change an unsupported effort to **Default**, or disable a missing tool source. A profile
with missing resources can still be applied and repaired. If availability could not be checked, the
setup can be tried as selected; the server rejects unavailable resources rather than substituting
others. A missing scope is harmless in Chat while Infumap tools are off.

In **Tools → Tool approvals**, choose **Automatic** to run tools automatically while asking before
external requests when the chat uses Infumap tools, attachments or skills. Choose
**Always ask** to approve every tool call. Some tool sources always require approval. Prompts show
the tool source and full arguments; **Deny request** lets the model continue without that call.
These rules apply to both Chat and Deep research, using the current Infumap setting without tracking
earlier retrieval after tools are disabled. Retained attachments and skill instructions still require external approval.
For sensitive text pasted directly into a message, select Always ask. Existing profiles and older
chats retain Always ask after upgrading.

Profiles, pins, ordering, the default and model favorites are saved with your account and included in
account backups. Changes to a query's setup and unsent drafts are local.

## What the model can read

With the Infumap data source enabled in **Tools**, the model has two read-only tools:

- `infumap_search` finds items by their titles and indexed text, 10 results at a time.
- `infumap_get_fragment` reads an item about 2,500 characters at a time: a document, an image's description, a
  note, or the items of a page, table or composite.

Both are limited to the chat's [scope](scopes.md). Pages and tables are read as they are now, but search can lag
recent edits (see [Data](data.md)). What the model reads stays in the chat for the rest of the conversation, so a
long chat with many reads can outgrow a small model's context, and then fails with "The conversation is too long for
the model's context window." To see what the model sees, run the same tools with [`infumap tool`](cli.md#tool).

To give a chat particular items as input, attach them to your message. For example, paste a report's item ID, then
ask for a summary. Use [Scope](scopes.md#choosing-a-scope) to choose which collection the Infumap tools can search.

## Skills

Skills give the model reusable instructions. Open **Skills** at the bottom of **Queries** and create a page
with the **Document** arrangement directly inside it. The page title is the skill's name. Write the instructions
in the document body. Existing notes and composites from the former Prompts page stay where they are.

In Chat or Deep research, type `/` at the start of the message or after a space in your draft, then type part
of a skill name. Use ↑ and ↓ to choose, Enter to insert the mention, or Esc to dismiss the picker. You can also
click a result. The mention stays in your message. Delete it to remove the skill from the draft.

You can use multiple skills in one message. For example, write “Use `/review-code` on this diff, then use
`/release-notes` to draft the changelog,” selecting each skill from the picker as you type.

Infumap reads the document when the message is sent and passes its Markdown body to the model as instructions
alongside your message. The chat keeps a copy of the instructions it received. Edits to the document apply the
next time you use the skill. A message can use up to 10 skills with up to 1 MB of instructions in total. The model's
context limit still applies.

## Attaching text

Long text, such as a video transcript to summarize, can be attached to a message instead of filling it. Each
attachment is shown above the input, with its size and an estimate of its tokens, and is sent with the message.

- **Paste text.** A paste of 4,000 characters or more, or 40 lines or more, becomes an attachment named "Pasted text".
  A shorter paste goes into the message as usual. To put an attachment's text into the message after all, use its
  insert-as-text button; × removes it.
- **Paste an item ID or link** on its own. The composer shows the item as a named attachment. Notes and text files
  attach their full text. PDFs attach their extracted text when available, and images attach their generated
  descriptions. A page, table or composite attaches a listing of its direct contents, with nested pages and tables
  shown as references. An item you cannot read or whose text is unavailable shows an error above the input.

You can attach in the chat input, and in New Query when Chat or Deep research is selected. A message can be
attachments alone, with no text.

A message can have up to 10 attachments, of up to 1 MB each. If the model reports its context limit and the
estimated draft plus chat history reaches it, the composer shows a warning. The model determines whether the full
request fits.

The model gets the whole text of each attachment, before your message, and it stays in what the model sees for the
rest of the chat. Large attachments use up context in every later turn.

In the chat, a message's attachments are listed above its text. Click one to open it. Shift-drag one onto a page to
copy it there as a text item, or shift-drag the whole message to copy it with its attachments. Attachments are kept
with the chat, including when you keep it as a `.chat` item, and copied when you continue one.

## Deleting an earlier chat

Drag it to the trash. New Query cannot be deleted. A chat in the trash can be dragged
back to the Queries page. Emptying the trash deletes it for good.

## Keeping a chat in your items

Drag an earlier chat out of the Queries page onto a page. It becomes a `.chat` item there and is removed from the
Queries page. The item keeps the whole chat, including what the model read and how it reasoned, and opens as a
read-only page laid out like the chat window. Shift-drag a `.chat` item to make an ordinary page from it that you
can edit.

A chat can't be dragged while a response is running in it, and New Query can't be dragged.

## Continuing a kept chat

- **Continue** (the chat button in the toolbar of a `.chat` item, or of its page) opens a copy of it as the newest
  earlier chat. The `.chat` item stays where it is.
- Dragging a `.chat` item onto the Queries page moves it back: it becomes the newest earlier chat, and the `.chat`
  item goes to the trash.

Either way New Query stays at the top. The continued chat keeps the original's scope, tools and mode. A `.chat`
item can't be changed in place: keeping a continued chat again makes a second `.chat` item, and you delete the old
one if you only want one.

## Copying part of a chat

Hover a turn in a chat, or on a `.chat` item's page, to show its handle, then shift-drag the handle onto a page. The
turn is copied there as editable items: your message, or the response with its text, tables and lists. The chat is
unchanged.

## Search

- Chats on the Queries page and saved `.chat` items are searchable by their conversation: your messages and
  completed assistant answers. Reasoning, tool calls and tool results are not searched. Query-chat fragments
  refresh after completed turns, and search follows the normal indexing delay.
- Default search includes query chats alongside your home-page tree. Chat tools can retrieve earlier conversations
  within their scope, identifying both live and saved conversations as `chat`.
- Attachments are not searched, in `.chat` items either, and `infumap_search` doesn't see them. To make an
  attachment's text searchable, copy it out of the chat as a text item.
- A chat's tools cannot search or read that same conversation, including through links or container listings.
  For new continuations of a saved `.chat` item, its saved source is excluded too. This source exclusion is not
  retroactive for older continuations. Trash remains excluded.

## Things to know

- **Chats in the Queries page are not backed up.** They are kept in the server's data directory, not in your items,
  so backups do not include them, and losing the data directory loses them. The crossed-out cloud next to a chat's
  settings is this reminder. Surviving a reload does not mean a chat
  is safe. Keep a chat to store it with your items: its content is then held in the object store like any other file.
- **Chats in the Queries page are not encrypted on disk.** Unlike your files in the object store, they are stored as
  plain text in the data directory. See [Data](data.md#chats).
- **A scope limits what the model can find, not what is already in a chat.** Items you attach are sent whatever the
  scope, and so is a `.chat` item you attach, including what its answers quoted. A `.chat` item is searched
  according to where it is, not where the items it quotes are: an answer can repeat text from items outside the
  scope of a later search.
