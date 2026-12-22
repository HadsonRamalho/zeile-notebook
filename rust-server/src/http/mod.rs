use axum::extract::ConnectInfo;
use axum::extract::Json;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use diesel_async::AsyncPgConnection;
use diesel_async::pooled_connection::deadpool::Pool;
use std::net::SocketAddr;
use std::sync::Arc;
use tracing::error;
use tracing::info;
use uuid::Uuid;

use crate::CodeRequest;
use crate::CodeResponse;
use crate::controllers::jwt::extract_claims_from_header;
use crate::controllers::permissions::{TargetCtx, require};
use crate::controllers::utils::extract_module_name;
use crate::executor::ExecStatus;
use crate::executor::failure::CompileFailure;
use crate::executor::in_use;
use crate::executor::sanitize_session;
use crate::executor::slots::{ExecutionPermit, QueueFull};
use crate::executor::{
    compile_code, compile_rust_with_warnings, project_absolute_path, run_compiled, sandbox_rust,
};
use crate::file::RunLimits;
use crate::file::register_log;
use crate::file::session_dir;
use crate::file::setup_user_env;
use crate::middleware::rate_limit::client_ip;
use crate::models::state::AppState;
use crate::sec::ast::rust::verify_rust_ast;
use crate::sec::verify_code;

#[cfg(test)]
mod native_block_test;

fn ok_response(stdout: String, stderr: String) -> CodeResponse {
    CodeResponse {
        status: ExecStatus::Ok,
        error_code: None,
        stdout,
        stderr,
    }
}

fn failure(status: ExecStatus, error_code: &str, stderr: String) -> CodeResponse {
    CodeResponse {
        status,
        error_code: Some(error_code.to_string()),
        stdout: String::new(),
        stderr,
    }
}

pub fn execution_session(user_id: Uuid, notebook_id: Uuid) -> String {
    sanitize_session(&format!("u_{}_n_{}", user_id, notebook_id))
}

/// Why a run did not start. `Refused` keeps the usual 200 with a structured body.
pub enum NotStarted {
    Refused(CodeResponse),
    QueueFull(QueueFull),
}

impl IntoResponse for NotStarted {
    fn into_response(self) -> Response {
        match self {
            NotStarted::Refused(body) => Json(body).into_response(),
            NotStarted::QueueFull(full) => full.into_response(),
        }
    }
}

async fn enforce_execute(
    pool: &Pool<AsyncPgConnection>,
    headers: &HeaderMap,
    notebook_id: Option<Uuid>,
    language: &str,
) -> Result<(Uuid, String), CodeResponse> {
    let user_id = match extract_claims_from_header(headers).await {
        Ok(claims) => claims.1.id,
        Err(_) => {
            return Err(failure(
                ExecStatus::Unauthenticated,
                "NOT_AUTHENTICATED",
                "É necessário estar autenticado para executar código.".to_string(),
            ));
        }
    };

    let notebook_id = match notebook_id {
        Some(id) => id,
        None => {
            return Err(failure(
                ExecStatus::InvalidRequest,
                "MISSING_NOTEBOOK_ID",
                "É necessário informar o notebook do bloco que está sendo executado.".to_string(),
            ));
        }
    };

    let key = format!("notebook.blocks.{language}.execute");
    let target = TargetCtx {
        block_id: None,
        block_type: Some(language.to_string()),
    };

    match require(pool, Some(user_id), notebook_id, &key, &target).await {
        Ok(_) => Ok((user_id, execution_session(user_id, notebook_id))),
        Err(_) => Err(failure(
            ExecStatus::PermissionDenied,
            "PERMISSION_DENIED",
            "Você não tem permissão para executar este tipo de bloco.".to_string(),
        )),
    }
}

fn unsupported_execution() -> CodeResponse {
    failure(
        ExecStatus::ToolchainUnavailable,
        "UNSUPPORTED_PLATFORM",
        "Execução de código compilado (Rust/Go/C++/Zig) não é suportada nesta plataforma. Use blocos Python/JS.".into(),
    )
}

fn server_busy() -> CodeResponse {
    failure(
        ExecStatus::ServerBusy,
        "SERVER_SHUTTING_DOWN",
        "O servidor está encerrando e não aceita novas execuções.".to_string(),
    )
}

/// Everything a run needs before touching the code: permission, a slot and the
/// record in the log. Returns the session and the slot, held while it runs.
async fn start_execution(
    state: &AppState,
    addr: SocketAddr,
    headers: &HeaderMap,
    payload: &CodeRequest,
    language: &str,
) -> Result<(String, ExecutionPermit), NotStarted> {
    if !cfg!(unix) {
        return Err(NotStarted::Refused(unsupported_execution()));
    }

    let (user_id, safe_session) =
        enforce_execute(&state.pool, headers, payload.notebook_id, language)
            .await
            .map_err(NotStarted::Refused)?;

    let permit = state
        .executions
        .admit(user_id)
        .map_err(NotStarted::QueueFull)?
        .start()
        .await
        .ok_or_else(|| NotStarted::Refused(server_busy()))?;

    let ip = client_ip(addr, headers);

    let user_agent = headers
        .get("user-agent")
        .and_then(|h| h.to_str().ok())
        .unwrap_or("Unknown Agent");

    info!("New {} request from IP: {}", language, ip);

    if let Err(e) = register_log(&payload.code, &safe_session, &ip, user_agent).await {
        error!("File log failure: {}", e);
    }

    Ok((safe_session, permit))
}

#[utoipa::path(post, path = "/run", request_body = CodeRequest, responses((status = OK, body = CodeResponse)))]
pub async fn verify_request(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(payload): Json<CodeRequest>,
) -> Result<Json<CodeResponse>, NotStarted> {
    let (safe_session, _permit) = start_execution(&state, addr, &headers, &payload, "rust").await?;

    Ok(run_rust_block(&payload.code, &safe_session).await)
}

async fn run_rust_block(code: &str, safe_session: &str) -> Json<CodeResponse> {
    if let Err(msg) = verify_code(code) {
        return Json(failure(
            ExecStatus::SecurityRejected,
            "SECURITY_REJECTED",
            msg,
        ));
    }

    if let Err(msg) = verify_rust_ast(code) {
        return Json(failure(
            ExecStatus::SecurityRejected,
            "SECURITY_REJECTED",
            msg,
        ));
    }

    let _in_use = in_use::hold(&session_dir(safe_session));
    let project_path = setup_user_env(safe_session).await;
    let src_path = project_path.join("src");

    let module_name = extract_module_name(code);
    let (file_name, is_main) = match module_name {
        Some(name) => (format!("{}.rs", name), false),
        None => ("main.rs".to_string(), true),
    };

    if file_name == "build.rs" {
        return Json(failure(
            ExecStatus::InvalidRequest,
            "FORBIDDEN_MODULE_NAME",
            format!(
                "Não é permitido usar build.rs como nome de módulo: {}",
                file_name
            ),
        ));
    }

    if !is_main {
        let file_path = src_path.join(&file_name);

        if let Err(e) = tokio::fs::write(&file_path, code).await {
            return Json(failure(
                ExecStatus::Internal,
                "FILE_WRITE_FAILED",
                format!("Erro ao salvar arquivo {}: {}", file_name, e),
            ));
        }

        let sandbox = sandbox_rust(project_absolute_path(&project_path));

        return match sandbox.run("cargo", &["check"]).await {
            Ok(out) => Json(ok_response(
                format!(
                    "Módulo '{}' salvo.\nStdOut Check: {}",
                    file_name,
                    String::from_utf8_lossy(&out.stdout)
                ),
                String::from_utf8_lossy(&out.stderr).to_string(),
            )),
            Err(e) => Json(failure(
                ExecStatus::Internal,
                "SANDBOX_INVOCATION_FAILED",
                format!("Erro ao verificar módulo no sandbox: {}", e),
            )),
        };
    }

    info!("Starting isolated build for session {}", safe_session);

    let (bin_path, warnings) = match compile_rust_with_warnings(code, safe_session).await {
        Ok(compiled) => compiled,
        Err(failed) => {
            let msg = failed.to_string();
            error!("Compilation failed.");
            let error_code = if msg.contains("file not found for module") {
                "MODULE_NOT_FOUND"
            } else {
                "COMPILE_ERROR"
            };
            return Json(failure(ExecStatus::CompileError, error_code, msg));
        }
    };

    let out = run_compiled(&bin_path, None, RunLimits::default()).await;

    let status: ExecStatus = out.verdict.into();
    Json(CodeResponse {
        status,
        error_code: status.default_error_code().map(|c| c.to_string()),
        stdout: out.stdout,
        stderr: warnings + &out.stderr,
    })
}

struct NativeLanguage {
    key: &'static str,
    label: &'static str,
}

const GO: NativeLanguage = NativeLanguage {
    key: "go",
    label: "Go",
};

const CPP: NativeLanguage = NativeLanguage {
    key: "cpp",
    label: "C++",
};

const ZIG: NativeLanguage = NativeLanguage {
    key: "zig",
    label: "Zig",
};

fn compile_failure_response(label: &str, failed: CompileFailure) -> CodeResponse {
    match failed {
        CompileFailure::SecurityRejected(reason) => {
            failure(ExecStatus::SecurityRejected, "SECURITY_REJECTED", reason)
        }
        CompileFailure::Diagnostics { diagnostics, .. } => failure(
            ExecStatus::CompileError,
            "COMPILE_ERROR",
            format!("Erro de Compilação {label}:\n{diagnostics}"),
        ),
        CompileFailure::ResourceLimit { .. } => failure(
            ExecStatus::SecurityRejected,
            "COMPILATION_RESOURCE_LIMIT",
            "Segurança: compilação bloqueada por exceder os limites de recurso (possível bomba de compilação — template/include/macro).".to_string(),
        ),
        CompileFailure::Timeout { .. } => failure(
            ExecStatus::SecurityRejected,
            "COMPILATION_TIMEOUT",
            "Segurança: compilação bloqueada por exceder o tempo limite (possível bomba de compilação / negação de serviço).".to_string(),
        ),
        CompileFailure::Invocation { detail, .. } => failure(
            ExecStatus::Internal,
            "COMPILER_INVOCATION_FAILED",
            format!("Falha ao invocar compilador {label}: {detail}"),
        ),
        CompileFailure::Workspace(detail) => failure(
            ExecStatus::Internal,
            "FILE_WRITE_FAILED",
            format!("Erro ao salvar arquivo {label}: {detail}"),
        ),
        CompileFailure::UnsupportedLanguage(_) => failure(
            ExecStatus::Internal,
            "INTERNAL_ERROR",
            failed.to_string(),
        ),
    }
}

async fn execute_native_block(
    language: &NativeLanguage,
    code: &str,
    safe_session: &str,
) -> CodeResponse {
    info!("Compiling {}...", language.label);

    let program = match compile_code(language.key, code, safe_session).await {
        Ok(program) => program,
        Err(failed) => return compile_failure_response(language.label, failed),
    };

    let out = run_compiled(&program, None, RunLimits::default()).await;

    let status: ExecStatus = out.verdict.into();
    CodeResponse {
        status,
        error_code: status.default_error_code().map(|c| c.to_string()),
        stdout: out.stdout,
        stderr: out.stderr,
    }
}

async fn handle_native_block(
    language: &NativeLanguage,
    state: Arc<AppState>,
    addr: SocketAddr,
    headers: HeaderMap,
    payload: CodeRequest,
) -> Result<Json<CodeResponse>, NotStarted> {
    let (safe_session, _permit) =
        start_execution(&state, addr, &headers, &payload, language.key).await?;

    Ok(Json(
        execute_native_block(language, &payload.code, &safe_session).await,
    ))
}

#[utoipa::path(post, path = "/run/go", request_body = CodeRequest, responses((status = OK, body = CodeResponse)))]
pub async fn verify_go_request(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(payload): Json<CodeRequest>,
) -> Result<Json<CodeResponse>, NotStarted> {
    handle_native_block(&GO, state, addr, headers, payload).await
}

#[utoipa::path(post, path = "/run/cpp", request_body = CodeRequest, responses((status = OK, body = CodeResponse)))]
pub async fn verify_cpp_request(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(payload): Json<CodeRequest>,
) -> Result<Json<CodeResponse>, NotStarted> {
    handle_native_block(&CPP, state, addr, headers, payload).await
}

#[utoipa::path(post, path = "/run/zig", request_body = CodeRequest, responses((status = OK, body = CodeResponse)))]
pub async fn verify_zig_request(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(payload): Json<CodeRequest>,
) -> Result<Json<CodeResponse>, NotStarted> {
    handle_native_block(&ZIG, state, addr, headers, payload).await
}
