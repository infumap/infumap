// Copyright (C) The Infumap Authors
// SPDX-License-Identifier: AGPL-3.0-or-later

use super::ChatModelSelection;
use infusdk::util::infu::InfuResult;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// Only these keys can cross from a saved profile into a completion request.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum GenerationParameter {
  Temperature,
  TopP,
  TopK,
  MinP,
  RepetitionPenalty,
  PresencePenalty,
  FrequencyPenalty,
  MaxTokens,
  ThinkingBudget,
  Seed,
  Stop,
}

pub(crate) type GenerationSettings = BTreeMap<GenerationParameter, Value>;

impl GenerationParameter {
  pub(crate) fn valid(self, value: &Value) -> bool {
    use GenerationParameter::*;
    let unit = |x: f64| (0.0..=1.0).contains(&x);
    let integral = |min: u64, max: u64| value.as_u64().is_some_and(|n| (min..=max).contains(&n));
    match self {
      Temperature => value.as_f64().is_some_and(|n| (0.0..=f32::MAX as f64).contains(&n)),
      TopP | MinP => value.as_f64().is_some_and(unit),
      RepetitionPenalty => value.as_f64().is_some_and(|n| n > 0.0 && n <= f32::MAX as f64),
      PresencePenalty | FrequencyPenalty => value.as_f64().is_some_and(|n| (-2.0..=2.0).contains(&n)),
      MaxTokens => integral(1, i32::MAX as u64),
      TopK | ThinkingBudget => integral(0, i32::MAX as u64),
      Seed => integral(0, u32::MAX as u64),
      Stop => value.as_array().is_some_and(|list| {
        (1..=4).contains(&list.len())
          && list
            .iter()
            .all(|s| s.as_str().is_some_and(|text| !text.is_empty() && text.len() <= 256 && !text.contains('\0')))
      }),
    }
  }
}

pub(crate) fn validate_generation(model: &ChatModelSelection) -> InfuResult<()> {
  use GenerationParameter::*;
  if model.server_default_effort && model.reasoning_effort.is_some() {
    return Err("Choose either a reasoning effort or the server default.".into());
  }
  for (&key, value) in &model.generation {
    if !key.valid(value) {
      return Err(format!("Invalid generation setting {key:?}.").into());
    }
  }
  let tokens = |key| model.generation.get(&key).and_then(Value::as_u64);
  if let Some(budget) = tokens(ThinkingBudget) {
    if budget > 0 && model.reasoning_effort.as_deref().is_some_and(|s| s.trim().eq_ignore_ascii_case("none")) {
      return Err("Clear the thinking budget when reasoning is off.".into());
    }
    if tokens(MaxTokens).is_some_and(|limit| budget >= limit) {
      return Err("The thinking budget must leave room for the answer within the output limit.".into());
    }
  }
  Ok(())
}

#[cfg(test)]
mod tests {
  use super::*;
  use serde_json::json;

  #[test]
  fn profiles_round_trip_overrides_and_omit_unset_fields() {
    let legacy = json!({"backend":"local","model":"shared","reasoningEffort":null});
    let mut selected: ChatModelSelection = serde_json::from_value(legacy.clone()).unwrap();
    assert_eq!(serde_json::to_value(&selected).unwrap(), legacy);
    selected.generation = serde_json::from_value(json!({"minP":0.001,"seed":0,"stop":["\n"]})).unwrap();
    selected.server_default_effort = true;
    validate_generation(&selected).unwrap();
    assert_eq!(
      serde_json::from_value::<ChatModelSelection>(serde_json::to_value(&selected).unwrap()).unwrap(),
      selected
    );
  }

  #[test]
  fn reject_invalid_or_conflicting_generation_overrides() {
    let mut model: ChatModelSelection =
      serde_json::from_value(json!({"backend":"test","model":"m","reasoningEffort":null})).unwrap();
    assert!(serde_json::from_value::<GenerationSettings>(json!({"messages":[]})).is_err());
    for settings in [
      json!({"topP":1.1}),
      json!({"minP":-0.01}),
      json!({"topK":1.5}),
      json!({"maxTokens":0}),
      json!({"temperature":"1"}),
      json!({"stop":[""]}),
      json!({"seed":-1}),
      json!({"frequencyPenalty":3}),
      json!({"thinkingBudget":100,"maxTokens":100}),
      json!({"stop":["x".repeat(257)]}),
    ] {
      model.generation = serde_json::from_value(settings).unwrap();
      assert!(validate_generation(&model).is_err());
    }
    model.reasoning_effort = Some("none".into());
    model.generation = serde_json::from_value(json!({"thinkingBudget":100})).unwrap();
    assert!(validate_generation(&model).is_err());
    model.generation.clear();
    model.server_default_effort = true;
    assert!(validate_generation(&model).is_err());
  }
}
