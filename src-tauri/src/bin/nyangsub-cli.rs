//! 콘솔 진단용 바이너리.
//! GUI 본체(release)는 windows_subsystem="windows" 라 println 이 콘솔에 보이지 않으므로
//! CLI 플래그(--selftest, --review-srt, --ask-file 등)는 이 바이너리로 실행한다.
fn main() {
    nyangsub_lib::cli_dispatch();
}
