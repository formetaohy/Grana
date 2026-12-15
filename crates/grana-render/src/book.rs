use std::collections::{BTreeSet, HashMap};

use grana_volume::Reel;

const HOLLOW_BYTES: u64 = 8 << 20;

const ABSENT: u32 = u32::MAX;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct ResidentBrick {
    pub time: u32,
    pub level: usize,
    pub index: usize,
}

#[derive(Clone, Copy)]
pub(crate) struct Journaled {
    pub time: u32,
    pub level: usize,
    pub index: usize,
    pub slot: Option<u32>,
}

const fn class_index(future: bool, referenced: bool, pinned: bool) -> usize {
    (future as usize) * 4 + (referenced as usize) * 2 + pinned as usize
}

pub(crate) struct Resident {
    pub time: u32,
    pub index: usize,
    pub slot: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Standing {
    Data(u32),
    Hollow,
    Absent,
}

#[derive(Clone, Copy)]
struct Slot {
    brick: Option<ResidentBrick>,
    hold_epoch: u32,
    referenced: bool,
    previous: u32,
    next: u32,
}

impl Slot {
    const EMPTY: Self = Self {
        brick: None,
        hold_epoch: 0,
        referenced: false,
        previous: ABSENT,
        next: ABSENT,
    };
}

#[derive(Clone, Copy)]
struct Frame {
    head: u32,
    tail: u32,
}

struct Space {
    words: Vec<u64>,
    free: usize,
    cursor: usize,
}

impl Space {
    fn new(capacity: usize) -> Self {
        let mut words = vec![u64::MAX; capacity.div_ceil(u64::BITS as usize)];
        let held = capacity % u64::BITS as usize;
        if held != 0
            && let Some(last) = words.last_mut()
        {
            *last = (1u64 << held) - 1;
        }
        Self {
            words,
            free: capacity,
            cursor: 0,
        }
    }

    fn take(&mut self) -> Option<u32> {
        if self.free == 0 {
            return None;
        }
        let count = self.words.len();
        for offset in 0..count {
            let word = (self.cursor + offset) % count;
            let bits = self.words[word];
            if bits == 0 {
                continue;
            }
            let bit = bits.trailing_zeros() as usize;
            self.words[word] &= !(1u64 << bit);
            self.free -= 1;
            self.cursor = word;
            return Some((word * u64::BITS as usize + bit) as u32);
        }
        None
    }

    fn occupy(&mut self, slot: u32) {
        let index = slot as usize;
        let word = index / u64::BITS as usize;
        let bit = 1u64 << (index % u64::BITS as usize);
        assert!(
            self.words[word] & bit != 0,
            "an adopted brick slot was free"
        );
        self.words[word] &= !bit;
        self.free -= 1;
    }

    fn restore(&mut self, capacity: usize) {
        *self = Self::new(capacity);
    }
}

#[derive(Default)]
struct BrickFrame {
    words: Vec<u64>,
    count: usize,
}

impl BrickFrame {
    fn holds(&self, index: usize) -> bool {
        self.words
            .get(index / u64::BITS as usize)
            .is_some_and(|word| word & (1u64 << (index % u64::BITS as usize)) != 0)
    }

    fn set(&mut self, index: usize) -> bool {
        let word = index / u64::BITS as usize;
        if self.words.len() <= word {
            self.words.resize(word + 1, 0);
        }
        let bit = 1u64 << (index % u64::BITS as usize);
        if self.words[word] & bit != 0 {
            return false;
        }
        self.words[word] |= bit;
        self.count += 1;
        true
    }

    fn clear(&mut self, index: usize) -> bool {
        let word = index / u64::BITS as usize;
        if self.words.len() <= word {
            return false;
        }
        let bit = 1u64 << (index % u64::BITS as usize);
        if self.words[word] & bit == 0 {
            return false;
        }
        self.words[word] &= !bit;
        self.count -= 1;
        true
    }
}

#[derive(Default)]
struct Frames {
    frames: HashMap<(u32, usize), BrickFrame>,
}

impl Frames {
    fn holds(&self, time: u32, level: usize, index: usize) -> bool {
        self.frames
            .get(&(time, level))
            .is_some_and(|frame| frame.holds(index))
    }

    fn set(&mut self, time: u32, level: usize, index: usize) -> bool {
        self.frames.entry((time, level)).or_default().set(index)
    }

    fn clear(&mut self, time: u32, level: usize, index: usize) -> bool {
        let Some(frame) = self.frames.get_mut(&(time, level)) else {
            return false;
        };
        if !frame.clear(index) {
            return false;
        }
        if frame.count == 0 {
            self.frames.remove(&(time, level));
        }
        true
    }

    fn reset(&mut self) {
        self.frames.clear();
    }

    fn take_time(&mut self, time: u32) -> Vec<(usize, usize)> {
        let keys = self
            .frames
            .keys()
            .copied()
            .filter(|(held, _)| *held == time)
            .collect::<Vec<_>>();
        let mut bricks = Vec::new();
        for (_, level) in keys {
            if let Some(frame) = self.frames.remove(&(time, level)) {
                bricks.extend(bricks_of(&frame).into_iter().map(|index| (level, index)));
            }
        }
        bricks
    }

    fn drop_frame(&mut self, time: u32) -> Vec<(usize, usize)> {
        self.take_time(time)
    }

    fn retain_journaled(&mut self, keep: impl Fn(u32, usize) -> bool) -> Vec<(u32, usize, usize)> {
        let mut dropped = Vec::new();
        self.frames.retain(|(time, level), frame| {
            if keep(*time, *level) {
                return true;
            }
            dropped.extend(
                bricks_of(frame)
                    .into_iter()
                    .map(|index| (*time, *level, index)),
            );
            false
        });
        dropped
    }

    fn words(&self, time: u32, level: usize) -> Option<&[u64]> {
        self.frames
            .get(&(time, level))
            .map(|frame| frame.words.as_slice())
    }

    fn contents(&self) -> Vec<(u32, usize, Vec<u64>)> {
        let mut contents = self
            .frames
            .iter()
            .map(|((time, level), frame)| (*time, *level, frame.words.clone()))
            .collect::<Vec<_>>();
        contents.sort_unstable_by_key(|(time, level, _)| (*time, *level));
        contents
    }

    fn holds_time(&self, time: u32) -> bool {
        self.frames.keys().any(|(held, _)| *held == time)
    }

    fn bytes(&self) -> u64 {
        self.frames
            .values()
            .map(|frame| frame.words.len() as u64 * size_of::<u64>() as u64)
            .sum()
    }
}

fn bricks_of(frame: &BrickFrame) -> Vec<usize> {
    let mut bricks = Vec::with_capacity(frame.count);
    for (position, word) in frame.words.iter().enumerate() {
        let mut bits = *word;
        while bits != 0 {
            bricks.push(position * u64::BITS as usize + bits.trailing_zeros() as usize);
            bits &= bits - 1;
        }
    }
    bricks
}

struct Hollows {
    frames: Frames,
    order: Vec<u32>,
    dropped: Vec<(u32, usize, usize)>,
    known: u64,
}

impl Hollows {
    fn new() -> Self {
        Self {
            frames: Frames::default(),
            order: Vec::new(),
            dropped: Vec::new(),
            known: 0,
        }
    }

    fn clear(&mut self) {
        self.frames.reset();
        self.order.clear();
        self.dropped.clear();
        self.known = self.known.wrapping_add(1);
    }

    fn digest(&self) -> u64 {
        self.digest_at(None)
    }

    fn digest_at(&self, time: Option<u32>) -> u64 {
        let mut value = 0x6a09_e667_f3bc_c909u64;
        let mut mix = |word: u64| {
            value = (value ^ word)
                .wrapping_mul(0x0000_0100_0000_01b3)
                .rotate_left(23);
        };
        let mut frames = self
            .frames
            .frames
            .iter()
            .filter(|((held, _), _)| time.is_none_or(|time| *held == time))
            .map(|((held, level), frame)| (*held, *level, frame))
            .collect::<Vec<_>>();
        frames.sort_unstable_by_key(|(held, level, _)| (*held, *level));
        for (held, level, frame) in frames {
            mix(u64::from(held) | (level as u64) << 32);
            mix(frame.words.len() as u64);
            mix(frame.count as u64);
            for word in &frame.words {
                mix(*word);
            }
        }
        value ^ (value >> 31)
    }

    fn take_dropped(&mut self) -> Vec<(u32, usize, usize)> {
        std::mem::take(&mut self.dropped)
    }

    fn holds(&self, time: u32, level: usize, index: usize) -> bool {
        self.frames.holds(time, level, index)
    }

    fn assign(&mut self, time: u32, level: usize, index: usize) -> Vec<u32> {
        if self.frames.holds(time, level, index) {
            return Vec::new();
        }
        self.frames.set(time, level, index);
        let forgotten = self.remember(time);
        self.known = self.known.wrapping_add(1);
        forgotten
    }

    fn release(&mut self, time: u32, level: usize, index: usize) -> bool {
        let released = self.frames.clear(time, level, index);
        if released {
            self.known = self.known.wrapping_add(1);
        }
        if released && !self.frames.holds_time(time) {
            self.order.retain(|held| *held != time);
        }
        released
    }

    fn remember(&mut self, time: u32) -> Vec<u32> {
        if !self.frames.holds_time(time) {
            return Vec::new();
        }
        match self.order.iter().position(|held| *held == time) {
            Some(position) if position + 1 == self.order.len() => return Vec::new(),
            Some(position) => {
                self.order.remove(position);
            }
            None => {}
        }
        self.order.push(time);
        let mut forgotten = Vec::new();
        while self.order.len() > 1 && self.frames.bytes() > HOLLOW_BYTES {
            let dropped = self.order.remove(0);
            self.known = self.known.wrapping_add(1);
            let bricks = self.frames.drop_frame(dropped);
            self.dropped.extend(
                bricks
                    .into_iter()
                    .map(|(level, index)| (dropped, level, index)),
            );
            forgotten.push(dropped);
        }
        forgotten
    }

    fn words(&self, time: u32, level: usize) -> Option<&[u64]> {
        self.frames.words(time, level)
    }

    fn contents(&self) -> Vec<(u32, usize, Vec<u64>)> {
        let mut contents = Vec::with_capacity(self.order.len());
        for time in &self.order {
            let mut held = self
                .frames
                .frames
                .iter()
                .filter(|((frame, _), _)| frame == time)
                .map(|((_, level), frame)| (*level, frame.words.clone()))
                .collect::<Vec<_>>();
            held.sort_unstable_by_key(|(level, _)| *level);
            contents.extend(held.into_iter().map(|(level, words)| (*time, level, words)));
        }
        contents
    }
}

pub(crate) struct Book {
    space: Space,
    slots: Vec<Slot>,
    frames: HashMap<(u32, usize), Frame>,
    hollow: Hollows,
    unavailable: Frames,
    classes: [BTreeSet<(usize, u32)>; 8],
    by_time: BTreeSet<(u32, u32)>,
    hand: (usize, u32),
    journal: Vec<Journaled>,
    journal_reset: bool,
    journaled: u64,
    hold_epoch: u32,
    evictions: u64,
    epoch: u64,
    now: u32,
    identity: HashMap<(u32, usize, usize), u32>,
    pins: Vec<(u32, usize)>,
}

impl Book {
    pub(crate) fn new(capacity: usize) -> Self {
        Self {
            space: Space::new(capacity),
            slots: vec![Slot::EMPTY; capacity],
            frames: HashMap::new(),
            hollow: Hollows::new(),
            unavailable: Frames::default(),
            classes: std::array::from_fn(|_| BTreeSet::new()),
            by_time: BTreeSet::new(),
            hand: (0, 0),
            journal: Vec::new(),
            journal_reset: false,
            journaled: 0,
            hold_epoch: 1,
            evictions: 0,
            epoch: 0,
            now: 0,
            identity: HashMap::new(),
            pins: Vec::new(),
        }
    }

    fn protected(&self, brick: ResidentBrick) -> bool {
        self.pins
            .iter()
            .any(|&(time, pin)| time == brick.time && brick.level >= pin)
    }

    pub(crate) fn protect(&mut self, pins: &[(u32, usize)]) {
        assert!(
            pins.iter().all(|&(_, level)| level < usize::MAX),
            "a residency pins the levels from a reachable one onwards"
        );
        let mut pins = pins.to_vec();
        pins.sort_unstable();
        pins.dedup();
        if pins == self.pins {
            return;
        }
        self.pins = pins;
        for class in &mut self.classes {
            class.clear();
        }
        for (slot, entry) in self.slots.iter().enumerate() {
            let Some(brick) = entry.brick else {
                continue;
            };
            self.classes[class_index(
                brick.time > self.now,
                entry.referenced,
                self.protected(brick),
            )]
            .insert((brick.level, slot as u32));
        }
    }

    fn push_journal(&mut self, time: u32, level: usize, index: usize, slot: Option<u32>) {
        self.journaled = self.journaled.wrapping_add(1);
        self.journal.push(Journaled {
            time,
            level,
            index,
            slot,
        });
    }

    fn drain_hollow_journal(&mut self) -> Vec<(u32, usize, usize)> {
        let dropped = self.hollow.take_dropped();
        for (time, level, index) in &dropped {
            self.push_journal(*time, *level, *index, None);
        }
        dropped
    }

    pub(crate) fn take_journal(&mut self) -> (Vec<Journaled>, bool) {
        (
            std::mem::take(&mut self.journal),
            std::mem::take(&mut self.journal_reset),
        )
    }

    pub(crate) fn journal_seq(&self) -> u64 {
        self.journaled
    }

    pub(crate) fn brick_of(&self, slot: u32) -> Option<ResidentBrick> {
        self.slots.get(slot as usize).and_then(|held| held.brick)
    }

    fn insert_class(&mut self, slot: u32, future: bool) {
        let held = self.slots[slot as usize];
        let brick = held.brick.expect("a classified slot holds a brick");
        self.classes[class_index(future, held.referenced, self.protected(brick))]
            .insert((brick.level, slot));
        self.by_time.insert((brick.time, slot));
    }

    fn remove_class(&mut self, slot: u32, future: bool) {
        let held = self.slots[slot as usize];
        let brick = held.brick.expect("a classified slot holds a brick");
        self.classes[class_index(future, held.referenced, self.protected(brick))]
            .remove(&(brick.level, slot));
        self.by_time.remove(&(brick.time, slot));
    }

    fn flip_future(&mut self, now: u32) {
        if now == self.now {
            return;
        }
        let old = self.now;
        let (lo, hi, from_future) = if now > old {
            (old, now, true)
        } else {
            (now, old, false)
        };
        let flipping = self
            .by_time
            .range((lo.saturating_add(1), 0)..=(hi, u32::MAX))
            .map(|&(_, slot)| slot)
            .collect::<Vec<_>>();
        for slot in flipping {
            let held = self.slots[slot as usize];
            let brick = held.brick.expect("a timed slot holds a brick");
            let pinned = self.protected(brick);
            self.classes[class_index(from_future, held.referenced, pinned)]
                .remove(&(brick.level, slot));
            self.classes[class_index(!from_future, held.referenced, pinned)]
                .insert((brick.level, slot));
        }
        self.now = now;
    }

    fn future_count(&self) -> usize {
        [false, true]
            .into_iter()
            .map(|referenced| {
                self.classes[class_index(true, referenced, false)].len()
                    + self.classes[class_index(true, referenced, true)].len()
            })
            .sum()
    }

    pub(crate) fn slots(&self) -> usize {
        self.slots.len()
    }

    pub(crate) fn slot(&self, time: u32, level: usize, index: usize) -> Option<u32> {
        self.identity.get(&(time, level, index)).copied()
    }

    pub(crate) fn evictions(&self) -> u64 {
        self.evictions
    }

    pub(crate) fn epoch(&self) -> u64 {
        self.epoch
    }

    pub(crate) fn occupied(&self) -> usize {
        self.space.free.abs_diff(self.slots.len())
    }

    pub(crate) fn times(&self) -> usize {
        let mut times = self.frames.keys().map(|frame| frame.0).collect::<Vec<_>>();
        times.sort_unstable();
        times.dedup();
        times.len()
    }

    pub(crate) fn affect(
        &mut self,
        level: usize,
        index: usize,
        held: &mut Vec<ResidentBrick>,
        released: &mut Vec<u32>,
    ) {
        held.clear();
        released.clear();
        for frame in self.frames.keys() {
            if frame.1 != level {
                continue;
            }
            if self.identity.contains_key(&(frame.0, level, index)) {
                held.push(ResidentBrick {
                    time: frame.0,
                    level,
                    index,
                });
            }
        }
        let remembered = self.hollow.order.clone();
        for time in remembered {
            if self.hollow.release(time, level, index) {
                self.epoch = self.epoch.wrapping_add(1);
                self.push_journal(time, level, index, None);
                released.push(time);
            }
        }
    }

    pub(crate) fn is_hollow(&self, time: u32, level: usize, index: usize) -> bool {
        self.hollow.holds(time, level, index)
    }

    pub(crate) fn assign_hollow(
        &mut self,
        time: u32,
        level: usize,
        index: usize,
    ) -> (Vec<u32>, Vec<(u32, usize, usize)>) {
        let cleared = self.unavailable.clear(time, level, index);
        let changed = !self.hollow.holds(time, level, index);
        let forgotten = self.hollow.assign(time, level, index);
        if changed || cleared {
            self.epoch = self.epoch.wrapping_add(1);
            self.push_journal(time, level, index, None);
        }
        let dropped = self.drain_hollow_journal();
        (forgotten, dropped)
    }

    pub(crate) fn is_unavailable(&self, time: u32, level: usize, index: usize) -> bool {
        self.unavailable.holds(time, level, index)
    }

    pub(crate) fn assign_unavailable(&mut self, time: u32, level: usize, index: usize) {
        if self.hollow.holds(time, level, index) {
            return;
        }
        if self.unavailable.set(time, level, index) {
            self.epoch = self.epoch.wrapping_add(1);
            self.push_journal(time, level, index, None);
        }
    }

    pub(crate) fn retry(&mut self, time: u32, level: usize, index: usize) {
        if self.unavailable.clear(time, level, index) {
            self.epoch = self.epoch.wrapping_add(1);
            self.push_journal(time, level, index, None);
        }
    }

    pub(crate) fn retry_time(&mut self, time: u32) {
        let bricks = self.unavailable.take_time(time);
        if bricks.is_empty() {
            return;
        }
        self.epoch = self.epoch.wrapping_add(1);
        for (level, index) in bricks {
            self.push_journal(time, level, index, None);
        }
    }

    pub(crate) fn retire(&mut self, reel: Reel, level: usize) {
        let dropped = self.unavailable.retain_journaled(|held, held_level| {
            reel.live(held) && (held != reel.current() || held_level == level)
        });
        for (time, level, index) in dropped {
            self.push_journal(time, level, index, None);
        }
    }

    pub(crate) fn remember(&mut self, time: u32) -> Vec<u32> {
        let forgotten = self.hollow.remember(time);
        if !forgotten.is_empty() {
            self.epoch = self.epoch.wrapping_add(1);
        }
        self.drain_hollow_journal();
        forgotten
    }

    pub(crate) fn reset(&mut self) {
        let capacity = self.slots.len();
        self.epoch = self.epoch.wrapping_add(1);
        self.space.restore(capacity);
        self.slots.fill(Slot::EMPTY);
        self.frames.clear();
        self.hollow.clear();
        self.unavailable.reset();
        self.classes = std::array::from_fn(|_| BTreeSet::new());
        self.by_time.clear();
        self.hand = (0, 0);
        self.journal.clear();
        self.journal_reset = true;
        self.hold_epoch = 1;
        self.identity.clear();
        self.pins.clear();
    }

    pub(crate) fn hollow_words(&self) -> Vec<(u32, usize, Vec<u64>)> {
        self.hollow.contents()
    }

    pub(crate) fn hollow_known(&self) -> u64 {
        self.hollow.known
    }

    pub(crate) fn hollow_digest(&self) -> u64 {
        self.hollow.digest()
    }

    pub(crate) fn hollow_digest_at(&self, time: u32) -> u64 {
        self.hollow.digest_at(Some(time))
    }

    pub(crate) fn hollow_holds_time(&self, time: u32) -> bool {
        self.hollow
            .frames
            .frames
            .keys()
            .any(|(held, _)| *held == time)
    }

    pub(crate) fn unavailable_words(&self) -> Vec<(u32, usize, Vec<u64>)> {
        self.unavailable.contents()
    }

    pub(crate) fn survivors(
        &self,
        capacity: usize,
        first_level: usize,
    ) -> Vec<(ResidentBrick, u32)> {
        let mut carried = self
            .identity
            .iter()
            .filter(|((_, level, _), slot)| *level >= first_level && (**slot as usize) < capacity)
            .map(|((time, level, index), slot)| {
                (
                    ResidentBrick {
                        time: *time,
                        level: *level,
                        index: *index,
                    },
                    *slot,
                )
            })
            .collect::<Vec<_>>();
        carried.sort_unstable_by_key(|(brick, slot)| (brick.time, brick.level, *slot));
        carried
    }

    pub(crate) fn adopt(&mut self, carried: &[(ResidentBrick, u32)]) {
        for (brick, slot) in carried {
            assert!(
                (*slot as usize) < self.slots.len(),
                "an adopted brick slot lies inside the atlas"
            );
            self.space.occupy(*slot);
            self.link(*slot, *brick, false);
            self.epoch = self.epoch.wrapping_add(1);
        }
    }

    pub(crate) fn restore_hollow(&mut self, words: Vec<(u32, usize, Vec<u64>)>) {
        for (time, level, bits) in words {
            let frame = self.hollow.frames.frames.entry((time, level)).or_default();
            if frame.words.len() < bits.len() {
                frame.words.resize(bits.len(), 0);
            }
            for (held, other) in frame.words.iter_mut().zip(bits) {
                *held |= other;
            }
            frame.count = frame
                .words
                .iter()
                .map(|word| word.count_ones() as usize)
                .sum();
            self.hollow.known = self.hollow.known.wrapping_add(1);
            for index in bricks_of(frame) {
                self.push_journal(time, level, index, None);
            }
            self.hollow.remember(time);
            self.drain_hollow_journal();
        }
    }

    pub(crate) fn restore_unavailable(&mut self, words: Vec<(u32, usize, Vec<u64>)>) {
        for (time, level, bits) in words {
            let frame = self.unavailable.frames.entry((time, level)).or_default();
            if frame.words.len() < bits.len() {
                frame.words.resize(bits.len(), 0);
            }
            for (held, other) in frame.words.iter_mut().zip(bits) {
                *held |= other;
            }
            frame.count = frame
                .words
                .iter()
                .map(|word| word.count_ones() as usize)
                .sum();
            for index in bricks_of(frame) {
                self.push_journal(time, level, index, None);
            }
        }
    }

    pub(crate) fn level_residents(&self, level: usize, out: &mut Vec<Resident>) {
        out.clear();
        for ((time, frame_level), frame) in &self.frames {
            if *frame_level != level {
                continue;
            }
            let mut cursor = frame.head;
            while cursor != ABSENT {
                let slot = &self.slots[cursor as usize];
                out.push(Resident {
                    time: *time,
                    index: slot.brick.expect("a framed slot holds a brick").index,
                    slot: Some(cursor),
                });
                cursor = slot.next;
            }
            if let Some(words) = self.hollow.words(*time, level) {
                for (position, word) in words.iter().enumerate() {
                    let mut bits = *word;
                    while bits != 0 {
                        let bit = bits.trailing_zeros() as usize;
                        out.push(Resident {
                            time: *time,
                            index: position * u64::BITS as usize + bit,
                            slot: None,
                        });
                        bits &= bits - 1;
                    }
                }
            }
        }
    }

    pub(crate) fn standing(&self, time: u32, level: usize, index: usize) -> Standing {
        match self.identity.get(&(time, level, index)).copied() {
            Some(slot) => Standing::Data(slot),
            None => match self.hollow.holds(time, level, index) {
                true => Standing::Hollow,
                false => Standing::Absent,
            },
        }
    }

    pub(crate) fn pin_slot(&mut self, slot: u32) {
        let entry = self.slots[slot as usize];
        if entry.referenced {
            return;
        }
        let brick = entry.brick.expect("a pinned slot holds a brick");
        let future = brick.time > self.now;
        let pinned = self.protected(brick);
        self.classes[class_index(future, false, pinned)].remove(&(brick.level, slot));
        self.slots[slot as usize].referenced = true;
        self.classes[class_index(future, true, pinned)].insert((brick.level, slot));
    }

    fn held(&self, slot: u32) -> bool {
        self.slots[slot as usize].hold_epoch == self.hold_epoch
    }

    pub(crate) fn advance_holds(&mut self) {
        self.hold_epoch = self.hold_epoch.wrapping_add(1);
        if self.hold_epoch == 0 {
            self.hold_epoch = 1;
            for slot in &mut self.slots {
                slot.hold_epoch = 0;
            }
        }
    }

    pub(crate) fn reserve(
        &mut self,
        now: u32,
        count: usize,
        evicted: &mut Vec<ResidentBrick>,
    ) -> Vec<u32> {
        self.flip_future(now);
        let mut ahead = Some(self.future_count());
        let mut slots = Vec::with_capacity(count);
        while slots.len() < count {
            if let Some(slot) = self.space.take() {
                slots.push(slot);
                continue;
            }
            let future = *ahead.get_or_insert_with(|| self.future_count());
            let Some(victim) = self.victim(future > 0) else {
                break;
            };
            if let Some(brick) = self.detach(victim) {
                if brick.time > now {
                    ahead = Some(future.saturating_sub(1));
                }
                evicted.push(brick);
            }
            slots.push(victim);
        }
        slots
    }

    fn detach(&mut self, slot: u32) -> Option<ResidentBrick> {
        let held = self.slots[slot as usize];
        let brick = held.brick?;
        self.remove_class(slot, brick.time > self.now);
        self.push_journal(brick.time, brick.level, brick.index, Some(slot));
        let Self {
            slots,
            frames,
            identity,
            ..
        } = self;
        self.evictions += 1;
        self.epoch = self.epoch.wrapping_add(1);
        let key = (brick.time, brick.level);
        let (previous, next) = (held.previous, held.next);
        slots[slot as usize] = Slot::EMPTY;
        identity.remove(&(brick.time, brick.level, brick.index));
        if let Some(frame) = frames.get_mut(&key) {
            if previous == ABSENT {
                frame.head = next;
            } else {
                slots[previous as usize].next = next;
            }
            if next == ABSENT {
                frame.tail = previous;
            } else {
                slots[next as usize].previous = previous;
            }
            if frame.head == ABSENT {
                frames.remove(&key);
            }
        }
        Some(brick)
    }

    fn victim(&mut self, ahead: bool) -> Option<u32> {
        if ahead && let Some(slot) = self.victim_in(true) {
            return Some(slot);
        }
        self.victim_in(false)
    }

    fn victim_in(&mut self, future: bool) -> Option<u32> {
        if let Some(slot) = self.candidate(class_index(future, false, false)) {
            return Some(slot);
        }
        self.clear_referenced(future, false);
        if let Some(slot) = self.candidate(class_index(future, false, false)) {
            return Some(slot);
        }
        if let Some(slot) = self.candidate(class_index(future, false, true)) {
            return Some(slot);
        }
        self.clear_referenced(future, true);
        self.candidate(class_index(future, false, true))
    }

    fn candidate(&mut self, class: usize) -> Option<u32> {
        let hand = self.hand;
        let found = self.classes[class]
            .range(hand..)
            .chain(self.classes[class].range(..hand))
            .copied()
            .find(|&(_, slot)| !self.held(slot));
        let (level, slot) = found?;
        self.classes[class].remove(&(level, slot));
        self.hand = (level, slot);
        Some(slot)
    }

    fn clear_referenced(&mut self, future: bool, pinned: bool) {
        let source = class_index(future, true, pinned);
        let target = class_index(future, false, pinned);
        let cleared = self.classes[source].iter().copied().collect::<Vec<_>>();
        self.classes[source].clear();
        for (level, slot) in cleared {
            self.slots[slot as usize].referenced = false;
            self.classes[target].insert((level, slot));
        }
    }

    pub(crate) fn assign(&mut self, slot: u32, brick: ResidentBrick, hold: bool) {
        assert!(
            self.slots[slot as usize].brick.is_none(),
            "an allocated brick slot is vacant"
        );
        self.hollow.release(brick.time, brick.level, brick.index);
        self.unavailable.clear(brick.time, brick.level, brick.index);
        self.link(slot, brick, hold);
        self.epoch = self.epoch.wrapping_add(1);
    }

    fn link(&mut self, slot: u32, brick: ResidentBrick, hold: bool) {
        {
            let Self {
                slots,
                frames,
                identity,
                hold_epoch,
                ..
            } = self;
            let orphan = identity.insert((brick.time, brick.level, brick.index), slot);
            assert!(
                orphan.is_none(),
                "a resident brick identity names at most one slot"
            );
            let frame = frames.entry((brick.time, brick.level)).or_insert(Frame {
                head: ABSENT,
                tail: ABSENT,
            });
            let tail = frame.tail;
            slots[slot as usize].previous = tail;
            slots[slot as usize].next = ABSENT;
            slots[slot as usize].brick = Some(brick);
            slots[slot as usize].referenced = true;
            if tail == ABSENT {
                frame.head = slot;
            } else {
                slots[tail as usize].next = slot;
            }
            frame.tail = slot;
            slots[slot as usize].hold_epoch = if hold { *hold_epoch } else { 0 };
        }
        self.insert_class(slot, brick.time > self.now);
        self.push_journal(brick.time, brick.level, brick.index, Some(slot));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn brick(time: u32, level: usize, index: usize) -> ResidentBrick {
        ResidentBrick { time, level, index }
    }

    fn fill(book: &mut Book, time: u32, level: usize, count: usize, hold: bool) {
        let mut evicted = Vec::new();
        let slots = book.reserve(time, count, &mut evicted);
        assert_eq!(
            slots.len(),
            count,
            "an empty book grants every requested slot"
        );
        for (index, slot) in slots.iter().enumerate() {
            book.assign(*slot, brick(time, level, index), hold);
        }
    }

    fn advance(book: &mut Book) {
        book.advance_holds();
    }

    fn stream(book: &mut Book, time: u32, level: usize, count: usize) -> Vec<ResidentBrick> {
        advance(book);
        let mut evicted = Vec::new();
        let slots = book.reserve(time, count, &mut evicted);
        assert_eq!(
            slots.len(),
            count,
            "the book never starves a streaming reservation"
        );
        for (index, slot) in slots.iter().enumerate() {
            book.assign(*slot, brick(time, level, index), false);
        }
        evicted
    }

    #[test]
    fn time_series_streaming_never_starves() {
        let mut book = Book::new(8);
        fill(&mut book, 0, 3, 4, false);
        fill(&mut book, 0, 0, 4, false);
        book.protect(&[(0, 3)]);
        for time in 1..=12u32 {
            book.protect(&[(time, 3)]);
            stream(&mut book, time, 3, 4);
            assert_eq!(book.occupied(), 8);
        }
        assert!(
            book.times() <= 2,
            "dead time bricks drain out of the book as playback advances"
        );
    }

    #[test]
    fn reserve_always_grants_under_full_pin_pressure() {
        let mut book = Book::new(8);
        fill(&mut book, 0, 3, 8, false);
        book.protect(&[(0, 3)]);
        advance(&mut book);
        let mut evicted = Vec::new();
        let slots = book.reserve(0, 8, &mut evicted);
        assert_eq!(
            slots.len(),
            8,
            "a fully pinned book never starves a reservation"
        );
    }

    #[test]
    fn live_time_pinned_bricks_survive_unpinned_pressure() {
        let mut book = Book::new(8);
        fill(&mut book, 0, 3, 4, false);
        fill(&mut book, 0, 0, 4, false);
        assert_eq!(book.occupied(), 8);
        book.protect(&[(0, 3)]);
        advance(&mut book);
        let mut evicted = Vec::new();
        let slots = book.reserve(0, 2, &mut evicted);
        assert_eq!(slots.len(), 2);
        assert!(
            evicted.iter().all(|brick| brick.level == 0),
            "unpinned bricks are the first victims"
        );
    }

    #[test]
    fn victim_falls_back_into_pinned_classes_instead_of_starving() {
        let mut book = Book::new(4);
        fill(&mut book, 0, 3, 4, false);
        book.protect(&[(0, 3)]);
        advance(&mut book);
        let mut evicted = Vec::new();
        let slots = book.reserve(0, 2, &mut evicted);
        assert_eq!(
            slots.len(),
            2,
            "a fully pinned book still grants slots rather than starving"
        );
        assert_eq!(evicted.len(), 2);
        assert!(
            evicted.iter().all(|brick| brick.level == 3),
            "the last-resort victims are the pinned bricks themselves"
        );
    }

    #[test]
    fn protection_is_scoped_per_time_and_level() {
        let mut book = Book::new(8);
        fill(&mut book, 0, 4, 4, false);
        fill(&mut book, 1, 4, 4, false);
        book.protect(&[(0, 4)]);
        advance(&mut book);
        let mut evicted = Vec::new();
        let slots = book.reserve(0, 4, &mut evicted);
        assert_eq!(slots.len(), 4);
        assert!(
            evicted.iter().all(|brick| brick.time == 1),
            "the unprotected time is evicted before the protected one"
        );
    }

    #[test]
    fn protect_reattributes_existing_residents() {
        let mut book = Book::new(8);
        fill(&mut book, 0, 4, 8, false);
        book.protect(&[(0, 4)]);
        advance(&mut book);
        let mut evicted = Vec::new();
        let slots = book.reserve(0, 2, &mut evicted);
        assert_eq!(
            slots.len(),
            2,
            "protected bricks yield only as a last resort"
        );
        book.protect(&[]);
        advance(&mut book);
        advance(&mut book);
        let mut evicted = Vec::new();
        let slots = book.reserve(0, 2, &mut evicted);
        assert_eq!(slots.len(), 2);
    }

    #[test]
    fn hold_epoch_shields_fresh_bricks_for_one_cycle() {
        let mut book = Book::new(2);
        fill(&mut book, 0, 0, 2, true);
        let mut evicted = Vec::new();
        let slots = book.reserve(0, 1, &mut evicted);
        assert!(
            slots.is_empty(),
            "bricks held this cycle cannot be evicted in the same cycle"
        );
    }

    #[test]
    fn identity_is_removed_with_the_evicted_brick() {
        let mut book = Book::new(2);
        fill(&mut book, 0, 0, 2, false);
        advance(&mut book);
        let mut evicted = Vec::new();
        let slots = book.reserve(0, 1, &mut evicted);
        assert_eq!(slots.len(), 1);
        assert_eq!(evicted.len(), 1);
        let gone = evicted[0];
        assert_eq!(book.slot(gone.time, gone.level, gone.index), None);
    }

    #[test]
    fn a_new_hollow_brick_advances_knowledge_and_the_digest() {
        let mut book = Book::new(4);
        let known = book.hollow_known();
        let digest = book.hollow_digest();
        book.assign_hollow(0, 0, 7);
        assert_ne!(
            book.hollow_known(),
            known,
            "learning a hollow brick is new knowledge"
        );
        assert_ne!(
            book.hollow_digest(),
            digest,
            "the digest names the learned brick"
        );
        let known = book.hollow_known();
        let digest = book.hollow_digest();
        book.assign_hollow(0, 0, 7);
        assert_eq!(
            book.hollow_known(),
            known,
            "remembering the same hollow brick teaches nothing"
        );
        assert_eq!(book.hollow_digest(), digest);
        let at_time = book.hollow_digest_at(0);
        book.assign_hollow(1, 0, 7);
        assert_eq!(
            book.hollow_digest_at(0),
            at_time,
            "another frame's hollow bricks do not rewrite this frame's digest"
        );
        assert_ne!(book.hollow_digest_at(1), at_time);
        assert!(book.hollow_holds_time(0), "the learned frame is held");
        assert!(
            book.hollow_holds_time(1),
            "the second learned frame is held"
        );
        assert!(
            !book.hollow_holds_time(2),
            "a frame the ledger never learned is not held"
        );
        assert_eq!(
            book.hollow_digest_at(2),
            book.hollow_digest_at(3),
            "every unseen frame carries the same empty digest"
        );
    }
}
