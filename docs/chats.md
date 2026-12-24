# Chats

Infumap saves each chat on the server as you go. You can reload the page or close the browser, then return
to the page that holds the chat to continue it or copy parts of it into your pages.

## New Chat and earlier chats

Open **Chats** from the toolbar or choose **All chats** in the chat panel's title menu.
Select **New Chat** at the top of the list to start a conversation. Choose a provider under
**Model** and send your first message.

Before you send, **New Chat** shows the settings below the message box. Choose a profile by
clicking its button. Pick a starred model in one click or open **Model** for the full list.
Choose the reasoning effort from the dropdown beside the model. Open **Advanced settings** for other model options.
Check the tools you want and use **Details** to see what each can do. Enable **Infumap** to
choose a search scope.

When the server accepts that message, the conversation moves into the list below **New Chat**,
newest first. It stays open while the response runs. You can start another chat immediately
by selecting **New Chat**, or select an earlier chat to read it and continue the conversation.

The first words of your message give the chat its initial name. Infumap replaces it with a short
description unless you rename it yourself.

If a response fails, Infumap keeps your message, attachments and the full results of completed tool rounds
in the conversation history. The model sees a short failure notice in place of the unfinished answer.
If the model ran out of context, increase its context window or choose a model with more room before sending
“continue”. Any follow-up carries the same history, so a shorter message alone may still fail.

If you stop a response or the Infumap server shuts down mid-response, the turn stays visible in the chat.
Infumap leaves that turn out of later model requests.

## Steering a response

While Infumap is answering, type a correction and press **Enter** or click **Steer** in the full chat or
chat panel. For example, if the model starts listing every company, send “Just compare the first two.”
Use **Shift+Enter** for a new line.

Infumap interrupts generation and asks the model to continue with your correction, the answer so far and
completed tool results. A tool already running can finish. Infumap skips calls that haven't started,
including calls waiting for approval. Steering leaves earlier changes and background work in place.

Each correction appears under your original message in the same turn. Steering sends text only and keeps
the turn's settings and page context. Send new attachments or skills after the response finishes.
If the response finishes before Infumap can apply your correction, the text stays in the composer.

## Moving and sharing chats

Drag an earlier chat out of **Chats** onto a page you own. You can use the dock to carry it
between pages. Click its title to open the conversation full screen. On a list page,
click the title to read the chat beside the list.

Click the speech bubble to preview a chat in a popup. Click the popup title bar to open it
full screen, or use **Back** or **Esc** to close the popup. You can continue the chat in
either view or drag the item back to Chats. **New Chat** stays pinned in Chats.
Shift-dragging the chat creates a link. To copy the text of a single turn, [drag its handle](#copying-part-of-a-chat).

Moving keeps the same chat, links, attachments, model settings and tool permissions. It leaves
the [storage schedule](#where-chats-are-stored) unchanged. Opening the chat on another page
doesn't automatically attach that page to your next message.

**Anyone who can read a public page can read the entire chat you put on it, even without
signing in.** This includes earlier and future messages, prompts, reasoning, privacy reviews,
attachment text and full tool results, even when the original items are private. Check the
transcript before you move a chat or make its page public.

Readers can choose **Formatted JSON** for the grouped view or **Open full transcript** for the
original JSON Lines records. Both include complete tool results. Only the owner can continue the
chat, change its settings or delete turns. A link to a private chat grants no access. Moving
the chat back to Chats or making its page private stops further reads. Readers can keep
copies they already received.

## Chat shortcuts

| Action | Mac | Windows and Linux |
| --- | --- | --- |
| Open Search | ⌘⇧F | Ctrl+Shift+F |
| Open Chats and focus New Chat | ⌘⇧K | Ctrl+Shift+K |
| Open or focus the chat panel on the current page | ⌘K | Ctrl+K |

Press **⌘K** or **Ctrl+K** to open the chat panel. If you sent the first message of your last chat
in this tab from the current page, the panel reopens that conversation. Otherwise it opens **New Chat**.
Press the shortcut again to focus the message box without switching chats.

## Chat panel

Right-click or go to another page to close the panel. A reply in progress keeps running.
You can also use **×** or the toolbar's chat button to close the panel.

- **Pin the panel** with the pin in its header to keep it open as you move between pages. Right-click then
  goes back as usual. You can pin before sending your first message to collect items from several pages.
  Click the pin again to unpin the panel and leave it open on the current page. Closing the panel or
  reloading the tab clears the pin.
- **From the full chat,** click the pin beside the model to take that chat with you. The panel stays hidden
  while you're in Chats or viewing the same chat in full.
- **Click the title** to choose **New Chat** or a recent chat. A new chat uses the settings from **New Chat**.
  Change the profile, scope, model and tools under the input. Open **Tools** between messages to change which
  tools the model can use.
- **Expand chat** (↗) opens the full workspace. Even before you send your first message, the draft,
  attachments, page and settings follow you. Use Back to return to the panel.
- **Scroll up to read earlier messages.** The panel opens at the bottom of the conversation. Scrolling up pauses
  automatic scrolling, even while a response is arriving. Scroll back to the bottom or click **Jump to latest**
  to follow the response again. Sending a new message also takes you to the bottom.
- **Click a shortened message** or **Show more** to read it in full. Click it again or choose **Show less**
  to collapse it. Drag across a question or answer to select text.
- **To move the panel,** drag its header to any corner of the window. Drag its edges away from that corner to resize
  it. It grows with the answer until you drag its top or bottom edge, which sets its height; double-click that edge
  to let it grow again, or a side edge for the default width. Its corner and size are kept in this browser.
- **Stop** ends a running response, as in the chat view. Tool approvals appear in the panel when a tool needs one.
  **Activity** shows the rest of what the model is doing.

### Attaching items

The panel names the page you're on as the source of your next message. The dashed page chip also attaches
its contents unless the chat already has them. Remove the chip to leave out the contents. The page can still
be identified and accessed through Infumap tools.

Drag an item or selection onto the panel to attach it without moving it, or paste an item's link or ID.
A Shift-drag makes a copy, which can't be attached.

Attachments are read whatever the chat's scope. The draft and its attachments stay as you move between pages, but a
reload clears them. To select skills with `/`, expand the chat.

## Chat history and activity

If you send a message in a chat that changed elsewhere since you last loaded it, for example in another tab, the
chat is reloaded and your message is put back in the input for you to send again. Only one response runs in a chat
at a time.

### Response info

While the model is responding, the full chat shows its activity above the message box. Expand
**Model details** for a round to see its settings and timings. Scroll up to read earlier activity,
then choose **Jump to latest** to follow the response again. In the chat panel, choose **Activity** to see
the model's progress. **Thinking** collapses when the answer starts. You can reopen it while the answer streams.

After the response finishes, expand **Response info** above the answer in the full chat or below
any answer in the chat panel. Each round represents one model request. The turn time also
includes time spent running tools and waiting for approvals.

If a response failed, was stopped or was interrupted, expand **Response info** beside the outcome
to see what Infumap recorded before the turn ended. Any **Partial answer** appears there. You can
still inspect the recorded activity after reopening the chat.

- **Thinking** shows reasoning text or a summary the provider returned separately. The requested
  effort is the setting Infumap sent. A model can use a different effort or omit its reasoning.
- **Result** under a completed tool call loads the full text recorded for the model. For example,
  **Read Infumap help** shows the guide itself. If you see **Result preview** while the round is
  being saved, choose **Retry** to load the full text.
- **Requested settings** lists the generation overrides sent for that round. Servers can
  enforce their own settings. Fields left at the server default are omitted.
- **First token** measures the wait for the first output received by the Infumap server, including
  reasoning or tool calls. **First answer** measures the wait for answer text within that round.
- **Prefill** and **Generation** show tokens per second for processing input and producing output.
  Infumap uses server timings when available. An **≈** marks an estimate from the stream.
  Prefill estimates use uncached input tokens and the wait for first output. Queueing, model
  loading and network buffering can affect estimates.
- **Cached** shows how much input the server reused. **Processed** shows the remaining input.
  **Context used** includes input and output, relative to the model's advertised context size.

Infumap saves measurements with the chat. Older chats and providers that omit usage or timing
data may show fewer fields.

### Transcript and privacy reviews

Select a chat and click **Open text file** in the toolbar to read it as indented JSON.
The initial setup appears at the top. Each entry in `turns` contains your message, its settings and
the model rounds that followed. When you change tools, `user.setup` records the new system prompt
and tool definitions. `user.content` appears only when the model received different text, for example
when you attached a file.

Each round groups the request, response, privacy review and tool calls. Each tool call's `result`
contains the full recorded text, including its original formatting. If no result was recorded,
the view shows `resultPreview` when available. You can also expand **Result** in the chat's **Response info**.
If the recorded arguments differ from the model's original output, `modelArguments` shows
the original. While a response runs, the view includes only what has been recorded so far. If Infumap can't
match the records to turns and rounds, it displays an error. Opening the view leaves the
[stored transcript](data.md#chats) unchanged.

Expand a turn and open **Privacy review** above the tool calls in a round. Each shield jumps to
the decision for that call. Expand **Instructions** to read the judge's system prompt and **Context
and permissions** to see the instruction, source information and topics allowed at the time.
Each decision shows the reason and the arguments reviewed. A separate label shows any manual
approval or refusal. The header reports elapsed time.

Choose **Open raw JSON** inside the review to inspect the exact request, each decision and any
recorded token usage. Successful reviews generally do not record usage.
Both this view and **Open text file** show the original prompt and inference settings, including
temperature and reasoning effort. **Open text file** omits the privacy reviewer's token usage. Failed reviews include the fallback
and the provider's response when available.
The same controls appear in **Run activity** for reviewed background work.

**Sharing a transcript also shares its recorded reviews**, including the topics allowed at the
time. Revoking a topic leaves earlier records intact. The chat model does not receive these
records in conversation history.

In the model activity, expand a web search's **Result** to see each result's title, URL and snippet when
the search provider supplies one. Snippet availability and content vary by provider and result.

In a chat with writing enabled, **Read Infumap help** means the model looked up a built-in guide,
such as how to place items on a canvas or apply a recipe. The activity shows the topic. This lookup
reads no workspace data, makes no changes and sends no external request.

## Query profiles

A profile saves **Scope**, **Model** (including reasoning effort and generation settings), **Tools** and **Privacy** under a
name. Choose a profile under the input to apply its complete setup. Selecting a profile
leaves the draft and attachments unchanged. Search uses only a scope, and
remembers its own ([Choosing a scope](scopes.md#choosing-a-scope)), so the profile control is hidden there.

Profiles are optional. New chats start with the first profile. Without a profile,
they start with Guarded privacy, every item in scope, the first available trusted model, Infumap tools
and any tool sources enabled by default. Changing Scope, Model, Tools or Privacy affects only the current
chat. The selected profile then shows a dot. Before sending the first message, click the profile again
to restore its saved settings.

On **New Chat**, drag a profile button to reorder it, or focus it and press **Alt+Left** or **Alt+Right**.
Moving a profile to the first position makes it the default for new chats. Reordering leaves your
current draft and settings unchanged.

Click **Save as new profile…** to save your first profile. Once you have profiles, open **…** beside
the buttons on **New Chat**, or the profile menu in the chat panel or an existing chat.
Choose **Save changes to “Profile name”** to update the saved profile. To keep a setup under
a new name, use **Save as new…**. **Manage profiles…** lets you reorder, rename and delete
profiles. Saving or managing profiles leaves
other chats and their recorded turns unchanged. Each turn records its actual settings and, if a
profile was applied, the profile ID and name at the time it was applied.

The first message fixes the chat's **Scope**. Start a new chat to use a different scope or apply
another profile. You can still save a profile from an existing chat.

Open **Tools** under the input in the panel or the full chat to enable or disable tool sources.
The change applies to your next message and stays in effect until you change it again. Earlier tool
results remain in the conversation. Changing tools can make the next reply slower because the model
may need to process the conversation again.

You can also change **Model**, reasoning effort, generation settings and **Privacy** between messages.
Controls lock while a response runs or the chat loads. If a request is rejected before recording, the draft
and its settings stay available for retry. Reloading restores the last submitted setup, while unsent changes remain
local.

If a tool source goes offline, you can continue with the same selection. Calls to that source will
fail until it returns. Changing the selection refreshes all tool definitions, so disable any unavailable
sources before sending. If the chat's collection is deleted, turn off Infumap tools or start a new chat.

If your server has a [download service](configuration.md#gpu-tools-and-chat), enable Infumap writing
and ask the chat to save web pages or PDFs to a destination. You can save the extracted text as Markdown
or keep the original PDF. Each `infumap_import` call uses one destination. If a download fails, the other
documents can still be saved. Start a new chat for imports if your chat predates this tool.

On **New Chat**, resolve any availability warnings before sending. Choose another scope or model,
choose a supported reasoning effort, or disable a missing tool source. A profile
with missing resources can still be applied and repaired. If availability could not be checked, the
setup can be tried as selected; the server rejects unavailable resources rather than substituting
others. A missing scope is harmless in Chat while Infumap tools are off.

### Generation settings

On **New Chat**, use the dropdown beside the model to change the reasoning effort. In the chat panel or an
existing chat, open **Model and provider** to change **Reasoning effort**.
The selection takes effect immediately. With GPU tools or a
[llama.cpp, oMLX or DwarfStar4 adapter](configuration.md#gpu-tools-and-chat), Infumap selects
**High** by default whenever the provider advertises it. This also applies to
existing chats and profiles saved with **Default**. Pick **Server default** to leave the effort
up to the server, or choose a specific level. If the provider reports no levels, new chats
use the server default. The reasoning dropdown and **Advanced settings** stay visible but
are disabled while loading or when the model offers no corresponding options. You can still
clear saved overrides that the model no longer supports.

Open **Advanced settings**, enter just the values you want to override and choose **Apply**.
Blank fields inherit server settings. A grey value shows a default reported by the server.
**Reset all** followed by **Apply** clears these overrides and leaves reasoning effort unchanged.

- **Temperature**, **Top P**, **Top K** and **Min P** affect how the next token is sampled.
  Use **Seed** to request a repeatable starting point. Outputs can still vary.
- **Presence**, **Frequency** and **Repetition** penalties affect how often tokens repeat.
- **Max output tokens** limits each model request, including any thinking tokens.
  Set **Thinking budget** below that limit to leave room for the answer.
- **Stop sequences** end generation when the model produces the specified text. Spaces and
  line breaks count. You can enter up to four sequences of 256 bytes each.

Available controls depend on the adapter and model catalog. OpenRouter shows the sampling
settings advertised for the selected model and uses its own default reasoning effort.
Switching to another provider or model clears the generation overrides. Save a profile
to reuse them. Background work
keeps its own settings and chat titles always request reasoning Off.

### Privacy

Choose **Privacy** on **New Chat**, or **Tools → Privacy** in the chat panel or an existing chat,
to control what the current turn can send outside your trusted environment.

| Mode | Model providers | External tool calls and downloads |
|---|---|---|
| **Private** | Trusted only | Blocked, including web search and fetch |
| **Guarded** (default) | Trusted only | GPU tools reviews each request and either allows it or asks for your approval |
| **Unrestricted** | Trusted or external | Run without privacy review |

In Guarded mode the GPU tools model uses a built-in system prompt to review each round of
outgoing requests. It sees your current instruction, allowed topics, limited information about
sources available to the chat, and the proposed destinations and arguments. For downloads it sees
the URLs and formats. One decision covers all downloads in the same import call. The review
runs separately from the conversation.

Routine public research can proceed automatically. If a request could reveal a sensitive interest
or share private information, the reviewer explains the risk and asks you to decide. Check the
destination and arguments before approving, especially if the reviewer warns of a data leak.
If GPU tools is unavailable or returns an incomplete review, you decide each external call manually.
A model can miss sensitive disclosures. Choose **Private** when no external disclosure is acceptable.

**Allow once** covers only the pending request. If the only concern is revealing a sensitive
research interest, the reviewer can suggest a topic. For example, **Allow “migraine prevention”
in this chat** approves the request and lets future public searches reveal that interest.
The permission also applies to work started from this chat. It gives no permission to share your
medical history or identifying details. Other requests already waiting for approval still need
individual decisions.

When a chat has allowed topics, open **Tools** and expand the topic count to review them or
choose **Revoke**. You can allow up to eight topics of 128 bytes each. They survive reopening
that chat and switching modes. A profile or saved transcript cannot grant permission to a new chat.

Open **Tools → Details** on **New Chat**, or **Tools** in a chat, to see how the selected mode
handles each source. Your Infumap administrator can require manual approval for every call to a
source, even in Unrestricted mode. The prompt shows the source and arguments. **Deny request**
lets the model continue without that call.

Turning on **Infumap write** also turns on **Infumap**. Turning off **Infumap** turns both off.
To keep read access only, turn off **Infumap write**.
Local changes run automatically in every mode. Downloads follow the selected privacy mode.

**Switching to an external model sends the conversation history to that provider**, including previous
tool results and attachments. Changing back to Private cannot recall earlier disclosures. The model
picker identifies external providers. If you run your own model, see [provider trust](configuration.md#gpu-tools-and-chat).

Existing chats and profiles using Automatic or Always ask open in Guarded. Check write access on
profiles that previously asked before every change.

Profiles, pins, ordering and model favorites are saved with your account and included in
account backups. Changes to a chat's setup and unsent drafts are local.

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

## Tables and work items

Each field is an attachment with a name. A table shows the fields you choose, in the order you choose.
For example, ask a chat with writing enabled to create **Companies** with these columns and a Toyota row.

| Company | Country | Summary | Rating |
| --- | --- | --- | --- |
| Toyota | Japan | | 4 |

Toyota is the item. Country and Rating are fields on Toyota. Summary is missing. An unnamed attachment,
such as a PDF, appears beside Toyota in the first cell. Open **▸N** to see fields without visible columns.

Click the down arrow beside a field heading and choose **Rename field** to change the heading and the field name on direct rows.
The preview counts affected attachments and warns you when more than 25 will change. Linked items you own
are optional. Other views and recipe definitions keep the names they already use.
You can edit the first column’s heading directly.

You can also ask a chat with writing enabled to “hide Summary and show Evidence” or “rename Summary
to Overview on the direct rows”. A rename changes matching attachments, including work outputs.
A row with both names blocks the rename. Ask explicitly to include linked items, which the chat must
have permission to edit. Field renames have no automatic undo.

Drag a field heading left or right to reorder columns. The first column stays fixed.
Open the column count in the toolbar (or **Table layout** on a page) to hide columns or drag field names
up or down. With a field name focused, Alt+Up or Alt+Down also moves it.
To display a different field, hide the current column and add or restore the one you want.
Choose **Show** beside a hidden column to restore its width and alignment. You can also add a field
from the loaded rows or choose **New field**. Removing a hidden column’s saved settings keeps its values on the rows.
If some columns are out of view, **Fit columns** narrows earlier columns when there’s enough space.

To remove a field column and its values, open the heading’s down arrow and choose **Delete column…**.
Check the attachment count before confirming. Infumap moves matching attachments on direct rows to Trash.
It leaves nested rows and the targets of linked rows alone. If a cell contains a link, only the link goes to Trash.

### Filling a field

To summarize company reports, give each company an **Evidence** field containing its report. Ask the chat
to make a recipe that reads Evidence on the same item and writes a one-sentence **Summary**. Try it on
Toyota first. Once you have checked that answer, apply the recipe to the direct children of Companies.

To try the recipe yourself, Shift-drag it into Toyota’s empty **Summary** cell, then run the new
work item. Shift-dragging the recipe onto a page also creates a work item linked to the recipe.
It starts without an output field.

To fill the remaining rows, open the **Summary** column menu. If you attached a recipe named
Summarize to the table, choose **Fill “Summarize”**. For a recipe stored elsewhere, choose
**Fill recipe…** and paste its UID or Infumap link. Filling creates work items in empty cells
without running them.

Choose **Run all unrun work items** from the same menu to queue every work item in the column
that has never run, including those from other recipes. It skips linked rows and nested contents.

You can ask the chat which fields appear on the companies and how many rows use each one, even
when a field has no visible column. The counts include readable linked rows. You can also ask
which recipe, model, tools and inputs a summary uses. Inspecting the settings leaves the answer unchanged.

A recipe defines the instruction, input references, tools, answer format and model. Each work item using
it shares these settings. Relative inputs resolve where the work item sits, so Toyota and Ford
can read different reports. Each has its own answer and run status. Recipes cannot use other recipes.

Click anywhere on a recipe or work item to edit its name and settings. When an answer replaces
the work item’s name, click the answer’s corner triangle to edit the work item.

Choose **Note** for one paragraph or **Markdown** for a longer answer such as a report with
headings, lists and tables. Click the Markdown answer’s icon to read it without replacing the work
item. Other work items can use the whole document as an input. Choose **Composite** for a collection
of notes you want to rearrange or edit individually after replacing the work item. **Table** gives
you rows and columns, and **Rating** gives you a whole number from 0 to 5.

Open **Read-only tools** in the work item or recipe editor to let the model look up evidence
before it answers. Leave every source unchecked to use just the instruction and inputs.
**Infumap** allows workspace search and reading. A run started in chat keeps that chat’s scope
and access to items you gave it. Running the same work directly uses your workspace access.

For example, enable **Infumap**, add the row as an input and set the instruction to “Search my
notes for the company’s latest earnings call. Read the two most recent matches. Give the revenue
figure and link to its source. Say if the figure is missing.” Try one row before running a column.

Background work cannot show approval prompts. It refuses individual calls that need manual approval,
including calls to sources that always require it. Other calls can still run.

**Work started from chat** keeps the initiating turn's privacy mode, including after a restart.
A blocked provider fails the run. For these runs the reviewer gets the work instruction, which
may come from a recipe, in place of a chat message. Work can use only topic permissions active
when queued and still active at review time.
Earlier pending chat runs resume as Guarded without topic permissions.

**Work started directly** skips chat privacy review.
A model or tool server can receive private information from the instruction, inputs or other tools.
Enable external sources only when you want that access.
Each run allows up to 8 tool rounds and 24 calls. Changes to the recipe or items read by the
tools can mark the answer out of date. Rerun to pick up new search matches or changes on the web.

To follow a work item, open **Edit → Run activity**. Expand **Arguments** or **Result preview** under a tool
call to inspect it. The view updates during the run and shows any thinking text the model supplies.
Choose **Open raw JSON** or the toolbar’s download icon to open a snapshot of the requests, replies
and tool results in a new tab. Only the work item’s owner can open these views.

Each completed attempt replaces the previous log, even if it fails and the earlier answer stays
on the item. Cancelling leaves the previous log available under **Last saved run**.

To limit a batch, ask for “retry failed Summary work in Companies” or “check this recipe’s
progress in Companies”. Chat can narrow a selection by both field and recipe. A batch on a page
or table includes work on direct children and their attachments. It skips links and stops before
nested contents. Ask for a recipe’s instances across locations to include work outside the current table.

- Applying a recipe skips linked rows and occupied fields. A blank note or work waiting for an answer
  already occupies a field.
- **Replace with answer** keeps the result at the work item's link, with the same field name.
  You can edit the result directly except for Markdown, which becomes a Text item with fixed contents.
  You can no longer rerun that work item. The shared recipe stays available.
- **Edit recipe** changes the shared settings for every instance. Existing answers stay until rerun.
- **Make independent** copies the current recipe settings into the work item. You can still run it.
  Future edits to the recipe no longer affect it.
- **Fill like this one** uses the same recipe on other items in the container. For standalone work, it copies the settings.
  If the original work is unnamed, choose an output field for its copies. The original stays unnamed.
- To compare the results, choose **A field across children**, select Companies and enter Summary.
  Check the coverage in the work dialog for missing results and earlier answers retained after failures.
  Reads include accessible linked rows. They keep following Summary when you move, hide or remove its column.

For saved instructions that call tools directly, use `"columns":["Company","Country","Summary","Rating"]`
when creating the table. Give each attachment its own `field` and omit missing values. To fill an existing
field, use `{"attachTo":"infumap://<toyota_id>","field":"Summary"}` as the destination.

In `infumap_update`, use `"set":{"hideColumn":"Summary","showColumn":"Evidence"}` to change the view.
To reorder columns, use `"set":{"columns":["Company","Rating","Country","Summary"]}`. Omitted columns
become hidden. To rename the field itself, send a separate call.

```json
{"changes":[{"item":"infumap://<companies_id>","renameField":{"from":"Summary","to":"Overview"}}]}
```

In `infumap_add`, use `"type":"recipe"` for a reusable definition and `"type":"work"` for a single task.
Include `"tools":["infumap_data"]` to allow workspace reads, or list configured MCP server ids
such as `"tools":["web_search","web_fetch"]`. The `edit` action of `infumap_work` replaces
the whole list on a recipe. Use `"tools":[]` to clear it.
To apply the recipe to one company, call `infumap_apply` with the following arguments, replacing
the example links with actual item links.

```json
{"recipe":"infumap://<recipe_id>","items":["infumap://<toyota_id>"],"field":"Summary","run":true}
```

For the remaining companies, replace `"items":[…]` with `"children":"infumap://<companies_id>"`.
Use `infumap_work` to check status or rerun existing work. If an earlier chat lacks `infumap_apply`,
start a new chat. Existing recipes still work. See [migration and repair](cli.md#migrate) for older
calls and work inputs.

## Skills

Skills give the model reusable instructions. Open **Skills** at the bottom of **Chats** and create a page
with the **Document** arrangement directly inside it. The page title is the skill's name. Write the instructions
in the document body. Existing notes and composites from the former Prompts page stay where they are.

In Chat, type `/` at the start of the message or after a space in your draft, then type part
of a skill name. Use ↑ and ↓ to choose, then press Tab or Enter to insert the mention. You can also
click a result. Press Esc to dismiss the picker. Delete a mention to remove the skill from the draft.

You can use multiple skills in one message. For example, write “Use `/review-code` on this diff, then use
`/release-notes` to draft the changelog,” selecting each skill from the picker as you type.

Infumap reads the document when you send the message and passes its Markdown body to the model.
Click a highlighted `/skill` in a sent message to open the exact instructions from that turn as
plain text in a new tab. This also works in the chat panel. Editing the skill only affects future uses.

A message can use up to 10 skills with up to 1 MB of instructions in total. The model's context limit still applies.

## Attaching text

Long text, such as a video transcript to summarize, can be attached to a message instead of filling it. Each
attachment is shown above the input, with its size and an estimate of its tokens, and is sent with the message.
Click an attachment's name to open its full text in a new tab without changing the draft. This also works in the chat panel.

- **Paste text.** A paste of 4,000 characters or more, or 40 lines or more, becomes an attachment named "Pasted text".
  A shorter paste goes into the message as usual. To put an attachment's text into the message after all, use its
  insert-as-text button; × removes it.
- **Paste an item ID or link** on its own. The composer shows the item as a named attachment. Notes and text files
  attach their full text. PDFs attach their [active extraction](#high-quality-pdf-extraction) when available, and images attach their generated
  descriptions. A page, table or composite attaches a listing of its direct contents, with nested pages and tables
  shown as references. An item you cannot read or whose text is unavailable shows an error above the input.

You can attach items in **New Chat** or in an existing conversation. A message can be
attachments alone, with no text.

A message can have up to 10 attachments, of up to 1 MB each. If the model reports its context limit and the
estimated draft plus chat history reaches it, the composer shows a warning. The model determines whether the full
request fits.

The model gets the whole text of each attachment, before your message, and it stays in what the model sees for the
rest of the chat. Large attachments use up context in every later turn.

In the chat, a message's attachments are listed above its text. Click one to open it. Shift-drag one onto a page to
copy it there as a text item, or shift-drag the whole message to copy it with its attachments. The chat keeps
its own copy of each attachment.

### High-quality PDF extraction

Check **Standard text** first. If it loses table headers, diagram connections or small footnotes,
high-quality extraction can help. A vision model reconstructs each page in Markdown from its
image. When available, the PDF's text layer helps the model read exact wording, numbers
and identifiers. A table or labelled sequence can capture the whole figure.
The model describes additional visual details under **Visual observations** beside the figure.
Web addresses stored in PDF annotations appear under **PDF links** at the end of the page.
The model reads each nonblank page once. If the response is unusable or the request fails
temporarily, the worker can try once more. The original PDF stays intact.

1. Select a PDF or a link to it and open **ⓘ** in the toolbar. Open any available text to inspect it.
   Choose **Reasoning effort** for this run. **Low** is the default. A higher setting
   can give the model more time to follow complex diagrams, but can also slow down every page.
   The available model may ignore or reject a level it does not support.
   The PDF owner can choose **Run high-quality extraction** even if standard extraction failed.
   If the button is disabled, the popup explains why.
2. Close the popup and keep working. Reopen **ⓘ** to see the current page and saved count.
   The owner can choose a saved page under **Unpublished preview** and click **Open Markdown in
   new tab**, even when the run is paused or has failed. Count the cover as page 1.
   The version marked **In use** stays active until the entire PDF succeeds.
3. Choose **Pause** to stop and keep the saved pages. Reopen **ⓘ** and choose **Resume** to
   continue, even after restarting Infumap. The page in progress may need to run again.
   Resuming or retrying with saved pages keeps the original reasoning effort.
   **Cancel and discard** deletes the unfinished run's saved pages. A retry then starts at page 1.
4. Expand **Unresolved pages** to see what went wrong. If page 2 fails, later pages can still finish
   and appear in the selector. After the run stops, choose **Retry missing pages**. Infumap rechecks
   the saved pages and reuses valid ones if the PDF and model configuration still match.
5. When **High-quality text** says **In use**, paste the PDF's item ID or link into chat on its own.
   Infumap attaches the saved Markdown, so even a text-only chat model can use it. If you attached the
   PDF before extraction finished, remove it from the draft and attach it again. Sent messages keep
   their original copies.

If available, **Standard text** is **In use** until the first successful high-quality run.
Afterwards it is **View only**. New chat attachments, work item inputs and search use
only high-quality text. **Updating search** means the new text is ready for chat while search catches
up. Open **Fragments** to inspect the sections used for search. If the active text exceeds the 1 MB
attachment limit, use search or copy the relevant sections into chat.

Check important figures and passages marked `[unclear]` against the original PDF.
A complete reading can still assign a value to the wrong column or miss a connection in a diagram.
The **Visual observations** heading separates the model's interpretation of an image
from the author's printed figures and claims. For example, a line might rise across a chart even
though the PDF gives no exact values for the points.

Changing the chat model or restarting GPU tools with different weights leaves saved text unchanged.
Use **ⓘ → Run again** on one PDF to request a replacement with the server's current vision model.
To process several PDFs, select them together and open **ⓘ**. One reasoning choice applies
to all new runs in the selection. The eligible count excludes completed,
active, paused and unavailable PDFs. Expand a paused PDF to resume it individually.
If an extraction upgrade requires restarting from page 1, expand that
PDF and choose **Retry** individually. Multiple links to one PDF count once. Each PDF runs independently.
Expand a row to inspect its results or retry a failure.

## Where chats are stored

Infumap keeps a working copy on the server. Your newest chat stays there until you send the
first message in another chat. Opening **New Chat** or running a search has no effect.
If the previous chat is still answering, Infumap waits for it to finish before uploading
an encrypted copy to each configured object store.

When you continue an older chat, Infumap saves each turn on the server. Every 24 hours it
uploads one snapshot per changed older chat, combining all the turns since the last upload.
Restarting the server also triggers an upload of outstanding changes. If the server disk
fails before the upload succeeds, you can lose those changes.

Both checks skip the newest chat and chats in the trash. Chats from before the upgrade
stay local until you send another message in them, even if you restore them from the trash.

Hover over the icon beside the chat settings to check the current conversation.

| Icon | What it means |
|---|---|
| Crossed-out cloud | The latest changes are only on this server. The tooltip explains when they will upload. |
| Cloud with an up arrow | The upload is queued or in progress. |
| Warning triangle | The upload failed. The server keeps the working copy and retries older chats daily and on restart. |
| Cloud with a check mark | All configured stores have accepted the latest snapshot. |
| Question mark | Infumap could not confirm the storage status. |

An object store can be on the same disk as the server. A check mark alone does not mean
you have an off-site backup. See [Chat data and recovery](data.md#chats).

## Deleting turns and continuing a chat

You can delete turns starting with the second turn. To remove the first turn, delete the whole chat.
Click the trash icon (**Delete this turn and after**) at the right edge of the **You** heading for the
first message you want to remove and confirm. If a response is running, stop it or wait for it to finish first.

This removes that message, its reply and all later turns from the current conversation,
including their attachments and tool results. Changes made by tools and allowed privacy
topics stay in place. If the chat was already uploaded, Infumap immediately queues a shortened version.
**Earlier snapshots can still contain the deleted turns** until you permanently delete the chat.
Deleting turns alone never starts the first upload of an older local chat.

Send a new message to continue with the remaining history. Check the model and privacy mode before sending.
Infumap restores them from the last remaining turn.

## Deleting an earlier chat

Drag an earlier chat to the trash. If a response is running, stop it or wait for it to finish.
New Chat cannot be deleted. Until you empty the trash, you can restore a chat to Chats or another page you own.
Moving the chat leaves its stored versions in place. Emptying the trash deletes the working copy
and all stored versions, including those referenced by older account backups. If the chat is
busy uploading, wait for it to finish and retry.

If you saved a chat on another page in an earlier version, its `.chat` item
still shows its title. You can drag it to the trash and empty the trash to delete it permanently.
You can no longer open that item or continue the conversation from it.

## Copying part of a chat

Hover over a turn to show its handle, then Shift-drag the handle onto a page. This copies your message
or the response, including tables and lists, as editable items. The chat stays unchanged.

## Search

Click the magnifying glass or press **⌘⇧F** (**Ctrl+Shift+F** on Windows and Linux).
Search fills the main area. Type your search and press Enter. Click a result preview to go to its
location, then use Back to return to the results. Use **×** to clear the search.

Results are temporary. Searching creates no chat or page. Pages you previously created
from search results keep their links.

- Default search covers your home page tree and chats in Chats. It finds your messages and completed
  assistant answers. The index updates after turns finish or you delete them, so changes may take a little
  time to appear.
- Search skips reasoning, tool calls, tool results and attachments. To make an attachment searchable, copy
  its contents to a text item.
- Chat tools can retrieve earlier conversations within their scope. They cannot read the current chat,
  even through a link or container listing.
- Search and AI tools skip the trash and older `.chat` items saved on pages.

## Things to know

- **Local transcripts are plain text.** Protect the server's data directory and back it up
  separately to preserve local-only chats and pending changes.
- **A scope limits what the model can retrieve.** The model still receives items you attach and keeps the
  conversation so far. An earlier answer may quote material outside the current scope.
