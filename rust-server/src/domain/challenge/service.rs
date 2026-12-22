use serde_json::Value;
use uuid::Uuid;

use crate::controllers::permissions::{TargetCtx, require};
use crate::models::error::ApiError;
use crate::models::state::AppState;

use super::entity::Challenge;

/// `num_cases` above this is lowered to it instead of being rejected.
pub const MAX_GENERATED_CASES: u64 = 200;
pub const MAX_SPEC_LINES: usize = 1_000;
pub const MAX_NUMBERS_PER_LINE: u64 = 100_000;
pub const MAX_STORED_CASES: i64 = 500;
/// Ceiling for all the cases of a challenge together. It applies separately to
/// the generated inputs and to the stored cases (input plus expected output).
pub const MAX_CASES_BYTES: u64 = 16 * 1024 * 1024;

pub(super) struct SpecLine {
    pub count: u64,
    pub min: i64,
    pub max: i64,
}

pub(super) fn spec_cases(spec: &Value) -> u64 {
    spec.get("num_cases")
        .and_then(|v| v.as_u64())
        .unwrap_or(10)
        .min(MAX_GENERATED_CASES)
}

pub(super) fn spec_lines(spec: &Value) -> impl ExactSizeIterator<Item = SpecLine> + '_ {
    spec.get("lines")
        .and_then(|v| v.as_array())
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .map(|line| SpecLine {
            count: line.get("count").and_then(|v| v.as_u64()).unwrap_or(1),
            min: line.get("min").and_then(|v| v.as_i64()).unwrap_or(0),
            max: line.get("max").and_then(|v| v.as_i64()).unwrap_or(100),
        })
}

/// Sizes the inputs from the widest number each range allows, without
/// generating them. Saving and judging share this check, so a challenge that
/// was accepted is never refused later.
pub fn check_property_spec(spec: &Value) -> Result<(), String> {
    let lines = spec_lines(spec);
    if lines.len() > MAX_SPEC_LINES {
        return Err(format!(
            "A especificação de casos aceita no máximo {MAX_SPEC_LINES} linhas por caso"
        ));
    }

    let mut bytes_per_case = 0u64;
    for line in lines {
        if line.count > MAX_NUMBERS_PER_LINE {
            return Err(format!(
                "A especificação de casos aceita no máximo {MAX_NUMBERS_PER_LINE} números por linha (count)"
            ));
        }
        let widest = line.min.to_string().len().max(line.max.to_string().len()) as u64;
        bytes_per_case += (line.count * (widest + 1)).max(1);
    }

    if bytes_per_case * spec_cases(spec) > MAX_CASES_BYTES {
        return Err(format!(
            "A especificação de casos gera entradas demais: o limite é de {} MiB somando todos os casos",
            MAX_CASES_BYTES / (1024 * 1024)
        ));
    }
    Ok(())
}

pub fn check_stored_cases(count: i64, bytes: i64) -> Result<(), String> {
    if count > MAX_STORED_CASES {
        return Err(format!(
            "O desafio aceita no máximo {MAX_STORED_CASES} casos de teste"
        ));
    }
    if bytes.max(0) as u64 > MAX_CASES_BYTES {
        return Err(format!(
            "Os casos de teste do desafio passam do limite de {} MiB somados",
            MAX_CASES_BYTES / (1024 * 1024)
        ));
    }
    Ok(())
}

pub fn challenge_notebook(challenge: &Challenge) -> Result<Uuid, ApiError> {
    challenge
        .notebook_id
        .ok_or_else(|| ApiError::Request("Desafio sem notebook vinculado".to_string()))
}

pub async fn require_notebook(
    state: &AppState,
    challenge: &Challenge,
    user_id: Option<Uuid>,
    key: &str,
    target: &TargetCtx,
) -> Result<(), ApiError> {
    let notebook_id = challenge_notebook(challenge)?;
    require(&state.pool, user_id, notebook_id, key, target).await?;
    Ok(())
}

pub fn reference_map(challenge: &Challenge) -> std::collections::HashMap<String, String> {
    match &challenge.reference_solutions {
        Some(serde_json::Value::Object(m)) if !m.is_empty() => m
            .iter()
            .filter_map(|(lang, v)| v.as_str().map(|code| (lang.clone(), code.to_string())))
            .collect(),
        _ => {
            let mut m = std::collections::HashMap::new();
            if let (Some(lang), Some(code)) =
                (&challenge.reference_language, &challenge.reference_solution)
                && !code.trim().is_empty()
            {
                m.insert(lang.to_string(), code.clone());
            }
            m
        }
    }
}

pub fn pick_reference(challenge: &Challenge) -> Option<(String, String)> {
    let map = reference_map(challenge);
    for lang in ["rust", "go", "cpp", "zig"] {
        if let Some(code) = map.get(lang)
            && !code.trim().is_empty()
        {
            return Some((lang.to_string(), code.clone()));
        }
    }
    map.into_iter().find(|(_, code)| !code.trim().is_empty())
}
