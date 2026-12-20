# Chats

Chats run in the **Queries** page. Each chat is kept as you go: reloading the page or closing the browser does not
lose it, and you can keep a chat in your item tree, continue it later, or copy parts of it into your pages.

## New Query and earlier chats

**New Query**, pinned at the top of the Queries page, is where you start a search or a chat.

- **Starting a chat** moves it down into the list, as the newest earlier chat, as soon as your first message is
  accepted. The chat stays open while its response runs, and a new, empty New Query takes its place at the top. To
  start another search or chat while the response is still running, select New Query. In **Model**,
  you can choose a different configured provider for the new query.
- **Earlier chats** are listed below New Query, newest first. Select one to read it, and send a message to
  continue it. Earlier chats are only for chatting: their search mode is not offered.
- A chat is named from the first words of its first message. When it becomes an earlier chat, it is given a short
  title describing it, unless you have renamed it.

If a response fails, Infumap keeps your message, attachments and the full results of completed tool rounds
in the conversation history. The model sees a short failure notice in place of the unfinished answer.
If the model ran out of context, increase its context window or choose a model with more room before sending
“continue”. Any follow-up carries the same history, so a shorter message alone may still fail.

If you stop a response or the Infumap server shuts down mid-response, the turn stays visible in the chat.
Infumap leaves that turn out of later model requests.

## Chat shortcuts

| Action | Mac | Windows and Linux |
| --- | --- | --- |
| Open New Query in Queries | ⌘⇧F | Ctrl+Shift+F |
| Open or focus the chat panel | ⌘⇧K | Ctrl+Shift+K |

**New Query** uses the last mode you chose in this tab, defaulting to Search when you load Infumap.
The shortcut takes you there even if you have a chat open.

On pages where the panel is available, pressing its shortcut again focuses the composer and keeps the chat pinned.
To expand the panel into Queries, click **Open in Queries** (↗) in its header. You can expand even before sending
your first message. The draft, attachments, page and settings follow you. Use Back to return to the panel.

## Pinned chat

Pin a chat to keep it with you as you move between pages. One chat is pinned at a time. It is shown in the chat panel,
over the bottom right of the window on every page except Queries.

- **To pin a chat,** click the pin beside its model in Queries, or choose it from the panel's title.
  Click the pin again or close the panel to unpin it. The conversation stays in Queries.
- **The toolbar's chat button,** left of the collections button, opens and closes the panel. In Queries,
  the button goes to the pinned chat.
- **The panel's title chooses the chat.** Choose **New chat** to unpin the current chat, or select a recent chat.
  A new chat starts with New Query's setup. Change the profile, scope, model and tools under the input.
  Sending the first message pins the chat.
- **The panel shows the latest exchange only.** Use **Open in Queries** (↗) to read the whole conversation,
  including a response in progress.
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
reload clears them. To select skills with `/`, open the chat in Queries.

## Chat history and activity

If you send a message in a chat that changed elsewhere since you last loaded it, for example in another tab, the
chat is reloaded and your message is put back in the input for you to send again. Only one response runs in a chat
at a time.

### Response info

Expand **Response info** above an answer in Queries or below the latest answer in the pinned
chat. While the model is responding, use **Activity** in the pinned chat. Each round represents
one model request. The turn time also includes time spent running tools and waiting for approvals.

- **Thinking** shows reasoning text or a summary the provider returned separately. The requested
  effort is the setting Infumap sent. A model can use a different effort or omit its reasoning.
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

Select a chat and click **Open text file** in the toolbar to read it as indented JSON. This works for both
live chats on the Queries page and saved `.chat` items. The chat's setup appears once at the top. Each entry
in `turns` contains your message, its settings and the model rounds that followed. `user.content` appears
only when the model received different text, for example when you attached a file.

Each round groups the request, response, privacy review and tool calls. Tool calls show `resultPreview`
when available. Full results stay in the stored transcript so Infumap can reconstruct model requests.
If the recorded arguments differ from the model's original output, `modelArguments` shows
the original. While a response runs, the view includes only what has been recorded so far. If Infumap can't
match the records to turns and rounds, it displays an error. Opening the view leaves the
[stored transcript](data.md#chats) unchanged.

Expand a turn and open **Privacy review** above the tool calls in a round. Each shield jumps to
the decision for that call. Expand **Instructions** to read the judge's system prompt and **Context
and permissions** to see the instruction, source information and topics allowed at the time.
Each decision shows the reason and the arguments reviewed. A separate label shows any manual
approval or refusal. The header reports elapsed time.

Choose **Open raw JSON** inside the review to inspect the exact request and each decision.
Both this view and **Open text file** show the original prompt and inference settings, including
temperature and reasoning effort. They omit the privacy reviewer’s token usage. Failed reviews include the fallback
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
name. The profile control is the first of the controls under the input: click it and choose a profile to
apply its complete setup, which the Scope, Model and Tools controls beside it then show. Selecting a profile
leaves the draft and attachments unchanged. Search uses only a scope, and
remembers its own ([Choosing a scope](scopes.md#choosing-a-scope)), so the profile control is hidden there.

Profiles are optional. New queries start with the first profile in **Manage profiles…**. Without a profile,
they start with Guarded privacy, every item in scope, the first available trusted model, Infumap tools
and any tool sources enabled by default. Changing Scope, Model, Tools or Privacy affects only the current
query. The profile control then shows a dot. To go back to the profile's saved settings, choose **Reset to
“Profile name”** in its menu, or choose the profile again. To update the saved profile, choose **Save changes to
“Profile name”**. To keep a setup under a new name, use **Save as new…**. **Manage profiles…** orders, renames
and deletes profiles; move a profile to the top to start new queries with it. Saving or managing profiles leaves
other chats and their recorded turns unchanged. Each turn records its actual settings and, if a
profile was applied, the profile ID and name at the time it was applied.

A chat's **Scope** and **Tools** are fixed by its first message. They shape what the model is told at the start of
every request, and keeping them fixed lets the model's server reuse its work on the earlier conversation instead
of processing it again on each message. To use a different scope or tools, start a new chat. In an existing chat these controls show the chat's setup and can't be changed, and
profiles can be saved from it but not applied to it.

**Model**, reasoning effort, generation settings and **Privacy** can still change in an existing chat, from the next message.
Controls lock while a response runs or the chat loads. If a request is rejected before recording, the draft
and its settings stay available for retry. Reloading restores the last submitted setup, while unsent changes remain
local.

A chat keeps the tools it started with. If a tool source becomes unavailable later, the chat still works, and
the model is told the source is unavailable when it tries to use it. If a chat's collection is deleted, the chat
can't continue; start a new one.

An unavailable resource, marked with a warning, needs an explicit repair before sending: choose another
scope or model, choose a supported reasoning effort, or disable a missing tool source. A profile
with missing resources can still be applied and repaired. If availability could not be checked, the
setup can be tried as selected; the server rejects unavailable resources rather than substituting
others. A missing scope is harmless in Chat while Infumap tools are off.

### Generation settings

Open **Model and provider** to change **Reasoning effort**. With GPU tools or a
[llama.cpp, oMLX or DwarfStar4 adapter](configuration.md#gpu-tools-and-chat), Infumap selects
**High** by default whenever the provider advertises it. This also applies to
existing chats and profiles saved with **Default**. Pick **Server default** to leave the effort
up to the server, or choose a specific level. If the provider reports no levels, new chats
use the server default and the picker hides the effort selector.

Open **Generation settings** in the same picker. Enter just the values you want to override
and choose **Apply**. Blank fields inherit server settings. A grey value shows a default reported
by the server. **Reset all** followed by **Apply** clears the generation overrides.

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

Choose **Tools → Privacy** to control what the current turn can send outside your trusted environment.

| Mode | Model providers | External tool calls and downloads |
|---|---|---|
| **Private** | Trusted only | Blocked, including web search and fetch |
| **Guarded** (default) | Trusted only | GPU tools reviews each request and either allows it or asks for your approval |
| **Unrestricted** | Trusted or external | Run automatically unless the tool server requires approval |

In Guarded mode the GPU tools model uses a built-in system prompt to review each round of
outgoing requests. It sees your current instruction, allowed topics, limited information about
sources available to the chat, and the proposed destinations and arguments. For downloads it sees
the URLs and formats. One decision covers all downloads in the same add operation. The review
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

Trusted tools run within the access you granted. A tool server can require approval in any mode.
The prompt shows the source and arguments. **Deny request** lets the model continue without that call.
**Write to Infumap** grants write access separately. Local changes can run without a prompt in every mode.

**Switching to an external model sends the conversation history to that provider**, including previous
tool results and attachments. Changing back to Private cannot recall earlier disclosures. The model
picker identifies external providers. If you run your own model, see [provider trust](configuration.md#gpu-tools-and-chat).

Saved chats and profiles using Automatic or Always ask open in Guarded. Check write access on
profiles that previously asked before every change.

Profiles, pins, ordering and model favorites are saved with your account and included in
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
from the loaded rows or choose **New field**. Removing a column keeps its values on the rows.
If some columns are out of view, **Fit columns** narrows earlier columns when there’s enough space.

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

Open **Read-only tools** in the work item or recipe editor to let the model look up evidence
before it answers. Leave every source unchecked to use just the instruction and inputs.
**Infumap** allows workspace search and reading. A run started in chat keeps that chat’s scope
and access to items you gave it. Running the same work directly uses your workspace access.

For example, enable **Infumap**, add the row as an input and set the instruction to “Search my
notes for the company’s latest earnings call. Read the two most recent matches. Give the revenue
figure and link to its source. Say if the figure is missing.” Try one row before running a column.

**Work started from chat** keeps the initiating turn's privacy mode, including after a restart.
A blocked provider fails the run. The runner refuses any tool call that needs approval because
background work cannot show prompts. For these runs the reviewer gets the work instruction, which
may come from a recipe, in place of a chat message. Work can use only topic permissions active
when queued and still active at review time.
Earlier pending chat runs resume as Guarded without topic permissions.

**Work started directly** runs without the chat privacy policy or tool approval prompts.
A model or tool server can receive private information from the instruction, inputs or other tools.
Enable external sources only when you want that access.
Each run allows up to 8 tool rounds and 24 calls. Changes to the recipe or items read by the
tools can mark the answer out of date. Rerun to pick up new search matches or changes on the web.

To follow a work item, open **Edit → Run activity**. Expand **Arguments** or **Result** under a tool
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
- **Replace with answer** makes the result editable and keeps the work item's link and field name.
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
field, use `{"attachTo":"infumap://<toyota>","field":"Summary"}` as the destination.

In `infumap_update`, use `"set":{"hideColumn":"Summary","showColumn":"Evidence"}` to change the view.
To reorder columns, use `"set":{"columns":["Company","Rating","Country","Summary"]}`. Omitted columns
become hidden. To rename the field itself, send a separate call.

```json
{"version":2,"changes":[{"item":"infumap://<companies>","renameField":{"from":"Summary","to":"Overview"}}]}
```

In `infumap_add`, use `"type":"recipe"` for a reusable definition and `"type":"work"` for a single task.
Include `"tools":["infumap_data"]` to allow workspace reads, or list configured MCP server ids
such as `"tools":["web_search","web_fetch"]`. The `edit` action of `infumap_work` replaces
the whole list on a recipe. Use `"tools":[]` to clear it.
To apply the recipe to one company, call `infumap_apply` with the following arguments, replacing
the example links with actual item links.

```json
{"version":2,"recipe":"infumap://<recipe>","items":["infumap://<toyota>"],"field":"Summary","run":true}
```

For the remaining companies, replace `"items":[…]` with `"children":"infumap://<companies>"`.
Use `infumap_work` to check status or rerun existing work. If a saved chat lacks `infumap_apply`,
start a new chat. Existing recipes still work. See [migration and repair](cli.md#migrate) for older
calls and work inputs.

## Skills

Skills give the model reusable instructions. Open **Skills** at the bottom of **Queries** and create a page
with the **Document** arrangement directly inside it. The page title is the skill's name. Write the instructions
in the document body. Existing notes and composites from the former Prompts page stay where they are.

In Chat, type `/` at the start of the message or after a space in your draft, then type part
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
  attach their full text. PDFs attach their [active extraction](#high-quality-pdf-extraction) when available, and images attach their generated
  descriptions. A page, table or composite attaches a listing of its direct contents, with nested pages and tables
  shown as references. An item you cannot read or whose text is unavailable shows an error above the input.

You can attach in the chat input, and in New Query when Chat is selected. A message can be
attachments alone, with no text.

A message can have up to 10 attachments, of up to 1 MB each. If the model reports its context limit and the
estimated draft plus chat history reaches it, the composer shows a warning. The model determines whether the full
request fits.

The model gets the whole text of each attachment, before your message, and it stays in what the model sees for the
rest of the chat. Large attachments use up context in every later turn.

In the chat, a message's attachments are listed above its text. Click one to open it. Shift-drag one onto a page to
copy it there as a text item, or shift-drag the whole message to copy it with its attachments. Attachments are kept
with the chat, including when you keep it as a `.chat` item, and copied when you continue one.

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

## Deleting turns and continuing a chat

In **Queries**, find the first message you want to remove. Click the trash icon (**Delete this turn and after**)
beside **You** and confirm. If a response is running, stop it or wait for it to finish first.

This permanently removes that message, its reply and all later turns, including their attachments and tool
results. Changes made by tools and allowed privacy topics stay in place. For a saved `.chat` item, choose
**Continue** first to edit a copy.

Send a new message to continue with the remaining history. Check the model and privacy mode before sending.
Infumap restores them from the last remaining turn. Deleting from the first turn leaves the chat empty with
its title, scope and tools intact.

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

Either way New Query stays at the top. The continued chat keeps the original's scope and tools. A `.chat`
item can't be changed in place: keeping a continued chat again makes a second `.chat` item, and you delete the old
one if you only want one.

## Copying part of a chat

Hover a turn in a chat, or on a `.chat` item's page, to show its handle, then shift-drag the handle onto a page. The
turn is copied there as editable items: your message, or the response with its text, tables and lists. The chat is
unchanged.

## Search

- Chats on the Queries page and saved `.chat` items are searchable by their conversation: your messages and
  completed assistant answers. Reasoning, tool calls and tool results are not searched. Query-chat fragments
  refresh after completed turns and deletions, and search follows the normal indexing delay.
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
