//! Clipboard and command-log text helpers.

use super::*;

pub(super) const UNICODE_CLIPBOARD_TEXT: u32 = 13;

pub(super) fn escape_log_field(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        if character.is_control()
            || matches!(
                character,
                '\u{061c}' | '\u{200e}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
            )
        {
            escaped.extend(character.escape_default());
        } else {
            escaped.push(character);
        }
    }
    escaped
}

pub(super) fn write_clipboard_text(window: HWND, text: &str) -> ClipboardWrite {
    use windows_sys::Win32::System::{
        DataExchange::{
            CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW,
            SetClipboardData,
        },
        Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE, GMEM_ZEROINIT},
    };

    if window.is_null() {
        return ClipboardWrite::Failed;
    }
    let data = wide(&text.replace('\0', "\u{fffd}"));
    // SAFETY: the block allocated below is `size_of_val(data)` bytes, so the
    // copy of `data.len()` UTF-16 units stays inside it. `SetClipboardData`
    // takes the memory when it succeeds and leaves it ours when it fails,
    // which is why each failure path frees exactly the handles it still owns.
    unsafe {
        // Keep diagnostic data out of Windows clipboard history and device sync.
        let exclude =
            RegisterClipboardFormatW(wide("ExcludeClipboardContentFromMonitorProcessing").as_ptr());
        if exclude == 0 {
            return ClipboardWrite::Failed;
        }
        let handle = GlobalAlloc(GMEM_MOVEABLE, std::mem::size_of_val(data.as_slice()));
        if handle.is_null() {
            return ClipboardWrite::Failed;
        }
        let destination = GlobalLock(handle).cast::<u16>();
        if destination.is_null() {
            GlobalFree(handle);
            return ClipboardWrite::Failed;
        }
        std::ptr::copy_nonoverlapping(data.as_ptr(), destination, data.len());
        GlobalUnlock(handle);
        let marker = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, size_of::<u32>());
        if marker.is_null() {
            GlobalFree(handle);
            return ClipboardWrite::Failed;
        }
        if OpenClipboard(window) == 0 {
            GlobalFree(handle);
            GlobalFree(marker);
            return ClipboardWrite::Busy;
        }
        let excluded = EmptyClipboard() != 0 && !SetClipboardData(exclude, marker).is_null();
        let copied = excluded && !SetClipboardData(UNICODE_CLIPBOARD_TEXT, handle).is_null();
        CloseClipboard();
        if !excluded {
            GlobalFree(marker);
        }
        if copied {
            ClipboardWrite::Copied
        } else {
            GlobalFree(handle);
            ClipboardWrite::Failed
        }
    }
}

pub(super) fn clipboard_code(window: HWND, code_length: CodeLength) -> Option<String> {
    use windows_sys::Win32::System::{
        DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard},
        Memory::{GlobalLock, GlobalSize, GlobalUnlock},
    };

    unsafe {
        if OpenClipboard(window) == 0 {
            return None;
        }
        let result = (|| {
            let handle = GetClipboardData(UNICODE_CLIPBOARD_TEXT);
            if handle.is_null() {
                return None;
            }
            let length = (GlobalSize(handle) / size_of::<u16>()).min(256);
            let data = GlobalLock(handle).cast::<u16>();
            if data.is_null() {
                return None;
            }
            // SAFETY: the locked block holds at least `length` units, and the
            // slice is dropped before GlobalUnlock gives the block back.
            let data = std::slice::from_raw_parts(data, length);
            let text = data
                .iter()
                .position(|&unit| unit == 0)
                .and_then(|end| String::from_utf16(&data[..end]).ok());
            GlobalUnlock(handle);
            let text = text.as_deref()?.trim();
            code_length.accepts(text).then(|| text.to_owned())
        })();
        CloseClipboard();
        result
    }
}

pub(super) fn stamp() -> String {
    let mut time = SYSTEMTIME::default();
    unsafe { GetLocalTime(&mut time) };
    format!(
        "[{:02}:{:02}:{:02}]",
        time.wHour, time.wMinute, time.wSecond
    )
}
