use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use grana_exec::{Pipe, Poll, Sender};
use grana_session::{Inquiry, InquiryKind};
use winit::raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, RawDisplayHandle,
    RawWindowHandle, WindowHandle,
};
use winit::window::Window;

use super::App;

#[derive(Clone, Copy)]
struct Parent {
    window: RawWindowHandle,
    display: RawDisplayHandle,
}

unsafe impl Send for Parent {}

impl Parent {
    fn of(window: &Window) -> Self {
        let handle = window
            .window_handle()
            .expect("the editor window exposes a native handle");
        let display = window
            .display_handle()
            .expect("the editor window exposes a native display");
        Self {
            window: handle.as_raw(),
            display: display.as_raw(),
        }
    }
}

impl HasWindowHandle for Parent {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        Ok(unsafe { WindowHandle::borrow_raw(self.window) })
    }
}

impl HasDisplayHandle for Parent {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        Ok(unsafe { DisplayHandle::borrow_raw(self.display) })
    }
}

pub(super) type Answer = Box<dyn FnOnce(&mut App, Option<PathBuf>)>;

pub(super) enum Awaiting {
    Session,
    App(Answer),
}

pub(super) enum Reply {
    Chosen(PathBuf),
    Cancelled,
}

impl Reply {
    fn path(self) -> Option<PathBuf> {
        match self {
            Self::Chosen(path) => Some(path),
            Self::Cancelled => None,
        }
    }
}

const QUEUE: usize = 4;

pub(super) struct Service {
    requests: Sender<Inquiry>,
    results: Pipe<Reply>,
    stopped: AtomicBool,
}

impl Service {
    pub(super) fn spawn(window: Arc<Window>, wake: impl Fn() + Send + 'static) -> Self {
        let parent = Parent::of(&window);
        let (requests, queue) = Pipe::new(QUEUE);
        let (sender, results) = Pipe::new(QUEUE);
        std::thread::Builder::new()
            .name("grana-dialog".to_string())
            .spawn(move || {
                let _window = window;
                while let Some(inquiry) = queue.receive() {
                    let reply = match grana_exec::contain(|| ask(&inquiry, &parent)) {
                        Ok(reply) => reply,
                        Err(fault) => {
                            grana_log::alert!(
                                "the dialog worker failed: {}",
                                fault.describe("the file dialog").to_string()
                            );
                            Reply::Cancelled
                        }
                    };
                    if !sender.send(reply) {
                        return;
                    }
                    wake();
                }
            })
            .expect("the dialog worker starts");
        Self {
            requests,
            results,
            stopped: AtomicBool::new(false),
        }
    }

    fn ask(&self, inquiry: Inquiry) -> bool {
        let accepted = self.requests.offer(inquiry);
        if !accepted {
            grana_log::alert!("the dialog queue is full or the dialog worker stopped");
        }
        accepted
    }

    fn poll(&self) -> Option<Reply> {
        match self.results.poll() {
            Poll::Event(reply) => Some(reply),
            Poll::Empty => None,
            Poll::Closed => match self.stopped.swap(true, Ordering::Relaxed) {
                true => None,
                false => {
                    grana_log::alert!("the dialog worker stopped");
                    Some(Reply::Cancelled)
                }
            },
        }
    }
}

fn ask(inquiry: &Inquiry, parent: &Parent) -> Reply {
    let mut dialog = rfd::FileDialog::new()
        .set_title(inquiry.title())
        .set_parent(parent);
    for filter in inquiry.mode().filters() {
        dialog = dialog.add_filter(&filter.name, &filter.extensions);
    }
    let chosen = match inquiry.mode() {
        InquiryKind::Folder => dialog.pick_folder(),
        InquiryKind::File { .. } => dialog.pick_file(),
        InquiryKind::Save { name, .. } => dialog.set_file_name(name).save_file(),
    };
    chosen.map_or(Reply::Cancelled, Reply::Chosen)
}

impl App {
    pub(super) fn ask(
        &mut self,
        inquiry: Inquiry,
        answer: impl FnOnce(&mut App, Option<PathBuf>) + 'static,
    ) {
        let service = self.dialog.as_ref().expect("a window answers an inquiry");
        if service.ask(inquiry) {
            self.awaiting.push_back(Awaiting::App(Box::new(answer)));
        } else {
            answer(self, None);
        }
    }

    pub(super) fn poll_inquiry(&mut self) -> bool {
        let Some(dialog) = self.dialog.as_ref() else {
            return false;
        };
        if let Some(inquiry) = self.session.take_inquiry() {
            match dialog.ask(inquiry) {
                true => self.awaiting.push_back(Awaiting::Session),
                false => self.session.answer_inquiry(None),
            }
        }
        let Some(reply) = dialog.poll() else {
            return false;
        };
        let Some(awaiting) = self.awaiting.pop_front() else {
            panic!("a dialog reply arrives for a pending inquiry only");
        };
        let path = reply.path();
        match awaiting {
            Awaiting::Session => self.session.answer_inquiry(path),
            Awaiting::App(answer) => answer(self, path),
        }
        self.request_redraw();
        true
    }
}
