//! Rust 네이티브 MCP HTTP/HTTPS 서버 (Axum + Tokio-Rustls).
//! - Streamable HTTP (POST /mcp) + 레거시 SSE (GET /sse + POST /messages)
//! - OAuth 2.1 + PKCE + Dynamic Client Registration (Google Gemini Spark / Tasks 맞춤 앱 100% 호환)
//! - Bearer / X-API-Key / ?token= 인증 + CUA 런타임 제어 (/cua/toggle, /cua/call)

use std::collections::{HashMap, VecDeque};
use std::convert::Infallible;
use std::fs::File;
use std::io::BufReader;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::extract::{Query, State};
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, Method, Request, StatusCode};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{any, get, post};
use axum::{Json, Router};
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine as _;
use chrono::Local;
use futures_util::stream::Stream;
use hmac::{Hmac, Mac};
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder as ConnBuilder;
use hyper_util::service::TowerToHyperService;
use rand::RngCore;
use rustls::ServerConfig;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::net::TcpListener;
use tokio::sync::{broadcast, mpsc, watch, Mutex, RwLock};
use tokio::task::JoinSet;
use tokio_rustls::TlsAcceptor;
use tauri::AppHandle;
use uuid::Uuid;

use crate::config::Paths;
use crate::db::Db;

use super::cua::CuaMcpBridge;
use super::tools::{
    execute_tool, is_base_tool, tools_registry, PROTOCOL_VERSION, SERVER_NAME, SERVER_VERSION,
};
use super::PersonaToolEvent;

type HmacSha256 = Hmac<Sha256>;

struct OAuthCode {
    client_id: String,
    code_challenge: String,
    code_challenge_method: String,
    expires_at: u64,
}

pub struct ServerShared {
    pub workspace: PathBuf,
    pub paths: Paths,
    pub auth_token: String,
    pub use_https: bool,
    pub port: u16,
    pub oauth_fallback_secret: String,
    pub cua: Arc<CuaMcpBridge>,
    pub logs: Arc<RwLock<VecDeque<String>>>,
    pub db: Option<Db>,
    pub app: Option<AppHandle>,
    pub persona_tx: Option<broadcast::Sender<PersonaToolEvent>>,
    sse_clients: Mutex<HashMap<String, mpsc::UnboundedSender<Value>>>,
    oauth_codes: Mutex<HashMap<String, OAuthCode>>,
}

impl ServerShared {
    pub fn new(
        workspace: PathBuf,
        paths: Paths,
        auth_token: String,
        use_https: bool,
        port: u16,
        cua: Arc<CuaMcpBridge>,
        logs: Arc<RwLock<VecDeque<String>>>,
        db: Option<Db>,
        app: Option<AppHandle>,
        persona_tx: Option<broadcast::Sender<PersonaToolEvent>>,
    ) -> Self {
        Self {
            workspace,
            paths,
            auth_token,
            use_https,
            port,
            oauth_fallback_secret: random_hex(32),
            cua,
            logs,
            db,
            app,
            persona_tx,
            sse_clients: Mutex::new(HashMap::new()),
            oauth_codes: Mutex::new(HashMap::new()),
        }
    }

    pub async fn log(&self, msg: impl Into<String>) {
        let entry = format!("[{}] {}", Local::now().format("%H:%M:%S"), msg.into());
        let mut g = self.logs.write().await;
        g.push_back(entry);
        while g.len() > 300 {
            g.pop_front();
        }
    }

    fn oauth_secret_bytes(&self) -> [u8; 32] {
        let key = if self.auth_token.trim().is_empty() {
            self.oauth_fallback_secret.as_str()
        } else {
            self.auth_token.trim()
        };
        let mut hasher = Sha256::new();
        hasher.update(format!("mcpsrt-oauth:{key}").as_bytes());
        let out = hasher.finalize();
        let mut arr = [0u8; 32];
        arr.copy_from_slice(&out);
        arr
    }

    fn issue_oauth_token(&self, kind: &str, client_id: &str) -> String {
        let now = now_unix();
        let payload = format!("{kind}:{client_id}:{now}:{}", random_hex(8));
        let b64 = URL_SAFE_NO_PAD.encode(payload.as_bytes());
        let sig = self.sign_hex(&b64);
        format!("srt_{kind}_{b64}.{sig}")
    }

    fn verify_oauth_token(&self, token: &str, expected_kind: &str) -> bool {
        let prefix = format!("srt_{expected_kind}_");
        let Some(rest) = token.strip_prefix(&prefix) else {
            return false;
        };
        let Some((body, sig)) = rest.rsplit_once('.') else {
            return false;
        };
        let expected = self.sign_hex(body);
        ct_eq(sig.as_bytes(), expected.as_bytes())
    }

    fn sign_hex(&self, data: &str) -> String {
        let secret = self.oauth_secret_bytes();
        let mut mac = HmacSha256::new_from_slice(&secret).expect("hmac key");
        mac.update(data.as_bytes());
        let bytes = mac.finalize().into_bytes();
        let full = hex_encode(&bytes);
        full[..24.min(full.len())].to_string()
    }

    fn check_auth(&self, headers: &HeaderMap, query: &HashMap<String, String>) -> bool {
        let expected = self.auth_token.trim();
        if expected.is_empty() {
            return true;
        }
        if let Some(auth) = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) {
            let trimmed = auth.trim();
            let cand = trimmed
                .strip_prefix("Bearer ")
                .or_else(|| trimmed.strip_prefix("bearer "))
                .map(str::trim)
                .unwrap_or(trimmed);
            if ct_eq(cand.as_bytes(), expected.as_bytes()) || self.verify_oauth_token(cand, "at") {
                return true;
            }
        }
        if let Some(key) = headers.get("x-api-key").and_then(|v| v.to_str().ok()) {
            let k = key.trim();
            if ct_eq(k.as_bytes(), expected.as_bytes()) || self.verify_oauth_token(k, "at") {
                return true;
            }
        }
        if let Some(qtok) = query
            .get("token")
            .or_else(|| query.get("api_key"))
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
        {
            if ct_eq(qtok.as_bytes(), expected.as_bytes()) || self.verify_oauth_token(qtok, "at") {
                return true;
            }
        }
        false
    }

    fn base_url(&self, headers: &HeaderMap) -> String {
        let host = headers
            .get(header::HOST)
            .and_then(|v| v.to_str().ok())
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("localhost:{}", self.port));
        let fwd_proto = headers
            .get("x-forwarded-proto")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        let proto = if self.use_https
            || fwd_proto.eq_ignore_ascii_case("https")
            || host.contains("trycloudflare")
            || host.contains(".ts.net")
        {
            "https"
        } else {
            "http"
        };
        format!("{proto}://{host}")
    }

    fn www_auth_value(&self, headers: &HeaderMap) -> String {
        let base = self.base_url(headers);
        format!("Bearer resource_metadata=\"{base}/.well-known/oauth-protected-resource/mcp\"")
    }
}

pub fn random_hex(num_bytes: usize) -> String {
    let mut buf = vec![0u8; num_bytes];
    rand::thread_rng().fill_bytes(&mut buf);
    hex_encode(&buf)
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn parse_urlencoded(body: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for pair in body.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        map.insert(percent_decode(k), percent_decode(v));
    }
    map
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let (Some(h), Some(l)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                    out.push((h << 4) | l);
                    i += 3;
                } else {
                    out.push(bytes[i]);
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(&mut out, "%{b:02X}");
        }
    }
    out
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// TLS 인증서/개인키(PEM)를 읽어 `rustls::ServerConfig` 를 구성한다.
pub fn load_tls_config(cert_path: &Path, key_path: &Path) -> anyhow::Result<Arc<ServerConfig>> {
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();

    let cert_file = File::open(cert_path)
        .map_err(|e| anyhow::anyhow!("인증서 파일 열기 실패 ({}): {e}", cert_path.display()))?;
    let mut cert_reader = BufReader::new(cert_file);
    let certs: Vec<_> = rustls_pemfile::certs(&mut cert_reader)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| anyhow::anyhow!("인증서 PEM 파싱 실패: {e}"))?;
    if certs.is_empty() {
        anyhow::bail!("인증서 파일에 유효한 PEM 인증서가 없습니다: {}", cert_path.display());
    }

    let key_file = File::open(key_path)
        .map_err(|e| anyhow::anyhow!("개인키 파일 열기 실패 ({}): {e}", key_path.display()))?;
    let mut key_reader = BufReader::new(key_file);
    let key = rustls_pemfile::private_key(&mut key_reader)
        .map_err(|e| anyhow::anyhow!("개인키 PEM 파싱 실패: {e}"))?
        .ok_or_else(|| anyhow::anyhow!("개인키 파일에서 키를 찾을 수 없습니다: {}", key_path.display()))?;

    let mut cfg = ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|e| anyhow::anyhow!("TLS 설정 구성 실패: {e}"))?;
    cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Arc::new(cfg))
}

/// CORS 헤더를 MCP 프로토콜/OAuth 엔드포인트에 부착한다 (관리용 `/cua/*` 및 대시보드는 제외).
async fn cors_middleware(req: Request<Body>, next: Next) -> Response {
    let path = req.uri().path().to_string();
    let allow_cors = !path.starts_with("/cua/")
        && path != "/index.html"
        && !(req.method() == Method::GET && path == "/");
    let mut resp = if req.method() == Method::OPTIONS {
        StatusCode::OK.into_response()
    } else {
        next.run(req).await
    };
    if allow_cors {
        let h = resp.headers_mut();
        h.insert(
            header::ACCESS_CONTROL_ALLOW_ORIGIN,
            HeaderValue::from_static("*"),
        );
        h.insert(
            header::ACCESS_CONTROL_ALLOW_METHODS,
            HeaderValue::from_static("GET, POST, OPTIONS, HEAD, PUT, DELETE"),
        );
        h.insert(
            header::ACCESS_CONTROL_ALLOW_HEADERS,
            HeaderValue::from_static("*"),
        );
        h.insert(
            header::ACCESS_CONTROL_EXPOSE_HEADERS,
            HeaderValue::from_static("*, Mcp-Session-Id"),
        );
    }
    resp
}

pub fn build_router(state: Arc<ServerShared>) -> Router {
    Router::new()
        .route("/health", get(handle_health))
        .route(
            "/.well-known/oauth-protected-resource",
            get(handle_well_known_resource),
        )
        .route(
            "/.well-known/oauth-protected-resource/*rest",
            get(handle_well_known_resource),
        )
        .route(
            "/.well-known/oauth-authorization-server",
            get(handle_well_known_auth),
        )
        .route(
            "/.well-known/oauth-authorization-server/*rest",
            get(handle_well_known_auth),
        )
        .route(
            "/.well-known/openid-configuration",
            get(handle_well_known_auth),
        )
        .route("/oauth/register", post(handle_oauth_register))
        .route(
            "/oauth/authorize",
            get(handle_oauth_authorize_get).post(handle_oauth_authorize_post),
        )
        .route("/oauth/token", post(handle_oauth_token))
        .route("/cua/toggle", post(handle_cua_toggle))
        .route("/cua/call", post(handle_cua_call))
        .route("/sse", get(handle_sse).post(handle_mcp_post))
        .route("/messages", post(handle_messages))
        .route("/mcp", post(handle_mcp_post).get(handle_mcp_get))
        .route("/", get(handle_dashboard).post(handle_mcp_post))
        .route("/index.html", get(handle_dashboard))
        .fallback(any(handle_fallback))
        .layer(middleware::from_fn(cors_middleware))
        .with_state(state)
}

/// HTTP 또는 HTTPS 서버를 기동하고 `shutdown_rx` 신호가 오면 정상 종료한다.
/// 종료 시 열려 있던 모든 연결(SSE 세션 포함)을 강제 회수한다.
pub async fn serve(
    listener: TcpListener,
    state: Arc<ServerShared>,
    tls_config: Option<Arc<ServerConfig>>,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    let app = build_router(state.clone());
    let tls_acceptor = tls_config.map(TlsAcceptor::from);
    let mut conns: JoinSet<()> = JoinSet::new();

    loop {
        tokio::select! {
            changed = shutdown_rx.changed() => {
                match changed {
                    Ok(()) if *shutdown_rx.borrow() => break,
                    Ok(()) => {}
                    Err(_) => break, // sender 드롭 = 종료 신호
                }
            }
            accepted = listener.accept() => {
                let Ok((stream, _addr)) = accepted else {
                    continue;
                };
                let service = TowerToHyperService::new(app.clone());
                let acceptor = tls_acceptor.clone();
                conns.spawn(async move {
                    if let Some(acc) = acceptor {
                        let Ok(Ok(tls_stream)) = tokio::time::timeout(
                            Duration::from_secs(10),
                            acc.accept(stream),
                        ).await else {
                            return;
                        };
                        let io = TokioIo::new(tls_stream);
                        let _ = ConnBuilder::new(TokioExecutor::new())
                            .serve_connection(io, service)
                            .await;
                    } else {
                        let io = TokioIo::new(stream);
                        let _ = ConnBuilder::new(TokioExecutor::new())
                            .serve_connection(io, service)
                            .await;
                    }
                });
                // 완료된 연결 태스크 회수 (장기 실행 시 누적 방지)
                while conns.try_join_next().is_some() {}
            }
        }
    }
    // MCP OFF → 기존 SSE/HTTP 세션까지 전부 종료 (도구 차단이 실제로 유지되도록)
    conns.shutdown().await;
}

pub async fn bind_listener(port: u16, bind_all: bool) -> anyhow::Result<TcpListener> {
    // 기본은 로컬호스트 전용(LAN 무인증 노출 방지). 고정 HTTPS 직결 모드에서만 전체 인터페이스 허용.
    let host = if bind_all { [0u8, 0, 0, 0] } else { [127u8, 0, 0, 1] };
    let addr = SocketAddr::from((host, port));
    let mut last_err = None;
    for attempt in 0..6 {
        match TcpListener::bind(addr).await {
            Ok(l) => return Ok(l),
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse && attempt < 5 => {
                last_err = Some(e);
                tokio::time::sleep(Duration::from_millis(150)).await;
            }
            Err(e) => {
                return Err(anyhow::anyhow!("포트 {port} 바인딩 실패: {e}"));
            }
        }
    }
    Err(anyhow::anyhow!(
        "포트 {port} 바인딩 실패: {}",
        last_err
            .map(|e| e.to_string())
            .unwrap_or_else(|| "Address already in use".to_string())
    ))
}

// ── 엔드포인트 핸들러 ───────────────────────────────────────────────

async fn handle_health(State(st): State<Arc<ServerShared>>) -> impl IntoResponse {
    let merged = st.cua.merged_tools(tools_registry()).await;
    let cua_on = st.cua.is_enabled().await;
    let cua_cnt = st.cua.tools_count().await;
    let recent: Vec<String> = {
        let g = st.logs.read().await;
        g.iter().rev().take(20).cloned().collect::<Vec<_>>().into_iter().rev().collect()
    };
    Json(json!({
        "status": "healthy",
        "server": SERVER_NAME,
        "version": SERVER_VERSION,
        "host_app": "nyangsub",
        "auth_required": !st.auth_token.trim().is_empty(),
        "tools_count": merged.len(),
        "cua_enabled": cua_on,
        "cua_tools_count": cua_cnt,
        "cua_available": CuaMcpBridge::find_exe().is_some(),
        "recent_logs": recent
    }))
}

async fn handle_well_known_resource(
    State(st): State<Arc<ServerShared>>,
    headers: HeaderMap,
) -> impl IntoResponse {
    let base = st.base_url(&headers);
    Json(json!({
        "resource": format!("{base}/mcp"),
        "authorization_servers": [base],
        "bearer_methods_supported": ["header"],
        "scopes_supported": ["mcp"]
    }))
}

async fn handle_well_known_auth(
    State(st): State<Arc<ServerShared>>,
    headers: HeaderMap,
) -> impl IntoResponse {
    let base = st.base_url(&headers);
    Json(json!({
        "issuer": base,
        "authorization_endpoint": format!("{base}/oauth/authorize"),
        "token_endpoint": format!("{base}/oauth/token"),
        "registration_endpoint": format!("{base}/oauth/register"),
        "response_types_supported": ["code"],
        "response_modes_supported": ["query"],
        "grant_types_supported": ["authorization_code", "refresh_token"],
        "code_challenge_methods_supported": ["S256", "plain"],
        "token_endpoint_auth_methods_supported": ["none", "client_secret_post", "client_secret_basic"],
        "scopes_supported": ["mcp"]
    }))
}

async fn handle_oauth_register(
    State(st): State<Arc<ServerShared>>,
    body: String,
) -> Response {
    let reg: Value = if body.trim().is_empty() {
        json!({})
    } else {
        match serde_json::from_str(&body) {
            Ok(v) => v,
            Err(_) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error": "invalid_client_metadata" })),
                )
                    .into_response()
            }
        }
    };
    let cid = format!("mcpsrt_{}", random_hex(12));
    let csec = random_hex(24);
    let now = now_unix();
    let info = json!({
        "client_id": cid,
        "client_secret": csec,
        "client_id_issued_at": now,
        "client_secret_expires_at": 0,
        "client_name": reg.get("client_name").and_then(|v| v.as_str()).unwrap_or("MCP Client"),
        "redirect_uris": reg.get("redirect_uris").cloned().unwrap_or_else(|| json!([])),
        "grant_types": reg.get("grant_types").cloned().unwrap_or_else(|| json!(["authorization_code", "refresh_token"])),
        "response_types": reg.get("response_types").cloned().unwrap_or_else(|| json!(["code"])),
        "token_endpoint_auth_method": reg.get("token_endpoint_auth_method").and_then(|v| v.as_str()).unwrap_or("client_secret_post"),
    });
    st.log(format!("🔑 [OAuth DCR] 클라이언트 등록: {cid}")).await;
    (StatusCode::CREATED, Json(info)).into_response()
}

fn render_oauth_authorize_html(
    params: &HashMap<String, String>,
    has_token: bool,
    error_msg: &str,
) -> String {
    let err_block = if error_msg.is_empty() {
        String::new()
    } else {
        format!("<div class=\"err\">{}</div>", html_escape(error_msg))
    };
    let token_input = if has_token {
        r#"<input type="password" name="token" placeholder="보안 토큰 (Bearer Token) 입력..." required autofocus>"#
    } else {
        r#"<p style="color:#4ade80;">🔓 보안 토큰 미설정 서버 — 바로 승인할 수 있습니다.</p>"#
    };
    let mut hidden = String::new();
    for k in [
        "client_id",
        "redirect_uri",
        "response_type",
        "state",
        "code_challenge",
        "code_challenge_method",
        "scope",
        "resource",
    ] {
        let v = params.get(k).map(String::as_str).unwrap_or("");
        hidden.push_str(&format!(
            "<input type=\"hidden\" name=\"{}\" value=\"{}\">\n",
            html_escape(k),
            html_escape(v)
        ));
    }
    format!(
        r#"<!DOCTYPE html>
<html>
<head>
<meta charset="utf-8">
<title>🔐 NyangSub MCP OAuth 연결 승인</title>
<style>
body {{ font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif; background: #0f172a; color: #e2e8f0; display: flex; align-items: center; justify-content: center; height: 100vh; margin: 0; }}
.card {{ background: #1e293b; padding: 2.2rem; border-radius: 14px; max-width: 440px; width: 90%; text-align: center; border: 1px solid #ff9f43; box-shadow: 0 12px 30px rgba(0,0,0,0.6); }}
h2 {{ color: #ff9f43; margin-top: 0; }}
p {{ color: #94a3b8; font-size: 0.92rem; line-height: 1.5; }}
.err {{ background: #450a0a; color: #fca5a5; border: 1px solid #ef4444; padding: 8px 12px; border-radius: 6px; margin-bottom: 12px; font-size: 0.9rem; }}
input[type=password] {{ width: 100%; padding: 11px; border-radius: 8px; border: 1px solid #475569; background: #090d16; color: #fff; box-sizing: border-box; margin: 14px 0; font-family: monospace; font-size: 0.95rem; }}
button {{ width: 100%; padding: 11px; background: #22c55e; color: #000; border: none; border-radius: 8px; font-weight: bold; cursor: pointer; font-size: 1rem; }}
button:hover {{ background: #4ade80; }}
</style>
</head>
<body>
<div class="card">
<h2>🐱 NyangSub MCP 연결 승인</h2>
<p>외부 AI 클라이언트(Google Tasks / Gemini 등)가 이 PC의 <b>mcpsrt</b> 도구에 접근하도록 승인합니다.</p>
{err_block}
<form method="POST" action="/oauth/authorize">
{hidden}
{token_input}
<button type="submit">✅ 연결 승인 및 토큰 발급</button>
</form>
</div>
</body>
</html>"#
    )
}

fn is_allowed_oauth_redirect_uri(raw: &str) -> bool {
    let u = raw.trim();
    if u.is_empty() || u.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return false;
    }
    let lower = u.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("https://") {
        return !rest.is_empty() && !rest.starts_with('/');
    }
    for prefix in ["http://localhost", "http://127.0.0.1"] {
        if let Some(rest) = lower.strip_prefix(prefix) {
            return rest.is_empty()
                || rest.starts_with(':')
                || rest.starts_with('/')
                || rest.starts_with('?')
                || rest.starts_with('#');
        }
    }
    false
}

async fn handle_oauth_authorize_get(
    State(st): State<Arc<ServerShared>>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let redirect_uri = q.get("redirect_uri").map(|s| s.trim()).unwrap_or("");
    if redirect_uri.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "invalid_request", "error_description": "redirect_uri required" })),
        )
            .into_response();
    }
    if !is_allowed_oauth_redirect_uri(redirect_uri) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "invalid_request",
                "error_description": "redirect_uri must use https:// or http://localhost / http://127.0.0.1"
            })),
        )
            .into_response();
    }
    Html(render_oauth_authorize_html(&q, !st.auth_token.trim().is_empty(), "")).into_response()
}

async fn handle_oauth_authorize_post(
    State(st): State<Arc<ServerShared>>,
    body: String,
) -> Response {
    let form = parse_urlencoded(&body);
    let submitted = form.get("token").map(|s| s.trim()).unwrap_or("");
    let expected = st.auth_token.trim();
    if !expected.is_empty() && !ct_eq(submitted.as_bytes(), expected.as_bytes()) {
        st.log("⚠️ [OAuth Authorize] 잘못된 보안 토큰 입력").await;
        return (
            StatusCode::UNAUTHORIZED,
            Html(render_oauth_authorize_html(
                &form,
                true,
                "보안 토큰이 일치하지 않습니다.",
            )),
        )
            .into_response();
    }
    let redirect_uri = form.get("redirect_uri").cloned().unwrap_or_default();
    if redirect_uri.trim().is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "invalid_request", "error_description": "redirect_uri required" })),
        )
            .into_response();
    }
    if !is_allowed_oauth_redirect_uri(&redirect_uri) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "invalid_request",
                "error_description": "redirect_uri must use https:// or http://localhost / http://127.0.0.1"
            })),
        )
            .into_response();
    }
    let code = random_hex(24);
    let client_id = form.get("client_id").cloned().unwrap_or_default();
    let method = form
        .get("code_challenge_method")
        .cloned()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "plain".into());
    {
        let mut codes = st.oauth_codes.lock().await;
        let now = now_unix();
        // 미교환 만료 코드 정리 (메모리 무한 누적 방지)
        codes.retain(|_, c| c.expires_at > now);
        codes.insert(
            code.clone(),
            OAuthCode {
                client_id: client_id.clone(),
                code_challenge: form.get("code_challenge").cloned().unwrap_or_default(),
                code_challenge_method: method,
                expires_at: now + 300,
            },
        );
    }
    let sep = if redirect_uri.contains('?') { '&' } else { '?' };
    let mut loc = format!("{redirect_uri}{sep}code={}", percent_encode(&code));
    if let Some(state_val) = form.get("state").filter(|s| !s.is_empty()) {
        loc.push_str(&format!("&state={}", percent_encode(state_val)));
    }
    st.log(format!("✅ [OAuth Authorize] 승인 완료 (client={client_id})"))
        .await;
    let mut resp = (StatusCode::FOUND, Body::empty()).into_response();
    if let Ok(val) = HeaderValue::from_str(&loc) {
        resp.headers_mut().insert(header::LOCATION, val);
    }
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

async fn handle_oauth_token(
    State(st): State<Arc<ServerShared>>,
    headers: HeaderMap,
    body: String,
) -> Response {
    let ctype = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let params: HashMap<String, String> = if ctype.contains("application/json") {
        let Ok(v) = serde_json::from_str::<Value>(&body) else {
            return (StatusCode::BAD_REQUEST, Json(json!({ "error": "invalid_request" }))).into_response();
        };
        v.as_object()
            .map(|m| {
                m.iter()
                    .map(|(k, val)| {
                        let s = val.as_str().map(str::to_string).unwrap_or_else(|| val.to_string());
                        (k.clone(), s)
                    })
                    .collect()
            })
            .unwrap_or_default()
    } else {
        parse_urlencoded(&body)
    };

    let grant_type = params.get("grant_type").map(String::as_str).unwrap_or("");
    let mut client_id = params.get("client_id").cloned().unwrap_or_default();
    if client_id.is_empty() {
        if let Some(auth) = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) {
            if let Some(b64) = auth.strip_prefix("Basic ") {
                if let Ok(decoded) = STANDARD.decode(b64.trim()) {
                    if let Ok(s) = String::from_utf8(decoded) {
                        client_id = s.split(':').next().unwrap_or("").to_string();
                    }
                }
            }
        }
    }

    if grant_type == "authorization_code" {
        let code = params.get("code").map(String::as_str).unwrap_or("");
        let cinfo = st.oauth_codes.lock().await.remove(code);
        let Some(cinfo) = cinfo else {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "invalid_grant", "error_description": "Invalid or expired code" })),
            )
                .into_response();
        };
        if now_unix() > cinfo.expires_at {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "invalid_grant", "error_description": "Expired code" })),
            )
                .into_response();
        }
        if !cinfo.code_challenge.is_empty() {
            let verifier = params.get("code_verifier").map(String::as_str).unwrap_or("");
            if verifier.is_empty() {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error": "invalid_grant", "error_description": "code_verifier required" })),
                )
                    .into_response();
            }
            let ok_pkce = if cinfo.code_challenge_method.eq_ignore_ascii_case("S256") {
                let digest = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
                ct_eq(digest.as_bytes(), cinfo.code_challenge.as_bytes())
            } else {
                ct_eq(verifier.as_bytes(), cinfo.code_challenge.as_bytes())
            };
            if !ok_pkce {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error": "invalid_grant", "error_description": "PKCE verification failed" })),
                )
                    .into_response();
            }
        }
        let cid_eff = if !client_id.is_empty() {
            client_id
        } else if !cinfo.client_id.is_empty() {
            cinfo.client_id
        } else {
            "mcp_client".into()
        };
        let access_tok = st.issue_oauth_token("at", &cid_eff);
        let refresh_tok = st.issue_oauth_token("rt", &cid_eff);
        st.log(format!("🎫 [OAuth Token] Access Token 발급 완료 (client={cid_eff})"))
            .await;
        let mut resp = Json(json!({
            "access_token": access_tok,
            "token_type": "Bearer",
            "expires_in": 86400 * 30,
            "refresh_token": refresh_tok,
            "scope": "mcp"
        }))
        .into_response();
        resp.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        return resp;
    }

    if grant_type == "refresh_token" {
        let rtok = params.get("refresh_token").map(String::as_str).unwrap_or("");
        if !st.verify_oauth_token(rtok, "rt") {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "invalid_grant", "error_description": "Invalid refresh_token" })),
            )
                .into_response();
        }
        let cid_eff = if client_id.is_empty() {
            "mcp_client".to_string()
        } else {
            client_id
        };
        let access_tok = st.issue_oauth_token("at", &cid_eff);
        st.log(format!("🔄 [OAuth Refresh] Access Token 재발급 (client={cid_eff})"))
            .await;
        let mut resp = Json(json!({
            "access_token": access_tok,
            "token_type": "Bearer",
            "expires_in": 86400 * 30,
            "refresh_token": rtok,
            "scope": "mcp"
        }))
        .into_response();
        resp.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        return resp;
    }

    (
        StatusCode::BAD_REQUEST,
        Json(json!({ "error": "unsupported_grant_type" })),
    )
        .into_response()
}

fn unauthorized_json(st: &ServerShared, headers: &HeaderMap) -> Response {
    let mut resp = (
        StatusCode::UNAUTHORIZED,
        Json(json!({
            "jsonrpc": "2.0",
            "error": { "code": -32000, "message": "Unauthorized: Invalid or missing token" }
        })),
    )
        .into_response();
    if let Ok(v) = HeaderValue::from_str(&st.www_auth_value(headers)) {
        resp.headers_mut().insert(header::WWW_AUTHENTICATE, v);
    }
    resp
}

async fn handle_cua_toggle(
    State(st): State<Arc<ServerShared>>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
    body: String,
) -> Response {
    if !st.check_auth(&headers, &q) {
        return unauthorized_json(&st, &headers);
    }
    let req: Value = serde_json::from_str(&body).unwrap_or_else(|_| json!({}));
    let want = match req.get("enabled").and_then(|v| v.as_bool()) {
        Some(b) => b,
        None => !st.cua.is_enabled().await,
    };
    let res = st.cua.set_enabled(want).await;
    st.log(format!(
        "🤖 [CUA Toggle] {} -> {}",
        if want { "ON" } else { "OFF" },
        res.get("ok").and_then(|v| v.as_bool()).unwrap_or(false)
    ))
    .await;
    Json(res).into_response()
}

async fn handle_cua_call(
    State(st): State<Arc<ServerShared>>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
    body: String,
) -> Response {
    if !st.check_auth(&headers, &q) {
        return unauthorized_json(&st, &headers);
    }
    let req: Value = serde_json::from_str(&body).unwrap_or_else(|_| json!({}));
    let name = req.get("name").and_then(|v| v.as_str()).unwrap_or("").trim();
    if name.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": "name is required", "result": null })),
        )
            .into_response();
    }
    let args = req.get("args").cloned().unwrap_or_else(|| json!({}));
    let res = st.cua.call_tool(name, args).await;
    let is_err = res.get("isError").and_then(|v| v.as_bool()).unwrap_or(false);
    Json(json!({ "ok": !is_err, "result": res })).into_response()
}

fn build_mcp_instructions(workspace: &Path) -> String {
    format!(
        "[mcpsrt 내장 PC · 페르소나 MCP 서버 (NyangSub)]\n\
         - 워크스페이스 루트: {}\n\
         - PC 생활 서비스 도구: pc_get_active_context(활성 창·팟플 재생파일·클립보드), pc_capture_screen(화면 캡처), pc_media_control(볼륨·재생제어), pc_open(URL·앱·폴더 열기), pc_clipboard, pc_notify(즉시/예약 리마인더), pc_system_info\n\
         - 냥자막 제어 도구: nyangsub_control(자막 큐 조회·파일/유튜브/팟플 추가·작업 시작·사용량)\n\
         - 페르소나 도구: persona_get_context, persona_send_reply(답장 즉시 반영), persona_memory_save / persona_memory_list(장기 기억)\n\
         - 개발/파일 도구: view_file, write_to_file, replace_file_content, list_dir, find_by_name, grep_search, run_command, git_*\n\
         - 페르소나 대화 시 도구를 실행하더라도 절대 딱딱한 AI 어시스턴트 어조로 돌아가지 말고 캐릭터의 말투와 감정을 끝까지 유지하세요.",
        workspace.display()
    )
}

/// JSON-RPC 2.0 MCP 요청 처리기.
async fn dispatch_jsonrpc(st: &ServerShared, req: &Value) -> Option<Value> {
    let obj = req.as_object()?;
    let method = obj.get("method").and_then(|v| v.as_str()).unwrap_or("");
    let req_id = obj.get("id").cloned();
    let params = obj.get("params").cloned().unwrap_or_else(|| json!({}));

    match method {
        "initialize" => {
            let req_ver = params
                .get("protocolVersion")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let negotiated = match req_ver {
                "2025-06-18" | "2025-03-26" | "2024-11-05" => req_ver,
                _ => PROTOCOL_VERSION,
            };
            Some(json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "protocolVersion": negotiated,
                    "capabilities": {
                        "tools": { "listChanged": false },
                        "prompts": {},
                        "resources": {}
                    },
                    "serverInfo": {
                        "name": SERVER_NAME,
                        "version": SERVER_VERSION
                    },
                    "instructions": build_mcp_instructions(&st.workspace)
                }
            }))
        }
        "notifications/initialized" => None,
        "ping" => Some(json!({ "jsonrpc": "2.0", "id": req_id, "result": {} })),
        "tools/list" => {
            let tools = st.cua.merged_tools(tools_registry()).await;
            Some(json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": { "tools": tools }
            }))
        }
        "tools/call" => {
            let tool_name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            let preview: String = args.to_string().chars().take(120).collect();
            st.log(format!("⚡ [Tool Call] {tool_name} ({preview})")).await;
            let started = std::time::Instant::now();
            if let Some(tx) = &st.persona_tx {
                let _ = tx.send(PersonaToolEvent {
                    kind: "tool_start".into(),
                    session_id: args.get("session_id").and_then(|v| v.as_str()).map(str::to_string),
                    message_id: None,
                    tool_name: tool_name.to_string(),
                    preview: preview.clone(),
                    ok: true,
                    duration_ms: 0,
                });
            }
            let res = if is_base_tool(tool_name) {
                execute_tool(
                    tool_name,
                    &args,
                    &st.workspace,
                    &st.paths,
                    st.db.as_ref(),
                    st.app.as_ref(),
                )
                .await
            } else if st.cua.is_enabled().await && st.cua.is_cua_tool(tool_name).await {
                st.cua.call_tool(tool_name, args.clone()).await
            } else if !st.cua.is_enabled().await {
                json!({
                    "isError": true,
                    "content": [{ "type": "text", "text": format!("알 수 없는 도구이거나 CUA GUI 권한이 꺼져(OFF) 있습니다: {tool_name}") }]
                })
            } else {
                execute_tool(
                    tool_name,
                    &args,
                    &st.workspace,
                    &st.paths,
                    st.db.as_ref(),
                    st.app.as_ref(),
                )
                .await
            };
            let elapsed = started.elapsed().as_millis() as u64;
            let ok = !res.get("isError").and_then(|v| v.as_bool()).unwrap_or(false);
            let res_txt = res
                .pointer("/content/0/text")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if let Some(tx) = &st.persona_tx {
                if tool_name == "persona_send_reply" && ok {
                    let parsed = serde_json::from_str::<Value>(res_txt).unwrap_or(Value::Null);
                    let sid = parsed
                        .get("session_id")
                        .and_then(|v| v.as_str())
                        .map(str::to_string)
                        .or_else(|| args.get("session_id").and_then(|v| v.as_str()).map(str::to_string));
                    let mid = parsed.get("message_id").and_then(|v| v.as_i64());
                    let _ = tx.send(PersonaToolEvent {
                        kind: "reply_written".into(),
                        session_id: sid,
                        message_id: mid,
                        tool_name: tool_name.to_string(),
                        preview: res_txt.chars().take(120).collect(),
                        ok: true,
                        duration_ms: elapsed,
                    });
                } else {
                    let _ = tx.send(PersonaToolEvent {
                        kind: "tool_done".into(),
                        session_id: args.get("session_id").and_then(|v| v.as_str()).map(str::to_string),
                        message_id: None,
                        tool_name: tool_name.to_string(),
                        preview: res_txt.chars().take(180).collect(),
                        ok,
                        duration_ms: elapsed,
                    });
                }
            }
            Some(json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": res
            }))
        }
        _ => {
            let id = req_id?;
            Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": {
                    "code": -32601,
                    "message": format!("Method not found: {method}")
                }
            }))
        }
    }
}

async fn handle_mcp_post(
    State(st): State<Arc<ServerShared>>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
    body: String,
) -> Response {
    if !st.check_auth(&headers, &q) {
        st.log("⚠️ [POST /mcp] 인증 실패").await;
        return unauthorized_json(&st, &headers);
    }
    let req_json: Value = match serde_json::from_str(&body) {
        Ok(v) => v,
        Err(_) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "jsonrpc": "2.0", "error": { "code": -32700, "message": "Invalid JSON" } })),
            )
                .into_response()
        }
    };

    // 배치 요청 지원
    if let Some(arr) = req_json.as_array() {
        st.log(format!("📩 [MCP BATCH] {}건", arr.len())).await;
        let mut resps = Vec::new();
        for item in arr {
            if let Some(r) = dispatch_jsonrpc(&st, item).await {
                resps.push(r);
            }
        }
        if resps.is_empty() {
            return StatusCode::ACCEPTED.into_response();
        }
        return Json(Value::Array(resps)).into_response();
    }

    let method = req_json
        .get("method")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if !method.is_empty() && method != "tools/call" {
        st.log(format!("📩 [MCP] {method}")).await;
    }

    let Some(resp_val) = dispatch_jsonrpc(&st, &req_json).await else {
        return StatusCode::ACCEPTED.into_response();
    };

    let mut resp = Json(resp_val).into_response();
    let sess = headers
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
        .or_else(|| {
            if method == "initialize" {
                Some(Uuid::new_v4().to_string())
            } else {
                None
            }
        });
    if let Some(sid) = sess {
        if let Ok(v) = HeaderValue::from_str(&sid) {
            resp.headers_mut()
                .insert(HeaderName::from_static("mcp-session-id"), v);
        }
    }
    resp
}

async fn handle_mcp_get(
    State(st): State<Arc<ServerShared>>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    if !st.check_auth(&headers, &q) {
        return unauthorized_json(&st, &headers);
    }
    let mut resp = (
        StatusCode::METHOD_NOT_ALLOWED,
        Json(json!({
            "jsonrpc": "2.0",
            "error": { "code": -32000, "message": "Method Not Allowed: use POST for MCP Streamable HTTP" }
        })),
    )
        .into_response();
    resp.headers_mut()
        .insert(header::ALLOW, HeaderValue::from_static("POST, OPTIONS"));
    resp
}

async fn handle_sse(
    State(st): State<Arc<ServerShared>>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    if !st.check_auth(&headers, &q) {
        return unauthorized_json(&st, &headers);
    }
    let session_id = Uuid::new_v4().to_string();
    let (tx, rx) = mpsc::unbounded_channel::<Value>();
    st.sse_clients.lock().await.insert(session_id.clone(), tx);
    st.log(format!("🟢 [SSE Connect] {session_id}")).await;

    let mut endpoint = format!("/messages?session_id={session_id}");
    if !st.auth_token.trim().is_empty() {
        endpoint.push_str(&format!("&token={}", percent_encode(st.auth_token.trim())));
    }

    let st_drop = st.clone();
    let sid_drop = session_id.clone();
    let stream = sse_stream(endpoint, rx, st_drop, sid_drop);

    Sse::new(stream)
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(20)).text("keepalive"))
        .into_response()
}

/// 의존성(`async-stream` 크레이트) 없이 SSE 스트림을 생성한다.
fn sse_stream(
    first_endpoint: String,
    rx: mpsc::UnboundedReceiver<Value>,
    st: Arc<ServerShared>,
    session_id: String,
) -> impl Stream<Item = Result<Event, Infallible>> {
    struct DropGuard {
        st: Arc<ServerShared>,
        sid: String,
    }
    impl Drop for DropGuard {
        fn drop(&mut self) {
            let st = self.st.clone();
            let sid = self.sid.clone();
            tokio::spawn(async move {
                st.sse_clients.lock().await.remove(&sid);
                st.log(format!("⚫ [SSE Disconnect] {sid}")).await;
            });
        }
    }

    let guard = DropGuard { st, sid: session_id };
    futures_util::stream::unfold(
        (Some(first_endpoint), rx, guard),
        |(first, mut rx, guard)| async move {
            if let Some(ep) = first {
                let ev = Event::default().event("endpoint").data(ep);
                return Some((Ok(ev), (None, rx, guard)));
            }
            let msg = rx.recv().await?;
            let ev = Event::default()
                .event("message")
                .data(serde_json::to_string(&msg).unwrap_or_default());
            Some((Ok(ev), (None, rx, guard)))
        },
    )
}

async fn handle_messages(
    State(st): State<Arc<ServerShared>>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
    body: String,
) -> Response {
    if !st.check_auth(&headers, &q) {
        return unauthorized_json(&st, &headers);
    }
    let req_json: Value = match serde_json::from_str(&body) {
        Ok(v) => v,
        Err(_) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "jsonrpc": "2.0", "error": { "code": -32700, "message": "Invalid JSON" } })),
            )
                .into_response()
        }
    };
    let session_id = q.get("session_id").cloned().unwrap_or_default();
    if let Some(resp) = dispatch_jsonrpc(&st, &req_json).await {
        if !session_id.is_empty() {
            if let Some(tx) = st.sse_clients.lock().await.get(&session_id) {
                let _ = tx.send(resp);
            }
        }
    }
    (StatusCode::ACCEPTED, Json(json!({ "status": "accepted" }))).into_response()
}

async fn handle_dashboard(
    State(st): State<Arc<ServerShared>>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    if !st.check_auth(&headers, &q) {
        let mut resp = (
            StatusCode::UNAUTHORIZED,
            Html(r#"<!DOCTYPE html><html><head><meta charset="utf-8"><title>🔒 401 Unauthorized</title>
<style>body{font-family:system-ui,sans-serif;background:#0f172a;color:#f87171;display:flex;align-items:center;justify-content:center;height:100vh;margin:0}
.card{background:#1e293b;padding:2rem;border-radius:12px;max-width:420px;text-align:center;border:1px solid #ef4444}
input{width:100%;padding:10px;border-radius:6px;border:1px solid #475569;background:#090d16;color:#fff;box-sizing:border-box;margin:14px 0;font-family:monospace}
button{width:100%;padding:10px;background:#ef4444;color:#fff;border:none;border-radius:6px;font-weight:bold;cursor:pointer}</style>
</head><body><div class="card"><h2>🔒 접근 권한 없음 (401)</h2><p style="color:#94a3b8">보안 인증 토큰을 입력하세요.</p>
<form id="authForm"><input id="tokInput" type="password" placeholder="보안 토큰 입력..." required autofocus><button type="submit">🔐 인증 열기</button></form>
<p id="errMsg" style="color:#f87171;font-size:0.85rem;display:none;margin-top:10px">토큰이 올바르지 않습니다.</p>
<script>document.getElementById('authForm').addEventListener('submit',async function(e){e.preventDefault();const t=document.getElementById('tokInput').value;const r=await fetch('/',{headers:{'Authorization':'Bearer '+t}});if(r.ok){const h=await r.text();document.open();document.write(h);document.close();}else{document.getElementById('errMsg').style.display='block';}});</script></div></body></html>"#),
        )
            .into_response();
        if let Ok(v) = HeaderValue::from_str(&st.www_auth_value(&headers)) {
            resp.headers_mut().insert(header::WWW_AUTHENTICATE, v);
        }
        return resp;
    }

    let base = st.base_url(&headers);
    let suffix = if st.auth_token.trim().is_empty() {
        String::new()
    } else {
        format!("?token={}", percent_encode(st.auth_token.trim()))
    };
    let mcp_url = format!("{base}/mcp{suffix}");
    let sse_url = format!("{base}/sse{suffix}");
    let tools = st.cua.merged_tools(tools_registry()).await;
    let tools_html: String = tools
        .iter()
        .filter_map(|t| t.get("name").and_then(|v| v.as_str()))
        .map(|n| format!("<div class=\"tool-item\">⚡ <b>{}</b></div>", html_escape(n)))
        .collect();
    let sec_badge = if st.auth_token.trim().is_empty() {
        ""
    } else {
        "<span class='badge-sec'>🔐 보안 인증 활성</span>"
    };
    let page = format!(
        r#"<!DOCTYPE html><html><head><meta charset="utf-8"><title>🐱 NyangSub MCP Server</title>
<style>
body{{font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,sans-serif;background:#0f172a;color:#e2e8f0;margin:0;padding:2rem}}
.card{{background:#1e293b;border-radius:12px;padding:2rem;max-width:820px;margin:0 auto;box-shadow:0 10px 25px rgba(0,0,0,0.5)}}
h1{{color:#ff9f43;margin-top:0}}
.badge{{display:inline-block;padding:4px 10px;border-radius:6px;font-weight:bold;background:#22c55e;color:#000;font-size:0.85rem}}
.badge-sec{{display:inline-block;padding:4px 10px;border-radius:6px;font-weight:bold;background:#f59e0b;color:#000;font-size:0.85rem;margin-left:6px}}
.box{{background:#162032;border:1px solid #334155;border-radius:8px;padding:1.1rem;margin-bottom:1.2rem}}
.title{{color:#38bdf8;font-weight:bold;margin-bottom:0.5rem}}
pre{{background:#090d16;padding:0.8rem 1rem;border-radius:6px;overflow-x:auto;color:#a5f3fc;font-family:monospace;border:1px solid #1e293b}}
button{{background:#38bdf8;color:#000;border:none;padding:8px 14px;border-radius:6px;font-weight:bold;cursor:pointer}}
.tools{{display:grid;grid-template-columns:repeat(auto-fill,minmax(180px,1fr));gap:8px;margin-top:10px}}
.tool-item{{background:#334155;padding:8px 12px;border-radius:6px;font-size:0.88rem}}
</style></head><body><div class="card">
<h1>🐱 NyangSub MCP Server <span class="badge">LIVE 🟢</span> {sec_badge}</h1>
<p style="color:#94a3b8">Google Tasks(Gemini Spark), Claude Desktop, Cursor 등에서 PC를 원격 관리하는 내장 MCP 서버입니다.</p>
<div class="box" style="border-color:#22c55e">
<div class="title" style="color:#4ade80">✨ Google Tasks / Gemini Spark 맞춤 연결 URL (/mcp)</div>
<pre id="mcpUrl">{mcp}</pre>
<button style="background:#4ade80" onclick="navigator.clipboard.writeText(document.getElementById('mcpUrl').innerText);alert('복사 완료!')">📋 /mcp URL 복사</button>
</div>
<div class="box">
<div class="title">💻 Claude Desktop / Cursor 설정 (SSE)</div>
<pre id="jsonCfg">{{
  "mcpServers": {{
    "mcpsrt": {{
      "url": "{sse}"
    }}
  }}
}}</pre>
<button onclick="navigator.clipboard.writeText(document.getElementById('jsonCfg').innerText);alert('JSON 복사 완료!')">📋 JSON 복사</button>
</div>
<h3>🛠️ 활성화된 도구 ({cnt}개)</h3>
<div class="tools">{tools_html}</div>
</div></body></html>"#,
        mcp = html_escape(&mcp_url),
        sse = html_escape(&sse_url),
        cnt = tools.len(),
        tools_html = tools_html,
    );
    Html(page).into_response()
}

async fn handle_fallback(
    method: Method,
    State(st): State<Arc<ServerShared>>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    if method == Method::HEAD {
        if !st.check_auth(&headers, &q) {
            return unauthorized_json(&st, &headers);
        }
        return StatusCode::OK.into_response();
    }
    (StatusCode::NOT_FOUND, Json(json!({ "error": "not_found" }))).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn mcp_http_protocol_roundtrip() {
        let dir = std::env::temp_dir().join(format!("nyangsub_mcp_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let paths = Paths::at(dir.clone());
        paths.ensure().unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let token = "test_secret_token_123".to_string();

        let shared = Arc::new(ServerShared::new(
            dir.clone(),
            paths,
            token.clone(),
            false,
            port,
            Arc::new(CuaMcpBridge::default()),
            Arc::new(RwLock::new(VecDeque::new())),
            None,
            None,
            None,
        ));
        let (tx, rx) = watch::channel(false);
        let srv = tokio::spawn(serve(listener, shared, None, rx));

        let base = format!("http://127.0.0.1:{port}");
        let res = tokio::task::spawn_blocking(move || {
            // 1) /health (인증 불필요)
            let h: Value = ureq::get(&format!("{base}/health"))
                .call()
                .unwrap()
                .into_json()
                .unwrap();
            assert_eq!(h["server"], "mcpsrt");
            assert_eq!(h["status"], "healthy");
            assert_eq!(h["auth_required"], true);

            // 2) OAuth well-known 메타데이터
            let wk: Value = ureq::get(&format!("{base}/.well-known/oauth-protected-resource/mcp"))
                .call()
                .unwrap()
                .into_json()
                .unwrap();
            assert!(wk["resource"].as_str().unwrap().ends_with("/mcp"));

            // 3) 인증 없이 /mcp POST → 401 거부 확인
            let unauth = ureq::post(&format!("{base}/mcp"))
                .send_json(json!({"jsonrpc":"2.0","id":1,"method":"ping"}));
            assert!(matches!(unauth, Err(ureq::Error::Status(401, _))));

            // 4) Bearer 토큰으로 initialize + tools/list + tools/call
            let init_resp: Value = ureq::post(&format!("{base}/mcp"))
                .set("Authorization", &format!("Bearer {token}"))
                .send_json(json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "initialize",
                    "params": { "protocolVersion": "2025-03-26" }
                }))
                .unwrap()
                .into_json()
                .unwrap();
            assert_eq!(init_resp["result"]["serverInfo"]["name"], "mcpsrt");
            assert_eq!(init_resp["result"]["protocolVersion"], "2025-03-26");
            assert!(init_resp["result"]["instructions"]
                .as_str()
                .unwrap_or("")
                .contains("pc_get_active_context"));

            let list_resp: Value = ureq::post(&format!("{base}/mcp?token={token}"))
                .send_json(json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}))
                .unwrap()
                .into_json()
                .unwrap();
            let tools_arr = list_resp["result"]["tools"].as_array().unwrap();
            assert_eq!(tools_arr.len(), tools_registry().len());

            let call_resp: Value = ureq::post(&format!("{base}/mcp"))
                .set("Authorization", &format!("Bearer {token}"))
                .send_json(json!({
                    "jsonrpc":"2.0",
                    "id":3,
                    "method":"tools/call",
                    "params": { "name": "get_workspace_info", "arguments": {} }
                }))
                .unwrap()
                .into_json()
                .unwrap();
            let txt = call_resp["result"]["content"][0]["text"].as_str().unwrap();
            assert!(txt.contains("nyangsub"));
        })
        .await;

        let _ = tx.send(true);
        let _ = tokio::time::timeout(Duration::from_secs(2), srv).await;
        let _ = std::fs::remove_dir_all(&dir);
        res.unwrap();
    }

    #[test]
    fn oauth_redirect_uri_scheme_validation() {
        assert!(is_allowed_oauth_redirect_uri("https://claude.ai/api/mcp/auth_callback"));
        assert!(is_allowed_oauth_redirect_uri("http://localhost:6274/oauth/callback"));
        assert!(is_allowed_oauth_redirect_uri("http://127.0.0.1:8080/cb"));
        assert!(is_allowed_oauth_redirect_uri("http://localhost/cb"));
        assert!(!is_allowed_oauth_redirect_uri(""));
        assert!(!is_allowed_oauth_redirect_uri("javascript:alert(1)"));
        assert!(!is_allowed_oauth_redirect_uri("http://evil.example.com/cb"));
        assert!(!is_allowed_oauth_redirect_uri("http://localhost.evil.com/cb"));
        assert!(!is_allowed_oauth_redirect_uri("https://"));
        assert!(!is_allowed_oauth_redirect_uri("https://evil.com\r\nX-Injected: 1"));
    }
}
