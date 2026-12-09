//! 전송용 가명 파일명.
//! korea.srt.py 의 `spark_name_crypt` 규칙을 그대로 따른다:
//!   `spark.<첫글자><끝글자>.<13글자 base32(HMAC-SHA256)>`
//!   예) '하얗고 이쁜 슬랜더 카섹 및 몸평.mp4' → 'spark.평하.xxxxxxxxxxxxx.mp3'
//! - 제목 전체가 아니라 '첫/끝 글자'만 노출하고 나머지는 해시로 덮어 구글 필터에 걸리는
//!   원본 제목 문자열을 없앤다.
//! - 같은 입력은 항상 같은 가명 → 수신 매칭 가능. 해시 입력에는 '전체 경로'를 써서
//!   서로 다른 폴더의 동명 파일이 캐시 폴더에서 충돌하지 않게 한다.

use sha2::{Digest, Sha256};

const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz234567";

fn hmac_sha256(key: &[u8], msg: &[u8]) -> [u8; 32] {
    let mut k = [0u8; 64];
    if key.len() > 64 {
        k[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut inner = Sha256::new();
    inner.update(k.map(|b| b ^ 0x36));
    inner.update(msg);
    let ih = inner.finalize();
    let mut outer = Sha256::new();
    outer.update(k.map(|b| b ^ 0x5c));
    outer.update(ih);
    outer.finalize().into()
}

/// RFC4648 base32(소문자) 앞 13글자.
fn base32_13(bytes: &[u8]) -> String {
    let mut out = String::new();
    let (mut buf, mut bits) = (0u32, 0u32);
    for &b in bytes {
        buf = (buf << 8) | b as u32;
        bits += 8;
        while bits >= 5 && out.len() < 13 {
            out.push(ALPHABET[((buf >> (bits - 5)) & 0x1f) as usize] as char);
            bits -= 5;
        }
        if out.len() >= 13 {
            break;
        }
    }
    if out.len() < 13 && bits > 0 {
        out.push(ALPHABET[((buf << (5 - bits)) & 0x1f) as usize] as char);
    }
    out
}

/// 첫 글자 + 끝 글자 (파일명에 위험한 문자는 '_' 로).
fn visible_pair(stem: &str) -> String {
    let ok = |c: char| !matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '.' | ' ')
        && (c as u32) >= 32;
    let mut chars = stem.chars();
    let first = chars.next().unwrap_or('_');
    let last = stem.chars().last().unwrap_or('_');
    let f = if ok(first) { first } else { '_' };
    let l = if ok(last) { last } else { '_' };
    format!("{f}{l}")
}

/// `spark.<첫·끝>.<13글자>` 형태. 같은 (salt, path) 는 항상 같은 가명을 만든다.
pub fn make_alias(salt: &str, path: &str) -> String {
    let stem = std::path::Path::new(path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("media");
    let mac = hmac_sha256(salt.as_bytes(), path.as_bytes());
    format!("spark.{}.{}", visible_pair(stem), base32_13(&mac[..8]))
}

/// 설치 최초 1회 생성되는 salt. (settings 테이블에 보관)
pub fn new_salt() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seed = format!(
        "{}-{}-{:?}",
        std::process::id(),
        nanos,
        std::env::current_exe().ok()
    );
    let hex: String = Sha256::digest(seed.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    hex[..32].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deterministic_and_masked() {
        let a = make_alias("salt", r"C:\media\비밀영화.mp4");
        let b = make_alias("salt", r"C:\media\비밀영화.mp4");
        assert_eq!(a, b);
        assert!(a.starts_with("spark.비화."), "got {a}");
        // 원본 제목 전체가 노출되지 않는다
        assert!(!a.contains("비밀영화"));
        let body = a.rsplit('.').next().unwrap();
        assert_eq!(body.len(), 13);
        assert!(body.chars().all(|c| ALPHABET.contains(&(c as u8))));
    }

    #[test]
    fn different_path_or_salt_differs() {
        assert_ne!(make_alias("s1", "a.mp4"), make_alias("s2", "a.mp4"));
        assert_ne!(make_alias("s1", "a.mp4"), make_alias("s1", "b.mp4"));
        // 동명 파일이라도 경로가 다르면 해시가 달라 충돌하지 않는다.
        assert_ne!(make_alias("s", r"C:\x\same.mp4"), make_alias("s", r"C:\y\same.mp4"));
    }

    #[test]
    fn visible_pair_sanitizes() {
        assert_eq!(visible_pair("abc"), "ac");
        assert_eq!(visible_pair("a/b"), "ab");
        assert_eq!(visible_pair("x."), "x_");
    }
}
