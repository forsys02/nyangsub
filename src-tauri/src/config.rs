use std::path::{Path, PathBuf};

/// 영구 데이터는 %LOCALAPPDATA%\NyangSub, 임시물은 그 아래 cache.
/// exe 옆에 `NyangSub-data` 가 있으면 포터블 모드로 그쪽을 쓴다.
#[derive(Debug, Clone)]
pub struct Paths {
    pub data_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub logs_dir: PathBuf,
    pub skill_dir: PathBuf,
    pub chrome_dir: PathBuf,
    pub bin_dir: PathBuf,
}

impl Paths {
    pub fn resolve() -> anyhow::Result<Self> {
        let exe_dir = std::env::current_exe()?
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let portable = exe_dir.join("NyangSub-data");
        let data_dir = if portable.is_dir() {
            portable
        } else {
            let local = std::env::var("LOCALAPPDATA")
                .map(PathBuf::from)
                .unwrap_or_else(|_| dirs::data_local_dir().unwrap_or_else(|| exe_dir.clone()));
            local.join("NyangSub")
        };
        Ok(Self::at(data_dir))
    }

    /// 데이터 폴더 하나로 경로 묶음을 만든다 (셀프테스트/포터블 공용).
    pub fn at(data_dir: PathBuf) -> Self {
        Self {
            cache_dir: data_dir.join("cache"),
            logs_dir: data_dir.join("logs"),
            skill_dir: data_dir.join("skill"),
            chrome_dir: data_dir.join("chrome"),
            bin_dir: data_dir.join("bin"),
            data_dir,
        }
    }

    pub fn ensure(&self) -> anyhow::Result<()> {
        for dir in [
            &self.data_dir,
            &self.cache_dir,
            &self.logs_dir,
            &self.skill_dir,
            &self.chrome_dir,
            &self.bin_dir,
        ] {
            std::fs::create_dir_all(dir)?;
        }
        Ok(())
    }

    pub fn db_file(&self) -> PathBuf {
        self.data_dir.join("app.db")
    }

    /// 사이드카 우선, 없으면 PATH 폴백.
    fn sidecar(&self, name: &str) -> PathBuf {
        let local = self.bin_dir.join(format!("{name}.exe"));
        if local.is_file() {
            local
        } else {
            PathBuf::from(name)
        }
    }

    pub fn ffprobe(&self) -> PathBuf {
        self.sidecar("ffprobe")
    }

    pub fn ffmpeg(&self) -> PathBuf {
        self.sidecar("ffmpeg")
    }

    pub fn rclone(&self) -> PathBuf {
        self.sidecar("rclone")
    }

    /// rclone 설정 파일. 없으면 사용자가 %LOCALAPPDATA%\NyangSub\rclone.conf 를 둔다.
    pub fn rclone_conf(&self) -> PathBuf {
        self.data_dir.join("rclone.conf")
    }
}

/// 시스템 Chrome 실행 파일 탐색 (설치형 경로 우선).
pub fn chrome_exe() -> Option<PathBuf> {
    let candidates = [
        r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
    ];
    for c in candidates {
        let p = PathBuf::from(c);
        if p.is_file() {
            return Some(p);
        }
    }
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let p = PathBuf::from(local).join(r"Google\Chrome\Application\chrome.exe");
        if p.is_file() {
            return Some(p);
        }
    }
    None
}
