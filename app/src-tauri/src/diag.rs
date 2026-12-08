// Diagnostics: one line in Android's logcat (tag PatoRust), next to
// the web player's PatoWeb lines. Release builds have no other trace
// of what the stream proxy does. No-op on other platforms.

#[cfg(target_os = "android")]
pub fn log(message: &str) {
    use std::ffi::CString;
    use std::os::raw::{c_char, c_int};

    #[link(name = "log")]
    extern "C" {
        fn __android_log_write(prio: c_int, tag: *const c_char, text: *const c_char) -> c_int;
    }
    const ANDROID_LOG_DEBUG: c_int = 3;

    let Ok(text) = CString::new(message.replace('\0', " ")) else {
        return;
    };
    // SAFETY: both pointers are valid NUL-terminated strings for the call.
    unsafe {
        __android_log_write(ANDROID_LOG_DEBUG, c"PatoRust".as_ptr(), text.as_ptr());
    }
}

#[cfg(not(target_os = "android"))]
pub fn log(_message: &str) {}
