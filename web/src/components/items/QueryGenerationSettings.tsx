/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { For, Show, createSignal, onMount, type JSX } from "solid-js";
import type { ChatModelInfo } from "../../server";
import { generationKeys, generationLabels, type GenerationSettings, type NumericParameter } from "../../items/generation";
import { DialogHeader, DIALOG_INPUT_CLASS, DIALOG_NOTE_CLASS, dialogButtonClass } from "../library/dialogStyle";

const integer = { min: 0, max: 2147483647, step: 1 };
const probability = { min: 0, max: 1 };
const penalty = { min: -2, max: 2 };
const limits: Record<NumericParameter, { min: number, max?: number, step?: number }> = {
  temperature: { min: 0 }, topP: probability, topK: integer, minP: probability,
  repetitionPenalty: { min: 0 }, presencePenalty: penalty, frequencyPenalty: penalty,
  maxTokens: { ...integer, min: 1 }, thinkingBudget: integer, seed: { ...integer, max: 4294967295 },
};

interface Props {
  model?: ChatModelInfo,
  settings?: GenerationSettings,
  reasoningOff: boolean,
  children?: JSX.Element,
  onReset?: () => void,
  disabled: boolean,
  onApply: (settings: GenerationSettings) => void,
  onCancel: () => void,
}

/** Keep partially typed numbers local. Apply all changes together, including cleared fields. */
export function QueryGenerationSettings(props: Props) {
  let form!: HTMLFormElement;
  const [error, setError] = createSignal("");
  const [cleared, setCleared] = createSignal(false);
  const [stops, setStops] = createSignal(props.settings?.stop?.length || 1);
  const supported = () => props.model?.generationParameters ?? [];
  const unavailable = () => generationKeys(props.settings).filter(key => !supported().includes(key));
  const reset = () => {
    props.onReset?.();
    setCleared(true);
    form.querySelectorAll<HTMLInputElement | HTMLTextAreaElement>("input,textarea").forEach(el => { el.value = ""; });
    setError("");
    setStops(1);
  };
  onMount(() => queueMicrotask(() => form.querySelector<HTMLElement>("select,input,textarea,button")?.focus()));
  const save = () => {
    if (props.disabled) { return; }
    const data = new FormData(form);
    const settings: GenerationSettings = {};
    for (const key of supported()) {
      if (key == "stop") {
        const sequences = data.getAll(key).map(String).filter(s => s.length > 0);
        if (sequences.some(s => new TextEncoder().encode(s).length > 256)) {
          return setError("Each stop sequence can contain up to 256 bytes.");
        }
        if (sequences.length) { settings.stop = sequences; }
      } else {
        const raw = data.get(key);
        if (raw != null && raw !== "") { settings[key] = Number(raw); }
      }
    }
    if (settings.repetitionPenalty === 0) { return setError("Repetition penalty must be greater than zero."); }
    if (settings.thinkingBudget != null && settings.maxTokens != null && settings.thinkingBudget >= settings.maxTokens) {
      return setError("Leave room for the answer by setting a thinking budget below the output limit.");
    }
    if (props.reasoningOff && (settings.thinkingBudget ?? 0) > 0) {
      return setError("Clear the thinking budget when reasoning is off.");
    }
    props.onApply(settings);
  };
  return <form ref={form} class="flex min-h-0 flex-col text-[12px]" onInput={() => setError("")} onSubmit={ev => { ev.preventDefault(); save(); }}>
    <DialogHeader title="Generation settings" description={supported().length ? "Leave a field blank to use the server setting." : undefined}>
      <Show when={props.model}><div class="mt-1 truncate text-neutral-600">{props.model!.name}</div></Show>
    </DialogHeader>
    <div class="min-h-0 overflow-y-auto px-3 py-2">
      <Show when={unavailable().length}>
        <div role="status" class="mb-2 text-amber-700">
          Applying will clear unavailable settings · {unavailable().map(key => generationLabels[key]).join(", ")}
        </div>
      </Show>
      <div class="grid gap-x-3 gap-y-2" style={{"grid-template-columns": "repeat(auto-fit, minmax(min(100%, 150px), 1fr))"}}>
        {props.children}
        <For each={supported().filter((key): key is NumericParameter => key != "stop")}>{key =>
          <label class="flex min-w-0 flex-col gap-0.5">
            <span>{generationLabels[key]}</span>
            <input class={DIALOG_INPUT_CLASS} type="number" name={key} disabled={props.disabled}
              min={limits[key].min} max={limits[key].max} step={limits[key].step ?? "any"}
              placeholder={props.model?.generationDefaults?.[key] == null ? "Server default" : `Server · ${props.model.generationDefaults[key]}`}
              value={cleared() ? "" : props.settings?.[key] ?? ""} />
          </label>
        }</For>
      </div>
      <Show when={supported().includes("stop")}>
        <div class="mt-2 flex items-center justify-between">Stop sequences
          <button class="cursor-pointer text-blue-700 hover:underline disabled:text-neutral-400" type="button"
            disabled={props.disabled || stops() >= 4} onClick={() => setStops(n => n + 1)}>+ Add sequence</button>
        </div>
        <For each={Array.from({length: stops()}, (_, i) => i)}>{i =>
          <textarea name="stop" aria-label={`Stop sequence ${i + 1}`} rows="1" disabled={props.disabled}
            class={`${DIALOG_INPUT_CLASS} mt-1 w-full resize-y`} placeholder="Exact text, including spaces"
            value={cleared() ? "" : props.settings?.stop?.[i] ?? ""} />
        }</For>
      </Show>
      <div class={`mt-1.5 ${DIALOG_NOTE_CLASS}`}>Applies to each model request in this chat. The server can enforce its own limits.</div>
    </div>
    <div class="shrink-0 border-t border-chrome-line px-3 py-2">
      <Show when={error()}><div role="alert" class="mb-2 text-red-700">{error()}</div></Show>
      <div class="flex items-center gap-2">
        <button type="button" class={dialogButtonClass()} disabled={props.disabled} onClick={reset}>Reset all</button>
        <div class="grow" />
        <button type="button" class={dialogButtonClass()} onClick={props.onCancel}>Cancel</button>
        <button type="submit" class={dialogButtonClass(true)} disabled={props.disabled}>Apply</button>
      </div>
    </div>
  </form>;
}
