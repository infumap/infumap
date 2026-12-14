# Named attachments and records

[Table simplification, steps 1–9 and earlier decisions](../done/named_items.md)

## 10. Review the result before rollout

Compare the preview and installed report on a copy of real data. Inspect the flagged tables
and recipes, then follow a reading through two differently ordered tables and a spatial page.
Check a narrow one-column table, a linked report shown in several views, a sparse imported
table and a generated table after detach. Confirm that removing and restoring a column reveals
the same item IDs, and that an old call cannot silently write to a different destination.
Enable the startup migration with the matching server and client release. Make the review
report and the repair actions available to the owner after upgrade.
Revisit records and templates only after using the simpler model for contacts and reports.

## Bulk field rename

Defer bulk field rename until its scope, conflict handling and recovery are defined.

## Records and templates (deferred)

Contacts are the first candidate. Others include household documents with scans and expiry dates,
purchases with receipts and warranty information, and papers with authors, year and PDF. Tables
already work well for comparing companies across many rows. Records would earn their keep when people
want to open one item and see a particular arrangement of images, files and short fields.

If the contacts trial warrants it, proceed in three steps.

1. **Template.** Use a spatial page containing field items. Each defines a name, preferred type and
   position. Start with notes and images. Keep field names unique within a template.
2. **Record.** Reference the template and store values as named attachments. Draw each attachment in
   the matching field's bounds. A missing value leaves an empty field. Show unmatched values through `▸N`.
   A link can hold a relationship such as Employer pointing to a company. When the template is missing,
   trashed, inaccessible or too large to display, fall back to the attachments popup.
3. **Editing.** Typing or dropping into an empty field creates the attachment. Moving a value to another
   record preserves the field name unless a different destination is chosen. Separate editing the
   template from editing a record, and show how many records a template change affects.

Keep the first version small.

- Attachments hold attributes and children hold content. A record can appear as an ordinary table row.
  Avoid combining a template layout and a second canvas of children. A page held in a field can contain
  additional material.
- Start with a contact's headshot. The template needs to render the image well, allow replacement and
  handle an unexpected item type after a move. Field types guide creation. Render an existing value
  even when its type differs.
- Keep the record title as its identity. Revisit binding a template field to the title if contacts
  duplicate the person's name in a field.
- Keep tables independent of templates. Changing which field a column displays is local. Renaming a stored field across
  records in many places would need a way to find every affected record and handle conflicts.
- Defer miniatures, tables derived from templates, propagation of renames across records and title
  binding until a record can be edited in place and read without its template.
