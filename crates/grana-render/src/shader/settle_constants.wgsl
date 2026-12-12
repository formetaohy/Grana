const SETTLE_BEYOND: f32 = 1.0e6;
const SETTLE_STREAM: f32 = 32.0;
const SETTLE_EVIDENCE: f32 = 8.0;

const SETTLE_LIVE: u32 = 0u;
const SETTLE_CANDIDATE: u32 = 1u;
const SETTLE_FROZEN: u32 = 2u;
const SETTLE_STATE_MASK: u32 = 3u;
const SETTLE_PROVEN: u32 = 4u;
const SETTLE_BLOCKED: u32 = 8u;
const SETTLE_LANDED: u32 = 16u;
