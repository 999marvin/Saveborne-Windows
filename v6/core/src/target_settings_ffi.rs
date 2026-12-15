//! Read-only metadata presentation and explicit settings edits; no save access.
use crate::{ConfigurationRevision, TargetEdit, TargetSettingsError};
use serde::Deserialize;
use zeroize::Zeroizing;
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Read {},
    Edit {
        expected_revision: ConfigurationRevision,
        change: TargetEdit,
    },
}
fn status(error: TargetSettingsError) -> u32 {
    match error {
        TargetSettingsError::Configuration(error) => crate::profile_ffi::status(error),
        TargetSettingsError::InvalidEdit => 90,
        TargetSettingsError::UnsafePath => 91,
        TargetSettingsError::Duplicate => 92,
        TargetSettingsError::MissingTarget => 93,
    }
}
/// Home is resolved by the native host, never accepted in the JSON request.
/// # Safety
/// Readable independent UTF-16 path and UTF-8 request/key buffers match their
/// lengths; output is aligned, independent and writable for capacity UTF-16 units.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_profile_target_settings(
    parent: *const u16,
    parent_len: usize,
    key: *const u8,
    key_len: usize,
    home: *const u16,
    home_len: usize,
    request: *const u8,
    request_len: usize,
    output: *mut u16,
    capacity: usize,
) -> u32 {
    if key.is_null()
        || key_len != 64
        || request.is_null()
        || !(1..=65536).contains(&request_len)
        || output.is_null()
        || !(4096..=1048576).contains(&capacity)
    {
        return 1;
    }
    unsafe { output.write(0) };
    let Some(parent) = (unsafe { crate::windows_path(parent, parent_len) }) else {
        return 1;
    };
    let Some(home) = (unsafe { crate::windows_path(home, home_len) }) else {
        return 1;
    };
    let key = Zeroizing::new(unsafe { std::slice::from_raw_parts(key, key_len) }.to_vec());
    let request = unsafe { std::slice::from_raw_parts(request, request_len) };
    let result = std::panic::catch_unwind(|| -> Result<Vec<u16>, u32> {
        let request: Request = serde_json::from_slice(request).map_err(|_| 90u32)?;
        match request {
            Request::Read {} => {
                let view = crate::read_profile_target_settings(std::path::Path::new(&parent), &key)
                    .map_err(status)?;
                crate::native_json::utf16_result(&view, capacity).map_err(|_| 90u32)
            }
            Request::Edit {
                expected_revision,
                change,
            } => {
                // Prepare the fixed acknowledgement before committing. Large
                // metadata cannot cause a failed response after a settings edit.
                let response =
                    crate::native_json::utf16_result(&serde_json::json!({"saved":true}), capacity)
                        .map_err(|_| 90u32)?;
                crate::edit_profile_target_settings(
                    std::path::Path::new(&parent),
                    &key,
                    std::path::Path::new(&home),
                    &expected_revision,
                    change,
                )
                .map_err(status)?;
                Ok(response)
            }
        }
    });
    match result {
        Ok(Ok(text)) => {
            unsafe { std::ptr::copy_nonoverlapping(text.as_ptr(), output, text.len()) };
            0
        }
        Ok(Err(code)) => code,
        Err(_) => 7,
    }
}
