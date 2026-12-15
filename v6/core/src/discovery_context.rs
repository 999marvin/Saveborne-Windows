//! Protected native-host discovery hints. Never imports legacy settings or
//! persists shell known folders, which are resolved afresh by each Windows host.
use crate::{ConfigurationError, WindowsScanRequest};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf};
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct WindowsDiscoveryContext {
    schema: u32,
    selected: BTreeMap<String, Vec<PathBuf>>,
    executables: BTreeMap<String, Vec<PathBuf>>,
    dolphin_executables: Vec<PathBuf>,
    title_library: Option<PathBuf>,
    cemu_database: Option<PathBuf>,
}
fn merge(into: &mut Vec<PathBuf>, paths: &[PathBuf]) {
    for path in paths {
        if !into
            .iter()
            .any(|old| crate::discovery_fs::path_key(old) == crate::discovery_fs::path_key(path))
        {
            into.push(path.clone());
        }
    }
}
impl WindowsDiscoveryContext {
    pub(crate) fn from_request(request: &WindowsScanRequest) -> Result<Self, ConfigurationError> {
        let mut result = Self {
            schema: 1,
            selected: request.locations.selected.clone(),
            executables: request.locations.executables.clone(),
            dolphin_executables: request.locations.dolphin_executables.clone(),
            title_library: request.title_library.clone(),
            cemu_database: request.cemu_database.clone(),
        };
        for paths in result
            .selected
            .values_mut()
            .chain(result.executables.values_mut())
        {
            let mut unique = Vec::new();
            merge(&mut unique, paths);
            *paths = unique;
        }
        let mut unique = Vec::new();
        merge(&mut unique, &result.dolphin_executables);
        result.dolphin_executables = unique;
        result.validate(true)?;
        Ok(result)
    }
    pub(crate) fn validate(&self, runtime: bool) -> Result<(), ConfigurationError> {
        if self.schema != 1
            || self.selected.len() > 64
            || self.executables.len() > 64
            || self.dolphin_executables.len() > 64
        {
            return Err(ConfigurationError::InvalidConfiguration);
        }
        let mut total = self.dolphin_executables.len();
        for (key, paths) in self.selected.iter().chain(self.executables.iter()) {
            if key.is_empty()
                || key.len() > 64
                || !key.bytes().all(|c| {
                    c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'-' | b'_')
                })
                || paths.len() > 64
            {
                return Err(ConfigurationError::InvalidConfiguration);
            }
            total += paths.len();
        }
        if total > 2048 {
            return Err(ConfigurationError::InvalidConfiguration);
        }
        for path in self
            .selected
            .values()
            .chain(self.executables.values())
            .flatten()
            .chain(self.dolphin_executables.iter())
            .chain(self.title_library.iter())
            .chain(self.cemu_database.iter())
        {
            if runtime {
                crate::discovery_fs::checked_local_path(path)
            } else {
                crate::discovery_fs::checked_path_syntax(path)
            }
            .map_err(|_| ConfigurationError::UnsafePath)?;
        }
        if serde_json::to_vec(self)
            .map_err(|_| ConfigurationError::InvalidConfiguration)?
            .len()
            > 512 * 1024
        {
            return Err(ConfigurationError::InvalidConfiguration);
        }
        Ok(())
    }
    pub(crate) fn apply(&self, request: &mut WindowsScanRequest) -> Result<(), ConfigurationError> {
        self.validate(false)?;
        for (key, paths) in &self.selected {
            merge(
                request.locations.selected.entry(key.clone()).or_default(),
                paths,
            );
        }
        for (key, paths) in &self.executables {
            merge(
                request
                    .locations
                    .executables
                    .entry(key.clone())
                    .or_default(),
                paths,
            );
        }
        merge(
            &mut request.locations.dolphin_executables,
            &self.dolphin_executables,
        );
        if request.title_library.is_none() {
            request.title_library = self.title_library.clone();
        }
        if request.cemu_database.is_none() {
            request.cemu_database = self.cemu_database.clone();
        }
        Ok(())
    }
}
