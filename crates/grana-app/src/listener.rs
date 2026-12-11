use std::any::Any;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use grana_exec::{Pipe, Poll, Sender};

const JOIN_GRACE: Duration = Duration::from_secs(2);
const WAKE: Duration = Duration::from_millis(100);

pub(crate) enum Heard {
    Line(String),
    Closed,
    Failed(String),
}

pub(crate) struct Listener {
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
    heard: Pipe<Heard>,
}

impl Listener {
    pub(crate) fn start() -> Self {
        let (sender, heard) = Pipe::new(16);
        let stop = Arc::new(AtomicBool::new(false));
        let reading = Arc::clone(&stop);
        let handle = std::thread::Builder::new()
            .name("grana-batch-console".to_string())
            .spawn(move || {
                if let Err(fault) = grana_exec::contain(|| feed(&reading, &sender)) {
                    let detail = fault.describe("the batch console").to_string();
                    sender.send(Heard::Failed(detail));
                }
            })
            .expect("the batch console listener starts");
        Self {
            stop,
            handle: Some(handle),
            heard,
        }
    }

    pub(crate) fn poll(&self) -> Poll<Heard> {
        self.heard.poll()
    }

    pub(crate) fn finish(mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let Some(handle) = self.handle.take() else {
            return;
        };
        let deadline = Instant::now() + JOIN_GRACE;
        while !handle.is_finished() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(2));
        }
        if handle.is_finished() {
            if let Err(payload) = handle.join() {
                let detail = describe(payload);
                grana_log::error!(target: "grana::batch", %detail, "the batch console listener panicked");
                grana_log::alert!(
                    "{}",
                    grana_i18n::console::batch_input_failed(crate::cli::language(), &detail)
                );
            }
        } else {
            grana_log::warn!(
                target: "grana::batch",
                "the batch console listener is still blocked reading standard input and stays detached as the process exits"
            );
        }
    }
}

fn describe(payload: Box<dyn Any + Send>) -> String {
    if let Some(text) = payload.downcast_ref::<String>() {
        text.clone()
    } else if let Some(text) = payload.downcast_ref::<&str>() {
        (*text).to_string()
    } else {
        "an unknown panic".to_string()
    }
}

fn feed(stop: &AtomicBool, sender: &Sender<Heard>) {
    #[cfg(windows)]
    if console(stop, sender) {
        return;
    }
    lines(stop, sender);
}

fn lines(stop: &AtomicBool, sender: &Sender<Heard>) {
    let stdin = std::io::stdin();
    let mut line = String::new();
    loop {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        line.clear();
        match stdin.read_line(&mut line) {
            Ok(0) => {
                if !stop.load(Ordering::Relaxed) {
                    sender.send(Heard::Closed);
                }
                return;
            }
            Ok(_) => {
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                if !sender.send_until(Heard::Line(line.clone()), || stop.load(Ordering::Relaxed)) {
                    return;
                }
            }
            Err(error) => {
                if !stop.load(Ordering::Relaxed) {
                    sender.send(Heard::Failed(error.to_string()));
                }
                return;
            }
        }
    }
}

#[cfg(windows)]
mod input {
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicBool, Ordering};

    use grana_exec::Sender;

    use crate::listener::Heard;

    const STD_INPUT_HANDLE: u32 = 0xffff_fff6;
    const STD_OUTPUT_HANDLE: u32 = 0xffff_fff5;
    const FILE_TYPE_CHAR: u32 = 2;
    const KEY_EVENT: u16 = 1;
    const VIRTUAL_RETURN: u16 = 0x0d;
    const BACKSPACE: u16 = 0x08;
    const TAB: u16 = 0x09;
    const WAIT_OBJECT: u32 = 0;
    const WAIT_TIMEOUT: u32 = 0x0000_0102;
    const RECORDS: usize = 32;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct KeyRecord {
        down: i32,
        repeat: u16,
        virtual_key: u16,
        scan: u16,
        character: u16,
        control: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct InputRecord {
        kind: u16,
        _pad: u16,
        key: KeyRecord,
    }

    const _: () = assert!(std::mem::size_of::<KeyRecord>() == 16);
    const _: () = assert!(std::mem::size_of::<InputRecord>() == 20);

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetStdHandle(which: u32) -> isize;
        fn GetFileType(handle: isize) -> u32;
        fn GetConsoleMode(handle: isize, mode: *mut u32) -> i32;
        fn WaitForSingleObject(handle: isize, milliseconds: u32) -> u32;
        fn PeekConsoleInputW(
            handle: isize,
            records: *mut InputRecord,
            length: u32,
            read: *mut u32,
        ) -> i32;
        fn ReadConsoleInputW(
            handle: isize,
            records: *mut InputRecord,
            length: u32,
            read: *mut u32,
        ) -> i32;
        fn WriteConsoleW(
            handle: isize,
            text: *const u16,
            length: u32,
            written: *mut u32,
            reserved: *mut c_void,
        ) -> i32;
        fn GetLastError() -> u32;
    }

    pub(super) fn console(stop: &AtomicBool, sender: &Sender<Heard>) -> bool {
        let handle = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
        if handle == -1 || unsafe { GetFileType(handle) } != FILE_TYPE_CHAR {
            return false;
        }
        let mut mode = 0u32;
        if unsafe { GetConsoleMode(handle, &mut mode) } == 0 {
            return false;
        }
        let output = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) };
        let mut line: Vec<u16> = Vec::new();
        let mut records = [InputRecord {
            kind: 0,
            _pad: 0,
            key: KeyRecord {
                down: 0,
                repeat: 0,
                virtual_key: 0,
                scan: 0,
                character: 0,
                control: 0,
            },
        }; RECORDS];
        'wait: loop {
            if stop.load(Ordering::Relaxed) {
                return true;
            }
            match unsafe { WaitForSingleObject(handle, super::WAKE.as_millis() as u32) } {
                WAIT_OBJECT => {}
                WAIT_TIMEOUT => continue 'wait,
                _ => {
                    if !stop.load(Ordering::Relaxed) {
                        let error = unsafe { GetLastError() };
                        sender.send(Heard::Failed(format!(
                            "waiting for console input failed with system error {error}"
                        )));
                    }
                    return true;
                }
            }
            'drain: loop {
                let mut available = 0u32;
                let peeked = unsafe {
                    PeekConsoleInputW(handle, records.as_mut_ptr(), RECORDS as u32, &mut available)
                };
                if peeked == 0 {
                    if !stop.load(Ordering::Relaxed) {
                        let error = unsafe { GetLastError() };
                        sender.send(Heard::Failed(format!(
                            "peeking at console input failed with system error {error}"
                        )));
                    }
                    return true;
                }
                if available == 0 {
                    break 'drain;
                }
                let mut read = 0u32;
                let granted = unsafe {
                    ReadConsoleInputW(
                        handle,
                        records.as_mut_ptr(),
                        available.min(RECORDS as u32),
                        &mut read,
                    )
                };
                if granted == 0 {
                    if !stop.load(Ordering::Relaxed) {
                        let error = unsafe { GetLastError() };
                        sender.send(Heard::Failed(format!(
                            "reading console input failed with system error {error}"
                        )));
                    }
                    return true;
                }
                for record in &records[..read as usize] {
                    if stop.load(Ordering::Relaxed) {
                        return true;
                    }
                    if record.kind != KEY_EVENT || record.key.down == 0 {
                        continue;
                    }
                    if record.key.virtual_key == VIRTUAL_RETURN {
                        echo(output, &[0x0d, 0x0a]);
                        let text = String::from_utf16_lossy(&line);
                        line.clear();
                        if !sender.send_until(Heard::Line(text), || stop.load(Ordering::Relaxed)) {
                            return true;
                        }
                        continue;
                    }
                    for _ in 0..record.key.repeat.max(1) {
                        let character = record.key.character;
                        if character == BACKSPACE {
                            if line.pop().is_some() {
                                echo(output, &[BACKSPACE, b' ' as u16, BACKSPACE]);
                            }
                        } else if character >= 0x20 || character == TAB {
                            line.push(character);
                            echo(output, &[character]);
                        }
                    }
                }
            }
        }
    }

    fn echo(handle: isize, text: &[u16]) {
        if handle == -1 {
            return;
        }
        let mut written = 0u32;
        unsafe {
            WriteConsoleW(
                handle,
                text.as_ptr(),
                text.len() as u32,
                &mut written,
                std::ptr::null_mut(),
            );
        }
    }
}

#[cfg(windows)]
use input::console;
