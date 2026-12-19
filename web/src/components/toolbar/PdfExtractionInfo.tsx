/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { Component, For, Show, createEffect, createMemo, createSignal, on, onCleanup } from "solid-js";
import { Item } from "../../items/base/item";
import { FileItem, asFileItem, isFile } from "../../items/file-item";
import { LinkFns, asLinkItem, isLink } from "../../items/link-item";
import { CommandFailedError, PdfReasoningEffort, serverOrRemote } from "../../server";
import { itemState } from "../../store/ItemState";
import { StoreContextModel } from "../../store/StoreProvider";
import {
  PdfTextVersion, fetchPdfExtractionInfo, openPdfPagePreview,
  openRemoteItemFragmentsInNewTab, openRemoteItemTextInNewTab,
} from "../../util/remoteFile";
import { DIALOG_INPUT_CLASS, DIALOG_LINK_CLASS, DIALOG_NOTE_CLASS, dialogButtonClass } from "../library/dialogStyle";
import { toolbarDialogContentRef } from "./toolbarDialog";

interface RequestInfo {
  requestId: string;
  reasoningEffort: PdfReasoningEffort | null;
  status: "queued" | "running" | "paused" | "staged" | "published" | "failed" | "cancelled";
  model: string | null;
  pageCount: number;
  completedPages: number;
  savedPages: number[];
  pageErrors: Record<string, { errorCode: string, error: string }>;
  currentPage: number | null;
  lastError: string | null;
  errorCode: string | null;
}

interface ExtractionInfo {
  standardAvailable: boolean;
  fragmentsAvailable: boolean;
  published: {
    model: string;
    quantization: string | null;
    reasoningEffort: PdfReasoningEffort | null;
    pageCount: number;
    publishedAt: number;
  } | null;
  publicationError: string | null;
  job: RequestInfo | null;
  model: string | null;
  unavailable: string | null;
  checkingGpu: boolean;
  updatingSearch: boolean;
}

function pdfTarget(item: Item | null): FileItem | null {
  if (item && isLink(item)) { item = itemState.get(LinkFns.getLinkToId(asLinkItem(item))); }
  return item && isFile(item) && asFileItem(item).mimeType == "application/pdf" ? asFileItem(item) : null;
}

// A selection contains placements. The same PDF may appear via several links.
export function pdfInfoTargets(store: StoreContextModel, focus: Item): FileItem[] {
  const selected = store.overlay.selectedVeids.get();
  const targets = new Map<string, FileItem>();
  const add = (item: Item | null) => {
    const pdf = pdfTarget(item);
    if (pdf) { targets.set(JSON.stringify([pdf.origin, pdf.id]), pdf); }
  };
  if (selected.length === 0) { add(focus); }
  for (const veid of selected) { add(itemState.get(veid.itemId) ?? (veid.linkIdMaybe ? itemState.get(veid.linkIdMaybe) : null)); }
  return [...targets.values()];
}

function active(job?: RequestInfo | null): boolean {
  return job?.status === "queued" || job?.status === "running" || job?.status === "staged";
}

function retryable(job?: RequestInfo | null): boolean {
  return job?.status === "failed" || job?.status === "cancelled";
}

function needsIndividualRetry(job?: RequestInfo | null): boolean {
  // An extraction upgrade can invalidate saved pages. Let the owner opt into
  // that cost for each affected document before starting over.
  return job?.errorCode === "pdf_prompt_changed";
}

function keepsEffort(job?: RequestInfo | null): boolean {
  return active(job) || job?.status === "paused" || (job?.status === "failed" && job.completedPages > 0);
}

const effortLabels: Record<PdfReasoningEffort, string> = {
  low: "Low", medium: "Medium", high: "High", xhigh: "Extra high",
};

const ReasoningSelect: Component<{
  value: PdfReasoningEffort, onChange: (value: PdfReasoningEffort) => void, disabled: boolean,
}> = props => (
  <label class="flex items-center justify-between gap-2">
    <span>Reasoning effort</span>
    <select class={DIALOG_INPUT_CLASS} value={props.value} disabled={props.disabled}
      onKeyDown={e => e.stopPropagation()} onChange={e => props.onChange(e.currentTarget.value as PdfReasoningEffort)}>
      <For each={Object.entries(effortLabels)}>{([level, label]) => <option value={level}>{label}</option>}</For>
    </select>
  </label>
);

function savedCount(job: RequestInfo): string {
  return `${job.completedPages} of ${job.pageCount} pages saved`;
}

function progress(job: RequestInfo): string {
  if (job.status === "queued") { return job.pageCount ? `Queued · ${savedCount(job)}` : "Queued"; }
  if (!job.pageCount) { return "Preparing PDF"; }
  if (job.status === "staged" || job.completedPages === job.pageCount) { return `Checking pages · ${savedCount(job)}`; }
  if (!job.currentPage) { return savedCount(job); }
  return `Processing page ${job.currentPage} of ${job.pageCount} · ${job.completedPages} saved`;
}

function primaryAction({ job, published }: ExtractionInfo) {
  if (active(job)) { return { action: "pause", label: "Pause" } as const; }
  if (job?.status === "paused") { return { action: "resume", label: "Resume" } as const; }
  if (job && retryable(job)) {
    const missing = job.status === "failed" && !needsIndividualRetry(job) && job.completedPages < job.pageCount;
    return { action: "retry", label: missing ? "Retry missing pages" : "Retry" } as const;
  }
  return { action: "start", label: published ? "Run again" : "Run high-quality extraction" } as const;
}

function failure(job: RequestInfo): string {
  if (job.status === "cancelled") { return "Extraction cancelled."; }
  if (job.errorCode === "pdf_password_required") { return "Upload an unlocked copy of this PDF."; }
  if (job.errorCode === "pdf_unreadable") { return "Cannot open this PDF. Export a fresh copy and upload it."; }
  if (job.errorCode === "pdf_conversion_timeout") { return "Processing timed out. Retry or split the PDF into smaller files."; }
  if (job.errorCode === "pdf_too_large") { return "The PDF or its output is too large. Split the document into smaller PDFs."; }
  return job.lastError || "Extraction failed. Check GPU tools, then retry.";
}

function createRow(item: FileItem) {
  const [info, setInfo] = createSignal<ExtractionInfo>();
  const [readError, setReadError] = createSignal("");
  const [actionError, setActionError] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  let revision = 0;

  const refresh = async (signal: AbortSignal) => {
    const request = ++revision;
    try {
      const bounded = AbortSignal.any([signal, AbortSignal.timeout(15000)]);
      const result: ExtractionInfo = await fetchPdfExtractionInfo(item.origin, item.id, bounded);
      if (signal.aborted || request !== revision) { return; }
      if (typeof result?.standardAvailable !== "boolean" ||
        (result.published && typeof result.published.model !== "string") ||
        (result.job && (!result.job.requestId ||
          !Number.isInteger(result.job.pageCount) || result.job.pageCount < 0 || result.job.pageCount > 2000 ||
          (result.job.savedPages != null && !Array.isArray(result.job.savedPages))))) {
        throw new Error("Invalid PDF information.");
      }
      setInfo(result);
      setReadError("");
    } catch {
      if (!signal.aborted && request === revision) {
        setReadError("Cannot load PDF status. Check your connection and access to this server.");
      }
    }
  };

  const run = async (signal: AbortSignal, mode: "primary" | "batch" | "cancel", effort?: PdfReasoningEffort) => {
    const current = info();
    if (!current || busy() || readError()) { return; }
    if (mode === "batch" && !eligible()) { return; }
    const action = mode === "cancel" ? "cancel" : primaryAction(current).action;
    if (action !== "cancel" && action !== "pause" && (current.unavailable || current.publicationError)) { return; }
    setBusy(true);
    setActionError("");
    ++revision;
    try {
      // Only status reads are tied to the popup lifetime. Commands already
      // requested by the user must finish even if they close the popup.
      await serverOrRemote.pdfReconstruction(
        item, action, current.job?.requestId ?? "", !current.published, keepsEffort(current.job) ? undefined : effort,
      );
    } catch (error) {
      setActionError(error instanceof CommandFailedError && error.failReason === "auth"
        ? "Sign in as the PDF owner on its server."
        : "The request could not be confirmed. Check the current status before trying again.");
    } finally {
      if (!signal.aborted) { await refresh(signal); }
      setBusy(false);
    }
  };

  const eligible = () => {
    const state = info();
    return !!state && !readError() && !busy() && !state.published && !active(state.job)
      && state.job?.status !== "paused" && !needsIndividualRetry(state.job) && !state.unavailable && !state.publicationError;
  };
  const summary = () => {
    const state = info();
    if (busy()) { return "Sending…"; }
    if (readError()) { return "Unavailable"; }
    if (!state) { return "Checking…"; }
    if (active(state.job)) { return progress(state.job!); }
    if (state.publicationError) { return "Needs repair"; }
    if (needsIndividualRetry(state.job)) { return "Retry from page 1"; }
    if (state.job?.status === "paused") { return "Paused"; }
    if (state.job?.status === "failed") { return "Failed"; }
    if (state.job?.status === "cancelled") { return "Cancelled"; }
    if (state.updatingSearch) { return "Updating search"; }
    if (state.published) { return "High quality"; }
    if (state.checkingGpu) { return "Checking GPU tools…"; }
    return state.unavailable ? "Unavailable" : "Eligible";
  };
  return { item, info, busy, refresh, run, eligible, readError, actionError, summary };
}

type Row = ReturnType<typeof createRow>;

const UnresolvedPages: Component<{ job: RequestInfo }> = props => {
  const missing = createMemo(() => {
    const job = props.job;
    // During processing, pages without results may simply be waiting their turn.
    if (job.status !== "failed" || job.savedPages?.length !== job.completedPages) {
      return Object.keys(job.pageErrors ?? {}).map(Number);
    }
    const saved = new Set(job.savedPages);
    return Array.from({ length: job.pageCount }, (_, i) => i + 1).filter(page => !saved.has(page));
  });
  return (
    <Show when={missing().length}>
      <details class="text-amber-800">
        <summary class="cursor-pointer">Unresolved pages ({missing().length})</summary>
        <div class="max-h-32 overflow-y-auto select-text">
          <For each={missing()}>{page =>
            <div class="mt-1"><strong>Page {page}</strong> · {props.job.pageErrors?.[page]?.error || "No saved result."}</div>
          }</For>
        </div>
      </details>
    </Show>
  );
};

const PagePreview: Component<{ item: FileItem, requestId: string, pages: number[] }> = props => {
  const [selected, setSelected] = createSignal(0);
  const [failedPage, setFailedPage] = createSignal<number>();
  const page = createMemo(() => props.pages.includes(selected()) ? selected() : 0);
  const open = async (number: number) => {
    setFailedPage(undefined);
    try {
      await openPdfPagePreview(props.item.origin, props.item.id, props.requestId, number);
    } catch {
      setFailedPage(number);
    }
  };

  return <>
    <label class="flex items-center justify-between gap-2">
      <span>Unpublished preview</span>
      <select class={`${DIALOG_INPUT_CLASS} min-w-0`} value={page()} onKeyDown={e => e.stopPropagation()}
        onChange={e => setSelected(Number(e.currentTarget.value))}>
        <option value="0">Choose a page…</option>
        <For each={props.pages}>{number => <option value={number}>Page {number}</option>}</For>
      </select>
    </label>
    <Show when={page()}>
      <button type="button" class={`self-start ${DIALOG_LINK_CLASS}`} onClick={() => void open(page())}>
        Open Markdown in new tab
      </button>
      <Show when={failedPage() === page()}>
        <div role="alert" class="text-red-700">Could not open this page. Check access and allow new tabs.</div>
      </Show>
    </Show>
  </>;
};

const PdfDetails: Component<{
  row: Row, signal: AbortSignal, effort: PdfReasoningEffort, onEffort?: (effort: PdfReasoningEffort) => void,
}> = props => {
  const row = props.row;
  const [openError, setOpenError] = createSignal("");
  const open = async (version: PdfTextVersion | "fragments") => {
    setOpenError("");
    const { id, origin } = row.item;
    if (origin == null) {
      const path = version === "fragments" ? "fragments" : `text?version=${version}`;
      window.open(`/files/${id}/${path}`, "_blank", "noopener");
      return;
    }
    try {
      if (version === "fragments") { await openRemoteItemFragmentsInNewTab(origin, id); }
      else { await openRemoteItemTextInNewTab(origin, id, version); }
    } catch {
      setOpenError("Could not open this result. Check remote access and allow new tabs.");
    }
  };
  const textLink = (version: PdfTextVersion, inUse: boolean) => (
    <div class="flex items-center justify-between gap-2">
      <button type="button" class={DIALOG_LINK_CLASS} onClick={() => void open(version)}>
        {version === "standard" ? "Standard text" : "High-quality text"}
      </button>
      <span class={inUse ? "text-emerald-700" : "text-neutral-500"}>{inUse ? "In use" : "View only"}</span>
    </div>
  );
  return (
    <div class="flex flex-col gap-1.5 text-[12px] leading-[17px] break-words">
      <Show when={row.readError()}>
        <div class="text-red-700" role="alert">{row.readError()}</div>
        <button type="button" class={`self-start ${DIALOG_LINK_CLASS}`} onClick={() => void row.refresh(props.signal)}>Refresh</button>
      </Show>
      <Show when={row.info()} fallback={!row.readError() && <span class={DIALOG_NOTE_CLASS}>Checking extraction…</span>}>{info => {
        const job = () => info().job;
        const running = () => active(job());
        const paused = () => job()?.status === "paused";
        const model = () => running() ? job()?.model ?? info().model : info().model;
        return <>
          <Show when={info().published}>{published => <>
            {textLink("high-quality", true)}
            <div class={DIALOG_NOTE_CLASS}>
              {published().model}
              {published().quantization && !published().model.includes(published().quantization!) ? ` · ${published().quantization}` : ""}
              {published().reasoningEffort && ` · ${effortLabels[published().reasoningEffort!]} reasoning`}
              {" · "}{published().pageCount} {published().pageCount === 1 ? "page" : "pages"}
              {" · "}{new Date(published().publishedAt * 1000).toLocaleDateString()}
            </div>
          </>}</Show>
          <Show when={info().standardAvailable}>
            {textLink("standard", !info().published && !info().publicationError)}
          </Show>
          <Show when={info().published && info().standardAvailable}>
            <div class={DIALOG_NOTE_CLASS}>Standard text is for viewing only. Chat and search use high-quality text.</div>
          </Show>
          <Show when={!info().published && (!info().standardAvailable || info().publicationError)}>
            <div>No usable extraction is available.</div>
          </Show>
          <Show when={info().publicationError}><div class="text-red-700">{info().publicationError}</div></Show>
          <div class="flex items-center gap-2">
            <Show when={info().fragmentsAvailable}>
              <button type="button" class={DIALOG_LINK_CLASS} onClick={() => void open("fragments")}>Fragments</button>
            </Show>
            <Show when={info().updatingSearch}><span class={DIALOG_NOTE_CLASS}>Updating search</span></Show>
          </div>
          <Show when={openError()}><div class="text-red-700" role="alert">{openError()}</div></Show>
          <Show when={job()?.status !== "published" && job()}>{attempt => <>
            <Show when={running()}>
              <div role="status" class="font-medium">{progress(attempt())}</div>
            </Show>
            <Show when={paused()}>
              <div role="status" class="font-medium">Paused{attempt().pageCount ? ` · ${savedCount(attempt())}` : ""}</div>
              <Show when={attempt().errorCode === "pdf_identity_changed"}>
                <div class="text-amber-800">The PDF or model configuration changed. Restore the previous configuration to resume, or discard this run to start over.</div>
              </Show>
              <Show when={attempt().model && attempt().model !== model()}>
                <div class={DIALOG_NOTE_CLASS}>Paused model · {attempt().model}</div>
              </Show>
            </Show>
            <Show when={(running() || paused()) && attempt().pageCount > 0}>
              <progress aria-label="Pages saved" class="h-1.5 w-full" value={attempt().completedPages} max={attempt().pageCount} />
            </Show>
            <Show when={retryable(attempt())}>
              <Show when={attempt().pageCount > 0 && attempt().errorCode !== "pdf_pages_incomplete"}>
                <div class={DIALOG_NOTE_CLASS}>{savedCount(attempt())}</div>
              </Show>
              <div class="text-amber-800">{failure(attempt())}</div>
              <Show when={attempt().model && attempt().model !== model()}>
                <div class={DIALOG_NOTE_CLASS}>Last attempt · {attempt().model}</div>
              </Show>
            </Show>
            <UnresolvedPages job={attempt()} />
            <Show when={!row.readError() && !row.busy() && !!attempt().savedPages?.length && attempt().requestId} keyed>
              {requestId => <PagePreview item={row.item} requestId={requestId} pages={attempt().savedPages} />}
            </Show>
          </>}</Show>
          <Show when={model() && (running() || model() !== info().published?.model)}>
            <div class={DIALOG_NOTE_CLASS}>{running() ? "Running with " : "Model · "}{model()}</div>
          </Show>
          <Show when={info().unavailable}><div class={DIALOG_NOTE_CLASS}>{info().unavailable}</div></Show>
          <Show when={keepsEffort(job()) && job()?.reasoningEffort}>{effort =>
            <div class={DIALOG_NOTE_CLASS}>Reasoning effort · {effortLabels[effort()]}</div>
          }</Show>
          <Show when={props.onEffort && !keepsEffort(job()) && !info().unavailable && !info().publicationError}>
            <ReasoningSelect value={props.effort} onChange={props.onEffort!} disabled={row.busy() || !!row.readError()} />
          </Show>
          <div class="mt-1 flex flex-wrap items-center gap-2">
            <button type="button" class={dialogButtonClass()}
              disabled={row.busy() || !!row.readError() || (!running() && !!(info().publicationError || info().unavailable))}
              onClick={() => void row.run(props.signal, "primary", props.effort)}>
              {row.busy() ? "Sending…" : primaryAction(info()).label}
            </button>
            <Show when={running() || paused()}>
              <button type="button" class={DIALOG_LINK_CLASS} disabled={row.busy() || !!row.readError()}
                onClick={() => void row.run(props.signal, "cancel")}>Cancel and discard</button>
            </Show>
          </div>
        </>;
      }}</Show>
      <Show when={row.actionError()}><div role="alert" class="text-red-700">{row.actionError()}</div></Show>
    </div>
  );
};


// Limit simultaneous requests even for a large marquee selection. Each row
// handles its own errors so one inaccessible item cannot stop the others.
async function forRows(rows: Row[], visit: (row: Row) => Promise<void>) {
  let next = 0;
  const worker = async () => {
    while (next < rows.length) { await visit(rows[next++]); }
  };
  await Promise.all(Array.from({ length: Math.min(rows.length, 4) }, worker));
}

export const PdfExtractionInfo: Component<{ targets: FileItem[], selectionCount: number }> = props => {
  const rows = createMemo(() => props.targets.map(createRow));
  const [sending, setSending] = createSignal(false);
  const [effort, setEffort] = createSignal<PdfReasoningEffort>("low");
  const eligible = () => rows().filter(row => row.eligible());
  const checking = () => rows().some(row => !row.readError() && (!row.info() || row.info()?.checkingGpu));
  const batch = () => props.selectionCount > 1;
  const controller = new AbortController();
  onCleanup(() => controller.abort());

  createEffect(on(rows, current => {
    const poll = new AbortController();
    let timer: number | undefined;
    // An active PDF needs frequent progress updates. Avoid rereading every
    // finished document and its fragments at that same rate in a batch.
    const needsProgress = (row: Row) => !row.readError() &&
      (active(row.info()?.job) || row.info()?.checkingGpu || row.info()?.updatingSearch);
    let nextFullRefresh = 0;
    const refresh = async () => {
      const full = Date.now() >= nextFullRefresh;
      await forRows(full ? current : current.filter(needsProgress), async row => {
        if (!poll.signal.aborted && !row.busy()) { await row.refresh(poll.signal); }
      });
      if (full) { nextFullRefresh = Date.now() + 15000; }
      if (!poll.signal.aborted) { timer = window.setTimeout(refresh, 2500); }
    };
    void refresh();
    onCleanup(() => {
      poll.abort();
      window.clearTimeout(timer);
    });
  }));

  const startBatch = async () => {
    if (sending() || checking()) { return; }
    const selected = eligible();
    const selectedEffort = effort();
    setSending(true);
    try {
      await forRows(selected, row => row.run(controller.signal, "batch", selectedEffort));
    } finally {
      setSending(false);
    }
  };

  return (
    <section ref={el => toolbarDialogContentRef(el)} class="border-t border-chrome-line px-[14px] py-3 text-[12px] leading-[17px]">
      <div class="mb-2 flex items-center justify-between gap-2">
        <span class="font-semibold">{batch() ? `${rows().length} selected PDF${rows().length === 1 ? "" : "s"}` : "PDF extraction"}</span>
        <Show when={batch()}><span class={DIALOG_NOTE_CLASS}>{checking() ? "Checking…" : `${eligible().length} eligible`}</span></Show>
      </div>
      <Show when={batch()}>
        <div class="mb-2">
          <ReasoningSelect value={effort()} onChange={setEffort} disabled={sending()} />
        </div>
        <button type="button" class={dialogButtonClass()} disabled={sending() || checking() || !eligible().length}
          onClick={() => void startBatch()}>
          {sending() ? "Queueing…" : "Run high-quality extraction"}
        </button>
        <p class={`mt-1 mb-2 ${DIALOG_NOTE_CLASS}`}>Skips completed, active, paused and unavailable PDFs. Retries with saved pages keep their original effort.</p>
      </Show>
      <For each={rows()}>{row =>
        <Show when={batch()} fallback={<>
          <Show when={props.selectionCount > 0}><div class="truncate mb-1 font-medium" title={row.item.title}>{row.item.title}</div></Show>
          <PdfDetails row={row} signal={controller.signal} effort={effort()} onEffort={setEffort} />
        </>}>
          <details class="border-t border-chrome-line py-1.5">
            <summary class="cursor-pointer">
              <span class="float-right ml-2 text-neutral-500">{row.actionError() ? "Check request" : row.summary()}</span>
              <span class="break-words">{row.item.title || "Untitled PDF"}</span>
            </summary>
            <div class="pt-2 pl-3"><PdfDetails row={row} signal={controller.signal} effort={effort()} /></div>
          </details>
        </Show>
      }</For>
    </section>
  );
};
