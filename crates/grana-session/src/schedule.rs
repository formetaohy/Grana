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

#[cfg(test)]
mod tests {
    use grana_volume::{BrickCoord, BrickRequest};

    use super::order;

    fn requests(coords: &[(u32, u32, u32)]) -> Vec<BrickRequest> {
        coords
            .iter()
            .map(|(x, y, z)| BrickRequest::new(0, 0, BrickCoord::new(*x, *y, *z)))
            .collect()
    }

    #[test]
    fn a_band_is_read_whole_before_the_next_one_starts() {
        let demand = requests(&[(5, 3, 1), (0, 0, 0), (1, 0, 1), (2, 0, 0), (4, 1, 1)]);
        let ordered = order(&demand);
        let seen = ordered
            .iter()
            .map(|request| (request.coord.z(), request.coord.y(), request.coord.x()))
            .collect::<Vec<_>>();
        assert_eq!(
            seen,
            vec![(1, 0, 1), (1, 1, 4), (1, 3, 5), (0, 0, 0), (0, 0, 2)],
            "the reads run band by band, and each band row by row"
        );
    }

    #[test]
    fn the_band_holding_the_best_priority_goes_first() {
        let demand = requests(&[(3, 7, 4), (6, 2, 9), (1, 5, 4), (0, 1, 9)]);
        let seen = order(&demand)
            .iter()
            .map(|request| (request.coord.z(), request.coord.y(), request.coord.x()))
            .collect::<Vec<_>>();
        assert_eq!(
            seen,
            vec![(4, 5, 1), (4, 7, 3), (9, 1, 0), (9, 2, 6)],
            "the nearest band leads and its bricks follow storage order"
        );
    }
}
