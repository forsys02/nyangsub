//! Cloudflare Quick Tunnel (`cloudflared.exe`) 탐색·자동 설치·프로세스 관리.
//! - 탐색 순서: `%LOCALAPPDATA%\NyangSub\bin\cloudflared.exe` → PATH → exe 상위 폴더 `temp\cloudflared.exe`
//! - 미설치 시 GitHub 공식 릴리즈에서 자동 다운로드한다.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use regex::Regex;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{oneshot, Mutex};

use crate::config::Paths;

const CLOUDFLARED_URL: &str =
    "https://github.com/cloudflare/cloudflared/releases/latest/download/cloudflared-windows-amd64.exe";

pub struct TunnelHandle {
    pub url: String,
    child: Child,
}

impl TunnelHandle {
    pub async fn stop(mut self) {
        let _ = self.child.kill().await;
    }

    pub fn is_alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    /// 종료 경로 전용: 비동기 런타임 없이 cloudflared 자식을 즉시 회수한다.
    pub fn kill_blocking(&mut self) {
        if let Some(pid) = self.child.id() {
            let mut cmd = std::process::Command::new("taskkill");
            cmd.args(["/F", "/PID", &pid.to_string()]);
            crate::winproc::hide_console(&mut cmd);
            let _ = cmd.output();
        }
        let _ = self.child.start_kill();
    }
}

/// 시스템에서 `cloudflared.exe` 경로를 찾는다.
pub fn find_cloudflared(paths: &Paths) -> Option<PathBuf> {
    let local = paths.bin_dir.join("cloudflared.exe");
    if local.is_file() {
        return Some(local);
    }
    if let Some(path_env) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_env) {
            let p = dir.join("cloudflared.exe");
            if p.is_file() {
                return Some(p);
            }
        }
    }
    // exe 옆 또는 한 단계 위 temp/cloudflared.exe 폴백
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            for base in [Some(dir), dir.parent()] {
                if let Some(b) = base {
                    let c1 = b.join("temp").join("cloudflared.exe");
                    if c1.is_file() {
                        return Some(c1);
                    }
                    let c2 = b.join("cloudflared.exe");
                    if c2.is_file() {
                        return Some(c2);
                    }
                }
            }
        }
    }
    None
}

/// `cloudflared.exe` 가 없으면 공식 릴리즈에서 `bin_dir` 로 내려받는다.
pub fn ensure_cloudflared(paths: &Paths) -> anyhow::Result<PathBuf> {
    if let Some(found) = find_cloudflared(paths) {
        return Ok(found);
    }
    std::fs::create_dir_all(&paths.bin_dir)?;
    let dest = paths.bin_dir.join("cloudflared.exe");
    let tmp = paths.bin_dir.join("cloudflared.exe.tmp");
    let resp = ureq::get(CLOUDFLARED_URL)
        .call()
        .map_err(|e| anyhow::anyhow!("cloudflared 다운로드 실패: {e}"))?;
    let mut reader = resp.into_reader();
    let mut f = std::fs::File::create(&tmp)?;
    std::io::copy(&mut reader, &mut f)?;
    drop(f);
    std::fs::rename(&tmp, &dest).or_else(|_| {
        std::fs::copy(&tmp, &dest)?;
        let _ = std::fs::remove_file(&tmp);
        Ok::<(), std::io::Error>(())
    })?;
    Ok(dest)
}

/// Cloudflare Quick Tunnel (`trycloudflare.com`) 을 기동하고 공개 HTTPS URL 을 반환한다.
pub async fn start_quick_tunnel<F>(
    paths: &Paths,
    target_url: &str,
    on_log: F,
) -> anyhow::Result<TunnelHandle>
where
    F: Fn(String) + Send + Sync + 'static,
{
    let paths_clone = paths.clone();
    let exe = tokio::task::spawn_blocking(move || ensure_cloudflared(&paths_clone))
        .await
        .map_err(|e| anyhow::anyhow!("cloudflared 준비 오류: {e}"))??;

    let mut cmd = Command::new(&exe);
    crate::winproc::hide_console_tokio(&mut cmd);
    cmd.args(["tunnel", "--url", target_url])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);

    let mut child = cmd
        .spawn()
        .map_err(|e| anyhow::anyhow!("cloudflared 실행 실패: {e}"))?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let (tx, rx) = oneshot::channel::<String>();
    let tx_shared = Arc::new(Mutex::new(Some(tx)));
    let on_log = Arc::new(on_log);
    let url_re = Arc::new(Regex::new(r"https://[a-zA-Z0-9-]+\.trycloudflare\.com").unwrap());

    for stream in [
        stdout.map(|s| Box::new(BufReader::new(s)) as Box<dyn tokio::io::AsyncBufRead + Unpin + Send>),
        stderr.map(|s| Box::new(BufReader::new(s)) as Box<dyn tokio::io::AsyncBufRead + Unpin + Send>),
    ] {
        let Some(reader) = stream else { continue };
        let tx_s = tx_shared.clone();
        let logger = on_log.clone();
        let re = url_re.clone();
        tokio::spawn(async move {
            let mut lines = reader.lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if let Some(m) = re.find(&line) {
                    let found = m.as_str().to_string();
                    if let Some(sender) = tx_s.lock().await.take() {
                        let _ = sender.send(found);
                    }
                }
                if line.contains("ERR") || line.contains("trycloudflare.com") {
                    logger(format!("☁️ [Tunnel] {}", line.trim()));
                }
            }
        });
    }

    match tokio::time::timeout(Duration::from_secs(20), rx).await {
        Ok(Ok(url)) => Ok(TunnelHandle { url, child }),
        Ok(Err(_)) => {
            let _ = child.kill().await;
            anyhow::bail!("Cloudflare Quick Tunnel 이 URL 발급 전에 종료되었습니다")
        }
        Err(_) => {
            let _ = child.kill().await;
            anyhow::bail!("Cloudflare Quick Tunnel URL 발급 시간 초과 (20초)")
        }
    }
}
