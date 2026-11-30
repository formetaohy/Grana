use grana_volume::BrickRequest;

#[derive(Clone, Copy, Debug, Default)]
pub struct Stream<'a> {
    pub time: u32,
    pub wanted: &'a [BrickRequest],
    pub volume: &'a [BrickRequest],
    pub prefetch: &'a [BrickRequest],
}
