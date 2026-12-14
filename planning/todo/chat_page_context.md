# Chat page context and write grants

The [implementation notes](../done/chat_page_context.md) record an HTTP check for step 4. The browser check remains open.

## Browser check

- Client: typecheck, then an end-to-end check on the throwaway server with the fake model server. Remove the chip,
  ask about the page, check the line in the stored message and the "from" label, and add a note to the page.

## Created items and cancelled turns

- Possible gap: a turn cancelled between a write and its result being recorded loses that grant. I'll check whether
  the record is written right after the call returns. If it isn't, I'll accept the gap, because the items are still
  on a granted page and the user can grant them again.
