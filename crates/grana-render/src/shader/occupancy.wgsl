@group(4) @binding(0) var<storage, read> occupied: array<u32>;

fn occupancy_pair(slot: u32, channel: u32, word: u32) -> vec2<u32> {
    let base = slot * u32(frame.occupancy.y + 0.5) + channel * OCCUPANCY_COLUMN + word;
    let packed = occupied[base];
    return vec2<u32>(packed & 0xffffu, packed >> 16u);
}

fn channel_empty_range(channel: u32, range: vec2<u32>) -> bool {
    let row = channels[channel];
    if (row.categorical > 0.5 || row.inverse <= 0.0 || row.opacity <= 0.0) {
        return false;
    }
    let width = row.palette_width;
    let low = clamp((f32(range.x) * OCCUPANCY_UNIT - row.start) * row.inverse, 0.0, 1.0) * width - 2.0;
    let high = clamp((f32(range.y) * OCCUPANCY_UNIT - row.start) * row.inverse, 0.0, 1.0) * width + 1.0;
    if (low >= high) {
        return false;
    }
    return low >= row.reserved_a && high <= row.reserved_b;
}

fn spot_empty_range(spot: Spot, word: u32) -> bool {
    if (spot.kind != SPOT_DATA) {
        return false;
    }
    var empty = true;
    for (var pack = 0u; pack < PACK_LIMIT; pack += 1u) {
        let channels_in_pack = frame.pack_channels[pack];
        for (var component = 0u; component < PACK; component += 1u) {
            let channel = channels_in_pack[component];
            let live = pack_active(pack) && channel != CHANNEL_NONE && channel_active(channel);
            let range = occupancy_pair(
                spot.tap.slot,
                select(0u, channel, live),
                word,
            );
            let row_empty = range.x <= range.y && channel_empty_range(select(0u, channel, live), range);
            empty = empty && (!live || row_empty);
        }
    }
    return empty;
}

fn occupied_brick(spot: Spot) -> bool {
    return !spot_empty_range(spot, 0u);
}

fn occupied_cell(spot: Spot, cell: u32) -> bool {
    return !spot_empty_range(spot, 1u + cell);
}
