//! Protected Steam publication; native callbacks own Windows filesystem leases.
use crate::steam_publication::*;
use crate::{ConfigurationStore, SteamAccountInstance};
use std::os::windows::ffi::OsStrExt;
use std::{
    ffi::c_void,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};
use zeroize::Zeroizing;
type Closed = unsafe extern "C" fn(*mut c_void, *const u16, usize) -> u32;
type Inspect = unsafe extern "C" fn(
    *mut c_void,
    *const u16,
    usize,
    *mut u8,
    *mut u8,
    usize,
    *mut usize,
    *mut u32,
) -> u32;
type Publish = unsafe extern "C" fn(
    *mut c_void,
    *const u16,
    usize,
    *const u8,
    *const u8,
    usize,
    u32,
    *const u8,
    usize,
    *const u8,
    usize,
) -> u32;
type Recover = unsafe extern "C" fn(
    *mut c_void,
    *const u16,
    usize,
    *const u8,
    usize,
    *const u8,
    usize,
    u32,
) -> u32;
struct Native {
    closed: Closed,
    inspect: Inspect,
    publish: Publish,
    recover: Recover,
    context: *mut c_void,
    job: String,
    last: u32,
}
impl Native {
    fn checked(&mut self, code: u32) -> Result<(), ()> {
        if code == 0 {
            Ok(())
        } else {
            self.last = code;
            Err(())
        }
    }
}
impl SteamPublicationHost for Native {
    fn ensure_closed(&mut self, account: &SteamAccountInstance) -> Result<(), ()> {
        let path = account
            .installation()
            .as_os_str()
            .encode_wide()
            .collect::<Vec<_>>();
        let code = unsafe { (self.closed)(self.context, path.as_ptr(), path.len()) };
        self.checked(code)
    }
    fn inspect(&mut self, account: &SteamAccountInstance) -> Result<SteamFileImage, ()> {
        let path = account
            .shortcuts_path()
            .as_os_str()
            .encode_wide()
            .collect::<Vec<_>>();
        let mut bytes = Zeroizing::new(vec![0u8; 8 * 1024 * 1024]);
        let mut id = [0u8; 32];
        let (mut size, mut present) = (0, 0);
        let code = unsafe {
            (self.inspect)(
                self.context,
                path.as_ptr(),
                path.len(),
                id.as_mut_ptr(),
                bytes.as_mut_ptr(),
                bytes.len(),
                &mut size,
                &mut present,
            )
        };
        self.checked(code)?;
        if size > bytes.len() || present > 1 {
            return Err(());
        }
        bytes.truncate(size);
        SteamFileImage::new(
            id.iter().map(|b| format!("{b:02x}")).collect(),
            (present == 1).then(|| bytes.to_vec()),
        )
        .map_err(|_| ())
    }
    fn recover_missing(
        &mut self,
        account: &SteamAccountInstance,
        job: &str,
        before: Option<&[u8]>,
    ) -> Result<(), ()> {
        self.job = job.into();
        let path = account
            .shortcuts_path()
            .as_os_str()
            .encode_wide()
            .collect::<Vec<_>>();
        let bytes = before.unwrap_or_default();
        let code = unsafe {
            (self.recover)(
                self.context,
                path.as_ptr(),
                path.len(),
                job.as_ptr(),
                job.len(),
                bytes.as_ptr(),
                bytes.len(),
                u32::from(before.is_some()),
            )
        };
        self.checked(code)
    }
    fn publish_if_unchanged(
        &mut self,
        account: &SteamAccountInstance,
        id: &str,
        before: Option<&[u8]>,
        after: &[u8],
    ) -> Result<(), ()> {
        let path = account
            .shortcuts_path()
            .as_os_str()
            .encode_wide()
            .collect::<Vec<_>>();
        let mut identity = [0u8; 32];
        for (i, byte) in identity.iter_mut().enumerate() {
            *byte = u8::from_str_radix(id.get(i * 2..i * 2 + 2).ok_or(())?, 16).map_err(|_| ())?
        }
        let bytes = before.unwrap_or_default();
        let code = unsafe {
            (self.publish)(
                self.context,
                path.as_ptr(),
                path.len(),
                identity.as_ptr(),
                bytes.as_ptr(),
                bytes.len(),
                u32::from(before.is_some()),
                after.as_ptr(),
                after.len(),
                self.job.as_ptr(),
                self.job.len(),
            )
        };
        self.checked(code)
    }
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    #[serde(default)]
    artwork:Vec<Artwork>,
    account_id: String,
    binding_id: String,
    title: String,
    wrapper: PathBuf,
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Artwork{kind:String,path:PathBuf}
/// # Safety
/// Existing pinned profile/key, bounded readable request, independent UTF16
/// output, synchronous callbacks with valid context for this call. No callbacks
/// may log or retain borrowed Steam bytes/paths after returning.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_profile_publish_steam(
    parent: *const u16,
    parent_len: usize,
    key: *const u8,
    key_len: usize,
    request: *const u8,
    request_len: usize,
    closed: Closed,
    inspect: Inspect,
    publish: Publish,
    recover: Recover,
    context: *mut c_void,
    output: *mut u16,
    capacity: usize,
) -> u32 {
    if key.is_null()
        || key_len != 64
        || request.is_null()
        || !(1..=65536).contains(&request_len)
        || output.is_null()
        || !(4096..=65536).contains(&capacity)
    {
        return 1;
    }
    unsafe { output.write(0) };
    let Some(parent) = (unsafe { crate::windows_path(parent, parent_len) }) else {
        return 1;
    };
    let key = Zeroizing::new(unsafe { std::slice::from_raw_parts(key, key_len) }.to_vec());
    let result =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<Vec<u16>, u32> {
            let request: Request =
                serde_json::from_slice(unsafe { std::slice::from_raw_parts(request, request_len) })
                    .map_err(|_| 1u32)?;
            if request.artwork.len()>5{return Err(1)}
            let icon=request.artwork.iter().find(|art|art.kind=="icon" && crate::steam_shortcuts::valid_steam_image(&art.path)).map(|art|art.path.clone());
            let parent = Path::new(&parent);
            let mut host = Native {
                closed,
                inspect,
                publish,
                recover,
                context,
                job: String::new(),
                last: 0,
            };
            let cancel = AtomicBool::new(false);
            let work = || -> Result<PublishedSteamShortcut, SteamPublicationError> {
                let store = ConfigurationStore::open_existing(parent)?;
                let (config, _) = store
                    .load(&key)?
                    .ok_or(crate::ConfigurationError::InvalidStore)?;
                let _ = config
                    .steam_account_instance(&request.account_id)?
                    .ok_or(SteamPublicationError::InvalidJob)?;
                let jobs = steam_publication_jobs(parent, &key)?;
                let id = if let Some(job) = jobs.into_iter().find(|job| {
                    job.account_id == request.account_id
                        && job.binding_id == request.binding_id
                        && matches!(job.state, "prepared" | "publishing")
                }) {
                    job.job_id
                } else {
                    prepare_steam_publication(
                        parent,
                        &key,
                        SteamPublicationRequest {
                            icon,
                            account_id: request.account_id,
                            binding_id: request.binding_id,
                            action: SteamPublicationAction::Upsert {
                                title: request.title,
                                wrapper: request.wrapper,
                            },
                        },
                        &mut host,
                        &cancel,
                    )?
                };
                execute_steam_publication(parent, &key, &id, &mut host, &cancel)
            };
            let published = match work() {
                Ok(value) => value,
                Err(error) => {
                    return Err(match error {
                        SteamPublicationError::Configuration(e) => crate::profile_ffi::status(e),
                        SteamPublicationError::Changed | SteamPublicationError::Plan(_) => 132,
                        SteamPublicationError::Uncertain { .. }
                        | SteamPublicationError::Finalization { .. } => 133,
                        SteamPublicationError::Busy => 6,
                        SteamPublicationError::Host => {
                            if host.last != 0 {
                                host.last
                            } else {
                                134
                            }
                        }
                        _ => 131,
                    });
                }
            };
            crate::native_json::utf16_result(
                &serde_json::json!({"job_id":published.job_id,"app_id":published.app_id}),
                capacity,
            )
            .map_err(|_| 2u32)
        }));
    match result {
        Ok(Ok(text)) => {
            unsafe { std::ptr::copy_nonoverlapping(text.as_ptr(), output, text.len()) };
            0
        }
        Ok(Err(code)) => code,
        Err(_) => 7,
    }
}
