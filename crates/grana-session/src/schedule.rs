use std::collections::HashMap;

use grana_volume::BrickRequest;

type Band = (usize, u32);

fn band(request: &BrickRequest) -> Band {
    (request.level, request.coord.z())
}

pub(crate) fn order(requests: &[BrickRequest]) -> Vec<BrickRequest> {
    if requests.len() < 2 {
        return requests.to_vec();
    }
    let mut bands = HashMap::with_capacity(requests.len());
    for (rank, request) in requests.iter().enumerate() {
        bands
            .entry(band(request))
            .and_modify(|held: &mut usize| *held = (*held).min(rank))
            .or_insert(rank);
    }
    let mut keyed = requests
        .iter()
        .enumerate()
        .map(|(rank, request)| {
            (
                bands[&band(request)],
                request.coord.y(),
                request.coord.x(),
                rank,
            )
        })
        .collect::<Vec<_>>();
    keyed.sort_unstable();
    keyed
        .into_iter()
        .map(|(_, _, _, rank)| requests[rank])
        .collect()
}
