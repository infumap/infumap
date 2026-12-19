// Copyright (C) The Infumap Authors
// SPDX-License-Identifier: AGPL-3.0-or-later

use super::ChatAdapter;
use crate::query_configuration::{GenerationParameter as Param, GenerationSettings};
use serde_json::Value;
use std::collections::BTreeMap;

const PARAMETERS: &[Param] = &[
  Param::Temperature,
  Param::TopP,
  Param::TopK,
  Param::MinP,
  Param::RepetitionPenalty,
  Param::PresencePenalty,
  Param::FrequencyPenalty,
  Param::MaxTokens,
  Param::ThinkingBudget,
  Param::Seed,
  Param::Stop,
];

impl ChatAdapter {
  fn parameter_name(self, param: Param) -> Option<&'static str> {
    use Param::*;
    Some(match (self, param) {
      (Self::OpenaiCompatible, _) => return None,
      // OpenRouter's reasoning budget is nested, never a top-level thinking_budget.
      (Self::Openrouter, ThinkingBudget) => return None,
      (Self::Dwarfstar4, ThinkingBudget | FrequencyPenalty | RepetitionPenalty) => return None,
      (Self::LlamaCpp, ThinkingBudget) => "reasoning_budget_tokens",
      (Self::LlamaCpp, RepetitionPenalty) => "repeat_penalty",
      (_, ThinkingBudget) => "thinking_budget",
      (_, RepetitionPenalty) => "repetition_penalty",
      (_, Temperature) => "temperature",
      (_, TopP) => "top_p",
      (_, TopK) => "top_k",
      (_, MinP) => "min_p",
      (_, PresencePenalty) => "presence_penalty",
      (_, FrequencyPenalty) => "frequency_penalty",
      (_, MaxTokens) => "max_tokens",
      (_, Seed) => "seed",
      (_, Stop) => "stop",
    })
  }

  pub(super) fn parameters(self, advertised: Option<&[String]>) -> Vec<Param> {
    PARAMETERS
      .iter()
      .copied()
      .filter(|&param| {
        self.parameter_name(param).is_some_and(|name| advertised.is_none_or(|names| names.iter().any(|s| s == name)))
      })
      .collect()
  }

  pub(crate) fn generation_fields(self, settings: &GenerationSettings) -> BTreeMap<String, Value> {
    settings
      .iter()
      .filter_map(|(&param, value)| self.parameter_name(param).map(|key| (key.to_owned(), value.clone())))
      .collect()
  }

  pub(crate) fn generation_from_fields(self, fields: &Value) -> GenerationSettings {
    PARAMETERS
      .iter()
      .copied()
      .filter_map(|param| {
        let value = fields.get(self.parameter_name(param)?)?;
        param.valid(value).then(|| (param, value.clone()))
      })
      .collect()
  }
}
