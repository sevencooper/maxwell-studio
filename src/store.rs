//! Preferences, saved profiles and backups in %APPDATA%\Maxwell Studio.
use crate::eq::{self, Bands};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(default)]
pub struct Config {
    pub slot_names: [String; 4],
    pub spectrum: bool,
    /// Switch presets along with the ANC mode.
    pub anc_eq: bool,
    pub anc_link: crate::device::Link,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            slot_names: std::array::from_fn(|i| format!("EQ {}", i + 1)),
            spectrum: true,
            anc_eq: false,
            anc_link: Default::default(),
        }
    }
}

#[derive(Clone)]
pub struct Store {
    pub root: PathBuf,
}

impl Store {
    pub fn open(demo: bool) -> Self {
        let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        Store { root: base.join(if demo { "Maxwell Studio Demo" } else { "Maxwell Studio" }) }
    }
    fn dir(&self, name: &str) -> Result<PathBuf, String> {
        let dir = self.root.join(name);
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        Ok(dir)
    }
    pub fn load(&self) -> Config {
        let text = fs::read_to_string(self.root.join("settings.json")).unwrap_or_default();
        let config: Config = serde_json::from_str(&text).unwrap_or_default();
        config
    }
    pub fn save(&self, config: &Config) -> Result<(), String> {
        self.dir("")?;
        write(&self.root.join("settings.json"), &serde_json::to_string_pretty(config).expect("plain data"))
    }
    pub fn profiles(&self) -> Vec<String> {
        let files = fs::read_dir(self.root.join("profiles")).into_iter().flatten().flatten();
        let mut names: Vec<String> = files
            .map(|f| f.path())
            .filter(|p| p.extension().is_some_and(|e| e == "json"))
            .filter_map(|p| Some(p.file_stem()?.to_str()?.to_owned()))
            .collect();
        names.sort_by_key(|n| n.to_lowercase());
        names
    }
    fn profile(&self, name: &str) -> Result<PathBuf, String> {
        let name = clean(name).ok_or("Choose a name using letters or numbers")?;
        Ok(self.dir("profiles")?.join(name + ".json"))
    }
    pub fn load_profile(&self, name: &str) -> Result<Bands, String> {
        let text = fs::read_to_string(self.profile(name)?).map_err(|e| e.to_string())?;
        Ok(eq::from_json(&text)?.bands)
    }
    pub fn save_profile(&self, name: &str, bands: &Bands) -> Result<(), String> {
        write(&self.profile(name)?, &eq::to_json(bands))
    }
    /// Deleted profiles are moved aside, so a misclick is recoverable.
    pub fn delete_profile(&self, name: &str) -> Result<(), String> {
        let from = self.profile(name)?;
        let to = self.dir("deleted")?.join(format!("{} {}.json", from.file_stem().unwrap().to_string_lossy(), stamp()));
        fs::rename(from, to).map_err(|e| e.to_string())
    }
    pub fn backup(&self, slot: u8, bands: &Bands) -> Result<(), String> {
        let path = self.dir("backups")?.join(format!("EQ {} {}.json", slot - 5, stamp()));
        write(&path, &eq::to_json(bands))
    }
}

fn stamp() -> String {
    std::time::UNIX_EPOCH.elapsed().map(|t| t.as_millis().to_string()).unwrap_or_default()
}

/// A safe Windows file name, or None if nothing is left of it.
pub fn clean(name: &str) -> Option<String> {
    let kept: String = name.chars().filter(|c| !c.is_control() && !r#"<>:"/\|?*"#.contains(*c)).take(60).collect();
    let kept = kept.trim().trim_end_matches('.').trim().to_owned();
    let stem = kept.split('.').next().unwrap_or("").trim().to_ascii_uppercase();
    let numbered = |p: &str| stem.strip_prefix(p).is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit());
    let reserved = ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str()) || numbered("COM") || numbered("LPT");
    (!kept.is_empty() && !reserved).then_some(kept)
}

/// Write to a temporary file first, so a crash cannot leave a half-written one.
fn write(path: &Path, text: &str) -> Result<(), String> {
    let temp = path.with_extension("tmp");
    let result = fs::File::create(&temp)
        .and_then(|mut f| f.write_all(text.as_bytes()).and_then(|_| f.sync_all()))
        .and_then(|_| fs::rename(&temp, path));
    result.map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_and_config() {
        let store = Store { root: std::env::temp_dir().join(format!("maxwell-test-{}", stamp())) };
        let bands = eq::starters()[1].bands;
        store.save_profile("My: bass?", &bands).unwrap();
        assert_eq!(store.profiles(), ["My bass"]);
        assert_eq!(store.load_profile("My bass").unwrap(), bands);
        store.delete_profile("My bass").unwrap();
        assert!(store.profiles().is_empty());
        store.backup(6, &bands).unwrap();
        let mut config = Config::default();
        config.slot_names[0] = "Films".into();
        store.save(&config).unwrap();
        assert!(store.load() == config);
        fs::write(store.root.join("settings.json"), "broken").unwrap();
        assert!(store.load() == Config::default());
        fs::remove_dir_all(&store.root).unwrap();
    }

    #[test]
    fn names() {
        assert_eq!(clean("  a/b. "), Some("ab".into()));
        assert_eq!(clean("con"), None);
        assert_eq!(clean("..\\.."), None);
        assert_eq!(clean("Com1.x"), None);
        assert_eq!(clean("Concert"), Some("Concert".into()));
    }
}
