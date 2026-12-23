use std::collections::HashMap;
use std::path::Path;

use grana_object::Skeleton;

use crate::Error;

#[derive(Clone, Debug, PartialEq)]
pub struct Neuron {
    skeleton: Skeleton,
    roots: Vec<u32>,
    length: f64,
    diameter: f64,
    nodes: u32,
    tips: u32,
    branches: u32,
    junctions: u32,
    stems: u32,
}

impl Neuron {
    pub fn read(path: &Path) -> Result<Self, Error> {
        let text = std::fs::read_to_string(path).map_err(|error| Error::ReconstructionRead {
            detail: format!("{}: {error}", path.display()),
        })?;
        Self::parse(&text).map_err(|error| match error {
            Error::Reconstruction { detail } => Error::Reconstruction {
                detail: format!("{}: {detail}", path.display()),
            },
            other => other,
        })
    }

    pub fn parse(text: &str) -> Result<Self, Error> {
        let mut records = Vec::new();
        for (line, source) in text.lines().enumerate() {
            let source = source.trim();
            if source.is_empty() || source.starts_with('#') {
                continue;
            }
            let fields = source.split_whitespace().collect::<Vec<_>>();
            if fields.len() < 7 {
                return Err(invalid(line + 1, "a record holds seven fields"));
            }
            let id = fields[0]
                .parse::<i64>()
                .map_err(|_| invalid(line + 1, "the node id is not an integer"))?;
            let kind = fields[1]
                .parse::<i32>()
                .map_err(|_| invalid(line + 1, "the structure id is not an integer"))?;
            let x = number(fields[2], line + 1, "x")?;
            let y = number(fields[3], line + 1, "y")?;
            let z = number(fields[4], line + 1, "z")?;
            let radius = number(fields[5], line + 1, "radius")?;
            let parent = fields[6]
                .parse::<i64>()
                .map_err(|_| invalid(line + 1, "the parent id is not an integer"))?;
            records.push((id, kind, x, y, z, radius, parent));
        }
        if records.is_empty() {
            return Err(Error::Reconstruction {
                detail: "the file holds no reconstruction node".to_string(),
            });
        }
        let mut slots = HashMap::with_capacity(records.len());
        for (index, record) in records.iter().enumerate() {
            if slots.insert(record.0, index).is_some() {
                return Err(Error::Reconstruction {
                    detail: format!("the node id {} is listed twice", record.0),
                });
            }
        }
        let mut parents = vec![None; records.len()];
        let mut roots = Vec::new();
        for (index, record) in records.iter().enumerate() {
            if record.6 < 0 {
                roots.push(index as u32);
                continue;
            }
            let parent = slots
                .get(&record.6)
                .copied()
                .ok_or_else(|| Error::Reconstruction {
                    detail: format!(
                        "the node {} names the missing parent {}",
                        record.0, record.6
                    ),
                })?;
            parents[index] = Some(parent);
        }
        let mut state = vec![0u8; records.len()];
        for index in 0..records.len() {
            let mut chain = Vec::new();
            let mut cursor = index;
            while state[cursor] != 2 {
                if state[cursor] == 1 {
                    return Err(Error::Reconstruction {
                        detail: format!("the node {} belongs to a parent cycle", records[cursor].0),
                    });
                }
                state[cursor] = 1;
                chain.push(cursor);
                let Some(parent) = parents[cursor] else {
                    break;
                };
                cursor = parent;
            }
            for node in chain {
                state[node] = 2;
            }
        }
        let mut children = vec![0u32; records.len()];
        let mut edges = Vec::with_capacity(records.len());
        for (index, parent) in parents.iter().enumerate() {
            if let Some(parent) = parent {
                children[*parent] += 1;
                edges.push([*parent as u32, index as u32]);
            }
        }
        let nodes = records
            .iter()
            .map(|record| {
                let radius = if record.5.is_finite() && record.5 > 0.0 {
                    record.5 as f32
                } else {
                    0.5
                };
                [record.2 as f32, record.3 as f32, record.4 as f32, radius]
            })
            .collect::<Vec<_>>();
        let mut tips = 0u32;
        let mut junctions = 0u32;
        for (index, count) in children.iter().copied().enumerate() {
            if count == 0 {
                tips += 1;
            } else if count >= 2 && parents[index].is_some() {
                junctions += 1;
            }
        }
        let stems = roots
            .iter()
            .map(|root| children[*root as usize].max(1))
            .sum::<u32>();
        let mut length = 0.0f64;
        let mut weighted = 0.0f64;
        for [first, second] in &edges {
            let first = *first as usize;
            let second = *second as usize;
            let a = records[first];
            let b = records[second];
            let reach = ((b.2 - a.2).powi(2) + (b.3 - a.3).powi(2) + (b.4 - a.4).powi(2)).sqrt();
            length += reach;
            weighted += reach * (a.5 + b.5);
        }
        let diameter = if length > 0.0 { weighted / length } else { 0.0 };
        let skeleton = Skeleton::new(nodes, edges);
        Ok(Self {
            skeleton,
            roots,
            length,
            diameter,
            nodes: records.len() as u32,
            tips,
            branches: tips + junctions,
            junctions,
            stems,
        })
    }

    pub fn skeleton(&self) -> &Skeleton {
        &self.skeleton
    }

    pub fn roots(&self) -> &[u32] {
        &self.roots
    }

    pub fn length(&self) -> f64 {
        self.length
    }

    pub fn diameter(&self) -> f64 {
        self.diameter
    }

    pub fn nodes(&self) -> u32 {
        self.nodes
    }

    pub fn tips(&self) -> u32 {
        self.tips
    }

    pub fn branches(&self) -> u32 {
        self.branches
    }

    pub fn junctions(&self) -> u32 {
        self.junctions
    }

    pub fn stems(&self) -> u32 {
        self.stems
    }
}

fn number(value: &str, line: usize, name: &str) -> Result<f64, Error> {
    let value = value
        .parse::<f64>()
        .map_err(|_| invalid(line, &format!("the {name} is not a number")))?;
    if value.is_finite() {
        Ok(value)
    } else {
        Err(invalid(line, &format!("the {name} is not finite")))
    }
}

pub fn text(skeletons: &[Skeleton]) -> String {
    let mut out = String::new();
    let mut next_id = 1u32;
    for skeleton in skeletons {
        let nodes = skeleton.nodes();
        let count = nodes.len();
        if count == 0 {
            continue;
        }
        let mut adjacency = vec![Vec::<u32>::new(); count];
        for edge in skeleton.edges() {
            let a = edge[0];
            let b = edge[1];
            if a != b && (a as usize) < count && (b as usize) < count {
                adjacency[a as usize].push(b);
                adjacency[b as usize].push(a);
            }
        }
        for neighbours in &mut adjacency {
            neighbours.sort_unstable();
            neighbours.dedup();
        }
        let mut visited = vec![false; count];
        for pass in 0..2 {
            for root in 0..count {
                if visited[root] {
                    continue;
                }
                if pass == 0 && adjacency[root].len() > 1 {
                    continue;
                }
                visited[root] = true;
                let root_id = next_id;
                next_id += 1;
                let node = nodes[root];
                out.push_str(&format!(
                    "{root_id} 3 {:.4} {:.4} {:.4} {:.4} -1\n",
                    node[0], node[1], node[2], node[3]
                ));
                let mut queue = std::collections::VecDeque::from([(root, root_id)]);
                while let Some((current, current_id)) = queue.pop_front() {
                    for neighbour in &adjacency[current] {
                        let child = *neighbour as usize;
                        if visited[child] {
                            continue;
                        }
                        visited[child] = true;
                        let child_id = next_id;
                        next_id += 1;
                        let node = nodes[child];
                        out.push_str(&format!(
                            "{child_id} 3 {:.4} {:.4} {:.4} {:.4} {current_id}\n",
                            node[0], node[1], node[2], node[3]
                        ));
                        queue.push_back((child, child_id));
                    }
                }
            }
        }
    }
    out
}

pub fn write(path: &Path, skeletons: &[Skeleton]) -> Result<(), Error> {
    grana_file::write(path, text(skeletons).as_bytes()).map_err(|error| Error::Write {
        detail: format!("`{}`: {error}", path.display()),
    })
}

fn invalid(line: usize, detail: &str) -> Error {
    Error::Reconstruction {
        detail: format!("line {line}: {detail}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skeleton_export_orients_forest_and_breaks_cycles() {
        let fork = Skeleton::new(
            vec![
                [0.0, 0.0, 0.0, 0.5],
                [1.0, 0.0, 0.0, 0.5],
                [2.0, 1.0, 0.0, 0.4],
                [2.0, -1.0, 0.0, 0.4],
            ],
            vec![[2, 1], [1, 0], [3, 1]],
        );
        let cycle = Skeleton::new(
            vec![
                [10.0, 0.0, 0.0, 0.5],
                [11.0, 0.0, 0.0, 0.5],
                [10.0, 1.0, 0.0, 0.5],
            ],
            vec![[0, 1], [1, 2], [2, 0]],
        );
        let text = text(&[fork, cycle]);
        let neuron = Neuron::parse(&text).unwrap();
        assert_eq!(neuron.nodes(), 7);
        assert_eq!(neuron.roots().len(), 2);
        assert!(neuron.length() > 0.0);
    }

    #[test]
    fn swc_tree_measures_length_and_terminal_tips() {
        let neuron =
            Neuron::parse("1 3 0 0 0 0.5 -1\n2 3 1 0 0 0.5 1\n3 3 2 1 0 0.5 2\n4 3 2 -1 0 0.5 2\n")
                .unwrap();
        assert_eq!(neuron.nodes(), 4);
        assert_eq!(neuron.stems(), 1);
        assert_eq!(neuron.junctions(), 1);
        assert_eq!(neuron.tips(), 2);
        assert_eq!(neuron.branches(), 3);
        assert!((neuron.length() - (1.0 + 2.0 * 2.0_f64.sqrt())).abs() < 1.0e-9);
    }
}
