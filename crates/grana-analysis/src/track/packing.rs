use eo_mcf::{Problem, solve};
use grana_base::sync::Cancel;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Entry {
    pub(super) slots: [u32; 4],
    pub(super) count: u8,
    pub(super) weight: f64,
}

const WEIGHT_SCALE: f64 = 100_000.0;

pub(super) fn pack(entries: &[Entry], slot_count: usize, cancel: &Cancel) -> Option<Vec<usize>> {
    if entries.is_empty() || slot_count == 0 {
        return Some(Vec::new());
    }
    let weights = entries
        .iter()
        .map(|entry| {
            if entry.weight > 0.0 {
                ((entry.weight * WEIGHT_SCALE).round() as i64).max(1)
            } else {
                0
            }
        })
        .collect::<Vec<_>>();
    let mut events = entries
        .iter()
        .enumerate()
        .filter(|(index, entry)| entry.count != 2 && weights[*index] > 0)
        .map(|(index, _)| index)
        .collect::<Vec<_>>();
    events.sort_by(|left, right| weights[*right].cmp(&weights[*left]).then(left.cmp(right)));
    let mut chosen_events = vec![false; entries.len()];
    loop {
        if cancel.cancelled() {
            return None;
        }
        let mut blocked = vec![false; slot_count];
        for &index in &events {
            if chosen_events[index] {
                for &slot in &entries[index].slots[..entries[index].count as usize] {
                    blocked[slot as usize] = true;
                }
            }
        }
        let mut chosen = solve_links(entries, &weights, &blocked, slot_count, cancel)?;
        for &index in &events {
            if chosen_events[index] {
                chosen.push(index);
            }
        }
        if events.is_empty() {
            return Some(chosen);
        }
        let mut selected = vec![false; entries.len()];
        let mut owner = vec![u32::MAX; slot_count];
        for &index in &chosen {
            selected[index] = true;
            for &slot in &entries[index].slots[..entries[index].count as usize] {
                owner[slot as usize] = index as u32;
            }
        }
        let mut added = false;
        for &index in &events {
            if selected[index] {
                continue;
            }
            let entry = entries[index];
            let mut conflicts = [0u32; 4];
            let mut count = 0usize;
            for &slot in &entry.slots[..entry.count as usize] {
                let held = owner[slot as usize];
                if held != u32::MAX && !conflicts[..count].contains(&held) {
                    conflicts[count] = held;
                    count += 1;
                }
            }
            let lost = conflicts[..count]
                .iter()
                .map(|conflict| weights[*conflict as usize])
                .sum::<i64>();
            if weights[index] <= lost {
                continue;
            }
            for &conflict in &conflicts[..count] {
                let conflict = conflict as usize;
                selected[conflict] = false;
                if chosen_events[conflict] {
                    chosen_events[conflict] = false;
                }
                for &slot in &entries[conflict].slots[..entries[conflict].count as usize] {
                    owner[slot as usize] = u32::MAX;
                }
            }
            selected[index] = true;
            chosen_events[index] = true;
            for &slot in &entry.slots[..entry.count as usize] {
                owner[slot as usize] = index as u32;
            }
            added = true;
        }
        if !added {
            return Some(
                selected
                    .iter()
                    .enumerate()
                    .filter(|(_, held)| **held)
                    .map(|(index, _)| index)
                    .collect(),
            );
        }
    }
}

fn solve_links(
    entries: &[Entry],
    weights: &[i64],
    blocked: &[bool],
    slot_count: usize,
    cancel: &Cancel,
) -> Option<Vec<usize>> {
    let mut links = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        if weights[index] == 0 || entry.count != 2 {
            continue;
        }
        let source = entry.slots[0] as usize;
        let target = entry.slots[1] as usize;
        if blocked[source] || blocked[target] {
            continue;
        }
        links.push((index, source, target));
    }
    if links.is_empty() {
        return Some(Vec::new());
    }
    if cancel.cancelled() {
        return None;
    }
    let mut left = vec![u32::MAX; slot_count];
    let mut right = vec![u32::MAX; slot_count];
    let mut left_count = 0usize;
    let mut right_count = 0usize;
    for &(_, source, target) in &links {
        if left[source] == u32::MAX {
            left[source] = left_count as u32;
            left_count += 1;
        }
        if right[target] == u32::MAX {
            right[target] = right_count as u32;
            right_count += 1;
        }
    }
    let sink = 0usize;
    let left_base = 1usize;
    let right_base = left_base + left_count;
    let source_node = right_base + right_count;
    let node_count = source_node + 1;
    let mut builder = Problem::builder(node_count)
        .supply(source_node, left_count as i64)
        .supply(sink, -(left_count as i64));
    for node in 0..left_count {
        builder =
            builder
                .edge(source_node, left_base + node, 1, 0)
                .edge(left_base + node, sink, 1, 0);
    }
    let arc_base = 2 * left_count;
    for &(index, source, target) in &links {
        builder = builder.edge(
            left_base + left[source] as usize,
            right_base + right[target] as usize,
            1,
            -weights[index],
        );
    }
    for node in 0..right_count {
        builder = builder.edge(right_base + node, sink, 1, 0);
    }
    let problem = builder
        .build()
        .expect("a tracking matching forms a flow network");
    let solution = solve(&problem).expect("a tracking matching has an optimal flow");
    let flows = solution.flows();
    let mut chosen = Vec::new();
    for (position, &(index, _, _)) in links.iter().enumerate() {
        if flows[arc_base + position] > 0 {
            chosen.push(index);
        }
    }
    Some(chosen)
}
