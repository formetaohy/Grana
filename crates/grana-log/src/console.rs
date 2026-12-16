use std::io::Write;
use std::sync::Mutex;

#[macro_export]
macro_rules! out {
    ($($arg:tt)*) => {
        $crate::console::line(&format!($($arg)*))
    };
}

#[macro_export]
macro_rules! alert {
    ($($arg:tt)*) => {
        $crate::console::alert(&format!($($arg)*))
    };
}

#[macro_export]
macro_rules! progress {
    ($($arg:tt)*) => {
        $crate::console::progress(&format!($($arg)*))
    };
}

#[derive(Clone, Copy)]
enum Sink {
    Out,
    Err,
}

static LOCK: Mutex<()> = Mutex::new(());

pub fn line(text: &str) {
    write(Sink::Out, text, true);
}

pub fn alert(text: &str) {
    write(Sink::Err, text, true);
}

pub fn progress(text: &str) {
    write(Sink::Err, text, false);
}

fn write(sink: Sink, text: &str, newline: bool) {
    let _guard = LOCK.lock().expect("the console lock is never poisoned");
    #[cfg(target_os = "windows")]
    if console_write(sink, text, newline) {
        return;
    }
    let written = match sink {
        Sink::Out => {
            let mut out = std::io::stdout().lock();
            if newline {
                writeln!(out, "{text}")
            } else {
                write!(out, "{text}")
            }
            .and_then(|()| out.flush())
        }
        Sink::Err => {
            let mut err = std::io::stderr().lock();
            if newline {
                writeln!(err, "{text}")
            } else {
                write!(err, "{text}")
            }
            .and_then(|()| err.flush())
        }
    };
    let _ = written;
}

#[cfg(target_os = "windows")]
fn console_write(sink: Sink, text: &str, newline: bool) -> bool {
    use std::ffi::c_void;
    use std::ptr::null;

    const STD_OUTPUT_HANDLE: u32 = 0xFFFF_FFF5;
    const STD_ERROR_HANDLE: u32 = 0xFFFF_FFF4;
    const FILE_TYPE_CHAR: u32 = 2;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetStdHandle(handle: u32) -> isize;
        fn GetFileType(handle: isize) -> u32;
        fn WriteConsoleW(
            handle: isize,
            text: *const u16,
            length: u32,
            written: *mut u32,
            reserved: *const c_void,
        ) -> i32;
    }

    let handle = unsafe {
        GetStdHandle(match sink {
            Sink::Out => STD_OUTPUT_HANDLE,
            Sink::Err => STD_ERROR_HANDLE,
        })
    };
    if unsafe { GetFileType(handle) } != FILE_TYPE_CHAR {
        return false;
    }
    let mut buffer = text.encode_utf16().collect::<Vec<u16>>();
    if newline {
        buffer.push(u16::from(b'\n'));
    }
    let mut offset = 0;
    while offset < buffer.len() {
        let length = u32::try_from(buffer.len() - offset)
            .expect("a console line fits in one WriteConsoleW call");
        let mut written = 0;
        let success = unsafe {
            WriteConsoleW(
                handle,
                buffer[offset..].as_ptr(),
                length,
                &mut written,
                null(),
            )
        };
        if success == 0 || written == 0 {
            return offset > 0;
        }
        offset += written as usize;
    }
    true
}
