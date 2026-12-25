use crate::output::Kind;
use std::path::PathBuf;

#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Config {
    /// None = automatic: Xbox if the virtual controller is available, keyboard otherwise
    pub output: Option<Kind>,
    pub keys: [u16; 11],
    pub tilt: bool,
    /// Pose saved by the user; None = built-in default
    pub tilt_pose: Option<[f32; 3]>,
    /// Whether the virtual controller setup has already been offered once
    pub setup_asked: bool,
    pub turkish: bool,
    /// Remote photos, by address
    pub remotes: crate::remotes::Known,
    /// Addresses deleted from the history that still have to be removed from Windows (not possible in 200 Hz mode)
    pub forget: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        // A S J K L, arrows, Enter, H, (Home unset), H
        Self { output: None, keys: [65, 83, 74, 75, 76, 38, 40, 13, 72, 0, 72], tilt: true, tilt_pose: None, setup_asked: false, turkish: false, remotes: Default::default(), forget: vec![] }
    }
}

pub fn path() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join("NWU").join("settings.json"))
}

impl Config {
    pub fn kind(&self) -> Kind {
        self.output.unwrap_or_else(|| if crate::output::xbox_available() { Kind::Xbox } else { Kind::Keyboard })
    }
    pub fn pose(&self) -> Option<[f32; 3]> {
        self.tilt.then(|| self.tilt_pose.unwrap_or(crate::guitar::NECK_UP))
    }
    pub fn load() -> Self {
        path().and_then(|p| std::fs::read(p).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }
    pub fn save(&self) {
        let Some(p) = path() else { return };
        if let (Some(d), Ok(j)) = (p.parent(), serde_json::to_vec_pretty(self)) {
            let _ = std::fs::create_dir_all(d);
            let tmp = p.with_extension("tmp");
            if std::fs::write(&tmp, j).is_ok() {
                let _ = std::fs::rename(tmp, p);
            }
        }
    }
}
