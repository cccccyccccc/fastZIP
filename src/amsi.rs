use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;

use windows_sys::Win32::System::Antimalware::{
    AMSI_RESULT_BLOCKED_BY_ADMIN_END, AMSI_RESULT_BLOCKED_BY_ADMIN_START, AMSI_RESULT_DETECTED,
};

/// Maximum single-buffer scan size accepted before overflowing Win32 `AmsiScanBuffer` `u32` length
/// or reading unbounded multi-GB archives into memory.
pub const AMSI_MAX_SCAN_BYTES: usize = 256 * 1024 * 1024;

/// Windows AMSI scan outcome with explicit policy, size, and failure states.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AmsiResult {
    /// Scanned cleanly without malware detection or policy block.
    Clean,
    /// Blocked by Windows Defender / administrator policy (`16384..=20479`).
    BlockedByPolicy(i32),
    /// Malware detected (`>= 32768`).
    Detected(i32),
    /// Payload exceeds the maximum supported AMSI buffer limit.
    TooLarge { len: u64, max: usize },
    /// AMSI initialization or session creation failed.
    Unavailable,
    /// `AmsiScanBuffer` failed with a non-zero `HRESULT`.
    ScanFailed(i32),
}

/// Classifies a raw Win32 `AMSI_RESULT` score per Microsoft's documented ranges.
pub fn classify_amsi_raw_result(raw: i32) -> AmsiResult {
    if raw >= AMSI_RESULT_DETECTED {
        AmsiResult::Detected(raw)
    } else if (AMSI_RESULT_BLOCKED_BY_ADMIN_START..=AMSI_RESULT_BLOCKED_BY_ADMIN_END).contains(&raw)
    {
        AmsiResult::BlockedByPolicy(raw)
    } else {
        AmsiResult::Clean
    }
}

/// Windows AMSI session handle wrapper.
pub struct AmsiSession {
    context: windows_sys::Win32::System::Antimalware::HAMSICONTEXT,
    session: windows_sys::Win32::System::Antimalware::HAMSISESSION,
}

impl AmsiSession {
    /// Create a new AMSI session. Returns None if AMSI is unavailable.
    pub fn new() -> Option<Self> {
        let app_name: Vec<u16> = OsStr::new("FastZIP")
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();

        let mut context = std::ptr::null_mut();
        let hr = unsafe {
            windows_sys::Win32::System::Antimalware::AmsiInitialize(app_name.as_ptr(), &mut context)
        };

        if hr != 0 || context.is_null() {
            return None;
        }

        let mut session = std::ptr::null_mut();
        let hr = unsafe {
            windows_sys::Win32::System::Antimalware::AmsiOpenSession(context, &mut session)
        };

        if hr != 0 {
            unsafe {
                windows_sys::Win32::System::Antimalware::AmsiUninitialize(context);
            }
            return None;
        }

        Some(AmsiSession { context, session })
    }

    /// Scan a buffer, failing closed on oversized inputs or Win32 API errors.
    pub fn scan(&self, content_name: &str, data: &[u8]) -> AmsiResult {
        if data.len() > AMSI_MAX_SCAN_BYTES {
            return AmsiResult::TooLarge {
                len: data.len() as u64,
                max: AMSI_MAX_SCAN_BYTES,
            };
        }
        let Ok(len_u32) = u32::try_from(data.len()) else {
            return AmsiResult::TooLarge {
                len: data.len() as u64,
                max: AMSI_MAX_SCAN_BYTES,
            };
        };

        let name: Vec<u16> = OsStr::new(content_name)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();

        let mut result = 0i32;
        let hr = unsafe {
            windows_sys::Win32::System::Antimalware::AmsiScanBuffer(
                self.context,
                data.as_ptr() as *const std::ffi::c_void,
                len_u32,
                name.as_ptr(),
                self.session,
                &mut result,
            )
        };

        if hr != 0 {
            return AmsiResult::ScanFailed(hr);
        }

        classify_amsi_raw_result(result)
    }
}

impl Drop for AmsiSession {
    fn drop(&mut self) {
        if !self.session.is_null() {
            unsafe {
                windows_sys::Win32::System::Antimalware::AmsiCloseSession(
                    self.context,
                    self.session,
                );
            }
        }
        if !self.context.is_null() {
            unsafe {
                windows_sys::Win32::System::Antimalware::AmsiUninitialize(self.context);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_amsi_raw_result_covers_clean_policy_and_detected_ranges() {
        assert_eq!(classify_amsi_raw_result(0), AmsiResult::Clean);
        assert_eq!(classify_amsi_raw_result(1), AmsiResult::Clean);
        assert_eq!(
            classify_amsi_raw_result(AMSI_RESULT_BLOCKED_BY_ADMIN_START),
            AmsiResult::BlockedByPolicy(AMSI_RESULT_BLOCKED_BY_ADMIN_START)
        );
        assert_eq!(
            classify_amsi_raw_result(16388),
            AmsiResult::BlockedByPolicy(16388)
        );
        assert_eq!(
            classify_amsi_raw_result(AMSI_RESULT_BLOCKED_BY_ADMIN_END),
            AmsiResult::BlockedByPolicy(AMSI_RESULT_BLOCKED_BY_ADMIN_END)
        );
        assert_eq!(
            classify_amsi_raw_result(AMSI_RESULT_DETECTED),
            AmsiResult::Detected(AMSI_RESULT_DETECTED)
        );
        assert_eq!(
            classify_amsi_raw_result(40_000),
            AmsiResult::Detected(40_000)
        );
    }
}
