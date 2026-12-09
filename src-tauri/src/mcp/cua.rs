//! CUA Driver (`cua-driver.exe mcp`) stdio 비동기 브리지.
//! - 기본 OFF (안전 우선): 켰을 때만 GUI 제어 도구를 MCP tools/list 에 합류시킨다.
//! - OFF 전환 시 자식 프로세스를 종료하고 `cua-driver revoke --all` 로 권한을 회수한다.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{oneshot, Mutex};

use super::tools::{PROTOCOL_VERSION, SERVER_NAME, SERVER_VERSION};

struct RunningCua {
    child: Child,
    stdin: Arc<Mutex<ChildStdin>>,
    pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Value>>>>,
    tools: Vec<Value>,
    tool_names: HashSet<String>,
}

pub struct CuaMcpBridge {
    enabled: Mutex<bool>,
    running: Mutex<Option<RunningCua>>,
    /// set_enabled 동시 호출 직렬화 (이중 스폰 경합 방지)
    op: Mutex<()>,
    seq: AtomicU64,
}

impl Default for CuaMcpBridge {
    fn default() -> Self {
        Self {
            enabled: Mutex::new(false),
            running: Mutex::new(None),
            op: Mutex::new(()),
            seq: AtomicU64::new(100),
        }
    }
}

impl CuaMcpBridge {
    /// 시스템에서 `cua-driver.exe` 실행 파일을 찾는다.
    pub fn find_exe() -> Option<PathBuf> {
        let mut cands = Vec::new();
        if let Some(home) = dirs::home_dir() {
            cands.push(
                home.join("AppData")
                    .join("Local")
                    .join("Programs")
                    .join("Cua")
                    .join("cua-driver")
                    .join("bin")
                    .join("cua-driver.exe"),
            );
        }
        cands.push(PathBuf::from(
            r"C:\Program Files\Cua\cua-driver\bin\cua-driver.exe",
        ));
        for c in cands {
            if c.is_file() {
                return Some(c);
            }
        }
        if let Some(path) = std::env::var_os("PATH") {
            for dir in std::env::split_paths(&path) {
                let p = dir.join("cua-driver.exe");
                if p.is_file() {
                    return Some(p);
                }
            }
        }
        None
    }

    pub async fn is_enabled(&self) -> bool {
        *self.enabled.lock().await
    }

    pub async fn tools_count(&self) -> usize {
        if !self.is_enabled().await {
            return 0;
        }
        self.running
            .lock()
            .await
            .as_ref()
            .map(|r| r.tools.len())
            .unwrap_or(0)
    }

    fn next_id(&self) -> u64 {
        self.seq.fetch_add(1, Ordering::SeqCst) + 1
    }

    async fn rpc_on(
        stdin: &Arc<Mutex<ChildStdin>>,
        pending: &Arc<Mutex<HashMap<u64, oneshot::Sender<Value>>>>,
        id: u64,
        method: &str,
        params: Value,
        timeout_secs: u64,
    ) -> anyhow::Result<Value> {
        let (tx, rx) = oneshot::channel();
        pending.lock().await.insert(id, tx);
        let payload = serde_json::to_string(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        }))? + "\n";
        {
            // stdin 락은 쓰기 동안만 보유한다 (RPC 대기 중에는 해제)
            let mut w = stdin.lock().await;
            if let Err(e) = w.write_all(payload.as_bytes()).await {
                drop(w);
                pending.lock().await.remove(&id);
                return Err(anyhow::anyhow!("cua-driver stdin 쓰기 실패: {e}"));
            }
            let _ = w.flush().await;
        }
        match tokio::time::timeout(Duration::from_secs(timeout_secs), rx).await {
            Ok(Ok(v)) => Ok(v),
            Ok(Err(_)) => {
                pending.lock().await.remove(&id);
                anyhow::bail!("cua-driver stdout 스트림이 종료되었습니다")
            }
            Err(_) => {
                pending.lock().await.remove(&id);
                anyhow::bail!("cua-driver 응답 시간 초과 ({method}, {timeout_secs}s)")
            }
        }
    }

    async fn spawn_and_init(&self) -> anyhow::Result<RunningCua> {
        let exe = Self::find_exe()
            .ok_or_else(|| anyhow::anyhow!("cua-driver.exe 를 찾을 수 없습니다"))?;
        let mut cmd = Command::new(&exe);
        crate::winproc::hide_console_tokio(&mut cmd);
        cmd.arg("mcp")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);

        let mut child = cmd
            .spawn()
            .map_err(|e| anyhow::anyhow!("cua-driver 실행 실패: {e}"))?;
        let raw_stdin = child
            .stdin
            .take()
            .ok_or_else(|| anyhow::anyhow!("cua-driver stdin 획득 실패"))?;
        let stdin: Arc<Mutex<ChildStdin>> = Arc::new(Mutex::new(raw_stdin));
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow::anyhow!("cua-driver stdout 획득 실패"))?;

        let pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Value>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let reader_pending = pending.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let txt = line.trim();
                if txt.is_empty() {
                    continue;
                }
                let Ok(msg) = serde_json::from_str::<Value>(txt) else {
                    continue;
                };
                if let Some(id) = msg.get("id").and_then(|v| v.as_u64()) {
                    if let Some(tx) = reader_pending.lock().await.remove(&id) {
                        let _ = tx.send(msg);
                    }
                }
            }
            reader_pending.lock().await.clear();
        });

        let init_id = self.next_id();
        Self::rpc_on(
            &stdin,
            &pending,
            init_id,
            "initialize",
            json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": { "name": SERVER_NAME, "version": SERVER_VERSION }
            }),
            10,
        )
        .await?;

        let notif = serde_json::to_string(&json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        }))? + "\n";
        {
            let mut w = stdin.lock().await;
            let _ = w.write_all(notif.as_bytes()).await;
            let _ = w.flush().await;
        }

        let list_id = self.next_id();
        let resp = Self::rpc_on(&stdin, &pending, list_id, "tools/list", json!({}), 10).await?;
        let tools: Vec<Value> = resp
            .pointer("/result/tools")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|t| t.get("name").and_then(|n| n.as_str()).is_some())
            .collect();
        let tool_names: HashSet<String> = tools
            .iter()
            .filter_map(|t| t.get("name").and_then(|n| n.as_str()).map(str::to_string))
            .collect();

        Ok(RunningCua {
            child,
            stdin,
            pending,
            tools,
            tool_names,
        })
    }

    async fn stop_inner(&self, revoke: bool) {
        if let Some(mut r) = self.running.lock().await.take() {
            let _ = r.child.kill().await;
            r.pending.lock().await.clear();
        }
        if revoke {
            if let Some(exe) = Self::find_exe() {
                let mut cmd = Command::new(exe);
                crate::winproc::hide_console_tokio(&mut cmd);
                let _ = tokio::time::timeout(
                    Duration::from_secs(3),
                    cmd.args(["revoke", "--all"]).output(),
                )
                .await;
            }
        }
    }

    /// CUA 브리지 ON/OFF 실시간 전환.
    pub async fn set_enabled(&self, enable: bool) -> Value {
        // 동시 호출 직렬화 (이중 스폰/이중 회수 경합 방지)
        let _op = self.op.lock().await;
        if enable {
            let mut guard = self.running.lock().await;
            let alive = guard
                .as_mut()
                .map(|r| matches!(r.child.try_wait(), Ok(None)) && !r.tools.is_empty())
                .unwrap_or(false);
            if alive {
                let cnt = guard.as_ref().map(|r| r.tools.len()).unwrap_or(0);
                drop(guard);
                *self.enabled.lock().await = true;
                return json!({ "ok": true, "enabled": true, "tools_count": cnt });
            }
            drop(guard);
            self.stop_inner(false).await;
            match self.spawn_and_init().await {
                Ok(r) => {
                    let cnt = r.tools.len();
                    *self.running.lock().await = Some(r);
                    *self.enabled.lock().await = true;
                    json!({ "ok": true, "enabled": true, "tools_count": cnt })
                }
                Err(e) => {
                    *self.enabled.lock().await = false;
                    json!({ "ok": false, "enabled": false, "tools_count": 0, "error": e.to_string() })
                }
            }
        } else {
            let was_on = {
                let mut g = self.enabled.lock().await;
                let prev = *g;
                *g = false;
                prev
            };
            self.stop_inner(was_on).await;
            json!({ "ok": true, "enabled": false, "tools_count": 0 })
        }
    }

    /// 기본 도구 목록에 CUA 도구를 병합해 반환한다.
    pub async fn merged_tools(&self, mut base: Vec<Value>) -> Vec<Value> {
        if !self.is_enabled().await {
            return base;
        }
        let guard = self.running.lock().await;
        if let Some(r) = guard.as_ref() {
            let base_names: HashSet<String> = base
                .iter()
                .filter_map(|t| t.get("name").and_then(|n| n.as_str()).map(str::to_string))
                .collect();
            for t in &r.tools {
                if let Some(n) = t.get("name").and_then(|v| v.as_str()) {
                    if !base_names.contains(n) {
                        base.push(t.clone());
                    }
                }
            }
        }
        base
    }

    pub async fn is_cua_tool(&self, name: &str) -> bool {
        self.running
            .lock()
            .await
            .as_ref()
            .map(|r| r.tool_names.contains(name))
            .unwrap_or(false)
    }

    /// CUA 도구 실행 포워딩.
    pub async fn call_tool(&self, name: &str, arguments: Value) -> Value {
        if !self.is_enabled().await {
            return json!({
                "isError": true,
                "content": [{ "type": "text", "text": format!("🔒 CUA GUI 제어 권한이 비활성화(OFF)되어 '{name}' 실행이 차단되었습니다.") }]
            });
        }
        let id = self.next_id();
        // RPC 대기(최대 60초) 동안 running 락을 잡지 않는다 → tools/list 등이 블록되지 않음
        let (stdin, pending) = {
            let guard = self.running.lock().await;
            let Some(r) = guard.as_ref() else {
                return json!({
                    "isError": true,
                    "content": [{ "type": "text", "text": "❌ CUA Driver 브리지가 연결되어 있지 않습니다." }]
                });
            };
            (r.stdin.clone(), r.pending.clone())
        };
        match Self::rpc_on(
            &stdin,
            &pending,
            id,
            "tools/call",
            json!({ "name": name, "arguments": arguments }),
            60,
        )
        .await
        {
            Ok(resp) => {
                if let Some(err) = resp.get("error") {
                    json!({
                        "isError": true,
                        "content": [{ "type": "text", "text": err.to_string() }]
                    })
                } else {
                    resp.get("result")
                        .cloned()
                        .unwrap_or_else(|| json!({ "content": [{ "type": "text", "text": "{}" }] }))
                }
            }
            Err(e) => json!({
                "isError": true,
                "content": [{ "type": "text", "text": format!("CUA 실행 오류 ({name}): {e}") }]
            }),
        }
    }
}

/// 공식 설치 스크립트로 `cua-driver` 를 자동 설치(또는 업데이트)하고 설치된 경로를 반환한다.
pub async fn install_cua_driver() -> anyhow::Result<PathBuf> {
    #[cfg(windows)]
    let out = {
        let mut cmd = Command::new("powershell.exe");
        crate::winproc::hide_console_tokio(&mut cmd);
        cmd.args([
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            "irm https://cua.ai/driver/install.ps1 | iex",
        ]);
        tokio::time::timeout(Duration::from_secs(120), cmd.output())
            .await
            .map_err(|_| anyhow::anyhow!("CUA 드라이버 설치 시간 초과 (120초)"))?
            .map_err(|e| anyhow::anyhow!("PowerShell 실행 실패: {e}"))?
    };

    #[cfg(not(windows))]
    let out = {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "curl -fsSL https://cua.ai/driver/install.sh | bash"]);
        tokio::time::timeout(Duration::from_secs(120), cmd.output())
            .await
            .map_err(|_| anyhow::anyhow!("CUA 드라이버 설치 시간 초과 (120초)"))?
            .map_err(|e| anyhow::anyhow!("설치 셸 실행 실패: {e}"))?
    };

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let detail = if !stderr.is_empty() { stderr } else { stdout };
        anyhow::bail!(
            "CUA 드라이버 설치 실패 (exit {:?}): {}",
            out.status.code(),
            detail
        );
    }

    CuaMcpBridge::find_exe().ok_or_else(|| {
        anyhow::anyhow!(
            "설치 스크립트는 완료되었지만 cua-driver.exe 를 찾지 못했습니다. 앱 또는 PC를 재시작해 보세요."
        )
    })
}
