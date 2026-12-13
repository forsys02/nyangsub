//! Rust 네이티브 MCP PC 관리 · 페르소나 · 생활 서비스 통합 도구 31종.
//! - 파일: view_file, write_to_file, replace_file_content, list_dir, find_by_name, grep_search, pc_file_ops
//! - 쉘/Git: run_command, git_status, git_diff, git_commit, git_push
//! - 웹/정보/앱: web_fetch, get_workspace_info, get_srt_app_status (get_nyangsub_status 별칭), nyangsub_control
//! - PC 생활 서비스: pc_capture_screen, pc_get_active_context, pc_system_info, pc_window_process, pc_media_control, pc_open, pc_clipboard, pc_notify
//! - 미디어/문서: media_toolkit, pc_make_pptx, pc_make_report
//! - 페르소나: persona_get_context, persona_send_reply, persona_memory_save, persona_memory_list

use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::Local;
use encoding_rs::{EUC_KR, UTF_16BE, UTF_16LE};
use regex::RegexBuilder;
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter};

use crate::config::Paths;
use crate::db::Db;

pub const SERVER_NAME: &str = "mcpsrt";
pub const SERVER_VERSION: &str = "2.1.0-nyangsub";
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
        json!({
            "name": "persona_get_context",
            "description": "냥자막 페르소나 채팅방의 세션 정보, 페르소나 설정, 최근 대화 내역 및 첨부 이미지 경로를 SQLite에서 직접 조회합니다.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": {"type": "string", "description": "조회할 세션 ID (생략 시 가장 최근 대화 세션)"},
                    "limit": {"type": "integer", "description": "가져올 최근 메시지 수 (기본: 20)"}
                }
            }
        }),
        json!({
            "name": "persona_send_reply",
            "description": "냥자막 페르소나 채팅방 SQLite에 AI의 답장을 직접 기록합니다. 브라우저 DOM 파싱 없이 채팅방에 즉시 반영됩니다.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": {"type": "string", "description": "답장을 기록할 세션 ID"},
                    "content": {"type": "string", "description": "페르소나 답장 본문"},
                    "image_path": {"type": "string", "description": "로컬 이미지 파일 경로 (선택)"},
                    "image_tag": {"type": "string", "description": "이미지 식별 태그 (선택)"}
                },
                "required": ["session_id", "content"]
            }
        }),
        json!({
            "name": "persona_memory_save",
            "description": "사용자의 취향, 약속, 진행 중인 프로젝트, 호칭 등 오래 기억해야 할 핵심 사실을 로컬 SQLite 장기 기억에 저장합니다.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "content": {"type": "string", "description": "기억할 사실 한 문장 (간결하게)"},
                    "scope": {"type": "string", "description": "기억 범위: 'global'(모든 페르소나 공용, 기본) 또는 특정 session_id"},
                    "category": {"type": "string", "description": "분류: fact | preference | schedule | project | emotion"},
                    "importance": {"type": "integer", "description": "중요도 1~5 (기본 3)"}
                },
                "required": ["content"]
            }
        }),
        json!({
            "name": "persona_memory_list",
            "description": "저장된 페르소나 장기 기억 목록을 조회하거나, delete_id 로 특정 기억을 삭제합니다.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "scope": {"type": "string", "description": "특정 session_id (생략 시 전체 조회)"},
                    "limit": {"type": "integer", "description": "최대 조회 수 (기본 30)"},
                    "delete_id": {"type": "integer", "description": "삭제할 기억 ID (선택)"}
                }
            }
        }),
        json!({
            "name": "pc_get_active_context",
            "description": "현재 PC에서 사용자가 무엇을 하고 있는지 한 번에 조회합니다 (활성 창 제목/프로세스, 열린 창 목록, 팟플레이어 현재 재생 파일, 클립보드 미리보기, 현재 시각).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "include_clipboard": {"type": "boolean", "description": "클립보드 텍스트 포함 여부 (기본: true)"}
                }
            }
        }),
        json!({
            "name": "pc_capture_screen",
            "description": "현재 PC 전체 화면 또는 활성 창을 빠르게 PNG 이미지로 캡처해 로컬에 저장합니다 (CUA OFF 상태에서도 동작).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "active_window": {"type": "boolean", "description": "true 면 현재 활성 창만 캡처, false 면 주 모니터 전체 캡처 (기본: false)"}
                }
            }
        }),
        json!({
            "name": "pc_system_info",
            "description": "PC의 CPU 사용률, 메모리(RAM) 사용량, 드라이브별 남은 디스크 용량, 가동 시간 등 시스템 상태를 조회합니다.",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        }),
        json!({
            "name": "pc_media_control",
            "description": "PC 시스템 볼륨 및 미디어 재생을 제어합니다 (volume_up, volume_down, mute_toggle, play_pause, next, prev, stop).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["volume_up", "volume_down", "mute_toggle", "play_pause", "next", "prev", "stop"],
                        "description": "수행할 미디어/볼륨 제어 동작"
                    },
                    "steps": {"type": "integer", "description": "볼륨 조절 반복 횟수 (1~20, 기본 2)"}
                },
                "required": ["action"]
            }
        }),
        json!({
            "name": "pc_open",
            "description": "PC에서 웹 URL, 앱(notepad/calc/explorer/mspaint/taskmgr 등), 또는 로컬 파일/폴더를 엽니다.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "target": {"type": "string", "description": "열 대상 (https://... URL, 앱 이름, 또는 로컬 파일/폴더 경로)"},
                    "reveal_in_explorer": {"type": "boolean", "description": "로컬 파일일 때 탐색기에서 선택 표시로 열기 (기본: false)"}
                },
                "required": ["target"]
            }
        }),
        json!({
            "name": "pc_clipboard",
            "description": "Windows 클립보드 텍스트를 읽거나 새 텍스트를 클립보드에 복사합니다.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": ["read", "write"], "description": "read 또는 write"},
                    "text": {"type": "string", "description": "write 일 때 클립보드에 넣을 텍스트"}
                },
                "required": ["action"]
            }
        }),
        json!({
            "name": "pc_notify",
            "description": "PC에 즉시 알림 또는 N초 뒤 리마인더(타이머 알림)를 예약합니다.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "title": {"type": "string", "description": "알림 제목 (기본: 페르소나 알림)"},
                    "message": {"type": "string", "description": "알림 내용"},
                    "delay_seconds": {"type": "integer", "description": "예약 대기 초 (0=즉시, 최대 86400초)"}
                },
                "required": ["message"]
            }
        }),
        json!({
            "name": "nyangsub_control",
            "description": "냥자막(NyangSub) 자막 스튜디오의 작업 큐·수신·VAD 검수·팟플레이어를 제어합니다 (list_jobs, add_file, add_youtube, add_potplayer, start_job, harvest, review_srt, potplayer_current, usage).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["list_jobs", "add_file", "add_youtube", "add_potplayer", "start_job", "harvest", "review_srt", "potplayer_current", "usage"],
                        "description": "실행할 냥자막 제어 동작"
                    },
                    "path": {"type": "string", "description": "add_file 일 때 파일/폴더 경로, review_srt 일 때 .srt 파일 경로"},
                    "media_path": {"type": "string", "description": "review_srt 일 때 대조할 원본 영상/음원 경로 (생략 시 같은 이름 미디어 자동 탐색)"},
                    "url": {"type": "string", "description": "add_youtube 일 때 유튜브 링크 또는 영상 ID"},
                    "job_id": {"type": "integer", "description": "start_job 일 때 작업 ID"}
                },
                "required": ["action"]
            }
        }),
        json!({
            "name": "pc_make_pptx",
            "description": "파워포인트(PPTX) 발표자료를 python-pptx 로 직접 생성해 저장하고 바로 열어줍니다. GUI 클릭 없이 제목·글머리·하트 도형까지 안정적으로 만들 수 있습니다.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "title": {"type": "string", "description": "표지 제목 (선택)"},
                    "file_path": {"type": "string", "description": "저장할 .pptx 경로 (생략 시 바탕화면에 시각 이름으로 저장)"},
                    "open_after": {"type": "boolean", "description": "생성 후 파워포인트로 바로 열기 (기본: true)"},
                    "slides": {
                        "type": "array",
                        "description": "슬라이드 목록 (1개 이상)",
                        "items": {
                            "type": "object",
                            "properties": {
                                "title": {"type": "string", "description": "슬라이드 제목"},
                                "bullets": {"type": "array", "items": {"type": "string"}, "description": "글머리 항목들"},
                                "note": {"type": "string", "description": "맨 아래 보조 설명 (선택)"},
                                "heart": {"type": "boolean", "description": "하트 도형을 함께 그리기"}
                            }
                        }
                    }
                },
                "required": ["slides"]
            }
        }),
        json!({
            "name": "web_fetch",
            "description": "공개 웹 페이지(http/https URL)의 제목과 본문 텍스트를 HTML 태그를 정리해 빠르게 읽어옵니다.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "url": {"type": "string", "description": "가져올 공개 웹 URL (http:// 또는 https://)"},
                    "max_chars": {"type": "integer", "description": "반환할 최대 글자 수 (기본 12000, 최대 40000)"},
                    "raw": {"type": "boolean", "description": "true 면 HTML/원문 그대로 반환 (기본: false)"}
                },
                "required": ["url"]
            }
        }),
        json!({
            "name": "pc_window_process",
            "description": "Windows 창 제어(목록·전면활성화·최소화·최대화·닫기) 및 실행 중 프로세스 조회·종료를 수행합니다 (CUA OFF 에서도 동작).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["list_windows", "focus_window", "minimize_window", "maximize_window", "close_window", "list_processes", "kill_process"],
                        "description": "실행할 창/프로세스 동작"
                    },
                    "query": {"type": "string", "description": "창 제목 또는 프로세스 이름 부분 일치 검색어"},
                    "pid": {"type": "integer", "description": "대상 프로세스 ID (정확 지정)"},
                    "top_n": {"type": "integer", "description": "list_processes 상위 개수 (기본 20, 최대 60)"},
                    "sort_by": {"type": "string", "enum": ["memory", "cpu"], "description": "list_processes 정렬 기준 (기본: memory)"}
                },
                "required": ["action"]
            }
        }),
        json!({
            "name": "pc_file_ops",
            "description": "바이너리 파일·폴더의 복사, 이동, 이름 변경, 폴더 생성, 휴지통 안전 삭제, 메타데이터 조회를 수행합니다.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["copy", "move", "rename", "mkdir", "trash", "info"],
                        "description": "수행할 파일/폴더 작업 (trash 는 영구 삭제가 아닌 Windows 휴지통 이동)"
                    },
                    "source": {"type": "string", "description": "대상 원본 파일/폴더 경로"},
                    "destination": {"type": "string", "description": "copy/move/rename 의 대상 경로 또는 새 이름"},
                    "overwrite": {"type": "boolean", "description": "대상이 이미 있을 때 덮어쓸지 여부 (기본: false)"}
                },
                "required": ["action", "source"]
            }
        }),
        json!({
            "name": "media_toolkit",
            "description": "내장 ffmpeg/ffprobe 로 영상·음원 메타데이터 조회, MP3 음원 추출, 무손실 구간 자르기, 고화질 GIF 변환을 수행합니다.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["info", "extract_audio", "trim", "to_gif"],
                        "description": "수행할 미디어 작업"
                    },
                    "input_path": {"type": "string", "description": "원본 영상/음원 파일 경로"},
                    "output_path": {"type": "string", "description": "결과 저장 경로 (생략 시 원본 옆에 자동 생성)"},
                    "start": {"type": "string", "description": "시작 시각 (예: '00:01:20' 또는 '80')"},
                    "duration": {"type": "string", "description": "길이 (예: '15' 또는 '00:00:30')"},
                    "fps": {"type": "integer", "description": "to_gif 초당 프레임 (기본 12, 범위 4~30)"},
                    "width": {"type": "integer", "description": "to_gif 가로 폭 픽셀 (기본 640, 범위 160~1280)"}
                },
                "required": ["action", "input_path"]
            }
        }),
        json!({
            "name": "pc_make_report",
            "description": "Python 등 외부 의존성 없이 순수 네이티브로 HTML 보고서, Excel 호환 CSV(UTF-8 BOM), 또는 Markdown 문서를 생성하고 바로 열어줍니다.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "format": {
                        "type": "string",
                        "enum": ["html", "csv", "md"],
                        "description": "생성 형식: html(보고서, 기본) | csv(Excel 호환 표) | md(마크다운)"
                    },
                    "title": {"type": "string", "description": "문서 제목"},
                    "summary": {"type": "string", "description": "상단 요약 문단 (선택)"},
                    "sections": {
                        "type": "array",
                        "description": "본문 섹션 목록 (선택)",
                        "items": {
                            "type": "object",
                            "properties": {
                                "heading": {"type": "string"},
                                "body": {"type": "string"},
                                "bullets": {"type": "array", "items": {"type": "string"}}
                            }
                        }
                    },
                    "table": {
                        "type": "object",
                        "description": "표 데이터 (csv 형식일 때 필수, html/md 에서는 선택)",
                        "properties": {
                            "headers": {"type": "array", "items": {"type": "string"}},
                            "rows": {"type": "array", "items": {"type": "array", "items": {"type": "string"}}}
                        }
                    },
                    "file_path": {"type": "string", "description": "저장 경로 (생략 시 바탕화면에 자동 저장)"},
                    "open_after": {"type": "boolean", "description": "생성 후 기본 앱(브라우저/Excel 등)으로 바로 열기 (기본: true)"}
                },
                "required": ["title"]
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
            | "persona_get_context"
            | "persona_send_reply"
            | "persona_memory_save"
            | "persona_memory_list"
            | "pc_get_active_context"
            | "pc_capture_screen"
            | "pc_system_info"
            | "pc_media_control"
            | "pc_open"
            | "pc_clipboard"
            | "pc_notify"
            | "nyangsub_control"
            | "pc_make_pptx"
            | "web_fetch"
            | "pc_window_process"
            | "pc_file_ops"
            | "media_toolkit"
            | "pc_make_report"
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
    db: Option<&Db>,
    app: Option<&AppHandle>,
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
                "base_tools_count": tools_registry().len(),
            });
            ok_text(serde_json::to_string_pretty(&info).unwrap_or_default())
        }
        "get_srt_app_status" | "get_nyangsub_status" => {
            let ws = workspace.to_path_buf();
            let p = paths.clone();
            let d = db.cloned();
            tokio::task::spawn_blocking(move || tool_app_status(&ws, &p, d.as_ref()))
                .await
                .unwrap_or_else(|e| err_text(format!("실행 오류: {e}")))
        }
        "persona_get_context" => {
            let a = args.clone();
            let p = paths.clone();
            let d = db.cloned();
            tokio::task::spawn_blocking(move || tool_persona_get_context(&a, &p, d.as_ref()))
                .await
                .unwrap_or_else(|e| err_text(format!("실행 오류: {e}")))
        }
        "persona_send_reply" => {
            let a = args.clone();
            let p = paths.clone();
            let d = db.cloned();
            tokio::task::spawn_blocking(move || tool_persona_send_reply(&a, &p, d.as_ref()))
                .await
                .unwrap_or_else(|e| err_text(format!("실행 오류: {e}")))
        }
        "persona_memory_save" => {
            let a = args.clone();
            let p = paths.clone();
            let d = db.cloned();
            tokio::task::spawn_blocking(move || tool_persona_memory_save(&a, &p, d.as_ref()))
                .await
                .unwrap_or_else(|e| err_text(format!("실행 오류: {e}")))
        }
        "persona_memory_list" => {
            let a = args.clone();
            let p = paths.clone();
            let d = db.cloned();
            tokio::task::spawn_blocking(move || tool_persona_memory_list(&a, &p, d.as_ref()))
                .await
                .unwrap_or_else(|e| err_text(format!("실행 오류: {e}")))
        }
        "pc_get_active_context" => tool_pc_get_active_context(args).await,
        "pc_capture_screen" => tool_pc_capture_screen(args, paths).await,
        "pc_system_info" => tool_pc_system_info().await,
        "pc_media_control" => tool_pc_media_control(args).await,
        "pc_open" => tool_pc_open(args, workspace).await,
        "pc_clipboard" => tool_pc_clipboard(args).await,
        "pc_notify" => tool_pc_notify(args, app.cloned()).await,
        "nyangsub_control" => tool_nyangsub_control(args, paths, db, app).await,
        "pc_make_pptx" => tool_pc_make_pptx(args, workspace, paths).await,
        "web_fetch" => tool_web_fetch(args).await,
        "pc_window_process" => tool_pc_window_process(args).await,
        "pc_file_ops" => tool_pc_file_ops(args, workspace).await,
        "media_toolkit" => tool_media_toolkit(args, workspace, paths).await,
        "pc_make_report" => tool_pc_make_report(args, workspace).await,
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

fn resolve_db(paths: &Paths, shared: Option<&Db>) -> Result<Db, String> {
    if let Some(d) = shared {
        return Ok(d.clone());
    }
    Db::open(&paths.db_file()).map_err(|e| format!("DB 열기 실패: {e}"))
}

fn tool_app_status(workspace: &Path, paths: &Paths, shared_db: Option<&Db>) -> Value {
    let mut status = json!({
        "time": Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        "host_app": "nyangsub",
        "workspace": workspace.to_string_lossy(),
        "data_dir": paths.data_dir.to_string_lossy(),
        "db_exists": paths.db_file().is_file(),
    });
    if let Ok(db) = resolve_db(paths, shared_db) {
        if let Ok(jobs) = db.all_jobs_lite() {
            let total = jobs.len();
            let harvested = jobs.iter().filter(|j| j.state == "harvested").count();
            let sent = jobs.iter().filter(|j| j.state == "sent").count();
            status["jobs_total"] = json!(total);
            status["jobs_harvested"] = json!(harvested);
            status["jobs_sent"] = json!(sent);
        }
        status["usage"] = json!(crate::usage::cached(&db));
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

fn tool_persona_get_context(args: &Value, paths: &Paths, shared_db: Option<&Db>) -> Value {
    let db = match resolve_db(paths, shared_db) {
        Ok(d) => d,
        Err(e) => return err_text(e),
    };
    let sid_opt = args
        .get("session_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let limit = args
        .get("limit")
        .and_then(|v| v.as_u64())
        .unwrap_or(20) as usize;

    let session = match sid_opt {
        Some(sid) => db.persona_get_session(sid).ok(),
        None => db
            .persona_list_sessions()
            .ok()
            .and_then(|mut v| if v.is_empty() { None } else { Some(v.remove(0)) }),
    };
    let Some(sess) = session else {
        return ok_text(json!({ "session": Value::Null, "messages": [], "memories": [] }).to_string());
    };
    let mut msgs = db.persona_list_messages(&sess.id).unwrap_or_default();
    if msgs.len() > limit {
        msgs = msgs.split_off(msgs.len() - limit);
    }
    let memories = db.persona_list_memories(Some(&sess.id), 30).unwrap_or_default();
    let img_dir = paths.data_dir.join("persona_images").join(&sess.id);
    ok_text(
        serde_json::to_string_pretty(&json!({
            "session": sess,
            "messages": msgs,
            "memories": memories,
            "image_dir": img_dir.to_string_lossy(),
        }))
        .unwrap_or_default(),
    )
}

fn tool_persona_send_reply(args: &Value, paths: &Paths, shared_db: Option<&Db>) -> Value {
    let sid = args
        .get("session_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("");
    let content = args
        .get("content")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("");
    if sid.is_empty() || content.is_empty() {
        return err_text("session_id와 content가 필요합니다.".into());
    }
    let img_path = args.get("image_path").and_then(|v| v.as_str());
    let img_tag = args.get("image_tag").and_then(|v| v.as_str());
    let db = match resolve_db(paths, shared_db) {
        Ok(d) => d,
        Err(e) => return err_text(e),
    };
    match db.persona_insert_message(sid, "assistant", content, img_path, img_tag) {
        Ok(msg) => {
            let _ = db.persona_touch_session(sid, None);
            ok_text(
                json!({
                    "ok": true,
                    "session_id": sid,
                    "message_id": msg.id
                })
                .to_string(),
            )
        }
        Err(e) => err_text(format!("답장 저장 실패: {e}")),
    }
}

fn tool_persona_memory_save(args: &Value, paths: &Paths, shared_db: Option<&Db>) -> Value {
    let content = args
        .get("content")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("");
    if content.is_empty() {
        return err_text("저장할 기억 content 가 비어 있습니다.".into());
    }
    let scope = args
        .get("scope")
        .and_then(|v| v.as_str())
        .unwrap_or("global");
    let category = args
        .get("category")
        .and_then(|v| v.as_str())
        .unwrap_or("fact");
    let importance = args
        .get("importance")
        .and_then(|v| v.as_i64())
        .unwrap_or(3);
    let db = match resolve_db(paths, shared_db) {
        Ok(d) => d,
        Err(e) => return err_text(e),
    };
    match db.persona_add_memory(scope, category, content, importance) {
        Ok(mem) => ok_text(
            serde_json::to_string_pretty(&json!({ "ok": true, "memory": mem })).unwrap_or_default(),
        ),
        Err(e) => err_text(format!("장기 기억 저장 실패: {e}")),
    }
}

fn tool_persona_memory_list(args: &Value, paths: &Paths, shared_db: Option<&Db>) -> Value {
    let db = match resolve_db(paths, shared_db) {
        Ok(d) => d,
        Err(e) => return err_text(e),
    };
    if let Some(del_id) = args.get("delete_id").and_then(|v| v.as_i64()) {
        return match db.persona_delete_memory(del_id) {
            Ok(deleted) => ok_text(json!({ "ok": true, "deleted": deleted, "id": del_id }).to_string()),
            Err(e) => err_text(format!("기억 삭제 실패: {e}")),
        };
    }
    let scope = args
        .get("scope")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(30) as usize;
    match db.persona_list_memories(scope, limit) {
        Ok(list) => ok_text(
            serde_json::to_string_pretty(&json!({ "count": list.len(), "memories": list }))
                .unwrap_or_default(),
        ),
        Err(e) => err_text(format!("기억 조회 실패: {e}")),
    }
}

/// Windows 화면(또는 활성 창)을 경량 PNG 로 캡처한다 (CUA 없이도 ~150ms 내 완료).
pub async fn capture_screen_to_png(
    out_path: &Path,
    active_window_only: bool,
) -> anyhow::Result<(u32, u32)> {
    #[cfg(not(windows))]
    {
        let _ = (out_path, active_window_only);
        anyhow::bail!("화면 캡처는 Windows 환경에서만 지원됩니다.");
    }
    #[cfg(windows)]
    {
        if let Some(parent) = out_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let script = r#"
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
$activeOnly = ($env:NS_ACTIVE_ONLY -eq '1')
$rect = $null
if ($activeOnly) {
    Add-Type @"
using System;
using System.Runtime.InteropServices;
public class NsWinRect {
    [StructLayout(LayoutKind.Sequential)]
    public struct RECT { public int Left; public int Top; public int Right; public int Bottom; }
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hWnd, out RECT lpRect);
}
"@
    $hwnd = [NsWinRect]::GetForegroundWindow()
    $r = New-Object NsWinRect+RECT
    if ($hwnd -ne [IntPtr]::Zero -and [NsWinRect]::GetWindowRect($hwnd, [ref]$r)) {
        $w = $r.Right - $r.Left
        $h = $r.Bottom - $r.Top
        if ($w -gt 80 -and $h -gt 80) {
            $rect = New-Object System.Drawing.Rectangle($r.Left, $r.Top, $w, $h)
        }
    }
}
if ($null -eq $rect) {
    $rect = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
}
$bmp = New-Object System.Drawing.Bitmap($rect.Width, $rect.Height)
$g = [System.Drawing.Graphics]::FromImage($bmp)
$g.CopyFromScreen($rect.Location, [System.Drawing.Point]::Empty, $rect.Size)
$g.Dispose()
# 가독성 유지 + 전송 고속화를 위해 긴 변 최대 1600px 로 축소
$maxEdge = 1600
if ($bmp.Width -gt $maxEdge -or $bmp.Height -gt $maxEdge) {
    $scale = [Math]::Min($maxEdge / [double]$bmp.Width, $maxEdge / [double]$bmp.Height)
    $nw = [int][Math]::Round($bmp.Width * $scale)
    $nh = [int][Math]::Round($bmp.Height * $scale)
    $resized = New-Object System.Drawing.Bitmap($nw, $nh)
    $rg = [System.Drawing.Graphics]::FromImage($resized)
    $rg.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
    $rg.DrawImage($bmp, 0, 0, $nw, $nh)
    $rg.Dispose()
    $bmp.Dispose()
    $bmp = $resized
}
$bmp.Save($env:NS_CAP_OUT, [System.Drawing.Imaging.ImageFormat]::Png)
Write-Output "$($bmp.Width)x$($bmp.Height)"
$bmp.Dispose()
"#;
        let mut cmd = tokio::process::Command::new("powershell.exe");
        crate::winproc::hide_console_tokio(&mut cmd);
        cmd.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script])
            .env("NS_CAP_OUT", out_path.to_string_lossy().to_string())
            .env("NS_ACTIVE_ONLY", if active_window_only { "1" } else { "0" })
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        let out = tokio::time::timeout(Duration::from_secs(12), cmd.output())
            .await
            .map_err(|_| anyhow::anyhow!("화면 캡처 시간 초과 (12초)"))??;
        if !out.status.success() {
            anyhow::bail!("화면 캡처 실패: {}", decode_console_bytes(&out.stderr).trim());
        }
        let dim = decode_console_bytes(&out.stdout).trim().to_string();
        let (w, h) = dim
            .split_once('x')
            .and_then(|(a, b)| Some((a.trim().parse::<u32>().ok()?, b.trim().parse::<u32>().ok()?)))
            .unwrap_or((0, 0));
        if !out_path.is_file() {
            anyhow::bail!("캡처 이미지 파일이 생성되지 않았습니다.");
        }
        Ok((w, h))
    }
}

async fn tool_pc_capture_screen(args: &Value, paths: &Paths) -> Value {
    let active_only = args
        .get("active_window")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let dir = paths.cache_dir.join("persona_screens");
    let out_path = dir.join(format!("screen_{}.png", chrono::Utc::now().timestamp_millis()));
    match capture_screen_to_png(&out_path, active_only).await {
        Ok((w, h)) => ok_text(
            serde_json::to_string_pretty(&json!({
                "ok": true,
                "path": out_path.to_string_lossy(),
                "width": w,
                "height": h,
                "active_window_only": active_only,
            }))
            .unwrap_or_default(),
        ),
        Err(e) => err_text(e.to_string()),
    }
}

/// 페르소나 프롬프트에 가볍게 주입할 1~2줄 PC 현재 활동 요약 (~100ms).
pub async fn collect_active_pc_context_brief() -> String {
    let now_str = Local::now().format("%Y-%m-%d (%a) %H:%M").to_string();
    let pot = tokio::task::spawn_blocking(crate::potplayer::potplayer_current)
        .await
        .ok()
        .and_then(Result::ok)
        .map(|p| {
            Path::new(&p)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or(p)
        });
    #[cfg(windows)]
    let fg: Option<String> = {
        let ps = r#"[Console]::OutputEncoding=[Text.Encoding]::UTF8
Add-Type @"
using System;
using System.Text;
using System.Runtime.InteropServices;
public class NsFgWin {
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, StringBuilder sb, int n);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
}
"@
$h=[NsFgWin]::GetForegroundWindow()
$sb=New-Object System.Text.StringBuilder 256
[void][NsFgWin]::GetWindowText($h, $sb, 256)
$pidOut=0; [void][NsFgWin]::GetWindowThreadProcessId($h, [ref]$pidOut)
$pname=(Get-Process -Id $pidOut -ErrorAction SilentlyContinue).ProcessName
Write-Output "$pname|$($sb.ToString())"
"#;
        let mut cmd = tokio::process::Command::new("powershell.exe");
        crate::winproc::hide_console_tokio(&mut cmd);
        cmd.args(["-NoProfile", "-NonInteractive", "-Command", ps])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        tokio::time::timeout(Duration::from_millis(900), cmd.output())
            .await
            .ok()
            .and_then(Result::ok)
            .map(|o| decode_console_bytes(&o.stdout).trim().to_string())
            .filter(|s| !s.is_empty() && s != "|")
    };
    #[cfg(not(windows))]
    let fg: Option<String> = None;

    let mut parts = vec![format!("시각: {now_str}")];
    if let Some(f) = fg {
        if !f.to_lowercase().starts_with("nyangsub|") {
            let short: String = f.chars().take(90).collect();
            parts.push(format!("활성 창: {short}"));
        }
    }
    if let Some(p) = pot {
        let short: String = p.chars().take(80).collect();
        parts.push(format!("팟플레이어 재생 중: {short}"));
    }
    parts.join(" / ")
}

async fn tool_pc_get_active_context(args: &Value) -> Value {
    let include_clip = args
        .get("include_clipboard")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let pot = tokio::task::spawn_blocking(crate::potplayer::potplayer_current)
        .await
        .ok()
        .and_then(Result::ok);

    let ps = r#"[Console]::OutputEncoding=[Text.Encoding]::UTF8
Add-Type @"
using System;
using System.Text;
using System.Runtime.InteropServices;
public class NsCtxWin {
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, StringBuilder sb, int n);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
}
"@
$h=[NsCtxWin]::GetForegroundWindow()
$sb=New-Object System.Text.StringBuilder 256
[void][NsCtxWin]::GetWindowText($h, $sb, 256)
$pidOut=0; [void][NsCtxWin]::GetWindowThreadProcessId($h, [ref]$pidOut)
$fgProc=(Get-Process -Id $pidOut -ErrorAction SilentlyContinue).ProcessName
$wins = Get-Process | Where-Object { $_.MainWindowHandle -ne 0 -and $_.MainWindowTitle } | Select-Object -First 12 ProcessName, Id, MainWindowTitle
$clip = ''
if ($env:NS_INC_CLIP -eq '1') {
    try { $clip = (Get-Clipboard -Raw -ErrorAction SilentlyContinue) } catch {}
    if ($null -eq $clip) { $clip = '' }
    if ($clip.Length -gt 600) { $clip = $clip.Substring(0, 600) + '...' }
}
@{
    foreground_process = $fgProc
    foreground_title = $sb.ToString()
    windows = @($wins | ForEach-Object { @{ app = $_.ProcessName; pid = $_.Id; title = $_.MainWindowTitle } })
    clipboard = $clip
} | ConvertTo-Json -Depth 4 -Compress
"#;
    let mut cmd = tokio::process::Command::new("powershell.exe");
    crate::winproc::hide_console_tokio(&mut cmd);
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", ps])
        .env("NS_INC_CLIP", if include_clip { "1" } else { "0" })
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    let mut result = json!({
        "time": Local::now().format("%Y-%m-%d (%a) %H:%M:%S").to_string(),
        "potplayer_playing": pot,
    });
    if let Ok(Ok(out)) = tokio::time::timeout(Duration::from_secs(6), cmd.output()).await {
        let raw = decode_console_bytes(&out.stdout);
        if let Ok(parsed) = serde_json::from_str::<Value>(raw.trim()) {
            if let (Some(dst), Some(src)) = (result.as_object_mut(), parsed.as_object()) {
                for (k, v) in src {
                    dst.insert(k.clone(), v.clone());
                }
            }
        }
    }
    ok_text(serde_json::to_string_pretty(&result).unwrap_or_default())
}

async fn tool_pc_system_info() -> Value {
    let ps = r#"[Console]::OutputEncoding=[Text.Encoding]::UTF8
$os = Get-CimInstance Win32_OperatingSystem
$cpu = (Get-CimInstance Win32_Processor | Measure-Object -Property LoadPercentage -Average).Average
$totalMemGB = [Math]::Round($os.TotalVisibleMemorySize / 1MB, 2)
$freeMemGB = [Math]::Round($os.FreePhysicalMemory / 1MB, 2)
$usedMemGB = [Math]::Round($totalMemGB - $freeMemGB, 2)
$uptimeH = [Math]::Round(((Get-Date) - $os.LastBootUpTime).TotalHours, 1)
$disks = Get-CimInstance Win32_LogicalDisk -Filter "DriveType=3" | ForEach-Object {
    @{
        drive = $_.DeviceID
        free_gb = [Math]::Round($_.FreeSpace / 1GB, 1)
        total_gb = [Math]::Round($_.Size / 1GB, 1)
    }
}
@{
    time = (Get-Date -Format 'yyyy-MM-dd HH:mm:ss')
    computer = $env:COMPUTERNAME
    user = $env:USERNAME
    cpu_pct = $cpu
    ram_used_gb = $usedMemGB
    ram_total_gb = $totalMemGB
    uptime_hours = $uptimeH
    disks = @($disks)
} | ConvertTo-Json -Depth 4
"#;
    let mut cmd = tokio::process::Command::new("powershell.exe");
    crate::winproc::hide_console_tokio(&mut cmd);
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", ps])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    match tokio::time::timeout(Duration::from_secs(10), cmd.output()).await {
        Ok(Ok(out)) if out.status.success() => ok_text(decode_console_bytes(&out.stdout).trim().to_string()),
        Ok(Ok(out)) => err_text(format!("시스템 정보 조회 실패: {}", decode_console_bytes(&out.stderr).trim())),
        Ok(Err(e)) => err_text(format!("실행 실패: {e}")),
        Err(_) => err_text("시스템 정보 조회 시간 초과".into()),
    }
}

async fn tool_pc_media_control(args: &Value) -> Value {
    let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("");
    let vk: u8 = match action {
        "volume_up" => 0xAF,
        "volume_down" => 0xAE,
        "mute_toggle" => 0xAD,
        "play_pause" => 0xB3,
        "next" => 0xB0,
        "prev" => 0xB1,
        "stop" => 0xB2,
        _ => return err_text(format!("지원하지 않는 미디어 동작입니다: {action}")),
    };
    let steps = if matches!(action, "volume_up" | "volume_down") {
        args.get("steps").and_then(|v| v.as_u64()).unwrap_or(2).clamp(1, 20)
    } else {
        1
    };
    let ps = format!(
        r#"Add-Type @"
using System.Runtime.InteropServices;
public class NsMediaKey {{
    [DllImport("user32.dll")] public static extern void keybd_event(byte bVk, byte bScan, uint dwFlags, System.UIntPtr dwExtraInfo);
}}
"@
for ($i=0; $i -lt {steps}; $i++) {{
    [NsMediaKey]::keybd_event({vk}, 0, 0, [System.UIntPtr]::Zero)
    [NsMediaKey]::keybd_event({vk}, 0, 2, [System.UIntPtr]::Zero)
    Start-Sleep -Milliseconds 35
}}"#
    );
    let mut cmd = tokio::process::Command::new("powershell.exe");
    crate::winproc::hide_console_tokio(&mut cmd);
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", &ps])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    match tokio::time::timeout(Duration::from_secs(5), cmd.output()).await {
        Ok(Ok(out)) if out.status.success() => ok_text(
            json!({ "ok": true, "action": action, "steps": steps }).to_string(),
        ),
        Ok(Ok(out)) => err_text(format!("미디어 제어 실패: {}", decode_console_bytes(&out.stderr).trim())),
        Ok(Err(e)) => err_text(format!("실행 실패: {e}")),
        Err(_) => err_text("미디어 제어 시간 초과".into()),
    }
}

async fn tool_pc_open(args: &Value, workspace: &Path) -> Value {
    let target = args
        .get("target")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("");
    if target.is_empty() {
        return err_text("열 대상(target)이 비어 있습니다.".into());
    }
    let reveal = args
        .get("reveal_in_explorer")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    if target.starts_with("http://") || target.starts_with("https://") {
        let mut cmd = tokio::process::Command::new("cmd");
        crate::winproc::hide_console_tokio(&mut cmd);
        let res = cmd.args(["/C", "start", "", target]).spawn();
        return match res {
            Ok(_) => ok_text(format!("✅ 브라우저로 URL을 열었습니다: {target}")),
            Err(e) => err_text(format!("URL 열기 실패: {e}")),
        };
    }

    let known_apps = [
        "notepad", "calc", "explorer", "mspaint", "taskmgr", "cmd", "powershell", "wt", "chrome",
        "msedge", "code", "snippingtool",
    ];
    let lower = target.to_ascii_lowercase();
    let app_key = lower.trim_end_matches(".exe");
    if known_apps.contains(&app_key) {
        let exe = if app_key == "calc" {
            "calc.exe"
        } else if app_key == "notepad" {
            "notepad.exe"
        } else {
            target
        };
        let mut cmd = tokio::process::Command::new("cmd");
        crate::winproc::hide_console_tokio(&mut cmd);
        let res = cmd.args(["/C", "start", "", exe]).spawn();
        return match res {
            Ok(_) => ok_text(format!("✅ 앱을 실행했습니다: {target}")),
            Err(e) => err_text(format!("앱 실행 실패: {e}")),
        };
    }

    let path = resolve_path(Some(target), workspace);
    if !path.exists() {
        return err_text(format!("파일/폴더를 찾을 수 없습니다: {}", path.display()));
    }
    if reveal && path.is_file() {
        let res = tokio::process::Command::new("explorer")
            .arg("/select,")
            .arg(&path)
            .spawn();
        return match res {
            Ok(_) => ok_text(format!("✅ 탐색기에서 선택해 열었습니다: {}", path.display())),
            Err(e) => err_text(format!("탐색기 열기 실패: {e}")),
        };
    }
    let mut cmd = tokio::process::Command::new("cmd");
    crate::winproc::hide_console_tokio(&mut cmd);
    match cmd.args(["/C", "start", "", &path.to_string_lossy()]).spawn() {
        Ok(_) => ok_text(format!("✅ 열었습니다: {}", path.display())),
        Err(e) => err_text(format!("열기 실패: {e}")),
    }
}

async fn tool_pc_clipboard(args: &Value) -> Value {
    let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("read");
    match action {
        "read" => {
            let mut cmd = tokio::process::Command::new("powershell.exe");
            crate::winproc::hide_console_tokio(&mut cmd);
            cmd.args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "[Console]::OutputEncoding=[Text.Encoding]::UTF8; Get-Clipboard -Raw -ErrorAction SilentlyContinue",
            ])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
            match tokio::time::timeout(Duration::from_secs(5), cmd.output()).await {
                Ok(Ok(out)) => ok_text(
                    json!({ "ok": true, "text": decode_console_bytes(&out.stdout) }).to_string(),
                ),
                Ok(Err(e)) => err_text(format!("클립보드 읽기 실패: {e}")),
                Err(_) => err_text("클립보드 읽기 시간 초과".into()),
            }
        }
        "write" => {
            let text = args.get("text").and_then(|v| v.as_str()).unwrap_or("");
            let mut cmd = tokio::process::Command::new("powershell.exe");
            crate::winproc::hide_console_tokio(&mut cmd);
            cmd.args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "Set-Clipboard -Value $env:NS_CLIP_VAL",
            ])
            .env("NS_CLIP_VAL", text)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
            match tokio::time::timeout(Duration::from_secs(5), cmd.output()).await {
                Ok(Ok(out)) if out.status.success() => ok_text(
                    json!({ "ok": true, "chars": text.chars().count() }).to_string(),
                ),
                Ok(Ok(out)) => err_text(format!("클립보드 쓰기 실패: {}", decode_console_bytes(&out.stderr).trim())),
                Ok(Err(e)) => err_text(format!("클립보드 쓰기 실패: {e}")),
                Err(_) => err_text("클립보드 쓰기 시간 초과".into()),
            }
        }
        other => err_text(format!("알 수 없는 clipboard action: {other}")),
    }
}

async fn fire_windows_balloon(title: String, message: String, app: Option<AppHandle>) {
    if let Some(a) = app {
        let _ = a.emit(
            "persona-reminder",
            json!({ "title": title, "message": message }),
        );
    }
    #[cfg(windows)]
    {
        let ps = r#"
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
$ni = New-Object System.Windows.Forms.NotifyIcon
$ni.Icon = [System.Drawing.SystemIcons]::Information
$ni.BalloonTipTitle = $env:NS_N_TITLE
$ni.BalloonTipText = $env:NS_N_MSG
$ni.Visible = $true
$ni.ShowBalloonTip(6000)
Start-Sleep -Seconds 6
$ni.Dispose()
"#;
        let mut cmd = tokio::process::Command::new("powershell.exe");
        crate::winproc::hide_console_tokio(&mut cmd);
        cmd.args(["-NoProfile", "-NonInteractive", "-Command", ps])
            .env("NS_N_TITLE", title)
            .env("NS_N_MSG", message)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        let _ = tokio::time::timeout(Duration::from_secs(12), cmd.output()).await;
    }
}

async fn tool_pc_notify(args: &Value, app: Option<AppHandle>) -> Value {
    let title = args
        .get("title")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("페르소나 알림")
        .to_string();
    let message = args
        .get("message")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    if message.is_empty() {
        return err_text("알림 message 가 비어 있습니다.".into());
    }
    let delay = args
        .get("delay_seconds")
        .and_then(|v| v.as_u64())
        .unwrap_or(0)
        .min(86400);
    if delay == 0 {
        tokio::spawn(fire_windows_balloon(title.clone(), message.clone(), app));
        ok_text(json!({ "ok": true, "sent_immediately": true, "title": title, "message": message }).to_string())
    } else {
        let t = title.clone();
        let m = message.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(delay)).await;
            fire_windows_balloon(t, m, app).await;
        });
        ok_text(json!({ "ok": true, "scheduled_in_seconds": delay, "title": title, "message": message }).to_string())
    }
}

async fn tool_nyangsub_control(
    args: &Value,
    paths: &Paths,
    shared_db: Option<&Db>,
    app: Option<&AppHandle>,
) -> Value {
    let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("list_jobs");
    let db = match resolve_db(paths, shared_db) {
        Ok(d) => d,
        Err(e) => return err_text(e),
    };
    match action {
        "list_jobs" => match db.all_jobs_lite() {
            Ok(jobs) => {
                let tail: Vec<_> = jobs
                    .iter()
                    .rev()
                    .take(25)
                    .map(|j| json!({ "id": j.id, "state": j.state, "updated_at": j.updated_at, "has_chat": j.chat_url.is_some() }))
                    .collect();
                ok_text(
                    serde_json::to_string_pretty(&json!({
                        "total": jobs.len(),
                        "recent": tail
                    }))
                    .unwrap_or_default(),
                )
            }
            Err(e) => err_text(format!("작업 큐 조회 실패: {e}")),
        },
        "usage" => {
            let info = crate::usage::cached(&db);
            ok_text(serde_json::to_string_pretty(&info).unwrap_or_default())
        }
        "add_file" => {
            let p = args.get("path").and_then(|v| v.as_str()).map(str::trim).unwrap_or("");
            if p.is_empty() {
                return err_text("add_file 에는 path 가 필요합니다.".into());
            }
            let summary = crate::ingest::ingest_impl(&db, vec![p.to_string()]).await;
            if let Some(a) = app {
                let _ = a.emit("queue-changed", ());
            }
            ok_text(serde_json::to_string_pretty(&summary).unwrap_or_default())
        }
        "add_potplayer" => {
            let cur = tokio::task::spawn_blocking(crate::potplayer::potplayer_current)
                .await
                .ok()
                .and_then(Result::ok);
            let Some(file_path) = cur else {
                return err_text("팟플레이어에서 현재 재생 중인 파일을 찾지 못했습니다.".into());
            };
            let summary = crate::ingest::ingest_impl(&db, vec![file_path.clone()]).await;
            if let Some(a) = app {
                let _ = a.emit("queue-changed", ());
            }
            ok_text(
                serde_json::to_string_pretty(&json!({
                    "ok": true,
                    "potplayer_file": file_path,
                    "ingest": summary
                }))
                .unwrap_or_default(),
            )
        }
        "add_youtube" => {
            let url = args.get("url").and_then(|v| v.as_str()).map(str::trim).unwrap_or("");
            let Some(vid) = crate::youtube::extract_video_id(url) else {
                return err_text("유효한 유튜브 URL 또는 11자리 영상 ID 가 아닙니다.".into());
            };
            let canonical = format!("https://www.youtube.com/watch?v={vid}");
            let vid_c = vid.clone();
            let title = tokio::task::spawn_blocking(move || crate::youtube::fetch_oembed_title(&vid_c))
                .await
                .ok()
                .flatten()
                .unwrap_or_else(|| format!("YouTube {vid}"));
            let alias_stem = format!("yt_{vid}");
            match db.insert_youtube_job(&canonical, &alias_stem, &title) {
                Ok(added) => {
                    if let Some(a) = app {
                        let _ = a.emit("queue-changed", ());
                    }
                    ok_text(json!({ "ok": true, "added": added, "video_id": vid, "title": title }).to_string())
                }
                Err(e) => err_text(format!("유튜브 작업 추가 실패: {e}")),
            }
        }
        "start_job" => {
            let Some(job_id) = args.get("job_id").and_then(|v| v.as_i64()) else {
                return err_text("start_job 에는 job_id 가 필요합니다.".into());
            };
            match db.mark_planned(job_id, 1) {
                Ok(()) => {
                    if let Some(a) = app {
                        let _ = a.emit("queue-changed", ());
                    }
                    ok_text(json!({ "ok": true, "job_id": job_id, "state": "planned" }).to_string())
                }
                Err(e) => err_text(format!("작업 시작 전환 실패: {e}")),
            }
        }
        "harvest" => {
            let summary = crate::harvest::harvest_impl(&db, paths, None, false).await;
            if let Some(a) = app {
                let _ = a.emit("queue-changed", ());
            }
            ok_text(serde_json::to_string_pretty(&summary).unwrap_or_default())
        }
        "potplayer_current" => {
            let cur = tokio::task::spawn_blocking(crate::potplayer::potplayer_current)
                .await
                .ok()
                .and_then(Result::ok);
            match cur {
                Some(file) => ok_text(json!({ "playing": true, "file": file }).to_string()),
                None => ok_text(json!({ "playing": false, "file": null }).to_string()),
            }
        }
        "review_srt" => {
            let srt_raw = args.get("path").and_then(|v| v.as_str()).map(str::trim).unwrap_or("");
            if srt_raw.is_empty() {
                return err_text("review_srt 에는 path(.srt 경로)가 필요합니다.".into());
            }
            let srt_path = PathBuf::from(srt_raw);
            if !srt_path.is_file() {
                return err_text(format!("SRT 파일을 찾을 수 없습니다: {}", srt_path.display()));
            }
            let media_path = if let Some(m) = args.get("media_path").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()) {
                PathBuf::from(m)
            } else {
                let stem = srt_path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
                let clean_stem = stem.strip_suffix(".ko").unwrap_or(stem);
                let dir = srt_path.parent().unwrap_or_else(|| Path::new("."));
                let exts = ["mp4", "mkv", "avi", "mov", "wmv", "webm", "m4v", "ts", "mp3", "m4a", "wav", "flac"];
                let mut found = None;
                for ext in exts {
                    let cand = dir.join(format!("{clean_stem}.{ext}"));
                    if cand.is_file() {
                        found = Some(cand);
                        break;
                    }
                }
                match found {
                    Some(p) => p,
                    None => return err_text("원본 미디어 파일을 자동 탐색하지 못했습니다. media_path 를 지정해 주세요.".into()),
                }
            };
            let text = match std::fs::read_to_string(&srt_path) {
                Ok(t) => t,
                Err(e) => return err_text(format!("SRT 읽기 실패: {e}")),
            };
            let duration = crate::ingest::probe_duration(&paths.ffprobe(), &media_path)
                .await
                .unwrap_or(0.0);
            let speech = crate::review::detect_speech(&paths.ffmpeg(), &media_path, duration).await;
            let report = crate::review::review(&text, &speech, duration);
            ok_text(
                serde_json::to_string_pretty(&json!({
                    "srt": srt_path.to_string_lossy(),
                    "media": media_path.to_string_lossy(),
                    "report": report,
                }))
                .unwrap_or_default(),
            )
        }
        other => err_text(format!("알 수 없는 nyangsub_control action: {other}")),
    }
}

/// 파워포인트(PPTX) 를 python-pptx 로 직접 생성한다 (GUI 클릭 없이 안정적).
/// PowerPoint 창은 UIA 접근성 트리가 비어 있어 CUA 클릭으로 슬라이드를 편집하기 어렵다 →
/// 파일을 만들어 열어주는 방식이 실제로 동작하는 경로다.
async fn tool_pc_make_pptx(args: &Value, workspace: &Path, paths: &Paths) -> Value {
    let slides = match args.get("slides").and_then(|v| v.as_array()) {
        Some(s) if !s.is_empty() => s.clone(),
        _ => return err_text("slides 배열(1개 이상)이 필요합니다.".into()),
    };
    let title = args
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let open_after = args
        .get("open_after")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);

    let requested = args
        .get("file_path")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|p| resolve_path(Some(p), workspace));
    let mut out_path = requested.unwrap_or_else(|| {
        let desk = dirs::desktop_dir().unwrap_or_else(|| workspace.to_path_buf());
        desk.join(format!("nyang_{}.pptx", Local::now().format("%Y%m%d_%H%M%S")))
    });
    if !out_path
        .extension()
        .map(|e| e.eq_ignore_ascii_case("pptx"))
        .unwrap_or(false)
    {
        out_path.set_extension("pptx");
    }
    if let Some(parent) = out_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }

    let script_path = paths.cache_dir.join("make_pptx.py");
    if let Err(e) = std::fs::create_dir_all(&paths.cache_dir) {
        return err_text(format!("캐시 폴더 생성 실패: {e}"));
    }
    const PPTX_SCRIPT: &str = r#"
import json, os
from pptx import Presentation
from pptx.util import Inches, Pt
from pptx.dml.color import RGBColor
from pptx.enum.shapes import MSO_SHAPE

spec = json.loads(os.environ["NS_PPTX_SPEC"])
out = os.environ["NS_PPTX_OUT"]

prs = Presentation()
prs.slide_width = Inches(13.333)
prs.slide_height = Inches(7.5)
accent = RGBColor(0xE8, 0x62, 0x4A)

def add_footer(slide, idx, total):
    tb = slide.shapes.add_textbox(Inches(11.7), Inches(6.95), Inches(1.3), Inches(0.4))
    p = tb.text_frame.paragraphs[0]
    p.text = f"{idx} / {total}"
    p.font.size = Pt(11)
    p.font.color.rgb = RGBColor(0x99, 0x99, 0x99)

title = (spec.get("title") or "").strip()
slides = spec.get("slides") or []
total = len(slides) + (1 if title else 0)
num = 0

if title:
    s = prs.slides.add_slide(prs.slide_layouts[0])
    s.shapes.title.text = title
    if len(s.placeholders) > 1:
        s.placeholders[1].text = ""
    num += 1
    add_footer(s, num, total)

for item in slides:
    st = (item.get("title") or "").strip()
    bullets = [str(b).strip() for b in (item.get("bullets") or []) if str(b).strip()]
    heart = bool(item.get("heart"))
    note = (item.get("note") or "").strip()
    s = prs.slides.add_slide(prs.slide_layouts[1])
    s.shapes.title.text = st or " "
    body = s.placeholders[1].text_frame
    body.clear()
    first = True
    for b in bullets:
        p = body.paragraphs[0] if first else body.add_paragraph()
        first = False
        p.text = b
        p.level = 0
        p.font.size = Pt(18)
    if note:
        p = body.add_paragraph()
        p.text = note
        p.font.size = Pt(13)
        p.font.italic = True
        p.font.color.rgb = RGBColor(0x77, 0x77, 0x77)
    if heart:
        sh = s.shapes.add_shape(MSO_SHAPE.HEART, Inches(10.7), Inches(4.9), Inches(2.0), Inches(1.8))
        sh.fill.solid()
        sh.fill.fore_color.rgb = accent
        sh.line.fill.background()
    num += 1
    add_footer(s, num, total)

prs.save(out)
print("SAVED:", out)
"#;
    if let Err(e) = std::fs::write(&script_path, PPTX_SCRIPT) {
        return err_text(format!("PPTX 스크립트 저장 실패: {e}"));
    }

    let spec = json!({ "title": title, "slides": slides });
    let spec_str = match serde_json::to_string(&spec) {
        Ok(s) => s,
        Err(e) => return err_text(format!("슬라이드 사양 직렬화 실패: {e}")),
    };

    let mut cmd = tokio::process::Command::new("python");
    crate::winproc::hide_console_tokio(&mut cmd);
    cmd.arg(&script_path)
        .env("NS_PPTX_SPEC", spec_str)
        .env("NS_PPTX_OUT", out_path.to_string_lossy().to_string())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);

    match tokio::time::timeout(Duration::from_secs(60), cmd.output()).await {
        Ok(Ok(o)) if o.status.success() => {
            let stdout = decode_console_bytes(&o.stdout);
            if open_after {
                let mut open_cmd = tokio::process::Command::new("cmd");
                crate::winproc::hide_console_tokio(&mut open_cmd);
                let _ = open_cmd
                    .args(["/C", "start", "", &out_path.to_string_lossy()])
                    .spawn();
            }
            ok_text(
                serde_json::to_string_pretty(&json!({
                    "ok": true,
                    "path": out_path.to_string_lossy(),
                    "slides": slides.len() + if title.is_empty() { 0 } else { 1 },
                    "opened": open_after,
                    "stdout": stdout.trim(),
                }))
                .unwrap_or_default(),
            )
        }
        Ok(Ok(o)) => err_text(format!(
            "PPTX 생성 실패 (python-pptx 미설치 시 pc_make_report(format='html') 사용 권장): {}",
            decode_console_bytes(&o.stderr).trim()
        )),
        Ok(Err(e)) => err_text(format!(
            "python 실행 실패 (Python 미설치 PC에서는 pc_make_report 도구를 사용하세요): {e}"
        )),
        Err(_) => err_text("PPTX 생성 시간 초과 (60초)".into()),
    }
}

/// 1) 공개 웹 페이지(http/https) 읽기 — HTML 태그·스크립트 제거 후 제목과 본문 텍스트 반환
async fn tool_web_fetch(args: &Value) -> Value {
    let url_str = args
        .get("url")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    if !(url_str.starts_with("http://") || url_str.starts_with("https://")) {
        return err_text("url 은 http:// 또는 https:// 로 시작해야 합니다.".into());
    }
    // 기본 SSRF 차단 (로컬호스트·메타데이터·사설 대역 차단, 외부 크레이트 없이 직접 호스트 추출)
    let after_scheme = url_str
        .strip_prefix("https://")
        .or_else(|| url_str.strip_prefix("http://"))
        .unwrap_or("");
    let authority = after_scheme.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit('@').next().unwrap_or("");
    let host = if host_port.starts_with('[') {
        host_port.split(']').next().unwrap_or("").trim_start_matches('[')
    } else {
        host_port.split(':').next().unwrap_or("")
    };
    if host.is_empty() {
        return err_text("유효한 URL 형식이 아닙니다.".into());
    }
    let h = host.to_ascii_lowercase();
    let is_private_172 = h
        .strip_prefix("172.")
        .and_then(|rest| rest.split('.').next())
        .and_then(|oct| oct.parse::<u8>().ok())
        .map(|n| (16..=31).contains(&n))
        .unwrap_or(false);
    let blocked = h == "localhost"
        || h == "0.0.0.0"
        || h == "::1"
        || h.starts_with("127.")
        || h.starts_with("169.254.")
        || h.starts_with("10.")
        || h.starts_with("192.168.")
        || is_private_172
        || h.ends_with(".local");
    if blocked {
        return err_text(format!("보안상 로컬/내부 네트워크 주소는 web_fetch 로 조회할 수 없습니다: {host}"));
    }

    let max_chars = args
        .get("max_chars")
        .and_then(|v| v.as_u64())
        .unwrap_or(12_000)
        .clamp(500, 40_000) as usize;
    let raw_mode = args.get("raw").and_then(|v| v.as_bool()).unwrap_or(false);

    tokio::task::spawn_blocking(move || {
        let resp = match ureq::get(&url_str)
            .set("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) NyangSub-MCP/1.0")
            .set("Accept", "text/html,application/xhtml+xml,text/plain,application/json;q=0.9,*/*;q=0.8")
            .timeout(Duration::from_secs(15))
            .call()
        {
            Ok(r) => r,
            Err(e) => return err_text(format!("웹 요청 실패: {e}")),
        };
        let status = resp.status();
        let content_type = resp.content_type().to_string();
        let final_url = resp.get_url().to_string();
        let mut buf: Vec<u8> = Vec::new();
        let mut reader = std::io::Read::take(resp.into_reader(), 1_500_000);
        if let Err(e) = std::io::Read::read_to_end(&mut reader, &mut buf) {
            return err_text(format!("응답 본문 읽기 실패: {e}"));
        }
        let (body_str, _) = decode_bytes(&buf);

        let is_html = content_type.to_ascii_lowercase().contains("html")
            || body_str.trim_start().starts_with("<!")
            || body_str.to_ascii_lowercase().contains("<html");

        let (title, cleaned) = if raw_mode || !is_html {
            (String::new(), body_str)
        } else {
            extract_html_readable(&body_str)
        };

        let mut truncated = false;
        let out_text: String = if cleaned.chars().count() > max_chars {
            truncated = true;
            cleaned.chars().take(max_chars).collect()
        } else {
            cleaned
        };

        ok_text(
            serde_json::to_string_pretty(&json!({
                "status": status,
                "url": final_url,
                "content_type": content_type,
                "title": title,
                "truncated": truncated,
                "text": out_text,
            }))
            .unwrap_or_default(),
        )
    })
    .await
    .unwrap_or_else(|e| err_text(format!("web_fetch 실행 오류: {e}")))
}

fn extract_html_readable(html: &str) -> (String, String) {
    let title = RegexBuilder::new(r"(?is)<title[^>]*>(.*?)</title>")
        .build()
        .ok()
        .and_then(|re| re.captures(html))
        .and_then(|c| c.get(1))
        .map(|m| decode_html_entities(m.as_str()).trim().to_string())
        .unwrap_or_default();

    let mut s = html.to_string();
    for pat in [
        r"(?is)<script[^>]*>.*?</script>",
        r"(?is)<style[^>]*>.*?</style>",
        r"(?is)<noscript[^>]*>.*?</noscript>",
        r"(?is)<svg[^>]*>.*?</svg>",
        r"(?is)<!--.*?-->",
    ] {
        if let Ok(re) = RegexBuilder::new(pat).build() {
            s = re.replace_all(&s, " ").into_owned();
        }
    }
    if let Ok(re_block) = RegexBuilder::new(r"(?i)</?(p|div|br|li|tr|h[1-6]|section|article|header|footer|blockquote|pre)[^>]*>").build() {
        s = re_block.replace_all(&s, "\n").into_owned();
    }
    if let Ok(re_tag) = RegexBuilder::new(r"(?is)<[^>]+>").build() {
        s = re_tag.replace_all(&s, " ").into_owned();
    }
    s = decode_html_entities(&s);

    let mut lines: Vec<String> = Vec::new();
    for raw_line in s.lines() {
        let collapsed: String = raw_line.split_whitespace().collect::<Vec<_>>().join(" ");
        if !collapsed.is_empty() {
            lines.push(collapsed);
        }
    }
    (title, lines.join("\n"))
}

fn decode_html_entities(s: &str) -> String {
    s.replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
}

/// 2) Windows 창 제어 & 프로세스 조회/종료 (CUA OFF 상태에서도 동작)
async fn tool_pc_window_process(args: &Value) -> Value {
    let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("");
    let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    let pid = args.get("pid").and_then(|v| v.as_i64()).unwrap_or(0);
    let top_n = args.get("top_n").and_then(|v| v.as_u64()).unwrap_or(20).clamp(1, 60);
    let sort_by = args.get("sort_by").and_then(|v| v.as_str()).unwrap_or("memory");

    if action == "kill_process" {
        let protected = [
            "system", "idle", "smss", "csrss", "wininit", "winlogon", "services", "lsass", "dwm",
            "explorer", "svchost", "registry", "memory compression",
        ];
        let ql = query.to_ascii_lowercase().trim_end_matches(".exe").to_string();
        if !ql.is_empty() && protected.contains(&ql.as_str()) {
            return err_text(format!("보호된 Windows 핵심 시스템 프로세스는 종료할 수 없습니다: {query}"));
        }
        if pid <= 0 && query.is_empty() {
            return err_text("kill_process 에는 pid 또는 query(프로세스 이름)가 필요합니다.".into());
        }
    }

    let q_escaped = query.replace('\'', "''");
    let ps = match action {
        "list_windows" => format!(
            r#"[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$q = '{q_escaped}'
$list = Get-Process | Where-Object {{ $_.MainWindowHandle -ne 0 -and $_.MainWindowTitle }} | ForEach-Object {{
    [PSCustomObject]@{{ pid = $_.Id; process = $_.ProcessName; title = $_.MainWindowTitle; ram_mb = [Math]::Round($_.WorkingSet64 / 1MB, 1) }}
}}
if ($q) {{ $list = $list | Where-Object {{ $_.title -like "*$q*" -or $_.process -like "*$q*" }} }}
@($list | Select-Object -First 40) | ConvertTo-Json -Depth 3"#
        ),
        "focus_window" | "minimize_window" | "maximize_window" | "close_window" => {
            if pid <= 0 && query.is_empty() {
                return err_text(format!("{action} 에는 query(창 제목/프로세스명) 또는 pid 가 필요합니다."));
            }
            let sw_code = match action {
                "minimize_window" => 6,
                "maximize_window" => 3,
                _ => 9, // SW_RESTORE
            };
            format!(
                r#"[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
Add-Type @"
using System;
using System.Runtime.InteropServices;
public class NsWinCtl {{
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr hWnd, int nCmdShow);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hWnd);
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr hWnd, uint Msg, IntPtr wParam, IntPtr lParam);
}}
"@
$targetPid = {pid}
$q = '{q_escaped}'
$act = '{action}'
$p = $null
if ($targetPid -gt 0) {{
    $p = Get-Process -Id $targetPid -ErrorAction SilentlyContinue
}} elseif ($q) {{
    $p = Get-Process | Where-Object {{ $_.MainWindowHandle -ne 0 -and ($_.MainWindowTitle -like "*$q*" -or $_.ProcessName -like "*$q*") }} | Select-Object -First 1
}}
if (-not $p -or $p.MainWindowHandle -eq 0) {{
    @{{ ok = $false; error = "일치하는 창을 찾지 못했습니다." }} | ConvertTo-Json
    exit 0
}}
$hwnd = $p.MainWindowHandle
if ($act -eq 'close_window') {{
    [void][NsWinCtl]::PostMessage($hwnd, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero)
}} elseif ($act -eq 'focus_window') {{
    [void][NsWinCtl]::ShowWindow($hwnd, {sw_code})
    [void][NsWinCtl]::SetForegroundWindow($hwnd)
}} else {{
    [void][NsWinCtl]::ShowWindow($hwnd, {sw_code})
}}
@{{ ok = $true; action = $act; pid = $p.Id; process = $p.ProcessName; title = $p.MainWindowTitle }} | ConvertTo-Json"#
            )
        }
        "list_processes" => {
            let sort_expr = if sort_by == "cpu" { "CPU" } else { "WorkingSet64" };
            format!(
                r#"[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$q = '{q_escaped}'
$procs = Get-Process
if ($q) {{ $procs = $procs | Where-Object {{ $_.ProcessName -like "*$q*" -or $_.MainWindowTitle -like "*$q*" }} }}
$res = $procs | Sort-Object {sort_expr} -Descending | Select-Object -First {top_n} | ForEach-Object {{
    [PSCustomObject]@{{
        pid = $_.Id
        process = $_.ProcessName
        ram_mb = [Math]::Round($_.WorkingSet64 / 1MB, 1)
        cpu_sec = if ($_.CPU) {{ [Math]::Round($_.CPU, 1) }} else {{ 0 }}
        title = $_.MainWindowTitle
    }}
}}
@($res) | ConvertTo-Json -Depth 3"#
            )
        }
        "kill_process" => format!(
            r#"[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$protected = @('system','idle','smss','csrss','wininit','winlogon','services','lsass','dwm','explorer','svchost','registry')
$targetPid = {pid}
$q = '{q_escaped}'
$targets = @()
if ($targetPid -gt 0) {{
    $p = Get-Process -Id $targetPid -ErrorAction SilentlyContinue
    if ($p) {{ $targets += $p }}
}} elseif ($q) {{
    $clean = $q -replace '\.exe$',''
    $targets = @(Get-Process -Name $clean -ErrorAction SilentlyContinue)
}}
if ($targets.Count -eq 0) {{
    @{{ ok = $false; error = "대상 프로세스를 찾지 못했습니다." }} | ConvertTo-Json
    exit 0
}}
$killed = @()
foreach ($t in $targets) {{
    if ($protected -contains $t.ProcessName.ToLower()) {{
        @{{ ok = $false; error = "보호된 시스템 프로세스는 종료할 수 없습니다: $($t.ProcessName)" }} | ConvertTo-Json
        exit 0
    }}
    Stop-Process -Id $t.Id -Force -ErrorAction Stop
    $killed += @{{ pid = $t.Id; process = $t.ProcessName }}
}}
@{{ ok = $true; killed = $killed }} | ConvertTo-Json -Depth 3"#
        ),
        other => return err_text(format!("지원하지 않는 pc_window_process action: {other}")),
    };

    let mut cmd = tokio::process::Command::new("powershell.exe");
    crate::winproc::hide_console_tokio(&mut cmd);
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", &ps])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);

    match tokio::time::timeout(Duration::from_secs(10), cmd.output()).await {
        Ok(Ok(out)) if out.status.success() => ok_text(decode_console_bytes(&out.stdout).trim().to_string()),
        Ok(Ok(out)) => err_text(format!("창/프로세스 작업 실패: {}", decode_console_bytes(&out.stderr).trim())),
        Ok(Err(e)) => err_text(format!("PowerShell 실행 실패: {e}")),
        Err(_) => err_text("창/프로세스 작업 시간 초과 (10초)".into()),
    }
}

fn is_dangerous_system_path(p: &Path) -> bool {
    let norm = p.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_ascii_lowercase();
    if norm.len() <= 2 && norm.ends_with(':') {
        return true; // C:, D: 드라이브 루트
    }
    let blocked_prefixes = [
        "c:\\windows",
        "c:\\program files",
        "c:\\program files (x86)",
        "c:\\programdata\\microsoft",
    ];
    blocked_prefixes
        .iter()
        .any(|b| norm == *b || norm.starts_with(&format!("{b}\\")))
}

fn copy_dir_recursive(src: &Path, dst: &Path, overwrite: bool) -> std::io::Result<usize> {
    std::fs::create_dir_all(dst)?;
    let mut count = 0usize;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let s_path = entry.path();
        let d_path = dst.join(entry.file_name());
        if s_path.is_dir() {
            count += copy_dir_recursive(&s_path, &d_path, overwrite)?;
        } else {
            if d_path.exists() && !overwrite {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::AlreadyExists,
                    format!("대상 파일이 이미 존재합니다: {}", d_path.display()),
                ));
            }
            std::fs::copy(&s_path, &d_path)?;
            count += 1;
        }
    }
    Ok(count)
}

/// 3) 파일·폴더 복사/이동/이름변경/생성/휴지통 안전 삭제/정보 조회
async fn tool_pc_file_ops(args: &Value, workspace: &Path) -> Value {
    let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("");
    let src_raw = args.get("source").and_then(|v| v.as_str()).map(str::trim).unwrap_or("");
    if src_raw.is_empty() {
        return err_text("source 경로가 필요합니다.".into());
    }
    let src = resolve_path(Some(src_raw), workspace);
    let dst_raw = args.get("destination").and_then(|v| v.as_str()).map(str::trim).unwrap_or("");
    let overwrite = args.get("overwrite").and_then(|v| v.as_bool()).unwrap_or(false);

    match action {
        "info" => {
            if !src.exists() {
                return err_text(format!("경로를 찾을 수 없습니다: {}", src.display()));
            }
            match std::fs::metadata(&src) {
                Ok(m) => {
                    let modified = m
                        .modified()
                        .ok()
                        .map(|t| chrono::DateTime::<Local>::from(t).format("%Y-%m-%d %H:%M:%S").to_string());
                    ok_text(
                        serde_json::to_string_pretty(&json!({
                            "path": src.to_string_lossy(),
                            "is_file": m.is_file(),
                            "is_dir": m.is_dir(),
                            "size_bytes": m.len(),
                            "readonly": m.permissions().readonly(),
                            "modified": modified,
                        }))
                        .unwrap_or_default(),
                    )
                }
                Err(e) => err_text(format!("메타데이터 조회 실패: {e}")),
            }
        }
        "mkdir" => match std::fs::create_dir_all(&src) {
            Ok(()) => ok_text(json!({ "ok": true, "created": src.to_string_lossy() }).to_string()),
            Err(e) => err_text(format!("폴더 생성 실패: {e}")),
        },
        "copy" | "move" | "rename" => {
            if !src.exists() {
                return err_text(format!("원본을 찾을 수 없습니다: {}", src.display()));
            }
            if dst_raw.is_empty() {
                return err_text(format!("{action} 에는 destination 이 필요합니다."));
            }
            let dst = if action == "rename" && !dst_raw.contains('\\') && !dst_raw.contains('/') {
                src.parent().unwrap_or(workspace).join(dst_raw)
            } else {
                resolve_path(Some(dst_raw), workspace)
            };
            if (action == "move" || action == "rename") && is_dangerous_system_path(&src) {
                return err_text(format!("보안상 시스템 경로는 이동/이름변경할 수 없습니다: {}", src.display()));
            }
            if overwrite && is_dangerous_system_path(&dst) {
                return err_text(format!("보안상 시스템 경로를 덮어쓸 수 없습니다: {}", dst.display()));
            }
            let same_target = match (std::fs::canonicalize(&src), std::fs::canonicalize(&dst)) {
                (Ok(a), Ok(b)) => a == b,
                _ => false,
            };
            if same_target && action == "copy" {
                return err_text(format!("원본과 대상이 같은 경로입니다: {}", dst.display()));
            }
            if dst.exists() && !overwrite && !same_target {
                return err_text(format!("대상이 이미 존재합니다 (overwrite=true 로 덮어쓰기 가능): {}", dst.display()));
            }
            if let Some(parent) = dst.parent() {
                if let Err(e) = std::fs::create_dir_all(parent) {
                    return err_text(format!("대상 폴더 생성 실패: {e}"));
                }
            }
            let act_owned = action.to_string();
            let src_c = src.clone();
            let dst_c = dst.clone();
            tokio::task::spawn_blocking(move || {
                if act_owned == "copy" {
                    if src_c.is_dir() {
                        match copy_dir_recursive(&src_c, &dst_c, overwrite) {
                            Ok(n) => ok_text(json!({ "ok": true, "action": "copy", "files_copied": n, "from": src_c.to_string_lossy(), "to": dst_c.to_string_lossy() }).to_string()),
                            Err(e) => err_text(format!("폴더 복사 실패: {e}")),
                        }
                    } else {
                        match std::fs::copy(&src_c, &dst_c) {
                            Ok(bytes) => ok_text(json!({ "ok": true, "action": "copy", "bytes": bytes, "from": src_c.to_string_lossy(), "to": dst_c.to_string_lossy() }).to_string()),
                            Err(e) => err_text(format!("파일 복사 실패: {e}")),
                        }
                    }
                } else {
                    if same_target {
                        if src_c.to_string_lossy() == dst_c.to_string_lossy() {
                            return ok_text(json!({ "ok": true, "action": act_owned, "from": src_c.to_string_lossy(), "to": dst_c.to_string_lossy(), "unchanged": true }).to_string());
                        }
                        return match std::fs::rename(&src_c, &dst_c) {
                            Ok(()) => ok_text(json!({ "ok": true, "action": act_owned, "from": src_c.to_string_lossy(), "to": dst_c.to_string_lossy() }).to_string()),
                            Err(e) => err_text(format!("이름변경 실패: {e}")),
                        };
                    }
                    match std::fs::rename(&src_c, &dst_c) {
                        Ok(()) => ok_text(json!({ "ok": true, "action": act_owned, "from": src_c.to_string_lossy(), "to": dst_c.to_string_lossy() }).to_string()),
                        Err(_) => {
                            // 대상이 디렉토리이거나 다른 드라이브 간 이동(EXDEV)인 경우
                            let res = if src_c.is_dir() {
                                if dst_c.exists() && overwrite {
                                    let _ = if dst_c.is_dir() {
                                        std::fs::remove_dir_all(&dst_c)
                                    } else {
                                        std::fs::remove_file(&dst_c)
                                    };
                                }
                                std::fs::rename(&src_c, &dst_c).or_else(|_| {
                                    copy_dir_recursive(&src_c, &dst_c, overwrite)
                                        .and_then(|_| std::fs::remove_dir_all(&src_c))
                                })
                            } else {
                                std::fs::copy(&src_c, &dst_c)
                                    .and_then(|_| std::fs::remove_file(&src_c))
                            };
                            match res {
                                Ok(()) => ok_text(json!({ "ok": true, "action": act_owned, "cross_drive": true, "from": src_c.to_string_lossy(), "to": dst_c.to_string_lossy() }).to_string()),
                                Err(e) => err_text(format!("이동 실패: {e}")),
                            }
                        }
                    }
                }
            })
            .await
            .unwrap_or_else(|e| err_text(format!("파일 작업 오류: {e}")))
        }
        "trash" => {
            if !src.exists() {
                return err_text(format!("삭제할 대상을 찾을 수 없습니다: {}", src.display()));
            }
            if is_dangerous_system_path(&src) {
                return err_text(format!("보안상 시스템 경로는 삭제할 수 없습니다: {}", src.display()));
            }
            let is_dir = src.is_dir();
            let escaped = src.to_string_lossy().replace('\'', "''");
            let ps = if is_dir {
                format!(
                    "Add-Type -AssemblyName Microsoft.VisualBasic; [Microsoft.VisualBasic.FileIO.FileSystem]::DeleteDirectory('{escaped}', 'OnlyErrorDialogs', 'SendToRecycleBin')"
                )
            } else {
                format!(
                    "Add-Type -AssemblyName Microsoft.VisualBasic; [Microsoft.VisualBasic.FileIO.FileSystem]::DeleteFile('{escaped}', 'OnlyErrorDialogs', 'SendToRecycleBin')"
                )
            };
            let mut cmd = tokio::process::Command::new("powershell.exe");
            crate::winproc::hide_console_tokio(&mut cmd);
            cmd.args(["-NoProfile", "-NonInteractive", "-Command", &ps])
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .kill_on_drop(true);
            match tokio::time::timeout(Duration::from_secs(15), cmd.output()).await {
                Ok(Ok(out)) if out.status.success() => ok_text(
                    json!({ "ok": true, "action": "trash", "recycled": src.to_string_lossy() }).to_string(),
                ),
                Ok(Ok(out)) => err_text(format!("휴지통 이동 실패: {}", decode_console_bytes(&out.stderr).trim())),
                Ok(Err(e)) => err_text(format!("PowerShell 실행 실패: {e}")),
                Err(_) => err_text("휴지통 이동 시간 초과".into()),
            }
        }
        other => err_text(format!("지원하지 않는 pc_file_ops action: {other}")),
    }
}

/// 4) 내장 ffmpeg/ffprobe 기반 미디어 도구 (info / extract_audio / trim / to_gif)
async fn tool_media_toolkit(args: &Value, workspace: &Path, paths: &Paths) -> Value {
    let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("info");
    let inp_raw = args.get("input_path").and_then(|v| v.as_str()).map(str::trim).unwrap_or("");
    if inp_raw.is_empty() {
        return err_text("input_path 가 필요합니다.".into());
    }
    let inp = resolve_path(Some(inp_raw), workspace);
    if !inp.is_file() {
        return err_text(format!("미디어 파일을 찾을 수 없습니다: {}", inp.display()));
    }

    if action == "info" {
        let ffprobe = paths.ffprobe();
        let mut cmd = tokio::process::Command::new(&ffprobe);
        crate::winproc::hide_console_tokio(&mut cmd);
        cmd.args(["-v", "quiet", "-print_format", "json", "-show_format", "-show_streams"])
            .arg(&inp)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        return match tokio::time::timeout(Duration::from_secs(15), cmd.output()).await {
            Ok(Ok(out)) if out.status.success() => {
                let raw: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
                let fmt = raw.get("format");
                let streams = raw.get("streams").and_then(|s| s.as_array());
                let v_stream = streams.and_then(|arr| arr.iter().find(|s| s.get("codec_type").and_then(|v| v.as_str()) == Some("video")));
                let a_stream = streams.and_then(|arr| arr.iter().find(|s| s.get("codec_type").and_then(|v| v.as_str()) == Some("audio")));
                ok_text(
                    serde_json::to_string_pretty(&json!({
                        "file": inp.to_string_lossy(),
                        "format": fmt.and_then(|f| f.get("format_name")),
                        "duration_sec": fmt.and_then(|f| f.get("duration")).and_then(|d| d.as_str()).and_then(|s| s.parse::<f64>().ok()),
                        "size_mb": fmt.and_then(|f| f.get("size")).and_then(|d| d.as_str()).and_then(|s| s.parse::<f64>().ok()).map(|b| (b / 1_048_576.0 * 10.0).round() / 10.0),
                        "video": v_stream.map(|s| json!({
                            "codec": s.get("codec_name"),
                            "width": s.get("width"),
                            "height": s.get("height"),
                            "fps": s.get("r_frame_rate"),
                        })),
                        "audio": a_stream.map(|s| json!({
                            "codec": s.get("codec_name"),
                            "sample_rate": s.get("sample_rate"),
                            "channels": s.get("channels"),
                        })),
                    }))
                    .unwrap_or_default(),
                )
            }
            Ok(Ok(out)) => err_text(format!("ffprobe 실패: {}", decode_console_bytes(&out.stderr).trim())),
            Ok(Err(e)) => err_text(format!("ffprobe 실행 실패 ({}): {e}", ffprobe.display())),
            Err(_) => err_text("ffprobe 시간 초과".into()),
        };
    }

    let ffmpeg = paths.ffmpeg();
    let stem = inp.file_stem().and_then(|s| s.to_str()).unwrap_or("output");
    let orig_ext = inp.extension().and_then(|s| s.to_str()).unwrap_or("mp4");
    let parent = inp.parent().unwrap_or(workspace);

    let out_path = if let Some(custom) = args.get("output_path").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()) {
        resolve_path(Some(custom), workspace)
    } else {
        match action {
            "extract_audio" => parent.join(format!("{stem}.mp3")),
            "trim" => parent.join(format!("{stem}_clip.{orig_ext}")),
            "to_gif" => parent.join(format!("{stem}.gif")),
            _ => return err_text(format!("지원하지 않는 media_toolkit action: {action}")),
        }
    };
    if let Some(p) = out_path.parent() {
        let _ = std::fs::create_dir_all(p);
    }

    let start = args.get("start").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty());
    let duration = args.get("duration").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty());

    let mut cmd = tokio::process::Command::new(&ffmpeg);
    crate::winproc::hide_console_tokio(&mut cmd);
    cmd.arg("-y");
    if let Some(ss) = start {
        cmd.args(["-ss", ss]);
    }
    cmd.arg("-i").arg(&inp);
    if let Some(t) = duration {
        cmd.args(["-t", t]);
    }
    match action {
        "extract_audio" => {
            cmd.args(["-vn", "-c:a", "libmp3lame", "-b:a", "192k"]);
        }
        "trim" => {
            cmd.args(["-c", "copy", "-avoid_negative_ts", "make_zero"]);
        }
        "to_gif" => {
            let fps = args.get("fps").and_then(|v| v.as_u64()).unwrap_or(12).clamp(4, 30);
            let width = args.get("width").and_then(|v| v.as_u64()).unwrap_or(640).clamp(160, 1280);
            let vf = format!("fps={fps},scale={width}:-1:flags=lanczos,split[s0][s1];[s0]palettegen[p];[s1][p]paletteuse");
            cmd.args(["-vf", &vf, "-loop", "0"]);
        }
        other => return err_text(format!("지원하지 않는 media_toolkit action: {other}")),
    }
    cmd.arg(&out_path)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);

    match tokio::time::timeout(Duration::from_secs(180), cmd.output()).await {
        Ok(Ok(out)) if out.status.success() => {
            let sz = std::fs::metadata(&out_path).map(|m| m.len()).unwrap_or(0);
            ok_text(
                serde_json::to_string_pretty(&json!({
                    "ok": true,
                    "action": action,
                    "output_path": out_path.to_string_lossy(),
                    "size_bytes": sz,
                }))
                .unwrap_or_default(),
            )
        }
        Ok(Ok(out)) => {
            let err_tail: String = decode_console_bytes(&out.stderr)
                .lines()
                .rev()
                .take(8)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect::<Vec<_>>()
                .join("\n");
            err_text(format!("ffmpeg 작업 실패: {err_tail}"))
        }
        Ok(Err(e)) => err_text(format!("ffmpeg 실행 실패 ({}): {e}", ffmpeg.display())),
        Err(_) => err_text("ffmpeg 작업 시간 초과 (180초)".into()),
    }
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn csv_escape(s: &str) -> String {
    if s.contains(',') || s.contains('"') || s.contains('\n') || s.contains('\r') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// 5) 순수 Rust 0의존 HTML 보고서 / Excel 호환 CSV(UTF-8 BOM) / Markdown 생성기
async fn tool_pc_make_report(args: &Value, workspace: &Path) -> Value {
    let fmt = args
        .get("format")
        .and_then(|v| v.as_str())
        .unwrap_or("html")
        .to_ascii_lowercase();
    if !matches!(fmt.as_str(), "html" | "csv" | "md") {
        return err_text(format!("지원하지 않는 format 입니다 (html | csv | md): {fmt}"));
    }
    let title = args.get("title").and_then(|v| v.as_str()).unwrap_or("리포트").trim();
    let summary = args.get("summary").and_then(|v| v.as_str()).unwrap_or("").trim();
    let open_after = args.get("open_after").and_then(|v| v.as_bool()).unwrap_or(true);

    let out_path = if let Some(fp) = args.get("file_path").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()) {
        resolve_path(Some(fp), workspace)
    } else {
        let desktop = dirs::desktop_dir().unwrap_or_else(|| workspace.to_path_buf());
        let ts = Local::now().format("%Y%m%d_%H%M%S");
        desktop.join(format!("report_{ts}.{fmt}"))
    };
    if let Some(parent) = out_path.parent() {
        if let Err(e) = std::fs::create_dir_all(parent) {
            return err_text(format!("저장 폴더 생성 실패: {e}"));
        }
    }

    let now_str = Local::now().format("%Y-%m-%d %H:%M").to_string();
    let headers: Vec<String> = args
        .get("table")
        .and_then(|t| t.get("headers"))
        .and_then(|h| h.as_array())
        .map(|arr| arr.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    let rows: Vec<Vec<String>> = args
        .get("table")
        .and_then(|t| t.get("rows"))
        .and_then(|r| r.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|row| {
                    row.as_array().map(|cols| {
                        cols.iter()
                            .map(|c| c.as_str().map(str::to_string).unwrap_or_else(|| c.to_string()))
                            .collect()
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let bytes: Vec<u8> = match fmt.as_str() {
        "csv" => {
            if headers.is_empty() && rows.is_empty() {
                return err_text("csv 형식에는 table.headers 또는 table.rows 가 필요합니다.".into());
            }
            let mut out = String::from("\u{FEFF}"); // Excel 한글 호환 UTF-8 BOM
            if !headers.is_empty() {
                out.push_str(&headers.iter().map(|h| csv_escape(h)).collect::<Vec<_>>().join(","));
                out.push_str("\r\n");
            }
            for row in &rows {
                out.push_str(&row.iter().map(|c| csv_escape(c)).collect::<Vec<_>>().join(","));
                out.push_str("\r\n");
            }
            out.into_bytes()
        }
        "md" => {
            let mut out = format!("# {title}\n\n> 생성 시각: {now_str}\n\n");
            if !summary.is_empty() {
                out.push_str(summary);
                out.push_str("\n\n");
            }
            if let Some(secs) = args.get("sections").and_then(|s| s.as_array()) {
                for sec in secs {
                    if let Some(h) = sec.get("heading").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
                        out.push_str(&format!("## {h}\n\n"));
                    }
                    if let Some(b) = sec.get("body").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
                        out.push_str(b);
                        out.push_str("\n\n");
                    }
                    if let Some(bl) = sec.get("bullets").and_then(|v| v.as_array()) {
                        for item in bl.iter().filter_map(|x| x.as_str()) {
                            out.push_str(&format!("- {item}\n"));
                        }
                        out.push('\n');
                    }
                }
            }
            if !headers.is_empty() {
                out.push_str(&format!("| {} |\n", headers.join(" | ")));
                out.push_str(&format!("| {} |\n", headers.iter().map(|_| "---").collect::<Vec<_>>().join(" | ")));
                for row in &rows {
                    out.push_str(&format!("| {} |\n", row.join(" | ")));
                }
            }
            out.into_bytes()
        }
        _ => {
            let mut body_html = String::new();
            if !summary.is_empty() {
                body_html.push_str(&format!("<p class=\"summary\">{}</p>", html_escape(summary).replace('\n', "<br/>")));
            }
            if let Some(secs) = args.get("sections").and_then(|s| s.as_array()) {
                for sec in secs {
                    body_html.push_str("<section class=\"sec\">");
                    if let Some(h) = sec.get("heading").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
                        body_html.push_str(&format!("<h2>{}</h2>", html_escape(h)));
                    }
                    if let Some(b) = sec.get("body").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
                        body_html.push_str(&format!("<p>{}</p>", html_escape(b).replace('\n', "<br/>")));
                    }
                    if let Some(bl) = sec.get("bullets").and_then(|v| v.as_array()) {
                        body_html.push_str("<ul>");
                        for item in bl.iter().filter_map(|x| x.as_str()) {
                            body_html.push_str(&format!("<li>{}</li>", html_escape(item)));
                        }
                        body_html.push_str("</ul>");
                    }
                    body_html.push_str("</section>");
                }
            }
            if !headers.is_empty() || !rows.is_empty() {
                body_html.push_str("<div class=\"tbl-wrap\"><table>");
                if !headers.is_empty() {
                    body_html.push_str("<thead><tr>");
                    for h in &headers {
                        body_html.push_str(&format!("<th>{}</th>", html_escape(h)));
                    }
                    body_html.push_str("</tr></thead>");
                }
                body_html.push_str("<tbody>");
                for row in &rows {
                    body_html.push_str("<tr>");
                    for cell in row {
                        body_html.push_str(&format!("<td>{}</td>", html_escape(cell)));
                    }
                    body_html.push_str("</tr>");
                }
                body_html.push_str("</tbody></table></div>");
            }
            let doc = format!(
                r#"<!doctype html><html lang="ko"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>{t}</title><style>
body{{margin:0;padding:36px 20px;background:#f7f8fa;color:#1f2329;font-family:"Pretendard","Segoe UI","Malgun Gothic",sans-serif;line-height:1.65}}
.wrap{{max-width:860px;margin:0 auto;background:#fff;border:1px solid #e6e8ec;border-radius:18px;padding:36px 40px;box-shadow:0 8px 30px rgba(15,23,42,.06)}}
.head{{display:flex;align-items:flex-start;justify-content:space-between;gap:16px;border-bottom:1px solid #eceef2;padding-bottom:18px;margin-bottom:24px}}
h1{{margin:0;font-size:26px;letter-spacing:-.02em}} .meta{{font-size:12.5px;color:#76808f;margin-top:6px}}
.print-btn{{border:1px solid #d9dde4;background:#fff;color:#1f2329;border-radius:999px;padding:7px 14px;font-size:13px;cursor:pointer}}
.print-btn:hover{{background:#f2f4f7}}
.summary{{background:#f5f7fb;border-left:3px solid #2f6fd8;padding:14px 18px;border-radius:10px;margin:0 0 22px;color:#2b3445}}
.sec{{margin-bottom:22px}} .sec h2{{font-size:18px;margin:0 0 8px}} .sec p{{margin:0 0 10px;color:#394252}} .sec ul{{margin:6px 0 0;padding-left:20px;color:#394252}} .sec li{{margin:4px 0}}
.tbl-wrap{{overflow-x:auto;margin-top:16px;border:1px solid #e6e8ec;border-radius:12px}}
table{{width:100%;border-collapse:collapse;font-size:14px}} th,td{{padding:10px 14px;text-align:left;border-bottom:1px solid #eef0f4}}
th{{background:#f7f8fa;font-weight:600;color:#2b3445}} tr:last-child td{{border-bottom:none}}
@media print{{body{{background:#fff;padding:0}} .wrap{{box-shadow:none;border:none;padding:0}} .print-btn{{display:none}}}}
</style></head><body><main class="wrap"><div class="head"><div><h1>{t}</h1><div class="meta">생성 시각: {now} · NyangSub</div></div><button class="print-btn" onclick="window.print()">인쇄 / PDF 저장</button></div>{body}</main></body></html>"#,
                t = html_escape(title),
                now = html_escape(&now_str),
                body = body_html
            );
            doc.into_bytes()
        }
    };

    if let Err(e) = std::fs::write(&out_path, &bytes) {
        return err_text(format!("문서 저장 실패: {e}"));
    }
    if open_after {
        let mut open_cmd = tokio::process::Command::new("cmd");
        crate::winproc::hide_console_tokio(&mut open_cmd);
        let _ = open_cmd
            .args(["/C", "start", "", &out_path.to_string_lossy()])
            .spawn();
    }
    ok_text(
        serde_json::to_string_pretty(&json!({
            "ok": true,
            "format": fmt,
            "path": out_path.to_string_lossy(),
            "bytes": bytes.len(),
            "opened": open_after,
        }))
        .unwrap_or_default(),
    )
}
