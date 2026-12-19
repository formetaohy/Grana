mod language;

pub mod animation;
pub mod annotation;
pub mod app;
pub mod batch;
pub mod board;
pub mod coloc;
pub mod common;
pub mod console;
pub mod dialog;
pub mod distance;
pub mod export;
pub mod fault;
pub mod figure;
pub mod header;
pub mod inspector;
pub mod localization;
pub mod measure;
pub mod morph;
pub mod notice;
pub mod object;
pub mod panel;
pub mod pixel;
pub mod plate;
pub mod relation;
pub mod report;
pub mod settings;
pub mod shell;
pub mod stage;
pub mod task;
pub mod timeline;
pub mod track;
pub mod what;
pub mod workspace;

pub use fault::Fault;
pub use language::Language;

#[macro_export]
macro_rules! labels {
    ($($name:ident => $english:literal / $chinese:literal;)*) => {
        $(
            pub fn $name(language: $crate::Language) -> &'static str {
                match language {
                    $crate::Language::English => $english,
                    $crate::Language::Chinese => $chinese,
                }
            }
        )*
    };
}

#[macro_export]
macro_rules! messages {
    ($($name:ident ($($argument:ident : $kind:ty),* $(,)?) => $english:literal / $chinese:literal;)*) => {
        $(
            pub fn $name(language: $crate::Language, $($argument: $kind),*) -> String {
                match language {
                    $crate::Language::English => format!($english, $($argument = $argument),*),
                    $crate::Language::Chinese => format!($chinese, $($argument = $argument),*),
                }
            }
        )*
    };
}
