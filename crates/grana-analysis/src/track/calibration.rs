use std::collections::BTreeMap;

use grana_base::sync::Cancel;

use super::packing;

const SCORE_GAIN: f64 = 6.0;
const SCORE_PRIOR: f64 = 0.5;
const DIVISION_PRIOR: f64 = 0.8;
const MISSING_COST: f64 = 1.5;
const SPURIOUS_COST: f64 = 1.0;
const ENUMERATION_LIMIT: usize = 1 << 15;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Family {
    Link,
    Divide,
    Merge,
}

impl Family {
    fn offset(self) -> f64 {
        match self {
            Self::Link | Self::Merge => 0.0,
            Self::Divide => DIVISION_PRIOR,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Choice {
    Link {
        source: usize,
        target: usize,
    },
    Divide {
        source: usize,
        first: usize,
        second: usize,
    },
    Merge {
        first: usize,
        second: usize,
        target: usize,
    },
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Hypothesis {
    pub(super) choice: Choice,
    pub(super) slots: [u32; 4],
    pub(super) count: u8,
    pub(super) edges: u8,
    pub(super) family: Family,
    pub(super) score: f64,
    pub(super) gap: f64,
}

impl Hypothesis {
    pub(super) fn link(source: usize, target: usize, score: f64, gap: f64) -> Self {
        Self {
            choice: Choice::Link { source, target },
            slots: [slot_out(source), slot_in(target), 0, 0],
            count: 2,
            edges: 1,
            family: Family::Link,
            score,
            gap,
        }
    }

    pub(super) fn divide(source: usize, first: usize, second: usize, score: f64) -> Self {
        Self {
            choice: Choice::Divide {
                source,
                first,
                second,
            },
            slots: [
                slot_out(source),
                slot_in(first),
                slot_in(second),
                slot_event(source),
            ],
            count: 4,
            edges: 2,
            family: Family::Divide,
            score,
            gap: 0.0,
        }
    }

    pub(super) fn merge(first: usize, second: usize, target: usize, score: f64) -> Self {
        Self {
            choice: Choice::Merge {
                first,
                second,
                target,
            },
            slots: [
                slot_out(first),
                slot_out(second),
                slot_in(target),
                slot_event(target),
            ],
            count: 4,
            edges: 2,
            family: Family::Merge,
            score,
            gap: 0.0,
        }
    }

    fn members(&self) -> &[u32] {
        &self.slots[..self.count as usize]
    }
}

fn slot_in(node: usize) -> u32 {
    u32::try_from(node * 3).expect("a tracking detection fits the slot index")
}

fn slot_out(node: usize) -> u32 {
    u32::try_from(node * 3 + 1).expect("a tracking detection fits the slot index")
}

fn slot_event(node: usize) -> u32 {
    u32::try_from(node * 3 + 2).expect("a tracking detection fits the slot index")
}

fn log_odds(hypothesis: &Hypothesis) -> f64 {
    SCORE_GAIN * hypothesis.score - SCORE_PRIOR + hypothesis.family.offset() + hypothesis.gap
}

fn selection(hypothesis: &Hypothesis) -> f64 {
    let odds = log_odds(hypothesis) + (MISSING_COST / SPURIOUS_COST).ln();
    match hypothesis.family {
        Family::Link => odds,
        Family::Divide | Family::Merge => f64::from(hypothesis.edges) * odds,
    }
}

pub(super) fn resolve(
    hypotheses: &[Hypothesis],
    slot_count: usize,
    cancel: &Cancel,
) -> Option<Vec<(usize, f64)>> {
    let mut probability = vec![0.0; hypotheses.len()];
    let mut roots = (0..slot_count).collect::<Vec<usize>>();
    for hypothesis in hypotheses {
        let first = find(&mut roots, hypothesis.slots[0] as usize);
        for &slot in hypothesis.members().iter().skip(1) {
            let other = find(&mut roots, slot as usize);
            if other != first {
                roots[other] = first;
            }
        }
    }
    let mut groups = BTreeMap::<usize, Vec<usize>>::new();
    for (index, hypothesis) in hypotheses.iter().enumerate() {
        let root = find(&mut roots, hypothesis.slots[0] as usize);
        groups.entry(root).or_default().push(index);
    }
    for group in groups.values() {
        if cancel.cancelled() {
            return None;
        }
        marginals(hypotheses, group, &mut probability);
    }
    let entries = hypotheses
        .iter()
        .map(|hypothesis| packing::Entry {
            slots: hypothesis.slots,
            count: hypothesis.count,
            weight: selection(hypothesis),
        })
        .collect::<Vec<_>>();
    let chosen = packing::pack(&entries, slot_count, cancel)?;
    Some(
        chosen
            .into_iter()
            .map(|index| (index, probability[index].clamp(1.0e-9, 1.0)))
            .collect(),
    )
}

fn marginals(hypotheses: &[Hypothesis], group: &[usize], probability: &mut [f64]) {
    let mut slot_ids = BTreeMap::<u32, u32>::new();
    let mut local = Vec::with_capacity(group.len());
    for &index in group {
        let hypothesis = hypotheses[index];
        let mut slots = [0u32; 4];
        for slot in 0..hypothesis.count as usize {
            let next = slot_ids.len() as u32;
            let mapped = *slot_ids.entry(hypothesis.slots[slot]).or_insert(next);
            slots[slot] = mapped;
        }
        local.push(Hypothesis {
            slots,
            ..hypothesis
        });
    }
    let node_count = slot_ids.len();
    let mut incidents = vec![Vec::<u32>::new(); node_count];
    for (position, hypothesis) in local.iter().enumerate() {
        for &slot in hypothesis.members() {
            incidents[slot as usize].push(position as u32);
        }
    }
    let mut enumeration = Enumeration {
        hypotheses: &local,
        incidents: &incidents,
        used: vec![false; node_count],
        taken: Vec::new(),
        mass: vec![0.0; local.len()],
        total: 0.0,
        steps: 0,
        exhausted: false,
    };
    enumeration.run(0, 1.0);
    if enumeration.exhausted || !enumeration.total.is_finite() || enumeration.total <= 0.0 {
        for (position, &index) in group.iter().enumerate() {
            probability[index] = mean_field(&local[position]);
        }
        return;
    }
    for (position, &index) in group.iter().enumerate() {
        probability[index] = enumeration.mass[position] / enumeration.total;
    }
}

fn mean_field(hypothesis: &Hypothesis) -> f64 {
    1.0 / (1.0 + (-log_odds(hypothesis)).exp())
}

fn find(roots: &mut [usize], index: usize) -> usize {
    let mut root = index;
    while roots[root] != root {
        root = roots[root];
    }
    let mut walk = index;
    while roots[walk] != walk {
        let next = roots[walk];
        roots[walk] = root;
        walk = next;
    }
    root
}

struct Enumeration<'a> {
    hypotheses: &'a [Hypothesis],
    incidents: &'a [Vec<u32>],
    used: Vec<bool>,
    taken: Vec<usize>,
    mass: Vec<f64>,
    total: f64,
    steps: usize,
    exhausted: bool,
}

struct Frame {
    cursor: usize,
    weight: f64,
    entered: bool,
    position: usize,
    next: usize,
    held: Option<usize>,
}

impl Frame {
    fn enter(cursor: usize, weight: f64) -> Self {
        Self {
            cursor,
            weight,
            entered: false,
            position: 0,
            next: 0,
            held: None,
        }
    }
}

enum Act {
    Push(Frame),
    Pop,
    Halt,
    Stay,
}

impl Enumeration<'_> {
    fn run(&mut self, cursor: usize, weight: f64) {
        let mut stack = vec![Frame::enter(cursor, weight)];
        while !stack.is_empty() {
            let act = {
                let frame = stack
                    .last_mut()
                    .expect("an enumeration stack holds a frame");
                if !frame.entered {
                    frame.entered = true;
                    if self.exhausted {
                        Act::Halt
                    } else {
                        self.steps += 1;
                        if self.steps > ENUMERATION_LIMIT {
                            self.exhausted = true;
                            Act::Halt
                        } else {
                            let mut position = frame.cursor;
                            while position < self.used.len() && self.used[position] {
                                position += 1;
                            }
                            if position == self.used.len() {
                                self.total += frame.weight;
                                for &held in &self.taken {
                                    self.mass[held] += frame.weight;
                                }
                                Act::Pop
                            } else {
                                frame.position = position;
                                Act::Push(Frame::enter(position + 1, frame.weight))
                            }
                        }
                    }
                } else if let Some(position) = frame.held.take() {
                    self.taken.pop();
                    let hypothesis = self.hypotheses[position];
                    for &slot in hypothesis.members() {
                        self.used[slot as usize] = false;
                    }
                    Act::Stay
                } else {
                    let node = frame.position;
                    if frame.next < self.incidents[node].len() {
                        let position = self.incidents[node][frame.next] as usize;
                        frame.next += 1;
                        let hypothesis = self.hypotheses[position];
                        if hypothesis
                            .members()
                            .iter()
                            .any(|slot| self.used[*slot as usize])
                        {
                            Act::Stay
                        } else {
                            for &slot in hypothesis.members() {
                                self.used[slot as usize] = true;
                            }
                            self.taken.push(position);
                            frame.held = Some(position);
                            let weight = frame.weight * log_odds(&hypothesis).exp();
                            Act::Push(Frame::enter(frame.position + 1, weight))
                        }
                    } else {
                        Act::Pop
                    }
                }
            };
            match act {
                Act::Push(child) => stack.push(child),
                Act::Pop => {
                    stack.pop();
                }
                Act::Halt => return,
                Act::Stay => {}
            }
        }
    }
}
