use super::*;
use crate::LibraryTarget;

#[derive(Serialize)]
pub struct CatalogDiscoveryBinding {
    pub target_id: String,
    pub instance_id: String,
    pub game_id: Option<String>,
}
pub struct CatalogDiscoveryReport {
    pub generation: u64,
    /// Same order as the observations, including ambiguous legacy aliases.
    pub bindings: Vec<CatalogDiscoveryBinding>,
}
impl GameCatalog {
    /// Add observations; never removes absent records or authorizes save access.
    /// Paths identify observed locations, not canonical games. Distinct paths
    /// retain distinct instances, even when they share an old target ID.
    /// Each bounded batch is atomic; a later failure can leave earlier metadata
    /// batches committed. Retry is idempotent and never changes save data.
    pub fn record_discovery(
        &mut self,
        targets: &[LibraryTarget],
    ) -> Result<CatalogDiscoveryReport, CatalogError> {
        if targets.len() > 50_000 {
            return Err(CatalogError::Limit);
        }
        let device = self.local_device_id()?;
        let mut instances = Vec::with_capacity(targets.len());
        let mut games = std::collections::BTreeMap::<String, CatalogGame>::new();
        let mut aliases = Vec::with_capacity(targets.len());
        let mut bindings = Vec::with_capacity(targets.len());
        let mut generation = self.generation()?;
        // Validate the entire input before committing any batch. No save file
        // is opened: these are observations from an independently checked scan.
        for target in targets {
            if !text(&target.id, 1024)
                || !text(&target.name, 512)
                || !text(&target.emulator, 128)
                || !matches!(target.kind.as_str(), "FILE" | "DIR")
            {
                return Err(CatalogError::InvalidRecord);
            }
            crate::discovery_fs::checked_path_syntax(&target.path)
                .map_err(|_| CatalogError::InvalidRecord)?;
            let location = target
                .path
                .to_str()
                .filter(|s| text(s, 32767))
                .ok_or(CatalogError::InvalidRecord)?;
            // Deliberately keep case: Windows supports case-sensitive folders.
            // Host discovery performs safe deduplication; catalog guesses must
            // never collapse two locations on a case-sensitive filesystem.
            let key = format!(
                "observed-save-v1:{}",
                digest(
                    b"saveborne-observed-save-v1\0",
                    &[&target.id, location, &target.kind]
                )
            );
            let adapter = target
                .id
                .split_once(':')
                .map(|(prefix, _)| prefix)
                .filter(|s| token(s))
                .unwrap_or("legacy");
            let proposed = target
                .game
                .as_ref()
                .map(|game| {
                    if !text(&game.title, 512) || !text(&game.provenance, 512) {
                        return Err(CatalogError::InvalidRecord);
                    }
                    game.identity.id()
                })
                .transpose()?;
            if let (Some(key), Some(game)) = (&proposed, &target.game) {
                games
                    .entry(key.clone())
                    .and_modify(|old| {
                        // Resolve same-title metadata deterministically across
                        // emulators; repeated scans must not flip names mid-batch.
                        if game.source.priority() > old.source.priority()
                            || (game.source.priority() == old.source.priority()
                                && (&game.title, &game.provenance) < (&old.title, &old.provenance))
                        {
                            *old = game.clone();
                        }
                    })
                    .or_insert_with(|| game.clone());
            }
            let mut item = CatalogInstance {
                device_id: device.clone(),
                adapter: adapter.into(),
                installation_key: key,
                game_id: proposed,
                runtime: target.emulator.clone(),
                label: target.name.clone(),
                location: location.into(),
            };
            let instance_id = item.id()?;
            // Discovery without canonical evidence cannot erase a later, more
            // precise association made by an adapter or explicit registration.
            if let Some(old) = self.instance(&instance_id)? {
                if old.game_id.is_some() && item.game_id.is_some() && old.game_id != item.game_id {
                    return Err(CatalogError::Changed);
                }
                if item.game_id.is_none() {
                    item.game_id = old.game_id;
                }
            }
            aliases.push(CatalogAlias {
                device_id: device.clone(),
                adapter: adapter.into(),
                legacy_target_id: target.id.clone(),
                instance_id: instance_id.clone(),
            });
            bindings.push(CatalogDiscoveryBinding {
                target_id: target.id.clone(),
                instance_id,
                game_id: item.game_id.clone(),
            });
            instances.push(item);
        }
        for (items, names) in instances.chunks(500).zip(aliases.chunks(500)) {
            let keys = items
                .iter()
                .filter_map(|item| item.game_id.as_ref())
                .collect::<std::collections::BTreeSet<_>>();
            let batch = keys
                .into_iter()
                .filter_map(|key| games.get(key).cloned())
                .collect::<Vec<_>>();
            generation = self.upsert(generation, &batch, items, names)?;
        }
        Ok(CatalogDiscoveryReport {
            generation,
            bindings,
        })
    }
}
