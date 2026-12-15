use crate::{InspectError, LocationSearch, LocationSearchProgress};
use std::ffi::c_void;
use std::path::PathBuf;

struct SearchHandle {
    search: LocationSearch,
    pending: Option<LocationSearchProgress>,
}

/// # Safety
/// Path must reference path_length readable UTF-16 units. Output must
/// reference capacity writable UTF-16 units.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_location_catalog_load(
    path: *const u16,
    path_length: usize,
    output: *mut u16,
    capacity: usize,
) -> u32 {
    let Some(path) = (unsafe { crate::windows_path(path, path_length) }) else {
        return InspectError::InvalidArguments as u32;
    };
    unsafe {
        crate::native_json_output(output, capacity, || {
            crate::load_location_catalog(std::path::Path::new(&path))
        })
    }
}

/// # Safety
/// Path and JSON must reference readable buffers of their supplied lengths.
/// Only the fixed Saveborne cache destination is accepted.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_location_catalog_save(
    path: *const u16,
    path_length: usize,
    json: *const u8,
    json_length: usize,
) -> u32 {
    if json.is_null() || !(1..=2_097_152).contains(&json_length) {
        return InspectError::InvalidArguments as u32;
    }
    let Some(path) = (unsafe { crate::windows_path(path, path_length) }) else {
        return InspectError::InvalidArguments as u32;
    };
    let json = unsafe { std::slice::from_raw_parts(json, json_length) };
    match std::panic::catch_unwind(|| {
        let entries = serde_json::from_slice(json).map_err(|_| InspectError::InvalidConfig)?;
        crate::save_location_catalog(std::path::Path::new(&path), entries)
    }) {
        Ok(Ok(())) => 0,
        Ok(Err(error)) => error as u32,
        Err(_) => InspectError::InvalidArguments as u32,
    }
}

/// # Safety
/// Roots must reference length readable UTF-8 bytes and output must reference
/// a writable pointer. The returned handle requires exclusive use until destroyed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_location_search_create(
    roots: *const u8,
    length: usize,
    output: *mut *mut c_void,
) -> u32 {
    if roots.is_null() || output.is_null() || !(1..=1_048_576).contains(&length) {
        return InspectError::InvalidArguments as u32;
    }
    unsafe { output.write(std::ptr::null_mut()) };
    let bytes = unsafe { std::slice::from_raw_parts(roots, length) };
    match std::panic::catch_unwind(|| {
        let roots: Vec<PathBuf> =
            serde_json::from_slice(bytes).map_err(|_| InspectError::InvalidConfig)?;
        if roots.len() > 1024
            || roots.iter().any(|root| {
                !root.is_absolute()
                    || root
                        .components()
                        .any(|part| matches!(part, std::path::Component::ParentDir))
            })
        {
            return Err(InspectError::InvalidConfig);
        }
        Ok(Box::new(SearchHandle {
            search: LocationSearch::new(roots),
            pending: None,
        }))
    }) {
        Ok(Ok(handle)) => {
            unsafe { output.write(Box::into_raw(handle).cast()) };
            0
        }
        Ok(Err(error)) => error as u32,
        Err(_) => InspectError::InvalidArguments as u32,
    }
}

/// # Safety
/// Handle must be a live, exclusively accessed search handle. Output must
/// reference capacity writable UTF-16 units. A failed capacity check preserves
/// the pending result so the caller can retry with a larger buffer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_location_search_step(
    handle: *mut c_void,
    budget: u32,
    output: *mut u16,
    capacity: usize,
) -> u32 {
    if handle.is_null()
        || output.is_null()
        || !(1..=10_000).contains(&budget)
        || !(1024..=1_048_576).contains(&capacity)
    {
        return InspectError::InvalidArguments as u32;
    }
    unsafe { output.write(0) };
    let handle = unsafe { &mut *handle.cast::<SearchHandle>() };
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if handle.pending.is_none() {
            handle.pending = Some(handle.search.step(budget as usize));
        }
        crate::native_json::utf16_result(handle.pending.as_ref().unwrap(), capacity)
    })) {
        Ok(Ok(text)) => {
            unsafe { std::ptr::copy_nonoverlapping(text.as_ptr(), output, text.len()) };
            handle.pending = None;
            0
        }
        Ok(Err(error)) => error as u32,
        Err(_) => InspectError::InvalidArguments as u32,
    }
}

/// # Safety
/// Handle must be null or a live search handle with no concurrent operations.
/// A non-null handle becomes invalid after this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_location_search_destroy(handle: *mut c_void) {
    if !handle.is_null() {
        drop(unsafe { Box::from_raw(handle.cast::<SearchHandle>()) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undersized_native_output_preserves_pending_discoveries() {
        let expected = "x".repeat(1500);
        let handle = Box::new(SearchHandle {
            search: LocationSearch::new(vec![]),
            pending: Some(LocationSearchProgress {
                entries_examined: 17,
                skipped: 2,
                found: vec![crate::ExecutableLocation {
                    adapter: "dolphin".into(),
                    executable: PathBuf::from(&expected),
                }],
                save_hints: Vec::new(),
                complete: true,
            }),
        });
        let raw = Box::into_raw(handle).cast();
        let mut small = vec![99; 1024];
        assert_ne!(
            unsafe { saveborne_location_search_step(raw, 1, small.as_mut_ptr(), small.len()) },
            0
        );
        assert_eq!(small[0], 0);
        let mut large = vec![0; 4096];
        assert_eq!(
            unsafe { saveborne_location_search_step(raw, 1, large.as_mut_ptr(), large.len()) },
            0
        );
        let end = large.iter().position(|&unit| unit == 0).unwrap();
        let json = String::from_utf16(&large[..end]).unwrap();
        let result: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(result["entries_examined"], 17);
        assert_eq!(result["found"][0]["executable"], expected);
        assert_eq!(
            unsafe { saveborne_location_search_step(raw, 1, large.as_mut_ptr(), large.len()) },
            0
        );
        let end = large.iter().position(|&unit| unit == 0).unwrap();
        let json = String::from_utf16(&large[..end]).unwrap();
        let next: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert!(next["found"].as_array().unwrap().is_empty());
        unsafe { saveborne_location_search_destroy(raw) };
    }

    #[test]
    fn native_cursor_can_step_and_close_without_scanning_outside_fixture() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("saveborne-cursor-{}-{unique}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("Dolphin.exe"), b"fixture-executable").unwrap();
        let roots = serde_json::to_vec(&vec![&root]).unwrap();
        let mut handle = std::ptr::null_mut();
        assert_eq!(
            unsafe { saveborne_location_search_create(roots.as_ptr(), roots.len(), &mut handle) },
            0
        );
        let mut output = vec![0; 4096];
        let mut found = 0;
        loop {
            assert_eq!(
                unsafe {
                    saveborne_location_search_step(handle, 1, output.as_mut_ptr(), output.len())
                },
                0
            );
            let end = output.iter().position(|&unit| unit == 0).unwrap();
            let json = String::from_utf16(&output[..end]).unwrap();
            let progress: serde_json::Value = serde_json::from_str(&json).unwrap();
            found += progress["found"].as_array().unwrap().len();
            if progress["complete"] == true {
                break;
            }
        }
        assert_eq!(found, 1);
        unsafe { saveborne_location_search_destroy(handle) };
        assert_eq!(
            std::fs::read(root.join("Dolphin.exe")).unwrap(),
            b"fixture-executable"
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}
