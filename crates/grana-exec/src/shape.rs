#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shape {
    read: usize,
    write: usize,
    compute: usize,
}

impl Shape {
    const LANE_SHARE: usize = 2;
    const LANE_FLOOR: usize = 2;
    const WRITE_THREADS: usize = 2;

    pub fn new(read: usize, write: usize, compute: usize) -> Self {
        assert!(
            read > 0 && write > 0 && compute > 0,
            "every executor lane runs at least one worker"
        );
        Self {
            read,
            write,
            compute,
        }
    }

    pub fn read(self) -> usize {
        self.read
    }

    pub fn write(self) -> usize {
        self.write
    }

    pub fn compute(self) -> usize {
        self.compute
    }

    pub(crate) fn tuned() -> Self {
        let shape = Self::automatic();
        Self::new(
            override_threads("GRANA_EXEC_READ_THREADS", shape.read),
            override_threads("GRANA_EXEC_WRITE_THREADS", shape.write),
            override_threads("GRANA_EXEC_COMPUTE_THREADS", shape.compute),
        )
    }

    fn automatic() -> Self {
        let logical = std::thread::available_parallelism().map_or(2, |count| count.get());
        let share = (logical / Self::LANE_SHARE).max(Self::LANE_FLOOR);
        Self::new(share, Self::WRITE_THREADS, share)
    }
}

fn override_threads(variable: &str, fallback: usize) -> usize {
    let Some(value) = std::env::var_os(variable) else {
        return fallback;
    };
    match value
        .to_str()
        .and_then(|text| text.parse::<usize>().ok())
        .filter(|threads| *threads > 0)
    {
        Some(threads) => threads,
        None => {
            grana_log::alert!("{variable} must be a positive worker count; using {fallback}");
            fallback
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_shape_runs_every_lane() {
        let shape = Shape::automatic();
        assert!(shape.read() > 0);
        assert!(shape.write() > 0);
        assert!(shape.compute() > 0);
    }

    #[test]
    #[should_panic(expected = "at least one worker")]
    fn a_lane_cannot_be_empty() {
        let _ = Shape::new(0, 1, 1);
    }
}
