fn label_presence(channel: u32, value: f32) -> f32 {
    return select(0.0, 1.0, label_alpha(channel, value) > 0.0);
}

fn label_density(texel: vec3<u32>) -> f32 {
    var presence = 0.0;
    for (var pack = 0u; pack < PACK_LIMIT; pack += 1u) {
        if (!pack_active(pack) || !pack_categorical(pack)) {
            continue;
        }
        let values = textureLoad(atlases[pack], texel, 0);
        for (var component = 0u; component < PACK; component += 1u) {
            let channel = pack * PACK + component;
            if (!channel_categorical(channel) || !channel_active(channel)) {
                continue;
            }
            presence = max(presence, label_presence(channel, values[component]));
        }
    }
    return presence;
}
