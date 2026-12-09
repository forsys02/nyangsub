# 🐱 냥자막 (NyangSub)

Gemini Spark 기반 한국어 자막(.srt) 제작 및 내장 MCP 서버를 지원하는 Windows 데스크톱 스튜디오 앱입니다. (Tauri v2 + Rust + React/TypeScript)

## 주요 기능

- **자막 제작 및 병합**: 대용량 미디어 무음 구간 분할, 다중 파트 병합, 타임코드 보정 및 화자 태그 유지
- **PotPlayer 연동**: 재생 중인 미디어 자동 감지 및 오버레이 키보드/플레이어 제어
- **Google Drive / Gemini 연동**: rclone 기반 계정 동기화 및 자막 자동 수확
- **내장 MCP 서버 (`mcpsrt`)**:
  - Streamable HTTP (`/mcp`) 및 레거시 SSE (`/sse`, `/messages`) 지원
  - OAuth 2.1 + PKCE + Dynamic Client Registration 및 Bearer / API Key 인증
  - Cloudflare Quick Tunnel, Tailscale Funnel, 고정 HTTPS, 로컬 HTTP 모드 지원
  - 선택적 CUA GUI 제어 브리지

## 개발 및 빌드

### 사전 요구사항
- Node.js 18+
- Rust (1.77+)
- Windows (Tauri v2 WebView2)

### 실행 및 빌드
```bash
npm install
npm run build
npm run tauri -- dev
```

릴리스 빌드:
```bash
npm run release
```
