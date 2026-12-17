use glam::Vec3;

pub(super) struct Chain {
    points: Vec<usize>,
    velocities: Vec<Vec3>,
    start: u32,
    end: u32,
    velocity: Vec3,
    outgoing: u8,
}

impl Chain {
    pub(crate) fn points(&self) -> &[usize] {
        &self.points
    }

    pub(crate) fn velocities(&self) -> &[Vec3] {
        &self.velocities
    }

    pub(crate) fn start(&self) -> u32 {
        self.start
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct ChainLink {
    pub(super) parent: usize,
    pub(super) child: usize,
    pub(super) confidence: f64,
}

#[derive(Default)]
pub(super) struct Chains {
    chains: Vec<Chain>,
    links: Vec<ChainLink>,
}

impl Chains {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn len(&self) -> usize {
        self.chains.len()
    }

    pub(crate) fn chain(&self, index: usize) -> &Chain {
        &self.chains[index]
    }

    pub(crate) fn points(&self, index: usize) -> &[usize] {
        self.chains[index].points()
    }

    pub(crate) fn velocities(&self, index: usize) -> &[Vec3] {
        self.chains[index].velocities()
    }

    pub(crate) fn links(&self) -> &[ChainLink] {
        &self.links
    }

    pub(crate) fn push(&mut self, point: usize, frame: u32, velocity: Vec3) -> usize {
        assert!(velocity.is_finite(), "a chain follows a finite velocity");
        self.chains.push(Chain {
            points: vec![point],
            velocities: vec![velocity],
            start: frame,
            end: frame,
            velocity,
            outgoing: 0,
        });
        self.chains.len() - 1
    }

    pub(crate) fn extend(&mut self, index: usize, point: usize, frame: u32, velocity: Vec3) {
        assert!(velocity.is_finite(), "a chain follows a finite velocity");
        let chain = &mut self.chains[index];
        assert_eq!(
            frame,
            chain.end + 1,
            "a contiguous extension advances one frame"
        );
        chain.points.push(point);
        chain.velocities.push(velocity);
        chain.end = frame;
        chain.velocity = velocity;
    }

    pub(crate) fn attach(&mut self, parent: usize, child: usize, confidence: f64) {
        assert!(
            self.chains[parent].end < self.chains[child].start,
            "a link leaves a parent before its child starts"
        );
        assert!(
            self.chains[parent].outgoing < 2,
            "a chain leads to at most two chains"
        );
        assert!(
            confidence.is_finite() && confidence > 0.0 && confidence <= 1.0,
            "a solved chain link carries a probability"
        );
        self.chains[parent].outgoing += 1;
        self.links.push(ChainLink {
            parent,
            child,
            confidence,
        });
    }
}
