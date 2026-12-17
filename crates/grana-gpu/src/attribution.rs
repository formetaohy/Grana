use std::cell::Cell;

use crate::Consumer;

thread_local! {
    static SOURCE: Cell<Option<Consumer>> = const { Cell::new(None) };
}

struct Held {
    previous: Option<Consumer>,
}

impl Drop for Held {
    fn drop(&mut self) {
        SOURCE.with(|source| source.set(self.previous));
    }
}

pub fn attributed<T>(consumer: Consumer, build: impl FnOnce() -> T) -> T {
    let previous = SOURCE.with(|source| source.replace(Some(consumer)));
    let _held = Held { previous };
    build()
}

pub(crate) fn current() -> Option<Consumer> {
    SOURCE.with(Cell::get)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attribution_scopes_nest_and_restore_the_previous_source() {
        assert_eq!(current(), None);
        attributed(Consumer::Export, || {
            assert_eq!(current(), Some(Consumer::Export));
            attributed(Consumer::Restore, || {
                assert_eq!(current(), Some(Consumer::Restore));
            });
            assert_eq!(current(), Some(Consumer::Export));
        });
        assert_eq!(current(), None);
    }

    #[test]
    fn attribution_unwinds_to_the_previous_source() {
        let outcome = std::panic::catch_unwind(|| {
            attributed(Consumer::Export, || {
                attributed(Consumer::Restore, || {
                    panic!("the scoped operation failed");
                });
            });
        });
        assert!(outcome.is_err());
        assert_eq!(current(), None);
    }
}
