pub struct Ends {
    pub terminals: u32,
    pub junctions: u32,
}

pub fn ends(edges: &[[u32; 2]], nodes: usize) -> Ends {
    let mut degree = vec![0u32; nodes];
    for edge in edges {
        degree[edge[0] as usize] += 1;
        degree[edge[1] as usize] += 1;
    }
    Ends {
        terminals: degree.iter().filter(|degree| **degree == 1).count() as u32,
        junctions: degree.iter().filter(|degree| **degree >= 3).count() as u32,
    }
}
