use grana_ui::Clipboard;

pub(crate) struct SystemClipboard {
    clipboard: arboard::Clipboard,
}

impl SystemClipboard {
    pub(crate) fn new() -> Option<Self> {
        match arboard::Clipboard::new() {
            Ok(clipboard) => Some(Self { clipboard }),
            Err(error) => {
                grana_log::alert!("grana: the system clipboard is unavailable: {error}");
                None
            }
        }
    }
}

impl Clipboard for SystemClipboard {
    fn read(&mut self) -> Option<String> {
        self.clipboard.get_text().ok()
    }

    fn write(&mut self, text: &str) {
        if let Err(detail) = self.clipboard.set_text(text.to_string()) {
            grana_log::alert!("grana: failed to copy text: {detail}");
        }
    }
}
