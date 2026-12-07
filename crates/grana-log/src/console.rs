use std::io::Write;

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

pub fn line(text: &str) {
    let _ = writeln!(std::io::stdout(), "{text}");
}

pub fn alert(text: &str) {
    let _ = writeln!(std::io::stderr(), "{text}");
}

pub fn progress(text: &str) {
    let _ = write!(std::io::stderr(), "{text}");
    let _ = std::io::stderr().flush();
}
