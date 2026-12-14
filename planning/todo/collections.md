# Collections

[Original design and steps 1–9](../done/collections.md)

## 10. No bar: the toolbar button shows the mode — under trial

The collection mode bar is gone, and with it `toolbarHeightPx` / `collectionBarHeightPx` (`topToolbarHeightPx` is
again the toolbar alone) and Retry. The Collections button grows to name the collection; `toolbarDividers.ts`
measures it, since the divider lines are placed from the window's right edge.

## Open question from step 8

- The Add/Remove keyboard shortcut is still undecided (it needs a modifier). Leave it out until chosen.

## Later

Left out of v1 to keep it small:

- A member listing with source paths and inherited coverage, as a page layout or overlay.
- A **Show this collection** filter on source pages.
- A mixed indicator for containers that hold members without being covered. It needs a third visual state and
  every ancestor of every member on the client.
- Recent collections in the pickers.
- Collection composition.
- Computed filters that produce a selection for the same retrieval machinery.
- Warnings when deleting a collection that something refers to.
