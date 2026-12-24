use grana_core::NoData;

#[derive(Clone)]
pub struct ChannelSet {
    detection: usize,
    no_data: Vec<Option<NoData>>,
    measured: Vec<bool>,
}

impl ChannelSet {
    pub fn new(detection: usize, no_data: &[Option<NoData>]) -> Self {
        let measured = vec![true; no_data.len()];
        Self::of(detection, no_data, measured)
    }

    pub fn selected(detection: usize, no_data: &[Option<NoData>], measured: &[bool]) -> Self {
        assert_eq!(
            no_data.len(),
            measured.len(),
            "a channel selection names every stored channel"
        );
        Self::of(detection, no_data, measured.to_vec())
    }

    fn of(detection: usize, no_data: &[Option<NoData>], mut measured: Vec<bool>) -> Self {
        assert!(
            !no_data.is_empty() && detection < no_data.len(),
            "the detection channel is one of the measured channels"
        );
        measured[detection] = true;
        Self {
            detection,
            no_data: no_data.to_vec(),
            measured,
        }
    }

    pub fn count(&self) -> usize {
        self.no_data.len()
    }

    pub fn detection(&self) -> usize {
        self.detection
    }

    pub fn no_data(&self, channel: usize) -> Option<NoData> {
        self.no_data[channel]
    }

    pub fn measured(&self, channel: usize) -> bool {
        self.measured[channel]
    }
}
