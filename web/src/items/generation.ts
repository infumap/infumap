/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

export const generationLabels = {
  temperature: "Temperature", topP: "Top P", topK: "Top K", minP: "Min P",
  repetitionPenalty: "Repetition penalty", presencePenalty: "Presence penalty",
  frequencyPenalty: "Frequency penalty", maxTokens: "Max output tokens",
  thinkingBudget: "Thinking budget", seed: "Seed", stop: "Stop sequences",
};
export type GenerationParameter = keyof typeof generationLabels;
export type NumericParameter = Exclude<GenerationParameter, "stop">;
export type GenerationSettings = Partial<Record<NumericParameter, number>> & { stop?: string[] };

export function generationKeys(settings?: GenerationSettings): GenerationParameter[] {
  return (Object.keys(generationLabels) as GenerationParameter[]).filter(key => settings?.[key] != null);
}

export function generationEqual(a?: GenerationSettings, b?: GenerationSettings): boolean {
  const keys = generationKeys(a);
  if (keys.length != generationKeys(b).length) { return false; }
  return keys.every(key => key == "stop"
    ? a?.stop?.length == b?.stop?.length && a?.stop?.every((s, i) => s === b?.stop?.[i])
    : a?.[key] === b?.[key]);
}

export function validGeneration(value: unknown): value is GenerationSettings {
  return value != null && typeof value == "object" && !Array.isArray(value) &&
    Object.entries(value).every(([key, setting]) => Object.hasOwn(generationLabels, key) &&
      (key == "stop" ? Array.isArray(setting) && setting.every(s => typeof s == "string") : Number.isFinite(setting)));
}
