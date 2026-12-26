//! Platform interop helpers: immediate Windows cursor refresh and Windows Ink
//! (`WM_POINTER`) hardware stylus pressure observation.

use gpui::{CursorStyle, Window};
use std::sync::atomic::{AtomicU8, AtomicU32, AtomicU64, Ordering};

#[cfg(windows)]
pub fn clipboard_sequence() -> u32 {
    unsafe { windows::Win32::System::DataExchange::GetClipboardSequenceNumber() }
}

/// Apply `style` to the system cursor immediately on Windows so cursor changes
/// on modifier keys or tool switches do not wait for the next mouse move.
pub fn refresh_cursor(_window: &mut Window, _style: CursorStyle) {
    #[cfg(target_os = "windows")]
    {
        let _ = set_cursor_windows(_style);
    }
}

#[cfg(target_os = "windows")]
fn set_cursor_windows(style: CursorStyle) -> Result<(), String> {
    use windows::Win32::UI::WindowsAndMessaging::{
        IDC_ARROW, IDC_CROSS, IDC_HAND, IDC_IBEAM, IDC_SIZENESW, IDC_SIZENS, IDC_SIZENWSE,
        IDC_SIZEWE, LoadCursorW, SetCursor,
    };

    let idc = match style {
        CursorStyle::IBeam => IDC_IBEAM,
        CursorStyle::Crosshair => IDC_CROSS,
        CursorStyle::PointingHand | CursorStyle::OpenHand | CursorStyle::ClosedHand => IDC_HAND,
        CursorStyle::ResizeLeft
        | CursorStyle::ResizeRight
        | CursorStyle::ResizeLeftRight
        | CursorStyle::ResizeColumn => IDC_SIZEWE,
        CursorStyle::ResizeUp
        | CursorStyle::ResizeDown
        | CursorStyle::ResizeUpDown
        | CursorStyle::ResizeRow => IDC_SIZENS,
        CursorStyle::ResizeUpLeftDownRight => IDC_SIZENWSE,
        CursorStyle::ResizeUpRightDownLeft => IDC_SIZENESW,
        _ => IDC_ARROW,
    };

    unsafe {
        let hcursor = LoadCursorW(None, idc).map_err(|e| format!("LoadCursorW failed: {e}"))?;
        SetCursor(Some(hcursor));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Stylus pressure (Windows Ink / WM_POINTER)
// ---------------------------------------------------------------------------

/// One stylus sample recovered from the WM_POINTER stream.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PenSample {
    /// Digitizer pressure normalized to `0..=1` (raw packets are 0..1024).
    pub pressure: f32,
    /// True when the eraser end of the stylus is in use.
    pub eraser: bool,
}

const PT_PEN_RAW: i32 = 3;
const PEN_FLAG_ERASER_RAW: u32 = 4;
const PEN_PRESSURE_MAX: f32 = 1024.0;
const PEN_FRESH_MS: u64 = 200;

static PEN_PRESSURE_BITS: AtomicU32 = AtomicU32::new(0.0f32.to_bits());
static PEN_FLAGS: AtomicU32 = AtomicU32::new(0);
static PEN_PRESENT: AtomicU8 = AtomicU8::new(0);
static PEN_LAST_SEEN_MS: AtomicU64 = AtomicU64::new(0);

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn pen_sample_from(pointer_type: i32, pressure_raw: u32, pen_flags: u32) -> Option<PenSample> {
    if pointer_type != PT_PEN_RAW {
        return None;
    }
    Some(PenSample {
        pressure: (pressure_raw as f32 / PEN_PRESSURE_MAX).clamp(0.0, 1.0),
        eraser: pen_flags & PEN_FLAG_ERASER_RAW != 0,
    })
}

/// Latest stylus sample when a pen has produced packets recently.
pub fn latest_pen_sample() -> Option<PenSample> {
    if PEN_PRESENT.load(Ordering::Relaxed) != 1 {
        return None;
    }
    let age = now_ms().saturating_sub(PEN_LAST_SEEN_MS.load(Ordering::Relaxed));
    if age > PEN_FRESH_MS {
        return None;
    }
    Some(PenSample {
        pressure: f32::from_bits(PEN_PRESSURE_BITS.load(Ordering::Relaxed)),
        eraser: PEN_FLAGS.load(Ordering::Relaxed) & PEN_FLAG_ERASER_RAW != 0,
    })
}

/// Install the WM_POINTER observation hook on the GPUI window (idempotent).
pub fn init_pen_input(_window: &Window) {
    #[cfg(target_os = "windows")]
    {
        let _ = init_pen_input_windows(_window);
    }
}

#[cfg(target_os = "windows")]
fn init_pen_input_windows(window: &Window) -> Result<(), String> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::Shell::SetWindowSubclass;

    static INSTALLED: AtomicU8 = AtomicU8::new(0);
    if INSTALLED.load(Ordering::SeqCst) == 1 {
        return Ok(());
    }

    let raw = HasWindowHandle::window_handle(window)
        .map_err(|e| format!("window_handle: {e}"))?
        .as_raw();
    let hwnd = match raw {
        RawWindowHandle::Win32(h) => HWND(h.hwnd.get() as *mut core::ffi::c_void),
        _ => return Err("not a Win32 window".into()),
    };
    unsafe {
        SetWindowSubclass(hwnd, Some(pen_subclass_proc), PEN_SUBCLASS_ID, 0)
            .ok()
            .map_err(|e| format!("SetWindowSubclass failed: {e}"))?;
    }
    INSTALLED.store(1, Ordering::SeqCst);
    Ok(())
}

#[cfg(target_os = "windows")]
const PEN_SUBCLASS_ID: usize = 0xF011_0C45;

#[cfg(target_os = "windows")]
unsafe extern "system" fn pen_subclass_proc(
    hwnd: windows::Win32::Foundation::HWND,
    msg: u32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
    _uid_subclass: usize,
    _ref_data: usize,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::UI::Input::Pointer::{GetPointerInfo, GetPointerPenInfo, POINTER_INFO};
    use windows::Win32::UI::Shell::DefSubclassProc;
    use windows::Win32::UI::WindowsAndMessaging::{
        PT_PEN, WM_POINTERDOWN, WM_POINTERUP, WM_POINTERUPDATE,
    };

    if matches!(msg, WM_POINTERDOWN | WM_POINTERUPDATE | WM_POINTERUP) {
        let pointer_id = (wparam.0 & 0xFFFF) as u32;
        let mut info = POINTER_INFO::default();
        if unsafe { GetPointerInfo(pointer_id, &mut info) }.is_ok() && info.pointerType == PT_PEN {
            let mut pen = windows::Win32::UI::Input::Pointer::POINTER_PEN_INFO::default();
            if unsafe { GetPointerPenInfo(pointer_id, &mut pen) }.is_ok() {
                if let Some(s) = pen_sample_from(info.pointerType.0, pen.pressure, pen.penFlags) {
                    PEN_PRESSURE_BITS.store(s.pressure.to_bits(), Ordering::Relaxed);
                    PEN_FLAGS.store(pen.penFlags, Ordering::Relaxed);
                    PEN_PRESENT.store(1, Ordering::Relaxed);
                    PEN_LAST_SEEN_MS.store(now_ms(), Ordering::Relaxed);
                }
            }
        }
    }
    unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pen_classifier_normalizes_and_filters() {
        assert!(pen_sample_from(4, 512, 0).is_none());
        let half = pen_sample_from(PT_PEN_RAW, 512, 0).unwrap();
        assert!((half.pressure - 0.5).abs() < 1e-6);
        assert!(!half.eraser);
        assert!(pen_sample_from(PT_PEN_RAW, 100, PEN_FLAG_ERASER_RAW).unwrap().eraser);
    }
}
