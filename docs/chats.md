# Chats

Open **Chats → New Chat**, choose a model and send a message. Infumap saves the conversation
on the server as you go. Select an earlier chat to continue it, even after closing the browser.

| Action | Mac | Windows and Linux |
| --- | --- | --- |
| Open New Chat | ⌘⇧K | Ctrl+Shift+K |
| Open or focus the chat panel | ⌘K | Ctrl+K |
| Search | ⌘⇧F | Ctrl+Shift+F |

Open `/chats` on your Infumap server to go to your Chats page. The address bar changes to
that page's ID. Open `/search` to start a search. Reloading clears the search text and results.

## Chat panel

Click the panel title to switch chats. **Pin** keeps the panel open across pages.
**Expand chat** (↗) opens the full chat with your draft and attachments. Responses keep
running when you close the panel. Reloading the tab clears unsent drafts and attachments.

Remove the dashed page chip to leave the current page's contents out of your message.
The model can still identify the page and read it if its tools and scope allow.

## Query profiles

A profile saves **Scope**, **Model**, **Tools** and **Privacy**. On **New Chat**, choose
**Save as new profile…** to create one. Drag a profile to the first position to make it
the default. Without a profile, new chats start with all items in scope and Guarded privacy.

**The first message fixes the scope.** Start a new chat to change scope or apply another
profile. You can change the model, tools and privacy between messages. Changes affect only
this chat unless you save them to a profile.

### Generation settings

Choose reasoning effort beside the model or under **Model and provider**.
In **Advanced settings**, leave fields blank for server defaults. **Max output tokens**
includes thinking, so keep the thinking budget below it. Switching models or providers
clears generation overrides.

### Privacy

Choose **Privacy** on **New Chat** or **Tools → Privacy** in an existing chat.

| Mode | Model providers | External tool calls and downloads |
| --- | --- | --- |
| **Private** | Trusted only | Blocked |
| **Guarded** (default) | Trusted only | GPU tools reviews requests and may ask for approval |
| **Unrestricted** | Trusted or external | No privacy review |

Guarded review can miss sensitive information. If the reviewer is unavailable, you decide
each external call. Administrators can require approval in any mode.

Check the destination and arguments before approving. **Allow once** covers one request.
Allowing a topic lets future public searches reveal that interest, including in work started
from this chat. Personal details still need separate review. Revoke topics under **Tools**.

**Switching to an external model sends it the conversation history, including attachments
and tool results.** Switching back cannot undo that disclosure. See [provider trust](configuration.md#gpu-tools-and-chat).

## What the model can read

Enable **Infumap** under **Tools** to let the model search and read items within your
[scope](scopes.md#choosing-a-scope). **Anything you attach reaches the model regardless of
scope.** Disabling tools leaves earlier results in the conversation.

Enable **Infumap write** to let the model change your workspace. **Local changes run
automatically in every privacy mode.** With a [download service](configuration.md#gpu-tools-and-chat),
you can also ask it to save web pages as Markdown or keep original PDFs.

### Attaching text

Drag items onto the panel or paste an item ID or link on its own. Infumap sends the item's
text, a PDF's active extraction, an image description or a listing of a container's direct
contents. Click an attachment to check what the model will receive.

Pastes of at least 4,000 characters or 40 lines become attachments. Each message can include
up to 10 attachments of 1 MB each. Their full text counts toward the model's context limit
on later turns.

### High-quality PDF extraction

If **Standard text** loses tables or diagrams, the PDF owner can select the PDF and choose
**ⓘ → Run high-quality extraction**. A vision model reconstructs the pages as Markdown.
Check important figures and passages marked `[unclear]` against the original.

Reopen **ⓘ** to check progress, resume a paused run or **Retry missing pages**. The version
marked **In use** stays active until the whole run succeeds. Then chat, work items and search
use the new text. Reattach the PDF to update a draft. Sent messages keep their original copies.

### Skills

For reusable instructions, create a page with the **Document** arrangement directly under
**Chats → Skills**. Give it a name and write the instructions in the body. In the full chat,
type `/` and select the skill. Click a sent mention to see the instructions used that turn.

## Steering a response

While the model answers, type a correction and press **Enter** or click **Steer**.
Infumap continues with your correction, the partial answer and completed tool results.
A running tool can finish. Infumap skips pending calls, including those awaiting approval.
Steering leaves earlier changes and background work in place. Send new attachments or
skills after the response finishes.

## Chat history and activity

Open **Activity** during a response or **Response info** afterwards to inspect model settings,
timings, tool results and partial answers. **Privacy review** shows what the reviewer saw
and why it allowed a call or asked for approval. **Open text file** shows the full transcript.

If a response fails, Infumap includes your message, attachments and completed tool results
in later requests. If you ran out of context, use a larger context window or start a new
chat. Even a short follow-up sends the history.

If you stop a response or the server shuts down mid-response, the turn stays visible
but Infumap leaves it out of later requests.

## Tables and work items

A field is a named attachment on a row. Hiding a column keeps its values. **Delete column…**
moves matching attachments on direct rows to the trash, skipping linked and nested rows.
**Rename field** renames matching attachments. Other views and recipes keep the old name.

### Filling a field

A recipe defines the instructions, inputs, model, tools and answer format. Each work item
runs the recipe against its own inputs and keeps its own answer.

1. With writing enabled, ask chat to create a recipe that reads each company's **Evidence**
   field and writes a one-sentence **Summary**.
2. Shift-drag the recipe into one empty **Summary** cell. Run the work item and check the answer.
3. In the column menu, choose **Fill recipe…** and paste the recipe link. This fills empty
   cells without running them.
4. **Run all unrun work items** queues every unrun item in the column, even those using
   other recipes. It skips linked rows and nested contents. Check **Edit → Run activity**.

Work started from chat keeps that turn's scope and privacy mode. **Running work directly
uses your workspace access and skips chat privacy review.** External models and tools may
receive private inputs. Background work refuses calls that require manual approval.

## Moving and sharing chats

Drag a chat from **Chats** onto a page you own to move it. Shift-drag to create a link.
To copy just one message or answer as editable items, Shift-drag its handle onto a page.

**Putting a chat on a public page makes its entire history and future messages public.**
Anyone can read prompts, reasoning, privacy reviews, attachment text and full tool results,
even from private items. Only the owner can continue the chat.

A link to a private chat grants no access. Moving a public chat back to **Chats** stops
further public reads. Readers may keep copies.

## Search

Use the magnifying glass to find your messages and completed answers. Search excludes
reasoning, tool exchanges, attachments and trash. The index can lag recent changes.
Chat tools can find earlier chats in scope but cannot retrieve the current chat.

## Where chats are stored

The server stores transcripts in plain text. Your newest chat stays local until you send
the first message in a new chat. Infumap then uploads an encrypted snapshot once any
response finishes. It uploads changes to older chats daily and on restart. Hover over
the storage icon to check upload status.

A configured store can share the server's disk. Back up the data directory separately
to protect local changes. See [chat data and recovery](data.md#chats).

## Deleting turns and continuing a chat

Stop any running response first. From the second turn onward, **Delete this turn and after**
removes that turn and everything after it. Check the model and privacy mode before continuing.
Infumap restores both from the last remaining turn.

Deleting turns leaves workspace changes and topic permissions intact. **Older snapshots
can retain deleted turns until you permanently delete the chat.**

## Deleting an earlier chat

Drag a chat to the trash to remove the whole conversation. You can restore it until you
empty the trash. **Emptying the trash permanently deletes all versions, including those
referenced by older account backups.**
