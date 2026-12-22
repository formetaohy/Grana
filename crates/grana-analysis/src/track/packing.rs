use std::collections::BTreeMap;

use grana_base::sync::Cancel;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Entry {
    pub(super) slots: [u32; 4],
    pub(super) count: u8,
    pub(super) weight: f64,
}

const SEARCH_LIMIT: usize = 1 << 15;
const IMPROVE_ROUNDS: usize = 64;

pub(super) struct Incidence {
    incidents: Vec<Vec<u32>>,
}

impl Incidence {
    pub(super) fn new(entries: &[Entry], slot_count: usize) -> Self {
        let mut incidents = vec![Vec::new(); slot_count];
        for (index, entry) in entries.iter().enumerate() {
            if entry.weight <= 0.0 {
                continue;
            }
            for slot in &entry.slots[..entry.count as usize] {
                incidents[*slot as usize].push(index as u32);
            }
        }
        Self { incidents }
    }

    fn pack(
        &self,
        entries: &[Entry],
        members: &[usize],
        slot_count: usize,
        cancel: &Cancel,
    ) -> Option<Vec<usize>> {
        if members.is_empty() || slot_count == 0 {
            return Some(Vec::new());
        }
        solve(entries, &self.incidents, members, slot_count, cancel)
    }
}

pub(super) fn pack(entries: &[Entry], slot_count: usize, cancel: &Cancel) -> Option<Vec<usize>> {
    if entries.is_empty() || slot_count == 0 {
        return Some(Vec::new());
    }
    let incidence = Incidence::new(entries, slot_count);
    let mut chosen = Vec::new();
    for group in components(entries, slot_count) {
        if cancel.cancelled() {
            return None;
        }
        chosen.extend(incidence.pack(entries, &group, slot_count, cancel)?);
    }
    chosen.sort_unstable();
    Some(chosen)
}

fn components(entries: &[Entry], slot_count: usize) -> Vec<Vec<usize>> {
    if entries.is_empty() || slot_count == 0 {
        return Vec::new();
    }
    let mut roots = (0..slot_count).collect::<Vec<usize>>();
    for entry in entries {
        let root = find(&mut roots, entry.slots[0] as usize);
        for slot in &entry.slots[1..entry.count as usize] {
            let other = find(&mut roots, *slot as usize);
            if other != root {
                roots[other] = root;
            }
        }
    }
    let mut groups = BTreeMap::<usize, Vec<usize>>::new();
    for (index, entry) in entries.iter().enumerate() {
        let root = find(&mut roots, entry.slots[0] as usize);
        groups.entry(root).or_default().push(index);
    }
    groups.into_values().collect()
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

fn solve(
    entries: &[Entry],
    incidents: &[Vec<u32>],
    members: &[usize],
    slot_count: usize,
    cancel: &Cancel,
) -> Option<Vec<usize>> {
    let mut slots = members
        .iter()
        .filter(|index| entries[**index].weight > 0.0)
        .flat_map(|index| entries[*index].slots[..entries[*index].count as usize].iter())
        .map(|slot| *slot as usize)
        .collect::<Vec<_>>();
    slots.sort_unstable();
    slots.dedup();
    if slots.is_empty() {
        return Some(Vec::new());
    }
    let mut search = Search {
        entries,
        incidents,
        slots: &slots,
        used: vec![false; slot_count],
        blocked: vec![false; entries.len()],
        taken: Vec::new(),
        best: Vec::new(),
        best_score: 0.0,
        steps: 0,
        exhausted: false,
        cancelled: false,
        cancel,
    };
    search.run(0, 0.0);
    if search.cancelled {
        return None;
    }
    if search.exhausted {
        let greedy = greedy(entries, members, slot_count, cancel)?;
        if greedy.1 > search.best_score {
            return Some(greedy.0);
        }
    }
    Some(search.best)
}

fn greedy(
    entries: &[Entry],
    members: &[usize],
    slot_count: usize,
    cancel: &Cancel,
) -> Option<(Vec<usize>, f64)> {
    let mut order = members.to_vec();
    order.retain(|index| entries[*index].weight > 0.0);
    order.sort_unstable_by(|left, right| {
        entries[*right]
            .weight
            .total_cmp(&entries[*left].weight)
            .then(left.cmp(right))
    });
    let mut owner = vec![u32::MAX; slot_count];
    let mut position = vec![usize::MAX; entries.len()];
    let mut selected = Vec::<usize>::new();
    let insert =
        |index: usize, selected: &mut Vec<usize>, position: &mut [usize], owner: &mut [u32]| {
            let entry = entries[index];
            position[index] = selected.len();
            selected.push(index);
            for slot in &entry.slots[..entry.count as usize] {
                owner[*slot as usize] = index as u32;
            }
        };
    let remove =
        |index: usize, selected: &mut Vec<usize>, position: &mut [usize], owner: &mut [u32]| {
            let entry = entries[index];
            let at = position[index];
            let last = selected.pop().expect("a selected entry is listed");
            if at < selected.len() {
                selected[at] = last;
                position[last] = at;
            }
            position[index] = usize::MAX;
            for slot in &entry.slots[..entry.count as usize] {
                owner[*slot as usize] = u32::MAX;
            }
        };
    for &index in &order {
        if cancel.cancelled() {
            return None;
        }
        let entry = entries[index];
        let free = entry.slots[..entry.count as usize]
            .iter()
            .all(|slot| owner[*slot as usize] == u32::MAX);
        if free {
            insert(index, &mut selected, &mut position, &mut owner);
        }
    }
    for _ in 0..IMPROVE_ROUNDS {
        if cancel.cancelled() {
            return None;
        }
        let mut improved = false;
        for &index in &order {
            if position[index] != usize::MAX {
                continue;
            }
            let entry = entries[index];
            let mut conflicts = [0usize; 4];
            let mut count = 0usize;
            for slot in &entry.slots[..entry.count as usize] {
                let held = owner[*slot as usize];
                if held != u32::MAX {
                    let held = held as usize;
                    if !conflicts[..count].contains(&held) {
                        conflicts[count] = held;
                        count += 1;
                    }
                }
            }
            let lost = conflicts[..count]
                .iter()
                .map(|conflict| entries[*conflict].weight)
                .sum::<f64>();
            if entry.weight > lost + 1.0e-12 {
                for conflict in conflicts[..count].iter().copied() {
                    remove(conflict, &mut selected, &mut position, &mut owner);
                }
                insert(index, &mut selected, &mut position, &mut owner);
                improved = true;
            }
        }
        if !improved {
            break;
        }
    }
    let score = selected.iter().map(|index| entries[*index].weight).sum();
    Some((selected, score))
}

struct Search<'a> {
    entries: &'a [Entry],
    incidents: &'a [Vec<u32>],
    slots: &'a [usize],
    used: Vec<bool>,
    blocked: Vec<bool>,
    taken: Vec<usize>,
    best: Vec<usize>,
    best_score: f64,
    steps: usize,
    exhausted: bool,
    cancelled: bool,
    cancel: &'a Cancel,
}

struct Frame {
    cursor: usize,
    score: f64,
    entered: bool,
    unmarked: bool,
    position: usize,
    incident: Vec<u32>,
    marked: Vec<usize>,
    next: usize,
    held: Option<usize>,
}

impl Frame {
    fn enter(cursor: usize, score: f64) -> Self {
        Self {
            cursor,
            score,
            entered: false,
            unmarked: false,
            position: 0,
            incident: Vec::new(),
            marked: Vec::new(),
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

impl Search<'_> {
    fn run(&mut self, cursor: usize, score: f64) {
        let mut stack = vec![Frame::enter(cursor, score)];
        while !stack.is_empty() {
            let act = {
                let frame = stack.last_mut().expect("a search stack holds a frame");
                if !frame.entered {
                    frame.entered = true;
                    if self.exhausted || self.cancelled {
                        Act::Halt
                    } else {
                        self.steps += 1;
                        if self.steps.is_multiple_of(1024) && self.cancel.cancelled() {
                            self.cancelled = true;
                            Act::Halt
                        } else if self.steps > SEARCH_LIMIT {
                            self.exhausted = true;
                            Act::Halt
                        } else {
                            if frame.score > self.best_score {
                                self.best_score = frame.score;
                                self.best = self.taken.clone();
                            }
                            let mut position = frame.cursor;
                            while position < self.slots.len() && self.used[self.slots[position]] {
                                position += 1;
                            }
                            if position == self.slots.len() {
                                Act::Pop
                            } else {
                                frame.position = position;
                                frame.incident = self.incidents[self.slots[position]].clone();
                                let incident = frame.incident.clone();
                                for index in &incident {
                                    let index = *index as usize;
                                    if !self.blocked[index] {
                                        self.blocked[index] = true;
                                        frame.marked.push(index);
                                    }
                                }
                                Act::Push(Frame::enter(position + 1, frame.score))
                            }
                        }
                    }
                } else if let Some(index) = frame.held.take() {
                    self.taken.pop();
                    let entry = self.entries[index];
                    for slot in &entry.slots[..entry.count as usize] {
                        self.used[*slot as usize] = false;
                    }
                    Act::Stay
                } else if !frame.unmarked {
                    frame.unmarked = true;
                    let marked = std::mem::take(&mut frame.marked);
                    for index in marked {
                        self.blocked[index] = false;
                    }
                    Act::Stay
                } else if frame.next < frame.incident.len() {
                    let index = frame.incident[frame.next] as usize;
                    frame.next += 1;
                    if self.blocked[index] {
                        Act::Stay
                    } else {
                        let entry = self.entries[index];
                        let count = entry.count as usize;
                        if entry.slots[..count]
                            .iter()
                            .any(|slot| self.used[*slot as usize])
                        {
                            Act::Stay
                        } else {
                            for slot in &entry.slots[..count] {
                                self.used[*slot as usize] = true;
                            }
                            self.taken.push(index);
                            frame.held = Some(index);
                            Act::Push(Frame::enter(frame.position + 1, frame.score + entry.weight))
                        }
                    }
                } else {
                    Act::Pop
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
