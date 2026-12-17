use std::sync::Arc;

use grana_sync::{Mutex, MutexGuard};

use crate::memory::{Memory, Pool};

const DISCRETE_SHARE: u64 = 4;

const INTEGRATED_SHARE: u64 = 2;

const INTEGRATED_HOST_SHARE: u64 = 4;

const FLOOR: u64 = 256 << 20;

impl Consumer {
    pub(crate) const ALL: [Self; 4] = [Self::Render, Self::Inference, Self::Export, Self::Restore];

    pub(crate) fn slot(self) -> usize {
        match self {
            Self::Render => 0,
            Self::Inference => 1,
            Self::Export => 2,
            Self::Restore => 3,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PressureReport {
    pub consumer: Consumer,
    pub detail: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Consumer {
    Render,
    Inference,
    Export,
    Restore,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Claims {
    render: u64,
    inference: u64,
    export: u64,
    restore: u64,
}

impl Claims {
    fn of(self, consumer: Consumer) -> u64 {
        match consumer {
            Consumer::Render => self.render,
            Consumer::Inference => self.inference,
            Consumer::Export => self.export,
            Consumer::Restore => self.restore,
        }
    }

    fn held(self) -> u64 {
        self.render
            .saturating_add(self.inference)
            .saturating_add(self.export)
            .saturating_add(self.restore)
    }

    fn add(&mut self, consumer: Consumer, bytes: u64) {
        match consumer {
            Consumer::Render => self.render = self.render.saturating_add(bytes),
            Consumer::Inference => self.inference = self.inference.saturating_add(bytes),
            Consumer::Export => self.export = self.export.saturating_add(bytes),
            Consumer::Restore => self.restore = self.restore.saturating_add(bytes),
        }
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
        restore: u64::MAX,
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
        let claims = self.claims();
        self.total_of(&claims)
    }

    pub fn refresh(&self) {
        self.memory.refresh();
    }

    fn total_of(&self, claims: &Claims) -> u64 {
        bounded(
            allowance(&self.memory),
            self.memory.headroom(),
            claims.held(),
        )
    }

    pub fn measured(&self) -> Option<Pool> {
        self.memory.usage()
    }

    pub fn pool(&self) -> Pool {
        self.memory.pool()
    }

    pub fn report(&self) {
        let claims = *self.claims();
        let held = claims.held();
        let pool = self.pool();
        let (measured_local, measured_shared, divergence) = match self.measured() {
            Some(usage) => (
                usage.local() as i64,
                usage.non_local() as i64,
                usage.local().saturating_sub(held) as i64,
            ),
            None => (-1, -1, -1),
        };
        grana_log::info!(
            target: "grana::gpu",
            total = self.total_of(&claims),
            claimed = held,
            render = claims.of(Consumer::Render),
            inference = claims.of(Consumer::Inference),
            export = claims.of(Consumer::Export),
            restore = claims.of(Consumer::Restore),
            spare = self.total_of(&claims).saturating_sub(held),
            headroom = self.memory.headroom().map_or(-1, |bytes| bytes as i64),
            budget_local = pool.local(),
            budget_shared = pool.non_local(),
            measured_local,
            measured_shared,
            divergence,
            "the graphics ledger reports its claims against the driver measurement"
        );
    }

    pub fn claimed(&self, consumer: Consumer) -> u64 {
        self.claims().of(consumer)
    }

    pub fn spare(&self) -> u64 {
        let claims = self.claims();
        self.total_of(&claims).saturating_sub(claims.held())
    }

    pub fn claim(self: &Arc<Self>, consumer: Consumer, bytes: u64) -> Option<Claim> {
        let mut claims = self.claims();
        let total = self.total_of(&claims);
        if claims.held().saturating_add(bytes) > total {
            return None;
        }
        claims.add(consumer, bytes);
        Some(Claim {
            ledger: Arc::clone(self),
            consumer,
            bytes,
        })
    }

    pub fn claim_up_to(self: &Arc<Self>, consumer: Consumer, bytes: u64) -> Option<Claim> {
        let mut claims = self.claims();
        let total = self.total_of(&claims);
        let granted = bytes.min(total.saturating_sub(claims.held()));
        if granted == 0 {
            return None;
        }
        claims.add(consumer, granted);
        Some(Claim {
            ledger: Arc::clone(self),
            consumer,
            bytes: granted,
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
        let mut claims = self.ledger.claims();
        let total = self.ledger.total_of(&claims);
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
            Consumer::Restore => {
                claims.restore = claims
                    .restore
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
            Consumer::Restore => claims.restore = claims.restore.saturating_sub(self.bytes),
        }
    }
}

fn bounded(base: u64, headroom: Option<u64>, held: u64) -> u64 {
    match headroom {
        Some(free) => base.min(free.saturating_add(held)),
        None => base,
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
    let dxgi = (pool / share * (share - 1)).max(FLOOR).min(pool);
    let host = if memory.integrated() {
        crate::system::available_memory()
            .map(|available| available / INTEGRATED_HOST_SHARE)
            .unwrap_or(u64::MAX)
    } else {
        u64::MAX
    };
    dxgi.min(host).min(crate::cap().unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ledger() -> Arc<Ledger> {
        Ledger::of(&Memory::synthetic(1 << 30, 0, false))
    }

    #[test]
    fn headroom_caps_the_total_and_reclaims_the_current_claim() {
        assert_eq!(bounded(1 << 30, None, 0), 1 << 30);
        assert_eq!(bounded(1 << 30, Some(1 << 29), 0), 1 << 29);
        assert_eq!(
            bounded(1 << 30, Some(1 << 29), 1 << 28),
            (1 << 29) + (1 << 28)
        );
        assert_eq!(bounded(1 << 30, Some(1 << 29), 1 << 29), 1 << 30);
        assert_eq!(bounded(1 << 30, Some(0), 0), 0);
    }

    #[test]
    fn claim_up_to_grants_the_spare_allowance() {
        let ledger = ledger();
        let total = ledger.total();
        assert_eq!(total, 768 << 20);
        let claim = ledger
            .claim_up_to(Consumer::Render, total * 2)
            .expect("a spare allowance grants a partial claim");
        assert_eq!(claim.bytes(), total);
        assert_eq!(ledger.spare(), 0);
        assert!(
            ledger.claim_up_to(Consumer::Inference, 1).is_none(),
            "an exhausted allowance grants nothing"
        );
    }

    #[test]
    fn claim_up_to_shares_what_remains_after_other_consumers() {
        let ledger = ledger();
        let total = ledger.total();
        let _held = ledger
            .claim(Consumer::Inference, total - (256 << 20))
            .expect("the inference claim fits the allowance");
        let claim = ledger
            .claim_up_to(Consumer::Render, total)
            .expect("the remaining allowance grants a partial claim");
        assert_eq!(claim.bytes(), 256 << 20);
        assert_eq!(ledger.claimed(Consumer::Render), 256 << 20);
    }
}
