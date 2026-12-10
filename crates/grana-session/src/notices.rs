use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crate::view::{Kind, Message};

const DWELL: Duration = Duration::from_secs(6);

struct Held {
    message: Message,
    subject: Option<String>,
    at: Instant,
}

pub(crate) struct Notices {
    held: VecDeque<Held>,
}

impl Default for Notices {
    fn default() -> Self {
        Self::new()
    }
}

impl Notices {
    pub(crate) const CAPACITY: usize = 8;

    pub(crate) fn new() -> Self {
        Self {
            held: VecDeque::with_capacity(Self::CAPACITY),
        }
    }

    pub(crate) fn say(&mut self, message: Message) {
        let subject = message.subject().map(str::to_owned);
        if let Some(subject) = subject.as_deref() {
            self.held
                .retain(|held| held.subject.as_deref() != Some(subject));
        }
        if let Some(held) = self.held.iter_mut().find(|held| held.message == message) {
            held.at = Instant::now();
            return;
        }
        if self.held.len() == Self::CAPACITY {
            self.evict();
        }
        self.held.push_back(Held {
            message,
            subject,
            at: Instant::now(),
        });
    }

    pub(crate) fn offer(&mut self, message: Option<Message>) {
        if let Some(message) = message {
            self.say(message);
        }
    }

    pub(crate) fn settle(&mut self, subject: &str) {
        self.held
            .retain(|held| held.subject.as_deref() != Some(subject));
    }

    pub(crate) fn dismiss(&mut self) -> bool {
        let Some(top) = self.top_index() else {
            return false;
        };
        self.held.remove(top);
        true
    }

    pub(crate) fn poll(&mut self, now: Instant) -> bool {
        let before = self.held.len();
        self.held.retain(|held| {
            held.message.kind() == Kind::Error || now.saturating_duration_since(held.at) < DWELL
        });
        before != self.held.len()
    }

    pub(crate) fn deadline(&self) -> Option<Instant> {
        self.held
            .iter()
            .filter(|held| held.message.kind() == Kind::Info)
            .map(|held| held.at + DWELL)
            .min()
    }

    pub(crate) fn top(&self) -> Option<&Message> {
        self.top_index().map(|index| &self.held[index].message)
    }

    fn top_index(&self) -> Option<usize> {
        self.held
            .iter()
            .rposition(|held| held.message.kind() == Kind::Error)
            .or(self.held.len().checked_sub(1))
    }

    fn evict(&mut self) {
        match self
            .held
            .iter()
            .position(|held| held.message.kind() == Kind::Info)
        {
            Some(index) => {
                self.held.remove(index);
            }
            None => {
                self.held.pop_front();
            }
        }
    }
}
