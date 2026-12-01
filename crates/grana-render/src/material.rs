use grana_volume::{ChannelInfo, VoxelSemantics};

pub fn categorical(channel: &ChannelInfo) -> bool {
    channel.color_table().is_some() || matches!(channel.semantics(), VoxelSemantics::Label)
}
