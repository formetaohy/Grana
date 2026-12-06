use std::collections::VecDeque;

use crate::view::{Kind, Message};

pub struct Notices {
    held: VecDeque<Message>,
}

impl Default for Notices {
    fn default() -> Self {
        Self::new()
    }
}

impl Notices {
    pub const CAPACITY: usize = 8;

    pub fn new() -> Self {
        Self {
            held: VecDeque::with_capacity(Self::CAPACITY),
        }
    }

    pub fn say(&mut self, message: Message) {
        if self.held.len() == Self::CAPACITY {
            self.evict();
        }
        self.held.push_back(message);
    }

    pub fn offer(&mut self, message: Option<Message>) {
        if let Some(message) = message {
            self.say(message);
        }
    }

    pub fn clear(&mut self) {
        self.held.clear();
    }

    pub fn top(&self) -> Option<&Message> {
        self.held
            .iter()
            .rev()
            .find(|message| message.kind() == Kind::Error)
            .or_else(|| self.held.back())
    }

    fn evict(&mut self) {
        match self
            .held
            .iter()
            .position(|message| message.kind() == Kind::Info)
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
