//! Tailscale Funnel 진단 · 초보자 자동 설정 안내 · 프록시 제어 모듈.
//! - Tailscale 설치/로그인/MagicDNS/HTTPS 인증서/포트 충돌/Funnel ACL 승인을 자동 감지한다.
//! - `tailscale funnel` 이 승인 URL을 출력하며 대기할 때 무한 블로킹되지 않도록 타임아웃 + 스트림 감지를 사용한다.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use regex::Regex;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::Mutex;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TailscaleIssue {
    pub code: String,
    pub title: String,
    pub detail: String,
    pub action_label: String,
    /// "install" | "up" | "open_url" | "switch_port"
    pub action_type: String,
    pub action_url: Option<String>,
    pub suggested_port: Option<u16>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TailscaleDiag {
    pub installed: bool,
    pub exe_path: String,
    pub running: bool,
    pub backend_state: String,
    pub auth_url: String,
    pub dns_name: String,
    pub node_id: String,
    pub magic_dns_enabled: bool,
    pub https_cert_enabled: bool,
    pub funnel_active: bool,
    pub funnel_url: String,
    pub port_8443_conflict: Option<String>,
    pub port_10000_conflict: Option<String>,
    pub recommended_port: u16,
    pub ready: bool,
    pub issues: Vec<TailscaleIssue>,
}

/// 시스템에서 `tailscale.exe` (또는 `tailscale`) 경로를 찾는다.
pub fn find_tailscale() -> Option<PathBuf> {
    let exe_name = if cfg!(windows) { "tailscale.exe" } else { "tailscale" };
    if let Some(path_env) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_env) {
            let p = dir.join(exe_name);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    #[cfg(windows)]
    {
        for cand in [
            r"C:\Program Files\Tailscale\tailscale.exe",
            r"C:\Program Files (x86)\Tailscale\tailscale.exe",
        ] {
            let p = PathBuf::from(cand);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

/// Tailscale Funnel 외부 포트 정규화 (8443 또는 10000만 허용, 그 외에는 기본값 8443으로 폴백).
pub fn normalize_funnel_port(port: u16) -> u16 {
    if matches!(port, 8443 | 10000) {
        port
    } else {
        8443
    }
}

pub fn build_funnel_url(dns_name: &str, funnel_port: u16) -> String {
    let host = dns_name.trim().trim_end_matches('.');
    if host.is_empty() {
        return String::new();
    }
    if funnel_port == 443 {
        format!("https://{host}")
    } else {
        format!("https://{host}:{funnel_port}")
    }
}

async fn run_ts_quick(exe: &PathBuf, args: &[&str], timeout_secs: u64) -> anyhow::Result<(i32, String, String)> {
    let mut cmd = Command::new(exe);
    crate::winproc::hide_console_tokio(&mut cmd);
    cmd.args(args)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);

    let child = cmd.spawn().map_err(|e| anyhow::anyhow!("tailscale 실행 실패: {e}"))?;
    let out = tokio::time::timeout(Duration::from_secs(timeout_secs), child.wait_with_output())
        .await
        .map_err(|_| anyhow::anyhow!("tailscale 명령 시간 초과 ({timeout_secs}초)"))?
        .map_err(|e| anyhow::anyhow!("tailscale 출력 읽기 실패: {e}"))?;

    let code = out.status.code().unwrap_or(-1);
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    Ok((code, stdout, stderr))
}

fn is_our_proxy(proxy_target: &str, mcp_port: u16) -> bool {
    let t = proxy_target.trim().to_ascii_lowercase();
    t.contains(&format!("127.0.0.1:{mcp_port}")) || t.contains(&format!("localhost:{mcp_port}"))
}

fn extract_port_proxy(serve_json: &serde_json::Value, funnel_port: u16) -> (Option<String>, bool) {
    let mut proxy_found: Option<String> = None;
    let mut allow_funnel = false;
    let suffix = format!(":{funnel_port}");

    if let Some(web) = serve_json.get("Web").and_then(|v| v.as_object()) {
        for (host_port, cfg) in web {
            if host_port.ends_with(&suffix) {
                if let Some(handlers) = cfg.get("Handlers").and_then(|v| v.as_object()) {
                    if let Some(root) = handlers.get("/") {
                        if let Some(p) = root.get("Proxy").and_then(|v| v.as_str()) {
                            proxy_found = Some(p.to_string());
                        }
                    } else if let Some((_, first_h)) = handlers.iter().next() {
                        if let Some(p) = first_h.get("Proxy").and_then(|v| v.as_str()) {
                            proxy_found = Some(p.to_string());
                        }
                    }
                }
            }
        }
    }

    if let Some(af) = serve_json.get("AllowFunnel").and_then(|v| v.as_object()) {
        for (host_port, val) in af {
            if host_port.ends_with(&suffix) && val.as_bool().unwrap_or(false) {
                allow_funnel = true;
            }
        }
    }

    (proxy_found, allow_funnel)
}

/// Tailscale 설치 · 로그인 · MagicDNS · HTTPS · 포트 충돌 상태를 종합 진단한다.
pub async fn diagnose(mcp_port: u16, preferred_funnel_port: u16) -> TailscaleDiag {
    let mut diag = TailscaleDiag {
        installed: false,
        exe_path: String::new(),
        running: false,
        backend_state: String::new(),
        auth_url: String::new(),
        dns_name: String::new(),
        node_id: String::new(),
        magic_dns_enabled: false,
        https_cert_enabled: false,
        funnel_active: false,
        funnel_url: String::new(),
        port_8443_conflict: None,
        port_10000_conflict: None,
        recommended_port: 8443,
        ready: false,
        issues: Vec::new(),
    };

    let Some(exe) = find_tailscale() else {
        diag.issues.push(TailscaleIssue {
            code: "not_installed".into(),
            title: "Tailscale이 설치되어 있지 않습니다".into(),
            detail: "고정 HTTPS 주소를 사용하려면 Tailscale 클라이언트가 필요합니다.".into(),
            action_label: "Tailscale 자동 설치 (winget)".into(),
            action_type: "install".into(),
            action_url: Some("https://tailscale.com/download/windows".into()),
            suggested_port: None,
        });
        return diag;
    };

    diag.installed = true;
    diag.exe_path = exe.to_string_lossy().to_string();

    if let Ok((_, stdout, _)) = run_ts_quick(&exe, &["status", "--json"], 6).await {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(&stdout) {
            diag.backend_state = val
                .get("BackendState")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            diag.auth_url = val
                .get("AuthURL")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            diag.running = diag.backend_state == "Running";

            if let Some(self_obj) = val.get("Self") {
                diag.dns_name = self_obj
                    .get("DNSName")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim_end_matches('.')
                    .to_string();
                diag.node_id = self_obj
                    .get("ID")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();

                let caps = self_obj
                    .get("Capabilities")
                    .and_then(|v| v.as_array())
                    .map(|arr| arr.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>())
                    .unwrap_or_default();
                if caps.iter().any(|c| *c == "https") {
                    diag.https_cert_enabled = true;
                }
            }

            if let Some(tailnet) = val.get("CurrentTailnet") {
                diag.magic_dns_enabled = tailnet
                    .get("MagicDNSEnabled")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
            }

            if let Some(certs) = val.get("CertDomains").and_then(|v| v.as_array()) {
                if !certs.is_empty() {
                    diag.https_cert_enabled = true;
                }
            }
        }
    }

    if !diag.running {
        let auth_link = if !diag.auth_url.is_empty() {
            Some(diag.auth_url.clone())
        } else {
            None
        };
        diag.issues.push(TailscaleIssue {
            code: "not_logged_in".into(),
            title: "Tailscale 로그인 또는 연결이 필요합니다".into(),
            detail: format!(
                "현재 상태: {}. 아래 버튼을 눌러 Tailscale에 연결(로그인)하세요.",
                if diag.backend_state.is_empty() {
                    "미실행"
                } else {
                    &diag.backend_state
                }
            ),
            action_label: if auth_link.is_some() {
                "Tailscale 로그인 페이지 열기".into()
            } else {
                "Tailscale 연결하기 (tailscale up)".into()
            },
            action_type: if auth_link.is_some() { "open_url".into() } else { "up".into() },
            action_url: auth_link,
            suggested_port: None,
        });
        return diag;
    }

    if !diag.magic_dns_enabled || diag.dns_name.is_empty() {
        diag.issues.push(TailscaleIssue {
            code: "magic_dns_disabled".into(),
            title: "Tailscale MagicDNS가 꺼져 있습니다".into(),
            detail: "Tailscale 관리자 콘솔 → DNS 메뉴에서 'Enable MagicDNS'를 켜주세요.".into(),
            action_label: "Tailscale DNS 설정 열기".into(),
            action_type: "open_url".into(),
            action_url: Some("https://login.tailscale.com/admin/dns".into()),
            suggested_port: None,
        });
    }

    if !diag.https_cert_enabled {
        diag.issues.push(TailscaleIssue {
            code: "https_disabled".into(),
            title: "Tailscale HTTPS 인증서가 비활성화되어 있습니다".into(),
            detail: "Tailscale 관리자 콘솔 → DNS 메뉴 하단에서 'Enable HTTPS Certificates'를 켜주세요.".into(),
            action_label: "Tailscale DNS 설정 열기".into(),
            action_type: "open_url".into(),
            action_url: Some("https://login.tailscale.com/admin/dns".into()),
            suggested_port: None,
        });
    }

    // 기존 Serve / Funnel 포트 점유 현황 점검 (8443, 10000)
    let effective_port = normalize_funnel_port(preferred_funnel_port);
    if let Ok((_, stdout, _)) = run_ts_quick(&exe, &["serve", "status", "--json"], 6).await {
        if let Ok(serve_json) = serde_json::from_str::<serde_json::Value>(&stdout) {
            for fp in [8443u16, 10000u16] {
                let (proxy_opt, allow_funnel) = extract_port_proxy(&serve_json, fp);
                if let Some(ref p) = proxy_opt {
                    if is_our_proxy(p, mcp_port) {
                        if allow_funnel && fp == effective_port {
                            diag.funnel_active = true;
                            diag.funnel_url = build_funnel_url(&diag.dns_name, fp);
                        }
                    } else {
                        match fp {
                            8443 => diag.port_8443_conflict = Some(p.clone()),
                            10000 => diag.port_10000_conflict = Some(p.clone()),
                            _ => {}
                        }
                    }
                }
            }
        }
    }

    // 추천 포트 계산 (8443 우선, 충돌 시 10000)
    diag.recommended_port = if diag.port_8443_conflict.is_none() {
        8443
    } else if diag.port_10000_conflict.is_none() {
        10000
    } else {
        8443
    };

    let selected_conflict = match effective_port {
        10000 => diag.port_10000_conflict.clone(),
        _ => diag.port_8443_conflict.clone(),
    };

    if let Some(other_target) = selected_conflict {
        let alt = if effective_port == 8443 { 10000 } else { 8443 };
        diag.issues.push(TailscaleIssue {
            code: "port_conflict".into(),
            title: format!("Tailscale {effective_port} 포트가 이미 다른 서비스에 사용 중입니다"),
            detail: format!(
                "현재 {effective_port} 포트는 '{other_target}' 에 연결되어 있습니다. 기존 서비스를 유지하려면 {alt} 포트로 전환하세요."
            ),
            action_label: format!("{alt} 포트로 자동 전환"),
            action_type: "switch_port".into(),
            action_url: None,
            suggested_port: Some(alt),
        });
    }

    diag.ready = diag.installed
        && diag.running
        && diag.magic_dns_enabled
        && diag.https_cert_enabled
        && !diag.dns_name.is_empty();

    diag
}

/// winget 으로 Tailscale 을 자동 설치한다.
pub async fn install_tailscale() -> anyhow::Result<String> {
    #[cfg(windows)]
    {
        let mut cmd = Command::new("winget");
        crate::winproc::hide_console_tokio(&mut cmd);
        cmd.args([
            "install",
            "--id",
            "Tailscale.Tailscale",
            "-e",
            "--accept-package-agreements",
            "--accept-source-agreements",
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);

        let child = cmd.spawn().map_err(|e| {
            anyhow::anyhow!("winget 실행 실패: {e}. https://tailscale.com/download/windows 에서 직접 설치하세요.")
        })?;
        let out = tokio::time::timeout(Duration::from_secs(120), child.wait_with_output())
            .await
            .map_err(|_| anyhow::anyhow!("Tailscale 설치 시간 초과 (120초)"))?
            .map_err(|e| anyhow::anyhow!("Tailscale 설치 오류: {e}"))?;

        if out.status.success() || find_tailscale().is_some() {
            return Ok("Tailscale 설치가 완료되었습니다! 이제 연결(로그인)을 진행하세요.".into());
        }
        let err = String::from_utf8_lossy(&out.stderr);
        let msg = String::from_utf8_lossy(&out.stdout);
        anyhow::bail!("winget 설치 실패: {} {}", err.trim(), msg.trim());
    }
    #[cfg(not(windows))]
    {
        anyhow::bail!("Windows 환경에서만 winget 자동 설치를 지원합니다.")
    }
}

/// `tailscale up` 을 실행해 로그인 URL을 얻거나 연결을 시도한다.
pub async fn run_tailscale_up(mcp_port: u16, funnel_port: u16) -> anyhow::Result<TailscaleDiag> {
    let exe = find_tailscale().ok_or_else(|| anyhow::anyhow!("Tailscale이 설치되어 있지 않습니다."))?;
    let f_port = normalize_funnel_port(funnel_port);
    let up_out = run_ts_quick(&exe, &["up", "--timeout=5s"], 8).await;
    let mut diag = diagnose(mcp_port, f_port).await;
    if diag.auth_url.is_empty() {
        if let Ok((_, stdout, stderr)) = up_out {
            let re = Regex::new(r"https://login\.tailscale\.com/\S+").unwrap();
            let combined = format!("{stdout}\n{stderr}");
            if let Some(m) = re.find(&combined) {
                let url = m.as_str().to_string();
                diag.auth_url = url.clone();
                if let Some(issue) = diag.issues.iter_mut().find(|i| i.code == "not_logged_in") {
                    issue.action_label = "Tailscale 로그인 페이지 열기".into();
                    issue.action_type = "open_url".into();
                    issue.action_url = Some(url);
                }
            }
        }
    }
    Ok(diag)
}

/// Tailscale Funnel 을 백그라운드로 활성화하고 공개 고정 HTTPS URL 을 반환한다.
/// - ACL/Funnel 미승인 시 Tailscale 이 출력하는 승인 URL (`https://login.tailscale.com/f/funnel?...`) 을
///   즉시 감지해 무한 대기를 방지하고 사용자에게 안내한다.
pub async fn enable_funnel(mcp_port: u16, funnel_port: u16) -> anyhow::Result<String> {
    let exe = find_tailscale().ok_or_else(|| anyhow::anyhow!("Tailscale이 설치되어 있지 않습니다. [MCP 서버] 설정에서 설치를 진행하세요."))?;
    let f_port = normalize_funnel_port(funnel_port);
    let diag = diagnose(mcp_port, f_port).await;
    if !diag.running {
        anyhow::bail!("Tailscale이 로그인/연결 상태가 아닙니다. [MCP 서버] 설정에서 Tailscale 연결을 먼저 완료하세요.");
    }
    if !diag.magic_dns_enabled || !diag.https_cert_enabled || diag.dns_name.is_empty() {
        anyhow::bail!(
            "Tailscale 관리자 콘솔(https://login.tailscale.com/admin/dns)에서 MagicDNS와 HTTPS Certificates를 먼저 활성화하세요."
        );
    }

    let port_arg = f_port.to_string();
    let target_arg = format!("http://127.0.0.1:{mcp_port}");

    let mut cmd = Command::new(&exe);
    crate::winproc::hide_console_tokio(&mut cmd);
    cmd.args(["funnel", "--bg", "--yes", "--https", &port_arg, &target_arg])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);

    let mut child = cmd
        .spawn()
        .map_err(|e| anyhow::anyhow!("tailscale funnel 실행 실패: {e}"))?;

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let captured = Arc::new(Mutex::new(Vec::<String>::new()));
    let approval_url = Arc::new(Mutex::new(Option::<String>::None));
    let url_re = Arc::new(Regex::new(r"https://login\.tailscale\.com/\S+").unwrap());

    let mut readers = Vec::new();
    for stream in [
        stdout.map(|s| Box::new(BufReader::new(s)) as Box<dyn tokio::io::AsyncBufRead + Unpin + Send>),
        stderr.map(|s| Box::new(BufReader::new(s)) as Box<dyn tokio::io::AsyncBufRead + Unpin + Send>),
    ] {
        let Some(reader) = stream else { continue };
        let cap = captured.clone();
        let app_u = approval_url.clone();
        let re = url_re.clone();
        readers.push(tokio::spawn(async move {
            let mut lines = reader.lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if let Some(m) = re.find(&line) {
                    *app_u.lock().await = Some(m.as_str().to_string());
                }
                cap.lock().await.push(line);
            }
        }));
    }

    // 최대 8초 대기하되, 승인 URL 이 감지되면 즉시 종료하고 안내 반환
    let mut exited_ok = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    loop {
        if let Some(url) = approval_url.lock().await.clone() {
            let _ = child.kill().await;
            anyhow::bail!(
                "Tailscale Funnel 기능 승인이 필요합니다. 다음 링크를 열어 승인한 뒤 다시 켜주세요: {url}"
            );
        }
        match child.try_wait() {
            Ok(Some(st)) => {
                exited_ok = st.success();
                break;
            }
            Ok(None) => {
                if tokio::time::Instant::now() >= deadline {
                    let _ = child.kill().await;
                    break;
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            Err(_) => break,
        }
    }

    for r in readers {
        let _ = tokio::time::timeout(Duration::from_millis(300), r).await;
    }

    if let Some(url) = approval_url.lock().await.clone() {
        anyhow::bail!(
            "Tailscale Funnel 기능 승인이 필요합니다. 다음 링크를 열어 승인한 뒤 다시 켜주세요: {url}"
        );
    }

    if !exited_ok {
        let out_text = captured.lock().await.join(" ");
        if out_text.is_empty() {
            anyhow::bail!("Tailscale Funnel 설정이 시간 초과되었습니다. Tailscale 앱 상태와 Funnel 권한을 확인하세요.");
        }
        anyhow::bail!("Tailscale Funnel 설정 실패: {}", out_text.trim());
    }

    Ok(build_funnel_url(&diag.dns_name, f_port))
}

/// 지정한 Funnel 포트를 안전하게 비활성화한다 (다른 포트의 Serve/Funnel 설정은 유지).
pub async fn disable_funnel(funnel_port: u16) {
    let Some(exe) = find_tailscale() else { return };
    let port_arg = normalize_funnel_port(funnel_port).to_string();
    let _ = run_ts_quick(&exe, &["funnel", "--bg", "--yes", "--https", &port_arg, "off"], 4).await;
}

/// 종료 경로 전용 동기 정리 — 런타임 안에서 `block_on` 하지 않고 지정한 Funnel 포트를 비활성화한다.
pub fn disable_funnel_blocking(funnel_port: u16) {
    let Some(exe) = find_tailscale() else { return };
    let port_arg = normalize_funnel_port(funnel_port).to_string();
    let mut cmd = std::process::Command::new(&exe);
    crate::winproc::hide_console(&mut cmd);
    cmd.args(["funnel", "--bg", "--yes", "--https", &port_arg, "off"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());

    let Ok(mut child) = cmd.spawn() else { return };
    let deadline = std::time::Instant::now() + Duration::from_secs(4);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(_) => break,
        }
    }
}
