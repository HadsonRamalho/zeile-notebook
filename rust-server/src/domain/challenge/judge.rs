use std::collections::HashMap;
use std::panic::AssertUnwindSafe;
use std::sync::Arc;
use std::time::Duration;

use futures::FutureExt;
use serde_json::Value;
use tracing::{error, warn};
use uuid::Uuid;

use crate::executor::slots::Ticket;
use crate::executor::{ExecVerdict, compile_code, run_compiled};
use crate::file::RunLimits;
use crate::models::state::AppState;

use super::entity::{JudgeMode, NewSubmissionResult, SubmissionStatus, Verdict};
use super::repository;
use super::service::{
    check_property_spec, check_stored_cases, pick_reference, spec_cases, spec_lines,
};

const STDERR_SNIPPET_LIMIT: usize = 500;

const REF_CACHE_BYTES: usize = 16 * 1024 * 1024;

const FINALIZE_ATTEMPTS: u32 = 3;
const FINALIZE_RETRY_DELAY: Duration = Duration::from_millis(500);

pub fn normalize(s: &str) -> String {
    s.replace("\r\n", "\n")
        .lines()
        .map(|l| l.trim_end())
        .collect::<Vec<_>>()
        .join("\n")
        .trim_end()
        .to_string()
}

fn truncate(s: &str, limit: usize) -> Option<String> {
    if s.is_empty() {
        return None;
    }
    // PostgreSQL text cannot hold NUL, and it would make the result unsavable.
    let trimmed: String = s
        .chars()
        .take(limit)
        .map(|c| if c == '\0' { '\u{FFFD}' } else { c })
        .collect();
    Some(trimmed)
}

pub fn limits_for(time_limit_ms: i32, mem_limit_kb: i32) -> RunLimits {
    let wall_ms = time_limit_ms.max(500) as u64;
    RunLimits {
        cpu_secs: (wall_ms / 1000).max(1) + 2,
        mem_kb: mem_limit_kb.max(4096) as u64,
        wall_ms,
    }
}

fn lcg_next(state: &mut u64) -> u64 {
    *state = state
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    *state
}

/// Callers check the spec with `check_property_spec` first. Changing the numbers
/// this produces changes the verdicts of existing challenges.
fn generate_property_inputs(spec: &Value) -> Vec<String> {
    let base_seed = spec.get("seed").and_then(|v| v.as_u64()).unwrap_or(1);

    let mut inputs = Vec::new();
    for c in 0..spec_cases(spec) {
        let mut state = base_seed.wrapping_add(c.wrapping_mul(2654435761));
        let mut buf = String::new();
        for line in spec_lines(spec) {
            // The full `i64` range has 2^64 values, one more than `u64` holds.
            let min = i128::from(line.min);
            let span = (i128::from(line.max) - min + 1).max(1);
            for i in 0..line.count {
                if i > 0 {
                    buf.push(' ');
                }
                let r = i128::from(lcg_next(&mut state));
                buf.push_str(&(min + r % span).to_string());
            }
            buf.push('\n');
        }
        inputs.push(buf);
    }
    inputs
}

struct JudgeCase {
    test_case_id: Option<Uuid>,
    input: String,
    expected: Option<String>,
    weight: i32,
    is_hidden: bool,
}

struct Judgement {
    status: SubmissionStatus,
    score: i32,
    max_score: i32,
    runtime_ms: i32,
    error_message: Option<String>,
}

impl Judgement {
    fn failed(status: SubmissionStatus, message: impl Into<String>) -> Self {
        Judgement {
            status,
            score: 0,
            max_score: 0,
            runtime_ms: 0,
            error_message: Some(message.into()),
        }
    }

    fn error(message: impl Into<String>) -> Self {
        Self::failed(SubmissionStatus::Error, message)
    }
}

pub async fn judge_submission(state: Arc<AppState>, submission_id: Uuid, ticket: Ticket) {
    let _tracked = state.judging.track(submission_id);

    let Some(_permit) = ticket.start().await else {
        settle(&state, submission_id, async {
            Judgement::error("Avaliação indisponível no momento")
        })
        .await;
        return;
    };

    let limit = state.evaluation_limit;
    // On the heap: every wrapper around this future would copy it on the stack.
    let evaluation = Box::pin(evaluate(&state, submission_id));
    settle(&state, submission_id, async {
        tokio::time::timeout(limit, evaluation)
            .await
            .unwrap_or_else(|_| {
                warn!("judge: evaluation of {submission_id} exceeded {limit:?}");
                Judgement::error(time_budget_message(limit))
            })
    })
    .await;
}

pub fn time_budget_message(limit: Duration) -> String {
    format!(
        "A avaliação passou do tempo total permitido ({} s, somando compilação e todos os casos) e foi interrompida",
        limit.as_secs()
    )
}

/// Stores whatever the evaluation produced. A panic inside it becomes an error
/// result, so the submission never stays pending.
async fn settle(
    state: &AppState,
    submission_id: Uuid,
    evaluation: impl Future<Output = Judgement>,
) {
    let judgement = AssertUnwindSafe(evaluation)
        .catch_unwind()
        .await
        .unwrap_or_else(|_| {
            error!("judge: evaluation of {} panicked", submission_id);
            Judgement::error("Falha interna ao avaliar a submissão")
        });

    for attempt in 1..=FINALIZE_ATTEMPTS {
        let stored = match state.pool.get().await {
            Ok(mut conn) => repository::finalize_submission(
                &mut conn,
                submission_id,
                judgement.status,
                judgement.score,
                judgement.max_score,
                judgement.runtime_ms,
                judgement.error_message.as_deref(),
            )
            .await
            .map_err(|e| e.to_string()),
            Err(e) => Err(e.to_string()),
        };
        match stored {
            Ok(()) => return,
            Err(e) => error!("judge: failed to store the result (attempt {attempt}): {e}"),
        }
        if attempt < FINALIZE_ATTEMPTS {
            tokio::time::sleep(FINALIZE_RETRY_DELAY * attempt).await;
        }
    }
}

async fn evaluate(state: &AppState, submission_id: Uuid) -> Judgement {
    let mut conn = match state.pool.get().await {
        Ok(c) => c,
        Err(e) => {
            error!("judge: failed to obtain connection: {}", e);
            return Judgement::error("Falha ao carregar a submissão");
        }
    };

    let submission = match repository::get_submission(&mut conn, submission_id).await {
        Ok(s) => s,
        Err(e) => {
            error!("judge: submission not found: {}", e);
            return Judgement::error("Falha ao carregar a submissão");
        }
    };

    let ch = match repository::get_challenge_by_id(&mut conn, submission.challenge_id).await {
        Ok(c) => c,
        Err(e) => {
            error!("judge: challenge not found: {}", e);
            return Judgement::error("Desafio indisponível");
        }
    };

    repository::set_submission_running(&mut conn, submission_id)
        .await
        .ok();

    let limits = limits_for(ch.time_limit_ms, ch.mem_limit_kb);
    let needs_reference =
        ch.judge_mode == JudgeMode::Reference || ch.judge_mode == JudgeMode::Property;

    let within_limits = match repository::stored_cases_size(&mut conn, ch.id).await {
        Ok((count, bytes)) => check_stored_cases(count, bytes),
        Err(e) => {
            error!("judge: failed to measure cases: {}", e);
            return Judgement::error("Falha ao carregar casos de teste");
        }
    };
    if let Err(message) = within_limits {
        return Judgement::error(message);
    }

    let stored = match repository::list_test_cases(&mut conn, ch.id).await {
        Ok(t) => t,
        Err(e) => {
            error!("judge: failed to load cases: {}", e);
            return Judgement::error("Falha ao carregar casos de teste");
        }
    };

    let mut cases: Vec<JudgeCase> = stored
        .into_iter()
        .map(|t| JudgeCase {
            test_case_id: Some(t.id),
            input: t.input,
            expected: t.expected,
            weight: t.weight.max(0),
            is_hidden: t.is_hidden,
        })
        .collect();

    if ch.judge_mode == JudgeMode::Property
        && let Some(spec) = &ch.property_spec
    {
        if let Err(message) = check_property_spec(spec) {
            return Judgement::error(message);
        }
        for input in generate_property_inputs(spec) {
            cases.push(JudgeCase {
                test_case_id: None,
                input,
                expected: None,
                weight: 1,
                is_hidden: true,
            });
        }
    }

    if cases.is_empty() {
        return Judgement::error("Desafio sem casos de teste");
    }

    let ref_session = format!("judge_ref_{}", ch.id);
    let user_session = format!("judge_sub_{}", submission.id);
    let mut ref_cache: HashMap<String, String> = HashMap::new();
    let mut ref_cache_bytes = 0;

    let user_bin = match compile_code(
        &submission.language.to_string(),
        &submission.code,
        &user_session,
    )
    .await
    {
        Ok(path) => path,
        Err(failure) => {
            return Judgement::failed(
                SubmissionStatus::CompileError,
                truncate(&failure.to_string(), STDERR_SNIPPET_LIMIT).unwrap_or_default(),
            );
        }
    };

    let ref_bin = if needs_reference {
        let Some((ref_lang, ref_sol)) = pick_reference(&ch) else {
            return Judgement::error("Desafio sem solução de referência configurada");
        };
        match compile_code(&ref_lang, &ref_sol, &ref_session).await {
            Ok(path) => Some(path),
            Err(_) => {
                error!("judge: reference solution does not compile");
                return Judgement::error("Solução de referência não compila");
            }
        }
    } else {
        None
    };

    let mut results: Vec<NewSubmissionResult> = Vec::new();
    let mut score = 0i32;
    let mut max_score = 0i32;
    let mut total_runtime = 0u64;

    for (idx, case) in cases.iter().enumerate() {
        let expected: Option<String> = if let Some(ref_path) = &ref_bin {
            if let Some(cached) = ref_cache.get(&case.input) {
                Some(cached.clone())
            } else {
                let r = run_compiled(ref_path, Some(&case.input), limits).await;
                if r.verdict != ExecVerdict::Ok {
                    warn!("judge: reference failed on case {}", idx);
                    let detail = truncate(&r.stderr, 400).unwrap_or_default();
                    let msg = format!(
                        "Falha ao executar a solução de referência no caso {}. \
                         Verifique se a especificação de casos gera entradas no formato \
                         que a referência lê.\n{}",
                        idx + 1,
                        detail
                    );
                    return Judgement::error(msg);
                }
                let norm = normalize(&r.stdout);
                let entry_bytes = case.input.len() + norm.len();
                if ref_cache_bytes + entry_bytes <= REF_CACHE_BYTES {
                    ref_cache_bytes += entry_bytes;
                    ref_cache.insert(case.input.clone(), norm.clone());
                }
                Some(norm)
            }
        } else {
            case.expected.as_ref().map(|e| normalize(e))
        };

        let run = run_compiled(&user_bin, Some(&case.input), limits).await;

        total_runtime += run.wall_ms;

        let verdict = match run.verdict {
            ExecVerdict::CompileError => Verdict::Ce,
            ExecVerdict::Timeout => Verdict::Tle,
            ExecVerdict::RuntimeError => Verdict::Re,
            ExecVerdict::Ok => match &expected {
                Some(exp) if normalize(&run.stdout) == *exp => Verdict::Ac,
                Some(_) => Verdict::Wa,
                None => Verdict::Skip,
            },
        };

        if verdict != Verdict::Skip {
            max_score = max_score.saturating_add(case.weight);
            if verdict == Verdict::Ac {
                score = score.saturating_add(case.weight);
            }
        }

        results.push(NewSubmissionResult {
            id: Uuid::new_v4(),
            submission_id,
            test_case_id: case.test_case_id,
            verdict,
            runtime_ms: run.wall_ms as i32,
            is_hidden: case.is_hidden,
            stderr_snippet: truncate(&run.stderr, STDERR_SNIPPET_LIMIT),
            ord: idx as i32,
        });
    }

    if let Err(e) = repository::insert_submission_results(&mut conn, &results).await {
        error!("judge: failed to write results: {}", e);
    }

    Judgement {
        status: SubmissionStatus::Done,
        score,
        max_score,
        runtime_ms: total_runtime as i32,
        error_message: None,
    }
}

#[cfg(test)]
#[path = "judge_tests.rs"]
pub(super) mod tests;
