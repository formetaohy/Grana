pub(crate) const EMPTY: u8 = 0;
pub(crate) const LABELLED: u8 = 1;
pub(crate) const UNTRACED: u8 = 2;

pub(crate) fn empty(plane: u8) -> bool {
    plane == EMPTY
}
