//! NyangSub 내장 MCP 서버 매니저 + Tauri 커맨드 + 외부 서버 충돌 방어.
//! - 설정은 SQLite `settings` 테이블의 `mcp_config` 키(JSON)에 영구 저장한다.
//! - 개인 도메인/토큰/인증서 경로는 소스에 하드코딩하지 않는다 (AGENTS.md 보안 경계 준수).

pub mod cua;
pub mod http;
pub mod tailscale;
pub mod tools;
pub mod tunnel;

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::{broadcast, watch, Mutex, RwLock};

use crate::config::Paths;
use crate::db::Db;

use self::cua::CuaMcpBridge;
use self::http::{bind_listener, load_tls_config, random_hex, serve, ServerShared};
use self::tailscale::{
    diagnose as ts_diagnose, disable_funnel as ts_disable_funnel,
    disable_funnel_blocking as ts_disable_funnel_blocking, enable_funnel as ts_enable_funnel,
    install_tailscale as ts_install, normalize_funnel_port, run_tailscale_up as ts_up,
    TailscaleDiag,
};
use self::tools::tools_registry;
use self::tunnel::{ensure_cloudflared, find_cloudflared, start_quick_tunnel, TunnelHandle};

const CONFIG_KEY: &str = "mcp_config";

fn default_tailscale_port() -> u16 {
    8443
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct McpConfig {
    /// 마지막 ON/OFF 상태 (auto_start 와 함께 재실행 시 자동 복원 근거).
    pub enabled: bool,
    /// 앱 시작 시 MCP 서버 자동 시작.
    pub auto_start: bool,
    /// 창 닫기(X) 시 시스템 트레이로 숨겨 MCP 서버 유지.
    pub close_to_tray: bool,
    /// 접속 모드: "tunnel" (Cloudflare Quick Tunnel) | "tailscale" (Tailscale Funnel) | "https" (고정 HTTPS 직결) | "http" (로컬 전용).
    pub mode: String,
    /// HTTP/HTTPS 바인딩 포트 (기본 8780).
    pub port: u16,
    /// AI 도구가 작업할 기본 루트 디렉토리.
    pub workspace: String,
    /// Bearer / ?token= 보안 인증 토큰 (비우면 인증 없음).
    pub auth_token: String,
    /// 고정 HTTPS 모드용 도메인 (예: my-pc.example.com).
    pub custom_domain: String,
    /// 고정 HTTPS 모드용 SSL 인증서 경로 (.pem/.crt).
    pub cert_path: String,
    /// 고정 HTTPS 모드용 SSL 개인키 경로 (.pem/.key).
    pub key_path: String,
    /// CUA Driver GUI 제어 도구 통합 여부 (기본 false — 안전 우선).
    pub cua_enabled: bool,
    /// Tailscale Funnel 외부 공개 HTTPS 포트 (8443 또는 10000, 기본 8443).
    #[serde(default = "default_tailscale_port")]
    pub tailscale_port: u16,
}

impl Default for McpConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            auto_start: true,
            close_to_tray: true,
            mode: "tunnel".to_string(),
            port: 8780,
            workspace: default_workspace_dir(),
            auth_token: String::new(),
            custom_domain: String::new(),
            cert_path: String::new(),
            key_path: String::new(),
            cua_enabled: false,
            tailscale_port: 8443,
        }
    }
}

fn default_workspace_dir() -> String {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            // exe 가 프로젝트 하위 폴더(예: .../nyangsub/nyangsub.exe)에 있으면 상위 폴더를 우선 제안
            if let Some(parent) = dir.parent() {
                if parent.join(".git").exists() {
                    return parent.to_string_lossy().to_string();
                }
            }
            return dir.to_string_lossy().to_string();
        }
    }
    dirs::home_dir()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|| r"C:\".into())
}

#[derive(Debug, Clone, Serialize)]
pub struct PersonaToolEvent {
    pub kind: String, // "tool_start" | "tool_done" | "reply_written"
    pub session_id: Option<String>,
    pub message_id: Option<i64>,
    pub tool_name: String,
    pub preview: String,
    pub ok: bool,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct McpStatus {
    pub running: bool,
    pub external_owner: bool,
    pub scheme: String,
    pub port: u16,
    pub mode: String,
    pub tunnel_running: bool,
    pub tunnel_url: String,
    pub tailscale_funnel_running: bool,
    pub tailscale_funnel_url: String,
    pub public_mcp_url: String,
    pub public_sse_url: String,
    pub local_mcp_url: String,
    pub cua_enabled: bool,
    pub cua_available: bool,
    pub cua_tools_count: usize,
    pub base_tools_count: usize,
    pub tools_count: usize,
    pub cloudflared_available: bool,
    pub last_error: Option<String>,
}

struct RunningServer {
    shutdown_tx: watch::Sender<bool>,
    task: tokio::task::JoinHandle<()>,
    tunnel: Option<TunnelHandle>,
    scheme: String,
    port: u16,
    mode: String,
    tunnel_url: String,
    tailscale_funnel_port: Option<u16>,
    tailscale_funnel_url: String,
}

pub struct McpState {
    op_lock: Mutex<()>,
    runtime: Mutex<Option<RunningServer>>,
    cua: Arc<CuaMcpBridge>,
    logs: Arc<RwLock<VecDeque<String>>>,
    last_error: Mutex<Option<String>>,
    persona_tx: broadcast::Sender<PersonaToolEvent>,
}

impl Default for McpState {
    fn default() -> Self {
        let (persona_tx, _) = broadcast::channel(64);
        Self {
            op_lock: Mutex::new(()),
            runtime: Mutex::new(None),
            cua: Arc::new(CuaMcpBridge::default()),
            logs: Arc::new(RwLock::new(VecDeque::with_capacity(300))),
            last_error: Mutex::new(None),
            persona_tx,
        }
    }
}

impl McpState {
    pub fn subscribe_persona_events(&self) -> broadcast::Receiver<PersonaToolEvent> {
        self.persona_tx.subscribe()
    }

    pub async fn is_cua_enabled(&self) -> bool {
        self.cua.is_enabled().await
    }

    pub async fn push_log(&self, msg: impl Into<String>) {
        let entry = format!("[{}] {}", chrono::Local::now().format("%H:%M:%S"), msg.into());
        let mut g = self.logs.write().await;
        g.push_back(entry);
        while g.len() > 300 {
            g.pop_front();
        }
    }

    pub fn load_config(db: &Db) -> McpConfig {
        let mut cfg = db
            .get_setting(CONFIG_KEY)
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_str::<McpConfig>(&raw).ok())
            .unwrap_or_default();
        if cfg.workspace.trim().is_empty() {
            cfg.workspace = default_workspace_dir();
        }
        if cfg.port == 0 {
            cfg.port = 8780;
        }
        if !matches!(cfg.mode.as_str(), "tunnel" | "tailscale" | "https" | "http") {
            cfg.mode = "tunnel".to_string();
        }
        cfg.tailscale_port = normalize_funnel_port(cfg.tailscale_port);
        cfg
    }

    pub fn save_config(db: &Db, cfg: &McpConfig) -> anyhow::Result<()> {
        let raw = serde_json::to_string(cfg)?;
        db.set_setting(CONFIG_KEY, &raw)
    }

    /// 127.0.0.1:<port>/health 를 조회해 이미 살아있는 외부 mcpsrt 서버가 있는지 감지한다.
    pub async fn probe_external(port: u16) -> Option<String> {
        tokio::task::spawn_blocking(move || {
            for scheme in ["http", "https"] {
                let url = format!("{scheme}://127.0.0.1:{port}/health");
                let agent = ureq::AgentBuilder::new()
                    .timeout(Duration::from_millis(600))
                    .build();
                if let Ok(resp) = agent.get(&url).call() {
                    if let Ok(val) = resp.into_json::<serde_json::Value>() {
                        if matches!(
                            val.get("server").and_then(|v| v.as_str()),
                            Some("mcpsrt" | "srt-workspace-mcp")
                        ) {
                            return Some(scheme.to_string());
                        }
                    }
                }
            }
            None
        })
        .await
        .ok()
        .flatten()
    }

    pub async fn status(&self, db: &Db, paths: &Paths) -> McpStatus {
        let cfg = Self::load_config(db);
        let mut rt = self.runtime.lock().await;
        let mut internal_running = false;
        let mut scheme = "http".to_string();
        let mut port = cfg.port;
        let mut mode = cfg.mode.clone();
        let mut tunnel_running = false;
        let mut tunnel_url = String::new();
        let mut tailscale_funnel_running = false;
        let mut tailscale_funnel_url = String::new();

        if let Some(r) = rt.as_mut() {
            if r.task.is_finished() {
                *rt = None;
            } else {
                internal_running = true;
                scheme = r.scheme.clone();
                port = r.port;
                mode = r.mode.clone();
                if let Some(th) = r.tunnel.as_mut() {
                    tunnel_running = th.is_alive();
                    if tunnel_running {
                        tunnel_url = r.tunnel_url.clone();
                    }
                }
                if r.tailscale_funnel_port.is_some() && !r.tailscale_funnel_url.is_empty() {
                    tailscale_funnel_running = true;
                    tailscale_funnel_url = r.tailscale_funnel_url.clone();
                }
            }
        }
        drop(rt);

        let external_scheme = if !internal_running {
            Self::probe_external(cfg.port).await
        } else {
            None
        };
        let external_owner = external_scheme.is_some();
        if let Some(es) = external_scheme {
            scheme = es;
        }
        let running = internal_running || external_owner;

        let token_qs = if cfg.auth_token.trim().is_empty() {
            String::new()
        } else {
            format!("?token={}", cfg.auth_token.trim())
        };

        let base_public = if scheme == "https" && !cfg.custom_domain.trim().is_empty() {
            format!("https://{}:{port}", cfg.custom_domain.trim())
        } else if tailscale_funnel_running && !tailscale_funnel_url.is_empty() {
            tailscale_funnel_url.clone()
        } else if tunnel_running && !tunnel_url.is_empty() {
            tunnel_url.clone()
        } else {
            format!("{scheme}://localhost:{port}")
        };

        let public_mcp_url = if running {
            format!("{base_public}/mcp{token_qs}")
        } else {
            String::new()
        };
        let public_sse_url = if running {
            format!("{base_public}/sse{token_qs}")
        } else {
            String::new()
        };
        let local_mcp_url = format!("{scheme}://localhost:{port}/mcp{token_qs}");

        let cua_enabled = self.cua.is_enabled().await;
        let cua_tools_count = self.cua.tools_count().await;
        let base_tools_count = tools_registry().len();
        let tools_count = base_tools_count + cua_tools_count;

        McpStatus {
            running,
            external_owner,
            scheme,
            port,
            mode,
            tunnel_running,
            tunnel_url,
            tailscale_funnel_running,
            tailscale_funnel_url,
            public_mcp_url,
            public_sse_url,
            local_mcp_url,
            cua_enabled,
            cua_available: CuaMcpBridge::find_exe().is_some(),
            cua_tools_count,
            base_tools_count,
            tools_count,
            cloudflared_available: find_cloudflared(paths).is_some(),
            last_error: self.last_error.lock().await.clone(),
        }
    }

    pub async fn start(
        &self,
        db: &Db,
        paths: &Paths,
        app: Option<&AppHandle>,
    ) -> anyhow::Result<McpStatus> {
        let _op = self.op_lock.lock().await;
        self.start_locked(db, paths, app).await
    }

    async fn start_locked(
        &self,
        db: &Db,
        paths: &Paths,
        app: Option<&AppHandle>,
    ) -> anyhow::Result<McpStatus> {
        let res = self.start_inner(db, paths, app).await;
        if res.is_err() {
            if let Some(a) = app {
                let st = self.status(db, paths).await;
                let _ = a.emit("mcp-status", &st);
            }
        }
        res
    }

    async fn start_inner(
        &self,
        db: &Db,
        paths: &Paths,
        app: Option<&AppHandle>,
    ) -> anyhow::Result<McpStatus> {
        // 이미 내부에서 실행 중이면 재기동
        self.stop_internal(false).await;
        *self.last_error.lock().await = None;

        let mut cfg = Self::load_config(db);

        // 외부에서 이미 mcpsrt 가 같은 포트를 점유하고 있으면 충돌을 피하고 상태를 그대로 안내한다.
        if let Some(ext_scheme) = Self::probe_external(cfg.port).await {
            let msg = format!(
                "포트 {} 에 이미 외부 MCP 서버({ext_scheme})가 실행 중입니다. 포트를 바꾸거나 기존 서버를 종료하세요.",
                cfg.port
            );
            self.push_log(format!("⚠️ {msg}")).await;
            *self.last_error.lock().await = Some(msg.clone());
            anyhow::bail!(msg);
        }

        // 외부 노출(tunnel / tailscale / https)인데 토큰이 비어있으면 보안을 위해 자동 생성한다.
        if matches!(cfg.mode.as_str(), "tunnel" | "tailscale" | "https") && cfg.auth_token.trim().is_empty() {
            cfg.auth_token = random_hex(16);
            self.push_log("🔐 외부 접속 보안 토큰이 자동 발급되었습니다.").await;
        }

        // HTTPS 모드 TLS 설정 로드
        let mut use_https = false;
        let tls_cfg = if cfg.mode == "https" {
            let crt = PathBuf::from(cfg.cert_path.trim());
            let key = PathBuf::from(cfg.key_path.trim());
            if !crt.is_file() || !key.is_file() {
                let msg = "고정 HTTPS 모드에는 유효한 SSL 인증서(.pem/.crt)와 개인키(.key/.pem) 경로가 필요합니다.".to_string();
                *self.last_error.lock().await = Some(msg.clone());
                anyhow::bail!(msg);
            }
            match load_tls_config(&crt, &key) {
                Ok(c) => {
                    use_https = true;
                    Some(c)
                }
                Err(e) => {
                    *self.last_error.lock().await = Some(e.to_string());
                    return Err(e);
                }
            }
        } else {
            None
        };

        let listener = match bind_listener(cfg.port, cfg.mode == "https").await {
            Ok(l) => l,
            Err(e) => {
                *self.last_error.lock().await = Some(e.to_string());
                return Err(e);
            }
        };

        let shared = Arc::new(ServerShared::new(
            PathBuf::from(cfg.workspace.trim()),
            paths.clone(),
            cfg.auth_token.clone(),
            use_https,
            cfg.port,
            self.cua.clone(),
            self.logs.clone(),
            Some(db.clone()),
            app.cloned(),
            Some(self.persona_tx.clone()),
        ));

        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let task = tokio::spawn(serve(listener, shared.clone(), tls_cfg, shutdown_rx));

        // CUA 권한이 ON 으로 저장되어 있으면 백그라운드로 브리지 연결
        if cfg.cua_enabled {
            let cua = self.cua.clone();
            let logs = self.logs.clone();
            tokio::spawn(async move {
                let r = cua.set_enabled(true).await;
                let ok = r.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
                let msg = if ok {
                    format!(
                        "🤖 [CUA Bridge] 연결 완료 ({}개 GUI 도구 활성)",
                        r.get("tools_count").and_then(|v| v.as_u64()).unwrap_or(0)
                    )
                } else {
                    format!(
                        "⚠️ [CUA Bridge] 시작 실패: {}",
                        r.get("error").and_then(|v| v.as_str()).unwrap_or("확인 필요")
                    )
                };
                let mut g = logs.write().await;
                g.push_back(format!("[{}] {msg}", chrono::Local::now().format("%H:%M:%S")));
            });
        }

        // Cloudflare Quick Tunnel / Tailscale Funnel 모드 연결
        let mut tunnel_handle = None;
        let mut tunnel_url = String::new();
        let mut tailscale_funnel_port = None;
        let mut tailscale_funnel_url = String::new();
        if cfg.mode == "tunnel" {
            self.push_log(format!(
                "☁️ Cloudflare Quick Tunnel 연결 중... (대상: http://127.0.0.1:{})",
                cfg.port
            ))
            .await;
            let logs_for_tunnel = self.logs.clone();
            match start_quick_tunnel(
                paths,
                &format!("http://127.0.0.1:{}", cfg.port),
                move |line| {
                    let logs_c = logs_for_tunnel.clone();
                    tokio::spawn(async move {
                        let mut g = logs_c.write().await;
                        g.push_back(format!(
                            "[{}] {line}",
                            chrono::Local::now().format("%H:%M:%S")
                        ));
                        while g.len() > 300 {
                            g.pop_front();
                        }
                    });
                },
            )
            .await
            {
                Ok(th) => {
                    tunnel_url = th.url.clone();
                    self.push_log(format!("🚇 Cloudflare Tunnel 연결 완료: {tunnel_url}"))
                        .await;
                    tunnel_handle = Some(th);
                }
                Err(e) => {
                    let _ = shutdown_tx.send(true);
                    task.abort();
                    let msg = format!("Cloudflare Tunnel 시작 실패: {e}");
                    self.push_log(format!("❌ {msg}")).await;
                    *self.last_error.lock().await = Some(msg.clone());
                    anyhow::bail!(msg);
                }
            }
        } else if cfg.mode == "tailscale" {
            let f_port = normalize_funnel_port(cfg.tailscale_port);
            self.push_log(format!(
                "🔗 Tailscale Funnel 연결 중... (외부 포트 {f_port} → http://127.0.0.1:{})",
                cfg.port
            ))
            .await;
            match ts_enable_funnel(cfg.port, f_port).await {
                Ok(url) => {
                    tailscale_funnel_port = Some(f_port);
                    tailscale_funnel_url = url.clone();
                    self.push_log(format!("🔗 Tailscale Funnel 고정 주소 연결 완료: {url}"))
                        .await;
                }
                Err(e) => {
                    let _ = shutdown_tx.send(true);
                    task.abort();
                    let msg = format!("Tailscale Funnel 시작 실패: {e}");
                    self.push_log(format!("❌ {msg}")).await;
                    *self.last_error.lock().await = Some(msg.clone());
                    anyhow::bail!(msg);
                }
            }
        }

        let scheme = if use_https { "https" } else { "http" }.to_string();
        self.push_log(format!(
            "🚀 [mcpsrt] 내장 MCP 서버 가동 ({} / 포트 {} / 모드: {})",
            scheme.to_uppercase(),
            cfg.port,
            cfg.mode
        ))
        .await;

        *self.runtime.lock().await = Some(RunningServer {
            shutdown_tx,
            task,
            tunnel: tunnel_handle,
            scheme,
            port: cfg.port,
            mode: cfg.mode.clone(),
            tunnel_url,
            tailscale_funnel_port,
            tailscale_funnel_url,
        });

        cfg.enabled = true;
        let _ = Self::save_config(db, &cfg);

        let st = self.status(db, paths).await;
        if let Some(a) = app {
            let _ = a.emit("mcp-status", &st);
        }
        Ok(st)
    }

    async fn stop_internal(&self, persist_off: bool) {
        if let Some(mut r) = self.runtime.lock().await.take() {
            let _ = r.shutdown_tx.send(true);
            if let Some(th) = r.tunnel {
                th.stop().await;
            }
            if let Some(fp) = r.tailscale_funnel_port {
                ts_disable_funnel(fp).await;
            }
            if tokio::time::timeout(Duration::from_secs(2), &mut r.task).await.is_err() {
                r.task.abort();
                tokio::time::sleep(Duration::from_millis(80)).await;
            }
            self.push_log("🛑 내장 MCP 서버 및 터널을 중지했습니다.").await;
        }
        if self.cua.is_enabled().await {
            let _ = self.cua.set_enabled(false).await;
        }
        let _ = persist_off;
    }

    pub async fn stop(&self, db: &Db, paths: &Paths, app: Option<&AppHandle>) -> McpStatus {
        let _op = self.op_lock.lock().await;
        self.stop_locked(db, paths, app).await
    }

    async fn stop_locked(&self, db: &Db, paths: &Paths, app: Option<&AppHandle>) -> McpStatus {
        self.stop_internal(true).await;
        let mut cfg = Self::load_config(db);
        cfg.enabled = false;
        let _ = Self::save_config(db, &cfg);
        let st = self.status(db, paths).await;
        if let Some(a) = app {
            let _ = a.emit("mcp-status", &st);
        }
        st
    }

    pub async fn toggle(
        &self,
        db: &Db,
        paths: &Paths,
        app: Option<&AppHandle>,
    ) -> anyhow::Result<McpStatus> {
        let _op = self.op_lock.lock().await;
        if self.is_running_internal().await {
            Ok(self.stop_locked(db, paths, app).await)
        } else {
            self.start_locked(db, paths, app).await
        }
    }

    /// 종료 경로 전용 동기 정리 — 런타임 안에서 `block_on` 하지 않는다.
    /// watch 종료 신호는 동기 전송하고, 터널 자식 프로세스는 taskkill 로 즉시 회수한다.
    pub fn shutdown_blocking(&self) {
        let mut guard = None;
        for _ in 0..20 {
            match self.runtime.try_lock() {
                Ok(g) => {
                    guard = Some(g);
                    break;
                }
                Err(_) => std::thread::sleep(Duration::from_millis(50)),
            }
        }
        let Some(mut guard) = guard else { return };
        if let Some(mut r) = guard.take() {
            let _ = r.shutdown_tx.send(true);
            if let Some(mut th) = r.tunnel.take() {
                th.kill_blocking();
            }
            if let Some(fp) = r.tailscale_funnel_port.take() {
                ts_disable_funnel_blocking(fp);
            }
        }
    }

    /// 비동기 없이 즉시 조회 가능한 실행 상태 (락이 바쁘면 None).
    pub fn is_running_quick(&self) -> Option<bool> {
        match self.runtime.try_lock() {
            Ok(mut g) => Some(match g.as_mut() {
                Some(r) => !r.task.is_finished(),
                None => false,
            }),
            Err(_) => None,
        }
    }

    pub async fn is_running_internal(&self) -> bool {
        let mut g = self.runtime.lock().await;
        if let Some(r) = g.as_mut() {
            if r.task.is_finished() {
                *g = None;
                return false;
            }
            return true;
        }
        false
    }
}

/// 앱 시작 시 마지막 상태(`cfg.enabled == true`)를 기억해 MCP 서버를 자동 복원한다.
/// 비정상 종료 직후 포트/터널이 아직 정리 중일 수 있어 최대 2회 재시도한다.
pub fn spawn_autostart(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let db = app.state::<Db>();
        let paths = app.state::<Paths>();
        let mcp = app.state::<McpState>();
        let cfg = McpState::load_config(&db);
        if !cfg.enabled {
            return;
        }
        for attempt in 0..3 {
            if mcp.is_running_internal().await {
                return;
            }
            if mcp.start(&db, &paths, Some(&app)).await.is_ok() {
                return;
            }
            if attempt < 2 {
                tokio::time::sleep(Duration::from_millis(1500 * (attempt + 1) as u64)).await;
            }
        }
    });
}

// ── Tauri 커맨드 ───────────────────────────────────────────────────

#[tauri::command]
pub fn mcp_get_config(db: State<'_, Db>) -> McpConfig {
    McpState::load_config(&db)
}

#[tauri::command]
pub async fn mcp_save_config(
    mut cfg: McpConfig,
    db: State<'_, Db>,
    paths: State<'_, Paths>,
    mcp: State<'_, McpState>,
    app: AppHandle,
) -> Result<McpStatus, String> {
    if cfg.port == 0 {
        cfg.port = 8780;
    }
    cfg.tailscale_port = normalize_funnel_port(cfg.tailscale_port);
    if cfg.workspace.trim().is_empty() {
        cfg.workspace = default_workspace_dir();
    }
    // 실행 중 상태를 보존 (설정 저장 자체로 서버를 끄지 않음)
    let was_running = mcp.is_running_internal().await;
    let prev = McpState::load_config(&db);
    cfg.enabled = prev.enabled;
    McpState::save_config(&db, &cfg).map_err(|e| e.to_string())?;

    // 실행 중이면 변경된 포트/모드/도메인/토큰/작업경로를 반영하기 위해 재시작
    if was_running {
        match mcp.start(&db, &paths, Some(&app)).await {
            Ok(st) => Ok(st),
            Err(e) => {
                // [수정] 새 설정 적용 실패 → 이전 설정으로 롤백하고 원래 서버 상태 복구 시도
                let _ = McpState::save_config(&db, &prev);
                let _ = mcp.start(&db, &paths, Some(&app)).await;
                Err(format!("새 설정 적용 실패 — 이전 설정으로 복원했습니다: {e}"))
            }
        }
    } else {
        Ok(mcp.status(&db, &paths).await)
    }
}

#[tauri::command]
pub async fn mcp_status(
    db: State<'_, Db>,
    paths: State<'_, Paths>,
    mcp: State<'_, McpState>,
) -> Result<McpStatus, String> {
    Ok(mcp.status(&db, &paths).await)
}

#[tauri::command]
pub async fn mcp_toggle(
    db: State<'_, Db>,
    paths: State<'_, Paths>,
    mcp: State<'_, McpState>,
    app: AppHandle,
) -> Result<McpStatus, String> {
    mcp.toggle(&db, &paths, Some(&app))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn mcp_start(
    db: State<'_, Db>,
    paths: State<'_, Paths>,
    mcp: State<'_, McpState>,
    app: AppHandle,
) -> Result<McpStatus, String> {
    mcp.start(&db, &paths, Some(&app))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn mcp_stop(
    db: State<'_, Db>,
    paths: State<'_, Paths>,
    mcp: State<'_, McpState>,
    app: AppHandle,
) -> Result<McpStatus, String> {
    Ok(mcp.stop(&db, &paths, Some(&app)).await)
}

#[tauri::command]
pub async fn mcp_regenerate_token(
    clear: Option<bool>,
    db: State<'_, Db>,
    paths: State<'_, Paths>,
    mcp: State<'_, McpState>,
    app: AppHandle,
) -> Result<String, String> {
    let mut cfg = McpState::load_config(&db);
    let new_tok = if clear.unwrap_or(false) {
        String::new()
    } else {
        random_hex(16)
    };
    cfg.auth_token = new_tok.clone();
    McpState::save_config(&db, &cfg).map_err(|e| e.to_string())?;
    if mcp.is_running_internal().await {
        let _ = mcp.start(&db, &paths, Some(&app)).await;
    }
    Ok(new_tok)
}

#[tauri::command]
pub async fn mcp_toggle_cua(
    enabled: bool,
    db: State<'_, Db>,
    paths: State<'_, Paths>,
    mcp: State<'_, McpState>,
    app: AppHandle,
) -> Result<McpStatus, String> {
    let mut cfg = McpState::load_config(&db);
    cfg.cua_enabled = enabled;
    McpState::save_config(&db, &cfg).map_err(|e| e.to_string())?;

    if mcp.is_running_internal().await {
        let res = mcp.cua.set_enabled(enabled).await;
        if !res.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
            cfg.cua_enabled = !enabled;
            let _ = McpState::save_config(&db, &cfg);
            let err_msg = res
                .get("error")
                .and_then(|v| v.as_str())
                .unwrap_or("CUA Driver 전환 실패")
                .to_string();
            return Err(err_msg);
        }
        mcp.push_log(if enabled {
            format!(
                "🤖 CUA GUI 제어 권한 ON ({}개 도구 활성)",
                res.get("tools_count").and_then(|v| v.as_u64()).unwrap_or(0)
            )
        } else {
            "🔒 CUA GUI 제어 권한 OFF (권한 회수 완료)".into()
        })
        .await;
    }
    let st = mcp.status(&db, &paths).await;
    let _ = app.emit("mcp-status", &st);
    Ok(st)
}

#[tauri::command]
pub async fn mcp_logs(mcp: State<'_, McpState>) -> Result<Vec<String>, String> {
    Ok(mcp.logs.read().await.iter().cloned().collect())
}

#[tauri::command]
pub async fn mcp_clear_logs(mcp: State<'_, McpState>) -> Result<(), String> {
    mcp.logs.write().await.clear();
    Ok(())
}

#[tauri::command]
pub async fn mcp_ensure_cloudflared(paths: State<'_, Paths>) -> Result<String, String> {
    let p = paths.inner().clone();
    let res = tokio::task::spawn_blocking(move || ensure_cloudflared(&p))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    Ok(res.to_string_lossy().to_string())
}

/// 고정 HTTPS 모드용 Windows 방화벽 인바운드 규칙 등록 (필요 시 UAC 1회 승격).
#[tauri::command]
pub async fn mcp_add_firewall_rule(port: u16) -> Result<String, String> {
    #[cfg(windows)]
    {
        let rule_name = format!("NyangSub MCP Server ({port})");
        let ps = format!(
            "$args = 'advfirewall firewall add rule name=\"{rule_name}\" dir=in action=allow protocol=TCP localport={port}'; \
             $chk = netsh advfirewall firewall show rule name=\"{rule_name}\" 2>$null; \
             if ($LASTEXITCODE -eq 0) {{ 'already_exists'; exit 0 }}; \
             Start-Process netsh -ArgumentList $args -Verb RunAs -Wait -WindowStyle Hidden; \
             'added'"
        );
        let mut cmd = tokio::process::Command::new("powershell.exe");
        crate::winproc::hide_console_tokio(&mut cmd);
        let out = cmd
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &ps])
            .output()
            .await
            .map_err(|e| e.to_string())?;
        let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if text.contains("already_exists") {
            return Ok(format!("방화벽 TCP {port} 규칙이 이미 등록되어 있습니다."));
        }
        return Ok(format!("Windows 방화벽 TCP {port} 인바운드 허용을 요청했습니다."));
    }
    #[cfg(not(windows))]
    {
        let _ = port;
        Err("Windows 전용 기능입니다.".into())
    }
}

/// 도메인에 맞는 로컬 SSL 인증서/키 쌍을 작업폴더 `certs/acme` 등에서 자동 탐색한다.
#[tauri::command]
pub fn mcp_auto_detect_cert(
    domain: String,
    workspace: String,
) -> Option<(String, String)> {
    let dom = domain.trim().to_ascii_lowercase();
    let ws = PathBuf::from(workspace.trim());
    let mut roots = Vec::new();
    if !dom.is_empty() {
        let parts: Vec<&str> = dom.split('.').filter(|p| !p.is_empty()).collect();
        if parts.len() >= 2 {
            roots.push(parts[parts.len() - 2..].join("_"));
        }
        roots.push(parts.join("_"));
    }
    let acme_dir = ws.join("certs").join("acme");
    let mut cands: Vec<(PathBuf, PathBuf)> = Vec::new();
    for r in &roots {
        cands.push((
            acme_dir.join(format!("acme_{r}-chain.pem")),
            acme_dir.join(format!("acme_{r}-key.pem")),
        ));
        cands.push((
            acme_dir.join(format!("acme_{r}.crt")),
            acme_dir.join(format!("acme_{r}.key")),
        ));
    }
    // acme_sync/ssl 폴더도 탐색 (와일드카드/도메인 인증서)
    let sync_ssl = ws.join("acme_sync").join("ssl");
    if !dom.is_empty() && sync_ssl.is_dir() {
        cands.push((
            sync_ssl.join(format!("{dom}.fullchain.cer")),
            sync_ssl.join(format!("{dom}.key")),
        ));
        for r in &roots {
            cands.push((
                sync_ssl.join(format!("wildcard_{r}.fullchain.cer")),
                sync_ssl.join(format!("wildcard_{r}.key")),
            ));
        }
    }
    for (c, k) in cands {
        if c.is_file() && k.is_file() {
            return Some((
                c.to_string_lossy().to_string(),
                k.to_string_lossy().to_string(),
            ));
        }
    }
    let _ = Path::new(&workspace);
    None
}

/// Tailscale Funnel 설치·로그인·MagicDNS·HTTPS·포트 충돌 진단.
#[tauri::command]
pub async fn mcp_tailscale_diagnose(
    mcp_port: u16,
    funnel_port: u16,
) -> Result<TailscaleDiag, String> {
    let f_port = if matches!(funnel_port, 8443 | 10000) {
        funnel_port
    } else {
        8443
    };
    Ok(ts_diagnose(mcp_port, f_port).await)
}

/// winget 으로 Tailscale 자동 설치.
#[tauri::command]
pub async fn mcp_tailscale_install() -> Result<String, String> {
    ts_install().await.map_err(|e| e.to_string())
}

/// `tailscale up` 을 실행해 로그인 또는 연결 시도 후 최신 진단 결과 반환.
#[tauri::command]
pub async fn mcp_tailscale_up(
    mcp_port: u16,
    funnel_port: u16,
) -> Result<TailscaleDiag, String> {
    let f_port = if matches!(funnel_port, 8443 | 10000) {
        funnel_port
    } else {
        8443
    };
    ts_up(mcp_port, f_port).await.map_err(|e| e.to_string())
}

#[derive(Debug, Clone, Serialize)]
pub struct CuaDriverInfo {
    pub installed: bool,
    pub path: String,
}

/// CUA Driver (`cua-driver.exe`) 설치 여부 및 경로 조회.
#[tauri::command]
pub fn mcp_cua_status() -> CuaDriverInfo {
    match CuaMcpBridge::find_exe() {
        Some(p) => CuaDriverInfo {
            installed: true,
            path: p.to_string_lossy().to_string(),
        },
        None => CuaDriverInfo {
            installed: false,
            path: String::new(),
        },
    }
}

/// 공식 설치 스크립트로 CUA Driver (`cua-driver.exe`) 자동 설치.
#[tauri::command]
pub async fn mcp_install_cua_driver(
    mcp: State<'_, McpState>,
    db: State<'_, Db>,
    paths: State<'_, Paths>,
    app: AppHandle,
) -> Result<CuaDriverInfo, String> {
    mcp.push_log("🤖 CUA 드라이버(cua-driver.exe) 자동 설치를 시작합니다...")
        .await;
    match cua::install_cua_driver().await {
        Ok(p) => {
            let path = p.to_string_lossy().to_string();
            mcp.push_log(format!("✅ CUA 드라이버 설치 완료: {path}"))
                .await;
            let st = mcp.status(&db, &paths).await;
            let _ = app.emit("mcp-status", &st);
            Ok(CuaDriverInfo {
                installed: true,
                path,
            })
        }
        Err(e) => {
            let msg = e.to_string();
            mcp.push_log(format!("❌ CUA 드라이버 설치 실패: {msg}"))
                .await;
            Err(msg)
        }
    }
}

/// 페르소나 채팅/UI에서 안전 로컬 PC 도구를 즉시(0ms 네트워크 왕복) 실행한다.
#[tauri::command]
pub async fn mcp_run_pc_tool(
    tool_name: String,
    args: serde_json::Value,
    db: State<'_, Db>,
    paths: State<'_, Paths>,
    app: AppHandle,
) -> Result<serde_json::Value, String> {
    let allowed = matches!(
        tool_name.as_str(),
        "pc_get_active_context"
            | "pc_capture_screen"
            | "pc_system_info"
            | "pc_media_control"
            | "pc_open"
            | "pc_clipboard"
            | "pc_notify"
            | "nyangsub_control"
            | "persona_memory_save"
            | "persona_memory_list"
            | "pc_make_pptx"
            | "web_fetch"
            | "pc_window_process"
            | "pc_file_ops"
            | "media_toolkit"
            | "pc_make_report"
    );
    if !allowed {
        return Err(format!("UI 직접 실행이 허용되지 않은 도구입니다: {tool_name}"));
    }
    let cfg = McpState::load_config(&db);
    let ws = PathBuf::from(cfg.workspace.trim());
    Ok(tools::execute_tool(&tool_name, &args, &ws, &paths, Some(&db), Some(&app)).await)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_config_and_status_tailscale_fields() {
        let cfg = McpConfig::default();
        assert_eq!(cfg.tailscale_port, 8443);

        let st = McpStatus {
            running: true,
            external_owner: false,
            scheme: "http".into(),
            port: 8780,
            mode: "tailscale".into(),
            tunnel_running: false,
            tunnel_url: String::new(),
            tailscale_funnel_running: true,
            tailscale_funnel_url: "https://pc.tail123.ts.net:8443".into(),
            public_mcp_url: "https://pc.tail123.ts.net:8443/mcp".into(),
            public_sse_url: "https://pc.tail123.ts.net:8443/sse".into(),
            local_mcp_url: "http://127.0.0.1:8780/mcp".into(),
            cua_enabled: false,
            cua_available: false,
            cua_tools_count: 0,
            base_tools_count: 25,
            tools_count: 25,
            cloudflared_available: false,
            last_error: None,
        };
        let v = serde_json::to_value(&st).unwrap();
        assert_eq!(v["mode"], "tailscale");
        assert_eq!(v["tailscale_funnel_running"], true);
        assert_eq!(v["tailscale_funnel_url"], "https://pc.tail123.ts.net:8443");
    }
}
