//! HTML 미리보기용 임시 로컬 웹서버.
//! YouTube IFrame 플레이어는 file:// 오리진을 거부(에러 153)하므로,
//! 오버레이 HTML 은 잠깐 http 로 서빙해야 브라우저에서 재생된다.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::time::{Duration, Instant};

/// 후보 포트 중 처음 비는 포트로 `file` 의 폴더를 서빙하고 미리보기 URL 을 돌려준다.
/// 서버는 데몬 스레드로 돌며 `ttl` 이 지나면 스스로 문을 닫는다 (앱 종료 시에도 즉시 소멸).
pub fn serve_preview(file: &Path, ports: &[u16], ttl: Duration) -> Result<String, String> {
    if !file.is_file() {
        return Err(format!("파일이 없습니다: {}", file.display()));
    }
    let root = file.parent().unwrap_or(Path::new(".")).to_path_buf();
    let name = file
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "파일명을 읽을 수 없습니다".to_string())?
        .to_string();

    let (listener, port) = ports
        .iter()
        .find_map(|&p| TcpListener::bind(("127.0.0.1", p)).ok().map(|l| (l, p)))
        .ok_or_else(|| format!("미리보기 포트를 열 수 없습니다 (시도: {ports:?})"))?;
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;

    std::thread::spawn(move || {
        let deadline = Instant::now() + ttl;
        while Instant::now() < deadline {
            match listener.accept() {
                Ok((stream, _)) => {
                    let _ = handle(stream, &root);
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(_) => break,
            }
        }
    });

    Ok(format!("http://127.0.0.1:{port}/{name}"))
}

fn handle(mut stream: TcpStream, root: &Path) -> std::io::Result<()> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
    let mut buf = [0u8; 8192];
    let n = stream.read(&mut buf)?;
    let req = String::from_utf8_lossy(&buf[..n]);
    let path = req
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .unwrap_or("/");
    let path = percent_decode(path.split(['?', '#']).next().unwrap_or("/"));
    let rel = path.trim_start_matches('/');
    let rel = if rel.is_empty() { "index.html" } else { rel };
    // 경로 탈출(../) 방지
    if rel.split(['/', '\\']).any(|s| s == "..") {
        return respond(&mut stream, 400, "text/plain; charset=utf-8", b"bad path");
    }
    let target = root.join(rel);
    match std::fs::read(&target) {
        Ok(body) => respond(&mut stream, 200, content_type(&target), &body),
        Err(_) => respond(&mut stream, 404, "text/plain; charset=utf-8", b"not found"),
    }
}

fn respond(stream: &mut TcpStream, code: u16, ctype: &str, body: &[u8]) -> std::io::Result<()> {
    let reason = match code {
        200 => "OK",
        400 => "Bad Request",
        _ => "Not Found",
    };
    let head = format!(
        "HTTP/1.1 {code} {reason}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or(""), 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn content_type(p: &Path) -> &'static str {
    match p
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("html") | Some("htm") => "text/html; charset=utf-8",
        Some("srt") | Some("vtt") | Some("txt") => "text/plain; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("json") => "application/json",
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("svg") => "image/svg+xml",
        Some("mp4") => "video/mp4",
        Some("webm") => "video/webm",
        Some("woff2") => "font/woff2",
        _ => "application/octet-stream",
    }
}

/// 서버를 띄우지 않고 URL 만 만들 때 쓰는 후보 포트 목록.
pub const PREVIEW_PORTS: [u16; 5] = [8788, 8789, 8790, 8791, 8792];

/// 기본 미리보기 TTL (잠깐 열어두는 용도).
pub const PREVIEW_TTL: Duration = Duration::from_secs(30 * 60);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_percent() {
        assert_eq!(percent_decode("%ED%95%9C.html"), "한.html");
        assert_eq!(percent_decode("plain.srt"), "plain.srt");
    }

    #[test]
    fn serves_file_over_http() {
        let dir = std::env::temp_dir().join(format!("nyangsub_prev_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("a.html");
        std::fs::write(&f, b"<h1>hi</h1>").unwrap();
        let url = serve_preview(&f, &[18788, 18789, 18790, 18791, 18792], Duration::from_secs(5)).unwrap();
        assert!(url.starts_with("http://127.0.0.1:18788/a.html"));
        let body = TcpStream::connect("127.0.0.1:18788")
            .and_then(|mut s| {
                s.write_all(b"GET /a.html HTTP/1.1\r\nHost: x\r\n\r\n")?;
                let mut out = String::new();
                s.read_to_string(&mut out)?;
                Ok(out)
            })
            .unwrap();
        assert!(body.contains("<h1>hi</h1>"));
        std::fs::remove_dir_all(&dir).ok();
    }
}
