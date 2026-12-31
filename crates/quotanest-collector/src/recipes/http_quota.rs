//! 通过子进程执行单次只读命令与安全 HTTP JSON 查询的共享配方。
//!
//! - 不引入额外 HTTP 依赖库，复刻官方 CLI 与系统内置 `curl`。
//! - 所有认证请求头均经 `curl --config -` 的标准输入传递，绝不写入进程命令行参数，
//!   避免凭据出现在 `ps` 进程列表中。

use std::sync::Arc;
use std::time::Duration;

use quotanest_core::domain::{QuotaError, QuotaErrorKind};
use quotanest_core::ports::Platform;
use serde_json::Value;

use super::locate_executable;

/// 默认单次命令或网络请求超时。
pub const DEFAULT_HTTP_TIMEOUT: Duration = Duration::from_secs(15);

/// 单次输出字节上限（4 MiB）。
const MAX_OUTPUT_BYTES: usize = 4 * 1024 * 1024;

/// 进程执行结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOutput {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
}

/// 运行一次短生命周期子进程：可选写入若干 stdin 行后关闭输入，带超时收集 stdout/stderr。
pub async fn run_command_with_stdin(
    platform: &Arc<dyn Platform>,
    executable: &str,
    arguments: &[String],
    stdin_lines: &[String],
    timeout: Duration,
) -> Result<CommandOutput, QuotaError> {
    let process = platform
        .processes()
        .start(executable, arguments, None, None)
        .await
        .map_err(|error| QuotaError::with_detail(QuotaErrorKind::EngineFailed, error.summary))?;

    for line in stdin_lines {
        if let Err(error) = process.write_line(line) {
            let _ = process.kill().await;
            return Err(QuotaError::with_detail(
                QuotaErrorKind::EngineFailed,
                error.summary,
            ));
        }
    }
    let _ = process.close_stdin().await;

    let stdout_rx = process.take_stdout_lines();
    let stderr_rx = process.take_stderr_lines();

    let read_all = async {
        let stdout_task = async move {
            let mut out = String::new();
            if let Some(mut rx) = stdout_rx {
                while let Some(line) = rx.recv().await {
                    if out.len().saturating_add(line.len()).saturating_add(1) > MAX_OUTPUT_BYTES {
                        break;
                    }
                    if !out.is_empty() {
                        out.push('\n');
                    }
                    out.push_str(&line);
                }
            }
            out
        };
        let stderr_task = async move {
            let mut err = String::new();
            if let Some(mut rx) = stderr_rx {
                while let Some(line) = rx.recv().await {
                    if err.len().saturating_add(line.len()).saturating_add(1) > MAX_OUTPUT_BYTES {
                        break;
                    }
                    if !err.is_empty() {
                        err.push('\n');
                    }
                    err.push_str(&line);
                }
            }
            err
        };
        let (stdout, stderr, exit_code) =
            tokio::join!(stdout_task, stderr_task, process.exit_code());
        CommandOutput {
            exit_code,
            stdout,
            stderr,
        }
    };

    match tokio::time::timeout(timeout, read_all).await {
        Ok(output) => Ok(output),
        Err(_) => {
            let _ = process.kill().await;
            Err(QuotaError::with_detail(QuotaErrorKind::Timeout, "timeout"))
        }
    }
}

/// 通过本机 `curl --config -` 执行一次只读 HTTP GET 并解析 JSON。
///
/// 请求头通过标准输入配置传递，命令行不出现任何密钥或 Cookie。
pub async fn http_get_json(
    platform: &Arc<dyn Platform>,
    url: &str,
    headers: &[(&str, &str)],
    timeout: Duration,
) -> Result<Value, QuotaError> {
    let explicit = [
        "/usr/bin/curl",
        "/opt/homebrew/bin/curl",
        "/usr/local/bin/curl",
        r"C:\Windows\System32\curl.exe",
    ];
    let Some(curl) = locate_executable(platform.as_ref(), &["curl"], &explicit).await else {
        return Err(QuotaError::with_detail(
            QuotaErrorKind::EngineFailed,
            "curl not found",
        ));
    };

    let max_time = timeout.as_secs().clamp(3, 30).to_string();
    let args = vec![
        "--silent".to_string(),
        "--show-error".to_string(),
        "--location".to_string(),
        "--max-time".to_string(),
        max_time,
        "--config".to_string(),
        "-".to_string(),
        "--write-out".to_string(),
        "\n%{http_code}".to_string(),
    ];

    let mut stdin_lines = Vec::with_capacity(headers.len() + 1);
    stdin_lines.push(format!("url = \"{}\"", escape_curl_config(url)));
    for (name, value) in headers {
        stdin_lines.push(format!(
            "header = \"{}: {}\"",
            escape_curl_config(name),
            escape_curl_config(value)
        ));
    }

    let output = run_command_with_stdin(platform, &curl, &args, &stdin_lines, timeout).await?;
    if output.exit_code != 0 {
        return Err(QuotaError::with_detail(
            QuotaErrorKind::EngineFailed,
            "curl failed",
        ));
    }

    let (body, status_code) = split_http_status(&output.stdout)?;
    match status_code {
        200..=299 => serde_json::from_str::<Value>(body)
            .map_err(|_| QuotaError::with_detail(QuotaErrorKind::EngineFailed, "invalid json")),
        401 | 403 => Err(QuotaError::new(QuotaErrorKind::NotLoggedIn)),
        429 => Err(QuotaError::with_detail(
            QuotaErrorKind::EngineFailed,
            "http 429",
        )),
        404 => Err(QuotaError::new(QuotaErrorKind::NoPlanQuota)),
        _ => Err(QuotaError::with_detail(
            QuotaErrorKind::EngineFailed,
            format!("http {status_code}"),
        )),
    }
}

fn escape_curl_config(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace(['\r', '\n'], "")
}

fn split_http_status(raw: &str) -> Result<(&str, u16), QuotaError> {
    let trimmed = raw.trim_end_matches(['\r', '\n']);
    let (body, status_str) = match trimmed.rsplit_once('\n') {
        Some((body, code)) => (body, code.trim()),
        None => ("", trimmed.trim()),
    };
    let status = status_str
        .parse::<u16>()
        .map_err(|_| QuotaError::with_detail(QuotaErrorKind::EngineFailed, "missing status"))?;
    Ok((body, status))
}
