use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::protocol::{ItemVote, WorkshopItem};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WorkshopCache {
    #[serde(default)]
    pub subscribed_ids: BTreeSet<u64>,
    #[serde(default)]
    pub votes: BTreeMap<u64, ItemVote>,
    #[serde(default)]
    pub items: BTreeMap<u64, WorkshopItem>,
}

impl WorkshopCache {
    pub fn default_path() -> Option<PathBuf> {
        #[cfg(target_os = "windows")]
        {
            for key in ["LOCALAPPDATA", "APPDATA", "USERPROFILE"] {
                if let Some(dir) = env::var_os(key) {
                    let path = PathBuf::from(dir);
                    if !path.as_os_str().is_empty() {
                        return Some(path.join("we-layerd").join("workshop_cache.json"));
                    }
                }
            }
            return None;
        }
        #[cfg(not(target_os = "windows"))]
        {
            if let Some(xdg) = env::var_os("XDG_CACHE_HOME") {
                let path = PathBuf::from(xdg);
                if !path.as_os_str().is_empty() {
                    return Some(path.join("we-layerd/workshop_cache.json"));
                }
            }
            let home = env::var_os("HOME")?;
            Some(PathBuf::from(home).join(".cache/we-layerd/workshop_cache.json"))
        }
    }

    pub fn load(path: &Path) -> Self {
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("failed to create {}", parent.display()))?;
        }
        let encoded = serde_json::to_string_pretty(self)?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, encoded).with_context(|| format!("failed to write {}", tmp.display()))?;
        fs::rename(&tmp, path).with_context(|| format!("failed to rename {}", path.display()))?;
        Ok(())
    }

    pub fn record_items(&mut self, items: &[WorkshopItem]) {
        for item in items {
            if item.state.subscribed {
                self.subscribed_ids.insert(item.id);
            }
            if let Some(vote) = item.user_vote {
                self.votes.insert(item.id, vote);
            }
            self.items.insert(item.id, item.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;
    use crate::protocol::ItemDownloadState;

    #[test]
    fn saves_and_loads_workshop_cache_atomically() {
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let path = std::env::temp_dir()
            .join(format!("we-workshop-cache-{suffix}"))
            .join("workshop_cache.json");

        let mut cache = WorkshopCache::default();
        cache.subscribed_ids.insert(1001);
        cache.votes.insert(1001, ItemVote::Up);
        cache.record_items(&[WorkshopItem {
            id: 1001,
            title: "Test Scene".into(),
            description: String::new(),
            owner_steam_id: 42,
            preview_url: None,
            tags: vec!["Scene".into()],
            wallpaper_type: "scene".into(),
            file_size: 2048,
            votes_up: 10,
            votes_down: 1,
            score: 0.9,
            created_at: 1,
            updated_at: 2,
            state: ItemDownloadState {
                subscribed: true,
                installed: true,
                ..Default::default()
            },
            install_folder: None,
            user_vote: Some(ItemVote::Up),
        }]);
        cache.save(&path).expect("save cache");

        let reloaded = WorkshopCache::load(&path);
        assert!(reloaded.subscribed_ids.contains(&1001));
        assert_eq!(reloaded.votes.get(&1001), Some(&ItemVote::Up));
        assert_eq!(reloaded.items.get(&1001).map(|i| i.title.as_str()), Some("Test Scene"));

        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }
}
