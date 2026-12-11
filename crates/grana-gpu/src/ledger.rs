use std::sync::Arc;

use grana_sync::{Mutex, MutexGuard};

use crate::memory::Memory;

const DISCRETE_SHARE: u64 = 4;

const INTEGRATED_SHARE: u64 = 2;

const FLOOR: u64 = 256 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Consumer {
    Render,
    Inference,
    Export,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Claims {
    render: u64,
    inference: u64,
    export: u64,
}

impl Claims {
    fn of(self, consumer: Consumer) -> u64 {
        match consumer {
            Consumer::Render => self.render,
            Consumer::Inference => self.inference,
            Consumer::Export => self.export,
        }
    }

    fn held(self) -> u64 {
        self.render
            .saturating_add(self.inference)
            .saturating_add(self.export)
    }
}

pub struct Ledger {
    memory: Memory,
    claims: Mutex<Claims>,
}

pub struct Claim {
    ledger: Arc<Ledger>,
    consumer: Consumer,
    bytes: u64,
}

fn poisoned(claims: &mut Claims) {
    *claims = Claims {
        render: u64::MAX,
        inference: u64::MAX,
        export: u64::MAX,
    };
    grana_log::alert!("the graphics ledger lock was poisoned; the budget is treated as exhausted");
}

impl Ledger {
    pub fn of(memory: &Memory) -> Arc<Self> {
        Arc::new(Self {
            memory: *memory,
            claims: Mutex::new(Claims::default()),
        })
    }

    pub fn memory(&self) -> &Memory {
        &self.memory
    }

    pub fn total(&self) -> u64 {
        allowance(&self.memory)
    }

    pub fn measured(&self) -> Option<u64> {
        self.memory.usage().map(|usage| usage.local())
    }

    pub fn claimed(&self, consumer: Consumer) -> u64 {
        self.claims().of(consumer)
    }

    pub fn spare(&self) -> u64 {
        self.total().saturating_sub(self.claims().held())
    }

    pub fn claim(self: &Arc<Self>, consumer: Consumer, bytes: u64) -> Option<Claim> {
        let total = self.total();
        let mut claims = self.claims();
        if claims.held().saturating_add(bytes) > total {
            return None;
        }
        match consumer {
            Consumer::Render => claims.render = claims.render.saturating_add(bytes),
            Consumer::Inference => claims.inference = claims.inference.saturating_add(bytes),
            Consumer::Export => claims.export = claims.export.saturating_add(bytes),
        }
        Some(Claim {
            ledger: Arc::clone(self),
            consumer,
            bytes,
        })
    }

    fn claims(&self) -> MutexGuard<'_, Claims> {
        self.claims.lock_or_reset(poisoned)
    }
}

impl Claim {
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    pub fn ledger(&self) -> &Arc<Ledger> {
        &self.ledger
    }

    pub fn resize(&mut self, bytes: u64) -> bool {
        if bytes == self.bytes {
            return true;
        }
        let total = self.ledger.total();
        let mut claims = self.ledger.claims();
        let others = claims.held().saturating_sub(self.bytes);
        if others.saturating_add(bytes) > total {
            return false;
        }
        match self.consumer {
            Consumer::Render => {
                claims.render = claims
                    .render
                    .saturating_sub(self.bytes)
                    .saturating_add(bytes);
            }
            Consumer::Inference => {
                claims.inference = claims
                    .inference
                    .saturating_sub(self.bytes)
                    .saturating_add(bytes);
            }
            Consumer::Export => {
                claims.export = claims
                    .export
                    .saturating_sub(self.bytes)
                    .saturating_add(bytes);
            }
        }
        self.bytes = bytes;
        true
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        let mut claims = self.ledger.claims();
        match self.consumer {
            Consumer::Render => claims.render = claims.render.saturating_sub(self.bytes),
            Consumer::Inference => claims.inference = claims.inference.saturating_sub(self.bytes),
            Consumer::Export => claims.export = claims.export.saturating_sub(self.bytes),
        }
    }
}

fn allowance(memory: &Memory) -> u64 {
    let pool = memory.pool();
    let (pool, share) = if memory.integrated() {
        (
            pool.local().saturating_add(pool.non_local()),
            INTEGRATED_SHARE,
        )
    } else {
        (pool.local(), DISCRETE_SHARE)
    };
    (pool / share * (share - 1))
        .max(FLOOR)
        .min(crate::cap().unwrap_or(u64::MAX))
}
