//! Account-bound folder discovery and immutable reserved-ID folder creation.
//! No backup contents, sharing changes, PATCH/DELETE or implicit default route.
use super::*;
use std::collections::{BTreeMap, BTreeSet};
const FOLDER: &str = "application/vnd.google-apps.folder";
const FORMAT: &str = "vault-v1";
const FOLDER_FIELDS: &str =
    "id,name,mimeType,trashed,capabilities(canAddChildren),properties,version,driveId,ownedByMe";
fn name_valid(name: &str) -> bool {
    !name.trim().is_empty() && name.len() <= 1024 && !name.chars().any(char::is_control)
}

/// Safe metadata from a verified request. No Deserialize: never accept a UI
/// round-trip as proof of the current account/folder; re-verify its opaque ID.
#[derive(Serialize)]
pub struct DriveVault {
    account: String,
    id: String,
    name: String,
    version: String,
}
impl DriveVault {
    pub(crate) fn version(&self) -> &str {
        &self.version
    }
    pub fn account_identity(&self) -> &str {
        &self.account
    }
    pub fn folder_id(&self) -> &str {
        &self.id
    }
    pub fn name(&self) -> &str {
        &self.name
    }
}
/// Persist in the encrypted profile BEFORE create. Retry uses this same reserved
/// ID and exact name; it never replaces or renames an existing folder.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DriveVaultCreation {
    schema: u32,
    account: String,
    id: String,
    name: String,
}
impl DriveVaultCreation {
    pub(crate) fn storage_id(&self) -> String {
        format!("{}:{}", self.account, self.id)
    }
    pub fn account_identity(&self) -> &str {
        &self.account
    }
    pub fn folder_id(&self) -> &str {
        &self.id
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    pub(crate) fn valid(&self) -> bool {
        self.schema == 1
            && opaque(&self.account)
            && opaque(&self.id)
            && self.id != "root"
            && name_valid(&self.name)
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct VaultCreationRecord {
    pub(crate) intent: DriveVaultCreation,
    pub(crate) key_context: String,
    pub(crate) completed_version: Option<String>,
}
#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Folder {
    id: String,
    name: String,
    mime_type: String,
    trashed: bool,
    capabilities: Option<Capabilities>,
    owned_by_me: Option<bool>,
    version: Option<String>,
    drive_id: Option<String>,
    #[serde(default)]
    properties: BTreeMap<String, String>,
}
impl Folder {
    fn writable(&self) -> bool {
        opaque(&self.id)
            && self.id != "root"
            && self.owned_by_me == Some(true)
            && name_valid(&self.name)
            && self.mime_type == FOLDER
            && !self.trashed
            && self.drive_id.is_none()
            && self
                .capabilities
                .as_ref()
                .is_some_and(|c| c.can_add_children)
            && self
                .version
                .as_deref()
                .and_then(|v| v.parse::<u64>().ok())
                .is_some_and(|v| v > 0)
    }
    fn vault(&self, account: &str) -> Result<DriveVault, DriveError> {
        if !self.writable() {
            return Err(DriveError::IdentityChanged);
        }
        Ok(DriveVault {
            account: account.into(),
            id: self.id.clone(),
            name: self.name.clone(),
            version: self.version.clone().ok_or(DriveError::InvalidResponse)?,
        })
    }
}
pub struct GoogleDriveVaults(Vaults<Https>);
#[derive(Serialize)]
pub struct DriveStorageQuota {pub limit:Option<u64>,pub used:u64,pub free:Option<u64>}
impl DriveStorageQuota {
    fn decode(value:serde_json::Value)->Result<Self,DriveError>{
        let value=value.get("storageQuota").ok_or(DriveError::InvalidResponse)?;
        let number=|v:&serde_json::Value|v.as_str().and_then(|s|s.parse::<u64>().ok()).filter(|n|*n<=i64::MAX as u64).ok_or(DriveError::InvalidResponse);
        let used=number(value.get("usage").ok_or(DriveError::InvalidResponse)?)?;
        let limit=value.get("limit").map(number).transpose()?;
        Ok(Self{limit,used,free:limit.map(|n|n.saturating_sub(used))})
    }
}
impl GoogleDriveVaults {
    pub fn storage_quota(&mut self,cancel:&AtomicBool)->Result<DriveStorageQuota,DriveError>{
        self.0.verify_account(cancel)?;
        let response=self.0.request("GET",&format!("{API}/about?fields=storageQuota(limit,usage)"),&[],vec![],cancel)?;
        DriveStorageQuota::decode(json(response)?)
    }
    pub fn connect(
        account: &str,
        token: DriveAccessToken,
        cancel: &AtomicBool,
    ) -> Result<Self, DriveError> {
        Vaults::connect(Https::new()?, account, token, cancel).map(Self)
    }
    /// Lists only app-marked, accessible My Drive vaults. No scope broadening or
    /// claim that this lists all historical MSS folders. Explicit-ID selection
    /// can verify another folder if the app already has permission to access it.
    pub fn list_vaults(&mut self, cancel: &AtomicBool) -> Result<Vec<DriveVault>, DriveError> {
        self.0.list(cancel)
    }
    pub fn verify_vault(
        &mut self,
        id: &str,
        cancel: &AtomicBool,
    ) -> Result<DriveVault, DriveError> {
        self.0.verify(id, cancel)
    }
    pub fn prepare_vault(
        &mut self,
        name: &str,
        cancel: &AtomicBool,
    ) -> Result<DriveVaultCreation, DriveError> {
        self.0.prepare(name, cancel)
    }
    /// Caller must first commit the preparation to protected storage. This never
    /// chooses the new folder as default or starts uploads/synchronization.
    pub fn create_prepared_vault(
        &mut self,
        intent: &DriveVaultCreation,
        cancel: &AtomicBool,
    ) -> Result<DriveVault, DriveError> {
        self.0.create(intent, cancel)
    }
}
struct Vaults<H> {
    http: H,
    account: String,
    token: DriveAccessToken,
}
impl<H: Http> Vaults<H> {
    fn connect(
        http: H,
        account: &str,
        token: DriveAccessToken,
        cancel: &AtomicBool,
    ) -> Result<Self, DriveError> {
        if !opaque(account) {
            return Err(DriveError::InvalidInput);
        }
        let mut this = Self {
            http,
            account: account.into(),
            token,
        };
        this.verify_account(cancel)?;
        Ok(this)
    }
    fn request(
        &mut self,
        method: &str,
        url: &str,
        headers: &[(&str, String)],
        body: Vec<u8>,
        cancel: &AtomicBool,
    ) -> Result<Response, DriveError> {
        check(cancel)?;
        let result = self.http.send(method, url, &self.token, headers, body);
        check(cancel)?;
        result
    }
    fn verify_account(&mut self, cancel: &AtomicBool) -> Result<(), DriveError> {
        let account = account_identity_response(self.request(
            "GET",
            &format!("{API}/about?fields=user(permissionId)"),
            &[],
            vec![],
            cancel,
        )?)?;
        if account != self.account {
            return Err(DriveError::IdentityChanged);
        }
        Ok(())
    }
    fn metadata(&mut self, id: &str, cancel: &AtomicBool) -> Result<Option<Folder>, DriveError> {
        if !opaque(id) || id == "root" {
            return Err(DriveError::InvalidInput);
        }
        let response = self.request(
            "GET",
            &format!("{API}/files/{id}?fields={FOLDER_FIELDS}"),
            &[],
            vec![],
            cancel,
        )?;
        if response.status == 404 {
            return Ok(None);
        }
        let folder: Folder = json(response)?;
        if folder.id != id {
            return Err(DriveError::IdentityChanged);
        }
        Ok(Some(folder))
    }
    fn verify(&mut self, id: &str, cancel: &AtomicBool) -> Result<DriveVault, DriveError> {
        self.verify_account(cancel)?;
        let folder = self
            .metadata(id, cancel)?
            .ok_or(DriveError::IdentityChanged)?;
        let vault = folder.vault(&self.account)?;
        self.verify_account(cancel)?;
        Ok(vault)
    }
    fn prepare(
        &mut self,
        name: &str,
        cancel: &AtomicBool,
    ) -> Result<DriveVaultCreation, DriveError> {
        if !name_valid(name) {
            return Err(DriveError::InvalidInput);
        }
        self.verify_account(cancel)?;
        #[derive(Deserialize)]
        struct Generated {
            ids: Vec<String>,
        }
        let generated: Generated = json(self.request(
            "GET",
            &format!("{API}/files/generateIds?count=1&space=drive&type=files&fields=ids"),
            &[],
            vec![],
            cancel,
        )?)?;
        if generated.ids.len() != 1 || !opaque(&generated.ids[0]) || generated.ids[0] == "root" {
            return Err(DriveError::InvalidResponse);
        }
        self.verify_account(cancel)?;
        Ok(DriveVaultCreation {
            schema: 1,
            account: self.account.clone(),
            id: generated.ids[0].clone(),
            name: name.into(),
        })
    }
    fn created(
        &mut self,
        intent: &DriveVaultCreation,
        folder: Folder,
        cancel: &AtomicBool,
    ) -> Result<DriveVault, DriveError> {
        if folder.id != intent.id
            || folder.name != intent.name
            || folder.properties.get("saveborneFormat").map(String::as_str) != Some(FORMAT)
        {
            return Err(DriveError::IdentityChanged);
        }
        let vault = folder.vault(&self.account)?;
        let current = self
            .metadata(&intent.id, cancel)?
            .ok_or(DriveError::IdentityChanged)?;
        if current != folder {
            return Err(DriveError::HistoryChanged);
        }
        self.verify_account(cancel)?;
        Ok(vault)
    }
    fn create(
        &mut self,
        intent: &DriveVaultCreation,
        cancel: &AtomicBool,
    ) -> Result<DriveVault, DriveError> {
        if !intent.valid() || intent.account != self.account {
            return Err(DriveError::IdentityChanged);
        }
        self.verify_account(cancel)?;
        if let Some(folder) = self.metadata(&intent.id, cancel)? {
            return self.created(intent, folder, cancel);
        }
        let body=serde_json::to_vec(&serde_json::json!({"id":intent.id,"name":intent.name,"mimeType":FOLDER,"properties":{"saveborneFormat":FORMAT}})).map_err(|_|DriveError::InvalidInput)?;
        let result = self.request(
            "POST",
            &format!("{API}/files?fields={FOLDER_FIELDS}"),
            &[("Content-Type", "application/json; charset=UTF-8".into())],
            body,
            cancel,
        );
        let folder = match result {
            Ok(response) if matches!(response.status, 200 | 201) => json(response)?,
            Ok(response)
                if response.status == 409 || response.status == 429 || response.status >= 500 =>
            {
                self.metadata(&intent.id, cancel)?
                    .ok_or(DriveError::PublicationUncertain)?
            }
            Err(DriveError::Unavailable) => self
                .metadata(&intent.id, cancel)?
                .ok_or(DriveError::PublicationUncertain)?,
            Ok(response) => return Err(status(response)),
            Err(error) => return Err(error),
        };
        self.created(intent, folder, cancel)
    }
    fn list(&mut self, cancel: &AtomicBool) -> Result<Vec<DriveVault>, DriveError> {
        self.verify_account(cancel)?;
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Page {
            files: Vec<Folder>,
            next_page_token: Option<String>,
            incomplete_search: bool,
        }
        let mut token: Option<String> = None;
        let mut seen = BTreeSet::new();
        let mut folders = BTreeMap::new();
        for _ in 0..32 {
            let mut url = reqwest::Url::parse(&format!("{API}/files"))
                .map_err(|_| DriveError::InvalidInput)?;
            {
                let mut query = url.query_pairs_mut();
                query.append_pair("q",&format!("trashed = false and mimeType = '{FOLDER}' and properties has {{ key='saveborneFormat' and value='{FORMAT}' }}"));
                query
                    .append_pair("spaces", "drive")
                    .append_pair("corpora", "user")
                    .append_pair("pageSize", "50")
                    .append_pair(
                        "fields",
                        &format!("files({FOLDER_FIELDS}),nextPageToken,incompleteSearch"),
                    );
                if let Some(token) = &token {
                    query.append_pair("pageToken", token);
                }
            }
            let page: Page = json(self.request("GET", url.as_str(), &[], vec![], cancel)?)?;
            if page.incomplete_search || page.files.len() > 50 {
                return Err(DriveError::IncompleteHistory);
            }
            for folder in page.files {
                if !opaque(&folder.id)
                    || !name_valid(&folder.name)
                    || folder.mime_type != FOLDER
                    || folder.trashed
                    || folder.properties.get("saveborneFormat").map(String::as_str) != Some(FORMAT)
                {
                    return Err(DriveError::InvalidResponse);
                }
                if folders.insert(folder.id.clone(), folder).is_some() {
                    return Err(DriveError::HistoryChanged);
                }
                if folders.len() > 256 {
                    return Err(DriveError::IncompleteHistory);
                }
            }
            match page.next_page_token {
                None => {
                    self.verify_account(cancel)?;
                    return folders
                        .into_values()
                        .filter(|f| f.writable())
                        .map(|f| f.vault(&self.account))
                        .collect();
                }
                Some(next) => {
                    if next.is_empty()
                        || next.len() > 2048
                        || next.chars().any(char::is_control)
                        || !seen.insert(next.clone())
                    {
                        return Err(DriveError::IncompleteHistory);
                    }
                    token = Some(next);
                }
            }
        }
        Err(DriveError::IncompleteHistory)
    }
}
#[cfg(test)]
mod tests;
