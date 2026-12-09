//! Rust 네이티브 MCP PC 관리 도구 13종 (korea.srt.py / scripts/mcp_server.py 1:1 포팅).
//! - 파일: view_file, write_to_file, replace_file_content, list_dir, find_by_name, grep_search
//! - 쉘/Git: run_command, git_status, git_diff, git_commit, git_push
//! - 정보: get_workspace_info, get_nyangsub_status (get_srt_app_status 별칭 호환)

use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::Local;
use encoding_rs::{EUC_KR, UTF_16BE, UTF_16LE};
use regex::RegexBuilder;
use serde_json::{json, Value};

use crate::config::Paths;

pub const SERVER_NAME: &str = "mcpsrt";
pub const SERVER_VERSION: &str = "2.0.0-nyangsub";
pub const PROTOCOL_VERSION: &str = "2024-11-05";

/// 기본 도구 정의 목록 (MCP tools/list 응답용).
pub fn tools_registry() -> Vec<Value> {
    vec![
        json!({
            "name": "view_file",
            "description": "지정한 파일의 내용을 줄 번호와 함께 읽습니다. 시작 줄(start_line)과 끝 줄(end_line)을 지정하여 필요한 부분만 정밀하게 읽을 수 있습니다.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file_path": {"type": "string", "description": "읽을 파일의 절대 경로 또는 워크스페이스 기준 상대 경로"},
                    "start_line": {"type": "integer", "description": "시작 줄 번호 (1부터 시작, 생략 시 1)"},
                    "end_line": {"type": "integer", "description": "끝 줄 번호 (생략 시 파일 끝까지)"}
                },
                "required": ["file_path"]
            }
        }),
        json!({
            "name": "write_to_file",
            "description": "새 파일을 생성하거나 기존 파일 전체를 덮어씁니다. 상위 폴더가 없으면 자동으로 생성하며 수정 전 백업을 보존합니다.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file_path": {"type": "string", "description": "작성할 파일의 경로"},
                    "content": {"type": "string", "description": "파일에 작성할 텍스트 내용"},
                    "overwrite": {"type": "boolean", "description": "기존 파일이 있을 때 덮어쓸지 여부 (기본: true)"}
                },
                "required": ["file_path", "content"]
            }
        }),
        json!({
            "name": "replace_file_content",
            "description": "파일 내의 특정 텍스트 블록(target_content)을 새 내용(replacement_content)으로 정밀하게 교체합니다. 줄바꿈 및 인코딩이 자동 보정됩니다.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file_path": {"type": "string", "description": "수정할 파일 경로"},
                    "target_content": {"type": "string", "description": "교체할 기존 원본 문자열 (정확히 일치해야 함)"},
                    "replacement_content": {"type": "string", "description": "새로 대체할 문자열"},
                    "start_line": {"type": "integer", "description": "탐색 범위 시작 줄 번호 (선택)"},
                    "end_line": {"type": "integer", "description": "탐색 범위 끝 줄 번호 (선택)"},
                    "allow_multiple": {"type": "boolean", "description": "여러 개 일치 시 모두 교체할지 여부 (기본: false)"}
                },
                "required": ["file_path", "target_content", "replacement_content"]
            }
        }),
        json!({
            "name": "list_dir",
            "description": "디렉토리 내 파일 및 하위 폴더 목록을 조회합니다.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "dir_path": {"type": "string", "description": "조회할 디렉토리 경로 (생략 시 워크스페이스 루트)"},
                    "recursive": {"type": "boolean", "description": "하위 폴더까지 재귀적으로 조회할지 여부 (기본: false)"}
                }
            }
        }),
        json!({
            "name": "find_by_name",
            "description": "지정한 폴더 내에서 파일 이름 패턴이나 확장자로 파일을 검색합니다.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "pattern": {"type": "string", "description": "검색할 파일명 패턴 (예: *.py, *test* 등)"},
                    "search_dir": {"type": "string", "description": "검색을 시작할 디렉토리 (생략 시 워크스페이스 루트)"}
                },
                "required": ["pattern"]
            }
        }),
        json!({
            "name": "grep_search",
            "description": "파일 내용 중에서 특정 키워드나 정규식 패턴을 검색하여 일치하는 줄과 파일명을 반환합니다.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {"type": "string", "description": "검색할 키워드 또는 정규표현식"},
                    "search_dir": {"type": "string", "description": "검색 디렉토리 또는 파일 경로"},
                    "case_sensitive": {"type": "boolean", "description": "대소문자 구분 여부 (기본: false)"},
                    "is_regex": {"type": "boolean", "description": "정규식 여부 (기본: false)"}
                },
                "required": ["query"]
            }
        }),
        json!({
            "name": "run_command",
            "description": "터미널 쉘(PowerShell/CMD) 명령어를 실행하고 stdout/stderr 출력 결과를 반환합니다. 파이썬 실행, 컴파일, 빌드, 테스트, PC 관리에 사용합니다.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "command": {"type": "string", "description": "실행할 쉘 명령어"},
                    "cwd": {"type": "string", "description": "명령어를 실행할 작업 폴더 (생략 시 워크스페이스 루트)"},
                    "timeout": {"type": "integer", "description": "타임아웃(초) (기본: 60)"}
                },
                "required": ["command"]
            }
        }),
        json!({
            "name": "git_status",
            "description": "로컬 Git 저장소의 현재 변경 상태(수정된 파일, 스테이지된 파일, 브랜치 등)를 확인합니다.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "repo_path": {"type": "string", "description": "Git 저장소 경로 (생략 시 워크스페이스 루트)"}
                }
            }
        }),
        json!({
            "name": "git_diff",
            "description": "로컬 Git 저장소의 코드 변경 내역(diff)을 조회합니다.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file_path": {"type": "string", "description": "특정 파일의 diff만 볼 경우 파일 경로 (생략 시 전체)"}
                }
            }
        }),
        json!({
            "name": "git_commit",
            "description": "모든 변경사항을 git add하고 지정한 메시지로 커밋합니다.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "message": {"type": "string", "description": "커밋 메시지"}
                },
                "required": ["message"]
            }
        }),
        json!({
            "name": "git_push",
            "description": "현재 브랜치의 커밋을 원격 Git 저장소로 푸시합니다.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "remote": {"type": "string", "description": "원격 저장소 이름 (기본: origin)"},
                    "branch": {"type": "string", "description": "푸시할 브랜치 (기본: 현재 브랜치)"}
                }
            }
        }),
        json!({
            "name": "get_workspace_info",
            "description": "현재 워크스페이스 경로, OS 환경, 서버 버전 및 시스템 정보를 확인합니다.",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        }),
        json!({
            "name": "get_srt_app_status",
            "description": "냥자막(NyangSub) 및 워크스페이스의 현재 상태, 작업 큐 통계, 최근 로그를 확인합니다.",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        }),
    ]
}

pub fn is_base_tool(name: &str) -> bool {
    matches!(
        name,
        "view_file"
            | "write_to_file"
            | "replace_file_content"
            | "list_dir"
            | "find_by_name"
            | "grep_search"
            | "run_command"
            | "git_status"
            | "git_diff"
            | "git_commit"
            | "git_push"
            | "get_workspace_info"
            | "get_srt_app_status"
            | "get_nyangsub_status"
    )
}

fn ok_text(text: String) -> Value {
    json!({ "content": [{ "type": "text", "text": text }] })
}

fn err_text(text: String) -> Value {
    json!({ "isError": true, "content": [{ "type": "text", "text": text }] })
}

fn resolve_path(target: Option<&str>, workspace: &Path) -> PathBuf {
    let Some(raw) = target.map(str::trim).filter(|s| !s.is_empty()) else {
        return workspace.to_path_buf();
    };
    let p = Path::new(raw);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        workspace.join(p)
    }
}

/// UTF-8 → EUC-KR(CP949) → UTF-16LE/BE → lossy UTF-8 순으로 안전하게 디코딩한다.
fn decode_bytes(raw: &[u8]) -> (String, &'static str) {
    if raw.starts_with(&[0xFF, 0xFE]) {
        let (cow, _, _) = UTF_16LE.decode(&raw[2..]);
        return (cow.into_owned(), "utf-16le");
    }
    if raw.starts_with(&[0xFE, 0xFF]) {
        let (cow, _, _) = UTF_16BE.decode(&raw[2..]);
        return (cow.into_owned(), "utf-16be");
    }
    if raw.starts_with(&[0xEF, 0xBB, 0xBF]) {
        if let Ok(s) = std::str::from_utf8(&raw[3..]) {
            return (s.to_string(), "utf-8-bom");
        }
    }
    if let Ok(s) = std::str::from_utf8(raw) {
        return (s.to_string(), "utf-8");
    }
    let (cow, _, had_err) = EUC_KR.decode(raw);
    if !had_err {
        return (cow.into_owned(), "cp949");
    }
    (String::from_utf8_lossy(raw).into_owned(), "utf-8-lossy")
}

fn decode_console_bytes(raw: &[u8]) -> String {
    if let Ok(s) = std::str::from_utf8(raw) {
        return s.to_string();
    }
    let (cow, _, _) = EUC_KR.decode(raw);
    cow.into_owned()
}

fn normalize_newlines(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\r', "\n")
}

fn make_backup(file_path: &Path, backup_root: &Path) -> Option<String> {
    if !file_path.is_file() {
        return None;
    }
    let _ = std::fs::create_dir_all(backup_root);
    let ts = Local::now().format("%Y%m%d_%H%M%S").to_string();
    let base = file_path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "file".into());
    let dest = backup_root.join(format!("{base}.{ts}.bak"));
    std::fs::copy(file_path, &dest)
        .ok()
        .map(|_| dest.to_string_lossy().to_string())
}

/// 단순 글롭 패턴(`*`, `?`)을 대소문자 무시 정규식으로 변환.
fn glob_match_ci(pattern: &str, text: &str) -> bool {
    let mut re = String::from("^");
    for ch in pattern.chars() {
        match ch {
            '*' => re.push_str(".*"),
            '?' => re.push('.'),
            other => re.push_str(&regex::escape(&other.to_string())),
        }
    }
    re.push('$');
    RegexBuilder::new(&re)
        .case_insensitive(true)
        .build()
        .map(|r| r.is_match(text))
        .unwrap_or(false)
}

fn should_skip_dir_name(name: &str) -> bool {
    matches!(
        name,
        ".git" | "__pycache__" | "node_modules" | "target" | ".venv" | "venv"
    )
}

fn is_searchable_text_ext(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "py" | "rs"
            | "ts"
            | "tsx"
            | "js"
            | "jsx"
            | "json"
            | "toml"
            | "txt"
            | "md"
            | "html"
            | "css"
            | "sh"
            | "bat"
            | "ps1"
            | "yml"
            | "yaml"
            | "sql"
            | "xml"
            | "ini"
            | "conf"
            | "cfg"
            | "env"
            | "srt"
    )
}

fn rel_display(path: &Path, base: &Path) -> String {
    path.strip_prefix(base)
        .unwrap_or(path)
        .to_string_lossy()
        .to_string()
}

/// 비동기 MCP 도구 실행기.
pub async fn execute_tool(
    tool_name: &str,
    args: &Value,
    workspace: &Path,
    paths: &Paths,
) -> Value {
    match tool_name {
        "view_file" => {
            let ws = workspace.to_path_buf();
            let a = args.clone();
            tokio::task::spawn_blocking(move || tool_view_file(&a, &ws))
                .await
                .unwrap_or_else(|e| err_text(format!("실행 오류: {e}")))
        }
        "write_to_file" => {
            let ws = workspace.to_path_buf();
            let bk = paths.data_dir.join("mcp_backups");
            let a = args.clone();
            tokio::task::spawn_blocking(move || tool_write_file(&a, &ws, &bk))
                .await
                .unwrap_or_else(|e| err_text(format!("실행 오류: {e}")))
        }
        "replace_file_content" => {
            let ws = workspace.to_path_buf();
            let bk = paths.data_dir.join("mcp_backups");
            let a = args.clone();
            tokio::task::spawn_blocking(move || tool_replace_content(&a, &ws, &bk))
                .await
                .unwrap_or_else(|e| err_text(format!("실행 오류: {e}")))
        }
        "list_dir" => {
            let ws = workspace.to_path_buf();
            let a = args.clone();
            tokio::task::spawn_blocking(move || tool_list_dir(&a, &ws))
                .await
                .unwrap_or_else(|e| err_text(format!("실행 오류: {e}")))
        }
        "find_by_name" => {
            let ws = workspace.to_path_buf();
            let a = args.clone();
            tokio::task::spawn_blocking(move || tool_find_by_name(&a, &ws))
                .await
                .unwrap_or_else(|e| err_text(format!("실행 오류: {e}")))
        }
        "grep_search" => {
            let ws = workspace.to_path_buf();
            let a = args.clone();
            tokio::task::spawn_blocking(move || tool_grep_search(&a, &ws))
                .await
                .unwrap_or_else(|e| err_text(format!("실행 오류: {e}")))
        }
        "run_command" => tool_run_command(args, workspace).await,
        "git_status" => tool_git_status(args, workspace).await,
        "git_diff" => tool_git_diff(args, workspace).await,
        "git_commit" => tool_git_commit(args, workspace).await,
        "git_push" => tool_git_push(args, workspace).await,
        "get_workspace_info" => {
            let info = json!({
                "server_name": SERVER_NAME,
                "server_version": SERVER_VERSION,
                "protocol_version": PROTOCOL_VERSION,
                "host_app": "nyangsub",
                "workspace_root": workspace.to_string_lossy(),
                "platform": std::env::consts::OS,
                "arch": std::env::consts::ARCH,
                "time": Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
            });
            ok_text(serde_json::to_string_pretty(&info).unwrap_or_default())
        }
        "get_srt_app_status" | "get_nyangsub_status" => {
            let ws = workspace.to_path_buf();
            let p = paths.clone();
            tokio::task::spawn_blocking(move || tool_app_status(&ws, &p))
                .await
                .unwrap_or_else(|e| err_text(format!("실행 오류: {e}")))
        }
        _ => err_text(format!("알 수 없는 도구 이름입니다: {tool_name}")),
    }
}

fn tool_view_file(args: &Value, workspace: &Path) -> Value {
    let path = resolve_path(args.get("file_path").and_then(|v| v.as_str()), workspace);
    if !path.exists() {
        return err_text(format!("파일을 찾을 수 없습니다: {}", path.display()));
    }
    if !path.is_file() {
        return err_text(format!("지정한 경로가 파일이 아닙니다: {}", path.display()));
    }
    let raw = match std::fs::read(&path) {
        Ok(b) => b,
        Err(e) => return err_text(format!("파일 읽기 실패: {e}")),
    };
    let (text, enc) = decode_bytes(&raw);
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let total_lines = lines.len();
    let start_line = args
        .get("start_line")
        .and_then(|v| v.as_u64())
        .map(|v| v.max(1) as usize)
        .unwrap_or(1);
    let end_line = args
        .get("end_line")
        .and_then(|v| v.as_u64())
        .map(|v| (v as usize).min(total_lines))
        .unwrap_or(total_lines);

    if total_lines == 0 {
        let res = json!({
            "file_path": path.to_string_lossy(),
            "total_lines": 0,
            "start_line": 1,
            "end_line": 0,
            "encoding": enc,
            "content": ""
        });
        return ok_text(serde_json::to_string_pretty(&res).unwrap_or_default());
    }
    if start_line > total_lines {
        let res = json!({
            "total_lines": total_lines,
            "encoding": enc,
            "lines": "",
            "message": format!("시작 줄 번호({start_line})가 전체 줄 수({total_lines})보다 큽니다.")
        });
        return ok_text(serde_json::to_string_pretty(&res).unwrap_or_default());
    }
    let end_eff = end_line.max(start_line).min(total_lines);
    let mut numbered = String::new();
    for (idx, line) in lines[(start_line - 1)..end_eff].iter().enumerate() {
        numbered.push_str(&format!("{:6}: {}", start_line + idx, line));
    }
    let res = json!({
        "file_path": path.to_string_lossy(),
        "total_lines": total_lines,
        "start_line": start_line,
        "end_line": end_eff,
        "encoding": enc,
        "content": numbered
    });
    ok_text(serde_json::to_string_pretty(&res).unwrap_or_default())
}

fn tool_write_file(args: &Value, workspace: &Path, backup_root: &Path) -> Value {
    let path = resolve_path(args.get("file_path").and_then(|v| v.as_str()), workspace);
    let content = args.get("content").and_then(|v| v.as_str()).unwrap_or("");
    let overwrite = args.get("overwrite").and_then(|v| v.as_bool()).unwrap_or(true);

    if path.exists() && !overwrite {
        return err_text(format!(
            "파일이 이미 존재합니다. 덮어쓰려면 overwrite=true 로 설정하세요: {}",
            path.display()
        ));
    }
    if let Some(parent) = path.parent() {
        if let Err(e) = std::fs::create_dir_all(parent) {
            return err_text(format!("상위 폴더 생성 실패: {e}"));
        }
    }
    let _bk = make_backup(&path, backup_root);
    let bytes = content.as_bytes();
    if let Err(e) = std::fs::write(&path, bytes) {
        return err_text(format!("파일 저장 실패: {e}"));
    }
    ok_text(format!(
        "✅ 파일 저장 완료: {} ({} bytes)",
        path.display(),
        bytes.len()
    ))
}

fn tool_replace_content(args: &Value, workspace: &Path, backup_root: &Path) -> Value {
    let path = resolve_path(args.get("file_path").and_then(|v| v.as_str()), workspace);
    if !path.is_file() {
        return err_text(format!("파일을 찾을 수 없습니다: {}", path.display()));
    }
    let target = args
        .get("target_content")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let repl = args
        .get("replacement_content")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if target.is_empty() {
        return err_text("target_content 가 비어 있습니다.".into());
    }
    let start_line = args.get("start_line").and_then(|v| v.as_u64()).map(|v| v as usize);
    let end_line = args.get("end_line").and_then(|v| v.as_u64()).map(|v| v as usize);
    let allow_multiple = args
        .get("allow_multiple")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let raw = match std::fs::read(&path) {
        Ok(b) => b,
        Err(e) => return err_text(format!("파일 읽기 실패: {e}")),
    };
    let is_crlf = raw.windows(2).any(|w| w == b"\r\n");
    let (full_text, enc) = decode_bytes(&raw);
    let norm_full = normalize_newlines(&full_text);
    let norm_target = normalize_newlines(target);
    let norm_repl = normalize_newlines(repl);

    let new_full = if let (Some(sl), Some(el)) = (start_line, end_line) {
        let lines: Vec<&str> = norm_full.split_inclusive('\n').collect();
        let total = lines.len();
        let s = sl.max(1).min(total.max(1));
        let e = el.min(total);
        if s > e || total == 0 {
            return err_text(format!("잘못된 줄 범위입니다: {s}~{e} (전체 {total}줄)"));
        }
        let prefix: String = lines[..(s - 1)].concat();
        let scope: String = lines[(s - 1)..e].concat();
        let suffix: String = lines[e..].concat();
        let count = scope.matches(&norm_target).count();
        if count == 0 {
            return err_text(format!(
                "지정된 줄 범위({s}~{e}) 내에서 target_content 를 찾을 수 없습니다."
            ));
        }
        if count > 1 && !allow_multiple {
            return err_text(format!(
                "지정된 줄 범위 내에서 target_content 가 {count}번 발견되었습니다. 범위를 좁히거나 allow_multiple=true 를 사용하세요."
            ));
        }
        let replaced = if allow_multiple {
            scope.replace(&norm_target, &norm_repl)
        } else {
            scope.replacen(&norm_target, &norm_repl, 1)
        };
        format!("{prefix}{replaced}{suffix}")
    } else {
        let count = norm_full.matches(&norm_target).count();
        if count == 0 {
            return err_text("파일 전체에서 target_content 를 찾을 수 없습니다.".into());
        }
        if count > 1 && !allow_multiple {
            return err_text(format!(
                "파일 전체에서 target_content 가 {count}번 발견되었습니다. 고유한 범위를 지정하거나 allow_multiple=true 를 사용하세요."
            ));
        }
        if allow_multiple {
            norm_full.replace(&norm_target, &norm_repl)
        } else {
            norm_full.replacen(&norm_target, &norm_repl, 1)
        }
    };

    let final_text = if is_crlf {
        new_full.replace('\n', "\r\n")
    } else {
        new_full
    };
    let _bk = make_backup(&path, backup_root);

    let out_bytes: Vec<u8> = match enc {
        "cp949" => EUC_KR.encode(&final_text).0.into_owned(),
        "utf-8-bom" => {
            let mut v = vec![0xEF, 0xBB, 0xBF];
            v.extend_from_slice(final_text.as_bytes());
            v
        }
        // [수정] UTF-16 파일은 원래 인코딩(BOM 포함) 그대로 되쓴다
        "utf-16le" => {
            let mut v = vec![0xFF, 0xFE];
            v.extend_from_slice(&UTF_16LE.encode(&final_text).0);
            v
        }
        "utf-16be" => {
            let mut v = vec![0xFE, 0xFF];
            v.extend_from_slice(&UTF_16BE.encode(&final_text).0);
            v
        }
        _ => final_text.into_bytes(),
    };
    if let Err(e) = std::fs::write(&path, out_bytes) {
        return err_text(format!("파일 쓰기 실패: {e}"));
    }
    ok_text(format!("✅ 파일 내용 치환 성공: {}", path.display()))
}

fn tool_list_dir(args: &Value, workspace: &Path) -> Value {
    let dir_path = resolve_path(args.get("dir_path").and_then(|v| v.as_str()), workspace);
    let recursive = args
        .get("recursive")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if !dir_path.is_dir() {
        return err_text(format!("디렉토리가 존재하지 않습니다: {}", dir_path.display()));
    }

    let mut items = Vec::new();
    if recursive {
        let mut stack = vec![dir_path.clone()];
        while let Some(cur) = stack.pop() {
            if items.len() >= 1000 {
                break;
            }
            let Ok(rd) = std::fs::read_dir(&cur) else { continue };
            for entry in rd.flatten() {
                let p = entry.path();
                let name = entry.file_name().to_string_lossy().to_string();
                if should_skip_dir_name(&name) {
                    continue;
                }
                let is_dir = p.is_dir();
                if is_dir {
                    items.push(json!({ "path": rel_display(&p, &dir_path), "isDir": true }));
                    stack.push(p);
                } else {
                    let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
                    items.push(json!({ "path": rel_display(&p, &dir_path), "isDir": false, "size": size }));
                }
                if items.len() >= 1000 {
                    break;
                }
            }
        }
    } else if let Ok(rd) = std::fs::read_dir(&dir_path) {
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if matches!(name.as_str(), ".git" | "__pycache__") {
                continue;
            }
            let p = entry.path();
            let is_dir = p.is_dir();
            let size = if is_dir {
                0
            } else {
                entry.metadata().map(|m| m.len()).unwrap_or(0)
            };
            items.push(json!({ "name": name, "isDir": is_dir, "sizeBytes": size }));
        }
    }
    let res = json!({
        "directory": dir_path.to_string_lossy(),
        "items": items
    });
    ok_text(serde_json::to_string_pretty(&res).unwrap_or_default())
}

fn tool_find_by_name(args: &Value, workspace: &Path) -> Value {
    let pattern = args.get("pattern").and_then(|v| v.as_str()).unwrap_or("*");
    let search_dir = resolve_path(args.get("search_dir").and_then(|v| v.as_str()), workspace);
    if !search_dir.exists() {
        return err_text(format!("경로가 존재하지 않습니다: {}", search_dir.display()));
    }
    let mut matches = Vec::new();
    let mut stack = vec![search_dir.clone()];
    while let Some(cur) = stack.pop() {
        if matches.len() >= 100 {
            break;
        }
        let Ok(rd) = std::fs::read_dir(&cur) else { continue };
        for entry in rd.flatten() {
            let p = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            if p.is_dir() {
                if !should_skip_dir_name(&name) {
                    stack.push(p);
                }
            } else if glob_match_ci(pattern, &name) {
                let sz = entry.metadata().map(|m| m.len()).unwrap_or(0);
                matches.push(json!({
                    "name": name,
                    "path": rel_display(&p, &search_dir),
                    "full_path": p.to_string_lossy(),
                    "sizeBytes": sz
                }));
                if matches.len() >= 100 {
                    break;
                }
            }
        }
    }
    let res = json!({ "pattern": pattern, "matches": matches });
    ok_text(serde_json::to_string_pretty(&res).unwrap_or_default())
}

fn tool_grep_search(args: &Value, workspace: &Path) -> Value {
    let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
    let search_dir = resolve_path(args.get("search_dir").and_then(|v| v.as_str()), workspace);
    let case_sens = args
        .get("case_sensitive")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let is_regex = args.get("is_regex").and_then(|v| v.as_bool()).unwrap_or(false);

    let pat_str = if is_regex {
        query.to_string()
    } else {
        regex::escape(query)
    };
    let re = match RegexBuilder::new(&pat_str)
        .case_insensitive(!case_sens)
        .build()
    {
        Ok(r) => r,
        Err(e) => return err_text(format!("정규식 컴파일 오류: {e}")),
    };

    let mut targets = Vec::new();
    if search_dir.is_file() {
        targets.push(search_dir.clone());
    } else if search_dir.is_dir() {
        let mut stack = vec![search_dir.clone()];
        while let Some(cur) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&cur) else { continue };
            for entry in rd.flatten() {
                let p = entry.path();
                let name = entry.file_name().to_string_lossy().to_string();
                if p.is_dir() {
                    if !should_skip_dir_name(&name)
                        && !matches!(name.as_str(), "backups" | "models_cache" | "dist")
                    {
                        stack.push(p);
                    }
                } else if is_searchable_text_ext(&p) {
                    targets.push(p);
                }
            }
        }
    } else {
        return err_text(format!("검색 경로가 없습니다: {}", search_dir.display()));
    }

    let mut results = Vec::new();
    'outer: for fp in targets {
        let Ok(raw) = std::fs::read(&fp) else { continue };
        if raw.len() > 20 * 1024 * 1024 {
            continue;
        }
        let text = String::from_utf8_lossy(&raw);
        for (idx, line) in text.lines().enumerate() {
            if re.is_match(line) {
                results.push(json!({
                    "file": rel_display(&fp, workspace),
                    "line": idx + 1,
                    "text": line.trim()
                }));
                if results.len() >= 150 {
                    break 'outer;
                }
            }
        }
    }

    let res = json!({
        "query": query,
        "count": results.len(),
        "results": results
    });
    ok_text(serde_json::to_string_pretty(&res).unwrap_or_default())
}

async fn tool_run_command(args: &Value, workspace: &Path) -> Value {
    let command = args.get("command").and_then(|v| v.as_str()).unwrap_or("");
    if command.trim().is_empty() {
        return err_text("command 가 비어 있습니다.".into());
    }
    let cwd = resolve_path(args.get("cwd").and_then(|v| v.as_str()), workspace);
    let timeout_secs = args
        .get("timeout")
        .and_then(|v| v.as_u64())
        .unwrap_or(60)
        .clamp(1, 600);

    let mut cmd = tokio::process::Command::new("powershell.exe");
    crate::winproc::hide_console_tokio(&mut cmd);
    cmd.args([
        "-NoProfile",
        "-ExecutionPolicy",
        "Bypass",
        "-Command",
        command,
    ]);
    if cwd.is_dir() {
        cmd.current_dir(&cwd);
    }
    cmd.stdout(std::process::Stdio::piped());
    cmd.stderr(std::process::Stdio::piped());
    cmd.kill_on_drop(true);

    match tokio::time::timeout(Duration::from_secs(timeout_secs), cmd.output()).await {
        Ok(Ok(out)) => {
            let res = json!({
                "exit_code": out.status.code().unwrap_or(-1),
                "stdout": decode_console_bytes(&out.stdout),
                "stderr": decode_console_bytes(&out.stderr),
                "cwd": cwd.to_string_lossy()
            });
            ok_text(serde_json::to_string_pretty(&res).unwrap_or_default())
        }
        Ok(Err(e)) => err_text(format!("명령 실행 실패: {e}")),
        Err(_) => err_text(format!("명령 실행 시간 초과 ({timeout_secs}초)")),
    }
}

async fn run_git(git_args: &[String], cwd: &Path) -> Value {
    let mut cmd = tokio::process::Command::new("git");
    crate::winproc::hide_console_tokio(&mut cmd);
    cmd.args(git_args);
    if cwd.is_dir() {
        cmd.current_dir(cwd);
    }
    cmd.stdout(std::process::Stdio::piped());
    cmd.stderr(std::process::Stdio::piped());
    match tokio::time::timeout(Duration::from_secs(60), cmd.output()).await {
        Ok(Ok(out)) => {
            let stdout = decode_console_bytes(&out.stdout);
            let stderr = decode_console_bytes(&out.stderr);
            let text = if !stdout.trim().is_empty() {
                stdout
            } else if !stderr.trim().is_empty() {
                stderr
            } else {
                "(출력 없음)".into()
            };
            ok_text(text)
        }
        Ok(Err(e)) => err_text(format!("git 실행 실패: {e}")),
        Err(_) => err_text("git 실행 시간 초과 (60초)".into()),
    }
}

async fn tool_git_status(args: &Value, workspace: &Path) -> Value {
    let repo = resolve_path(args.get("repo_path").and_then(|v| v.as_str()), workspace);
    run_git(&["status".into(), "-s".into(), "-b".into()], &repo).await
}

async fn tool_git_diff(args: &Value, workspace: &Path) -> Value {
    let mut gargs = vec!["diff".to_string()];
    if let Some(fp) = args
        .get("file_path")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
    {
        let resolved = resolve_path(Some(fp), workspace);
        gargs.push(resolved.to_string_lossy().to_string());
    }
    let res = run_git(&gargs, workspace).await;
    if res
        .pointer("/content/0/text")
        .and_then(|v| v.as_str())
        .map(|s| s == "(출력 없음)")
        .unwrap_or(false)
    {
        return ok_text("(변경사항 없음)".into());
    }
    res
}

async fn tool_git_commit(args: &Value, workspace: &Path) -> Value {
    let msg = args
        .get("message")
        .and_then(|v| v.as_str())
        .unwrap_or("Update via NyangSub MCP Server");
    let _ = run_git(&["add".into(), ".".into()], workspace).await;
    run_git(&["commit".into(), "-m".into(), msg.into()], workspace).await
}

async fn tool_git_push(args: &Value, workspace: &Path) -> Value {
    let remote = args
        .get("remote")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("origin");
    let mut gargs = vec!["push".into(), remote.into()];
    if let Some(br) = args
        .get("branch")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
    {
        gargs.push(br.into());
    }
    run_git(&gargs, workspace).await
}

fn tool_app_status(workspace: &Path, paths: &Paths) -> Value {
    let mut status = json!({
        "time": Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        "host_app": "nyangsub",
        "workspace": workspace.to_string_lossy(),
        "data_dir": paths.data_dir.to_string_lossy(),
        "db_exists": paths.db_file().is_file(),
    });
    if let Ok(db) = crate::db::Db::open(&paths.db_file()) {
        if let Ok(jobs) = db.all_jobs_lite() {
            let total = jobs.len();
            let harvested = jobs.iter().filter(|j| j.state == "harvested").count();
            let sent = jobs.iter().filter(|j| j.state == "sent").count();
            status["jobs_total"] = json!(total);
            status["jobs_harvested"] = json!(harvested);
            status["jobs_sent"] = json!(sent);
        }
    }
    if let Ok(conn) = rusqlite::Connection::open(&paths.db_file()) {
        if let Ok(mut stmt) =
            conn.prepare("SELECT at, state, message FROM events ORDER BY id DESC LIMIT 15")
        {
            if let Ok(rows) = stmt.query_map([], |r| {
                let at: String = r.get(0)?;
                let st: Option<String> = r.get(1)?;
                let msg: Option<String> = r.get(2)?;
                Ok(format!("[{at}] {} {}", st.unwrap_or_default(), msg.unwrap_or_default()))
            }) {
                let recent: Vec<String> = rows.flatten().collect();
                status["recent_events"] = json!(recent);
            }
        }
    }
    ok_text(serde_json::to_string_pretty(&status).unwrap_or_default())
}
