//! Native Windows process inventory adapter; policy remains shared Rust.
use crate::{ProcessBlock, ProcessPlatform, ProcessRecord, ProcessSnapshot, check_process_guard};
#[repr(C)]
pub struct NativeProcess {
    pid: u32,
    name: *const u16,
    name_len: usize,
}
unsafe fn text(data: *const u16, len: usize) -> Option<String> {
    if data.is_null() || len == 0 || len > 32767 {
        return None;
    }
    let text = String::from_utf16(unsafe { std::slice::from_raw_parts(data, len) }).ok()?;
    if text.contains('\0') {
        None
    } else {
        Some(text)
    }
}
/// # Safety
/// All text and process buffers must reference their stated readable lengths.
/// Output must be a writable aligned u32 and must not overlap any input.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_check_process_guard(
    id: *const u16,
    id_len: usize,
    emulator: *const u16,
    emulator_len: usize,
    binding: *const u16,
    binding_len: usize,
    processes: *const NativeProcess,
    count: usize,
    complete: u32,
    hit_pid: *mut u32,
) -> u32 {
    if hit_pid.is_null() || count > 50_000 || (count != 0 && processes.is_null()) || complete > 1 {
        return 4;
    }
    unsafe { hit_pid.write(0) };
    let Some(id) = (unsafe { text(id, id_len) }) else {
        return 4;
    };
    let Some(emulator) = (unsafe { text(emulator, emulator_len) }) else {
        return 4;
    };
    let bindings = if binding_len == 0 {
        vec![]
    } else {
        let Some(binding) = (unsafe { text(binding, binding_len) }) else {
            return 4;
        };
        vec![binding]
    };
    let records = if count == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(processes, count) }
    };
    let mut snapshot = ProcessSnapshot {
        complete: complete == 1,
        processes: Vec::new(),
    };
    for process in records {
        let Some(name) = (unsafe { text(process.name, process.name_len) }) else {
            return 2;
        };
        snapshot.processes.push(ProcessRecord {
            pid: process.pid,
            name,
            argv0: None,
            zombie: false,
        });
    }
    match check_process_guard(
        &id,
        &emulator,
        &bindings,
        ProcessPlatform::Windows,
        &snapshot,
    ) {
        Ok(()) => 0,
        Err(ProcessBlock::Running { pid }) => {
            unsafe { hit_pid.write(pid) };
            1
        }
        Err(ProcessBlock::InspectionIncomplete) => 2,
        Err(ProcessBlock::BindingRequired) => 3,
        Err(ProcessBlock::InvalidPolicy) => 4,
    }
}
