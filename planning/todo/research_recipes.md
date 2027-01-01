# Research recipes, pages and records

Design discussion, 17 December 2026. The first example is company research. The same
approach should work for a technology, a scientific question, a market or a historical event.
The record representation and the execution rules are still open.

> Write a research report on ASML, focusing particularly on whether its competitive
> advantages are sustainable over the next decade.

I'd like to be able to give that instruction in chat, choose **Company research** from a
library of methods, and open the investigation as soon as it starts. I should be able to see
which sources it found, add a missing filing, change the question about competitive
advantages, try it on one document and rerun just the affected analysis. A month later I
should be able to bring the investigation up to date.

There are two things worth keeping. One is the **method**, an Infumap page I might spend
months refining and use on hundreds of companies. The other is **one investigation**,
containing its brief, sources, evidence, judgments, open questions and report. Both should
be useful to read and edit even when nothing is running.

## What I would put on the page

Imagine opening the definition of **Company research**. The boxes below are items on
a spatial page. The tables are ordinary tables. Each recipe can be opened, edited and
tried independently. Explanatory notes can sit alongside the work.

```text
Company research                                             [Run…]

  Company                 Research brief                   History
  [company link]          [question or instructions]       [5 years]

  Company overview        Research plan
  [Describe company]      [Adapt the investigation to the brief]

  Source collection
  ┌──────────────────────┬──────────────────────────┬───────────────┐
  │ Destination          │ Discovery recipe         │ Coverage      │
  ├──────────────────────┼──────────────────────────┼───────────────┤
  │ Annual reports       │ Find filings             │ History       │
  │ Quarterly reports    │ Find filings             │ 3 years       │
  │ Press releases       │ Explore company archives │ History       │
  │ Earnings calls       │ Find transcripts         │ 3 years       │
  │ Competitors          │ Identify competitors     │ 5 peers       │
  │ Independent sources  │ Investigate externally   │ 30 sources    │
  └──────────────────────┴──────────────────────────┴───────────────┘

  Analysis
  ┌────────────────────┬─────────────────┬────────────────┬──────────┐
  │ Question           │ Per document    │ Across sources │ Judgment │
  ├────────────────────┼─────────────────┼────────────────┼──────────┤
  │ Competitive moat   │ Extract moat    │ Weigh evidence │ Assess   │
  │ Addressable market │ Extract TAM     │ Compare sizes  │ Assess   │
  │ Management         │ Find promises   │ Check delivery │ Assess   │
  │ Unit economics     │ Extract metrics │ Compare trends │ Assess   │
  │ Capital allocation │ Find decisions  │ Check outcomes │ Assess   │
  │ Risks              │ Identify risks  │ Track changes  │ Assess   │
  └────────────────────┴─────────────────┴────────────────┴──────────┘

  Review                  Challenge                        Report
  [Find gaps]             [Argue the opposing case]        [Synthesize]
```

The names and limits are examples. A user should be able to replace the management
assessment recipe, add a row for customer concentration or remove scoring altogether.
An optional overlay could draw arrows between items from their input references. Moving
the boxes changes the layout. The references determine what reads what. A document layout
with the same steps and commentary would also make sense.

## From a page recipe to a record template

The first idea was a **parameterized page recipe**. Supply the company and brief, copy the
page, create empty destinations, clear previous results and remap references between items
inside the copy. Keep references to shared recipes and external material pointing to their
originals. This works for a free-form investigation whose structure will diverge substantially
from the original. It leaves a question about how improvements to the method reach old copies.

The earlier [records and templates proposal](records_and_templates.md) suggests a simpler
way to express much of this. A template is a page of field definitions. A record references
that page and owns its values as [named attachments](../done/named_items.md). **A field
can hold a work item.** Its recipe can read other fields on the same record.

| Concept | What it owns | Example |
|---|---|---|
| Template page | Field names, preferred types, layout and initial contents | Company research |
| Record | The values for one investigation | ASML, competitive position, December 2026 |
| Recipe | A reusable instruction, inputs, model, tools and answer format | Assess competitive moat |
| Work item | One application of a recipe, its answer and run state | ASML's moat assessment |
| Table | A choice of fields to display across many holders | Companies to review |

In this version, creating an investigation binds a handful of fields and initializes the
others. The layout and recipes stay shared. Most references are relative, so there is
little to remap. A separate investigation can link to the same company with a different
brief or date. This matters if we want both a continuing company file and a historical
record of what we thought at a particular time.

Opening the record partway through a run might show the following. The counts are
illustrative. Each source collection opens as a page and each progress count opens the
work behind it.

```text
ASML · Competitive position                              [Pause]

  Brief          Are its advantages sustainable over the next decade?
  Plan           6 standard questions + 3 proposed additions to review

  Annual reports          Press releases           Earnings calls
  5 of 5 stored           84 stored, 2 failed      12 of 12 stored

  Moat evidence           TAM evidence             Management
  73 of 101 reviewed      62 of 101 reviewed       Ready to assess

  Open questions          2 awaiting a decision
  Final report            Waiting for assessments
```

### Editing a template and editing a record

On the template, place a field, give it a unique name, set its preferred type and size,
and optionally supply an initial value or a recipe. Three uses fall out of ordinary items.

| Field | Initial contents | Reads |
|---|---|---|
| Company | Link to an existing company or a supplied name | |
| Research brief | Note supplied at creation | |
| History | Note with a default of five years | |
| Research plan | Work item using the planning recipe | Company, Research brief, History |
| Annual reports | Empty page for this investigation | Populated by collection |
| Press releases | Empty page for this investigation | Populated by collection |
| Moat assessment | Work item using a synthesis recipe | Moat evidence across the source pages |
| Moat rating | Work item with a rating answer | Moat assessment, scoring rubric |
| Final report | Work item using the report recipe | Brief, assessments, contradictions, open questions |

Inputs, containers and computed results need no separate field types unless experience
shows otherwise. Each investigation needs its own destination pages. A template can
specify what to put in them without sharing their contents between investigations.

On the record, typing or dropping into an empty field creates the attachment. A manual
value can occupy a field that would usually hold work. Preserve a field name on a move
unless the user chooses another. Display unexpected item types and expose unmatched
values through `▸N`. If the template is missing, inaccessible, trashed or impractical
to render, the attachments must remain usable.

Keep editing the method distinct from editing one investigation. Show how many records
a shared edit affects. Rearranging fields changes the view. Editing a recipe can make
answers stale. Adding a computed field could offer to fill existing records, skipping
occupied fields. Removing a field from the layout leaves its values intact. Renaming a
stored field across records needs a separate operation that detects conflicts. Opening
a record should never start work or spend money.

### Do we need a Record item type?

| Choice | Company investigation | Annual report | Main trade-off |
|---|---|---|---|
| Dedicated Record item | A record linking to the company | A record with a Document field holding the PDF | Clear identity and layout, sometimes an extra wrapper |
| Template on an existing item | A page or note with a template reference | The PDF itself with named analysis fields | Preserves the item's identity, needs a way to switch between content and fields |

Try the second approach first, particularly on a PDF. An extraction recipe can then read
the item it is attached to. With a wrapper it reads the Document field. A contact with
a headshot and an Employer link is a useful independent trial of the same editing model.

The [original proposal](records_and_templates.md#contacts-trial-deferred) separates
attributes in attachments from content in children. It deliberately avoids giving a
record two overlapping canvases. If a page can take a template, decide how its normal
children and the template view coexist. A page held in a field can already contain
additional material. Keeping the holder's title as its identity also avoids having to
synchronize a title with a named field.

## Working through one investigation

### 1. Adapt the plan to the question

The planner reads the brief and the standard method. For ASML it might propose extra
questions about specialist suppliers, adoption of new lithography equipment, export
restrictions and customer concentration. For a bank it might suggest deposit stability,
credit underwriting and regulatory capital.

Those additions appear in the investigation's plan. The user can edit them before a
large batch starts. An addition to one investigation becomes part of the shared method
only if the user chooses to promote it. A fixed method should also run without a planner.

### 2. Discover and collect sources

A tool-enabled recipe explores an archive, follows pagination and returns a table with
document title, date, type and URL. Record the archive pages visited, date ranges
covered, gaps and stopping reason. “All press releases” is a coverage question. A list
of 200 successful downloads says little about an omitted year.

An explicit collection operation consumes the list and saves the documents in a
destination page. The model makes discovery decisions. The server downloads, stores,
deduplicates and tracks failures. Use the source URL as a starting identity, retain
redirects and handle a revised filing at the same URL. A retry should fill gaps without
creating duplicate rows. A PDF awaiting text extraction should stay visibly pending.
Manually supplied material should enter the same analysis as downloaded material.

Keep these durable documents separate from the discovery work item's table answer.
Rerunning discovery can replace the answer. It must leave the collected documents,
their annotations and the work attached to them intact.

### 3. Apply recipes to the documents

Each source page can specify a template for its documents. A **Press release** might
have a source URL, publication date, summary, moat evidence, market evidence, management
evidence and risks. Opening one document shows its own analysis. Looking across the
documents gives an evidence matrix.

| Source | Moat evidence | Market evidence | Management | Risks |
|---|---|---|---|---|
| Annual report | 4 observations | 2 estimates | Ready | Ready |
| Earnings call | Running | Ready | Ready | Waiting |
| Press release | Irrelevant | Irrelevant | Ready | Failed |

Each analysis cell is a work item. Try a recipe on a few documents, correct the
instruction and then fill the column. A small local model might do the repeated
extraction while a stronger model handles conflicting evidence.

For example, the **Extract moat evidence** recipe could say

> Find evidence about barriers to entry, switching costs, proprietary technology,
> customer dependence, pricing power and competitive threats. Include evidence that
> weakens the case. Separate management claims from observed outcomes. For each
> observation give a short quotation, its location and the direction of the evidence.
> Return “not relevant” if the document has nothing useful to say about this question.

For total addressable market (TAM), extract the estimate, date, units, geography,
segment, definition and who made the estimate. Distinct definitions can explain
apparently contradictory numbers. A later synthesis needs those details.

The important new operation is **persistent application**. Define once that every
document arriving in Press releases should have these fields. Today's Fill operates
on items that already exist. The method needs to describe work for items that have
yet to be discovered. Creating missing work and authorizing it to run are separate
decisions.

### 4. Combine, challenge and assess

```text
Documents → per-document moat evidence → synthesis by year → moat synthesis
                                                               │
                                  independent challenge ←──────┤
                                             │                 │
                                             └──→ assessment ←─┘
                                                       │
                                                report section
```

One synthesis reads a single evidence field across many documents. Group by year,
source type or another meaningful division when the evidence exceeds a model's context.
Retain links back to the underlying documents and precise locations through every level.
A reader should be able to follow a sentence in the report to the judgment, the
observations and the original passages. A future evidence answer could let the server
check source references and quotations.

Give the challenge step access to the evidence and, where useful, independent sources.
Thirty releases repeating one management claim provide one underlying claim. Record
disagreements and gaps. Keep “irrelevant”, “unreadable”, “failed”, “still waiting” and
“using an earlier answer” distinguishable when judging coverage.

An optional score needs an explicit rubric, a rationale and a separate confidence
assessment. Missing evidence should not silently become a low score. The report
recipe combines the assessments against the original brief, explains significant
conflicts and identifies what would change the conclusion.

### 5. Decide what to investigate next

A reviewing recipe can produce an editable Open questions table.

| Question | Why it matters | Proposed work | Priority |
|---|---|---|---|
| Has anyone independently verified the technical claim? | Moat depends on it | Search technical publications | High |
| Why do two market estimates disagree? | Changes the growth case | Compare definitions and periods | High |
| Did management deliver on earlier promises? | Tests credibility | Match forecasts with later outcomes | Medium |

Each accepted row could instantiate a Research question template or apply a smaller
recipe. New evidence feeds the affected assessments. Show the proposed work, expected
scale and remaining budget. Stop when the material questions are answered, the budget
is exhausted or the user wants to review. Bound iterations, generated items, nesting,
time and cost across the entire investigation. A per-item tool limit alone cannot
bound a plan that creates more work.

The user should be able to interrupt, add a source, amend a question and resume.
An explicit further pass is easier to understand than a circular dependency between
the reviewer and the work it requests.

### 6. Use the results elsewhere

An ordinary table can display selected fields from the same investigations.

| Investigation | Moat rating | TAM rating | Confidence | Report |
|---|---|---|---|---|
| Company A | 4 | 3 | Medium | Open |
| Company B | 3 | 5 | Low | Open |

Opening a row reveals the full investigation. Another table might show only coverage
and outstanding questions. An industry analysis could read the same fields across
companies. Tables stay independent of templates, so changing a column leaves the
underlying records alone.

## What generalizes beyond companies?

The method page supplies the questions, the source types, the rubrics and the desired
output. Discovery, collection, applying work to each source, combining answers and
following up on gaps are reusable operations. For example, a literature review could
reuse the same machinery.

| Company research | Literature review |
|---|---|
| Company, brief and history | Research question, inclusion criteria and date range |
| Filing or press release | Paper with authors, year and PDF |
| Extract moat evidence and market estimates | Extract study design, sample, effect size and limitations |
| Compare claims across years and competitors | Compare results across populations and methods |
| Challenge the investment thesis | Look for failed replications and alternative explanations |
| Company report | Review with supporting and conflicting findings |

Some recipes, such as checking whether a quotation supports a claim, could be shared
unchanged. Others depend on the discipline. A library of small recipes lets a user
improve citation checking once while keeping the two methods independent.

## What exists and what to build

| Operation | Current support | Missing piece |
|---|---|---|
| Bind inputs | [Named fields and relative work inputs](../../infusdk/rust/src/item/work.rs) | Initialize an investigation from a template, with fresh local destinations |
| Run | [Shared recipes and read-only tool calls](../../infumap/src/web/routes/command/work_items/runner/agent.rs) | Select and start a whole method with a visible plan |
| Collect | Chat can [save text](../../infumap/src/web/routes/command/workspace_tools/add/download_explanation.md) and [download PDFs](../../infumap/src/web/routes/command/workspace_tools/add/file_download_explanation.md) when configured | A resumable operation over discovered URLs with a defined write destination |
| Apply | [Fill](../../infumap/src/web/routes/command/work_items/fill.rs) creates work in missing fields on existing holders | Maintain the rule as new documents arrive |
| Combine | A work item can read one field across direct children of a specified container | Resolve the container relative to the investigation and combine in groups when necessary |
| Expand and repeat | A model can return a table of proposed tasks | Turn selected rows into ordinary work, with review and overall limits |

The key reference to add is **“Read Moat evidence on every child of my Press releases
field.”** Today `WorkInput::Field` finds a sibling field, while `ChildrenField` names
a particular container by ID. Composing these two ideas would let the same synthesis
recipe work across investigations. Keep absolute references for intentionally shared
material such as a scoring rubric.

The [runner](../../infumap/src/web/routes/command/work_items/runner.rs) already waits
on queued or running inputs. It can proceed with current values if everything is
waiting. A whole investigation needs to know when collection has finished, when new
work has been created, which gaps block synthesis and which are acceptable. Surface
cycles explicitly. Use [staleness](../../infumap/src/web/routes/command/work_items/stale.rs)
to suggest selective reruns. Refreshing discovery is still necessary to find new
documents or changes on the web.

Current [work tools](../../docs/configuration.md) are read-only and run without approval
prompts. They can send private data to external services. The current limits are eight
tool rounds, 24 calls and ten minutes per tool-enabled item. A future collection or
expansion operation would write items. Its destination, authority, approval policy and
restart behaviour need separate decisions. Keep proposed tasks visible before granting
an agent the ability to create or run them.

## A first trial

1. Start with two companies, a handful of manually supplied filings each and one
   question about moat. Use existing recipes and fill to test extraction and synthesis.
   Check the evidence against the documents before scaling up.
2. Build a template with a Company link, Brief, Reports page, Moat assessment and
   Report. Try applying a document template directly to a PDF. Compare the result
   with the dedicated record idea and the original contacts trial.
3. Make the same assessment recipe work on both companies using relative field
   references. Verify that it reads only its own company's reports. Add a filing,
   fill the missing work and rerun only the affected assessments.
4. Add discovery, collection, persistent application and dependency-aware execution.
   Interrupt a collection and resume it. Check duplicates, failures, late arrivals,
   manually corrected fields and incomplete coverage.
5. Strengthen evidence links and grouped synthesis. Then try agent-proposed additions
   to the plan and a bounded follow-up pass.

The first useful milestone is a fixed, readable method that works twice, survives
an update and lets someone trace a questionable conclusion back to its source.
That will tell us how much planning freedom the agent actually needs.

Related notes include the [original work item design](../done/work_items.md#design-points-so-far),
[deferred work on answers and aggregation](work_items.md#deferred-work) and
[open questions about AI writes](ai_writes.md#open-questions).
