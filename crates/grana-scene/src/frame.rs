use std::sync::Arc;

use grana_object::{ObjectIds, SpotPage, SpotSet};
use grana_store::{Digest, Page, Payload, SpillStore};

use grana_volume::Stretch;

use crate::object::{ObjectFrame, ObjectKind};

const SPOT_BUDGET: u64 = 64 << 20;

pub(crate) const SPOT_PAGE_THRESHOLD: usize = 1 << 20;

#[derive(Clone)]
pub enum Frame {
    Resident(Arc<ObjectFrame>),
    Paged {
        page: Arc<Page<SpotPage>>,
        objects: usize,
        ids: ObjectIds,
        channels: usize,
    },
}

impl Frame {
    pub fn resident(frame: Arc<ObjectFrame>) -> Self {
        Self::Resident(frame)
    }

    pub(crate) fn paged(store: &Arc<SpillStore>, spots: Arc<SpotSet>) -> Self {
        let objects = spots.len();
        let ids = spots.ids().clone();
        let channels = spots.intensities().channels();
        let page = Page::stored(store, SpotPage::new(spots))
            .unwrap_or_else(|error| panic!("a localization frame needs a page: {error}"));
        Self::Paged {
            page,
            objects,
            ids,
            channels,
        }
    }

    pub fn paged_bytes(
        store: &Arc<SpillStore>,
        bytes: Vec<u8>,
    ) -> Result<Self, grana_store::Error> {
        let (_, channels, ids) = SpotPage::probe(&bytes).ok_or(grana_store::Error::Format {
            path: std::path::PathBuf::new(),
        })?;
        let objects = ids.len();
        let page = Page::<SpotPage>::encoded(store, bytes)?;
        Ok(Self::Paged {
            page,
            objects,
            ids,
            channels,
        })
    }

    pub fn kind(&self) -> ObjectKind {
        match self {
            Self::Resident(frame) => frame.kind(),
            Self::Paged { .. } => ObjectKind::Spots,
        }
    }

    pub fn scaled(&self, stretch: Stretch) -> Result<Self, String> {
        match self {
            Self::Resident(frame) => Ok(Self::Resident(Arc::new(frame.scaled(stretch)?))),
            Self::Paged { page, .. } => {
                let spots = self.load(page).spots().scaled(stretch);
                Ok(Self::paged(&page.store(), Arc::new(spots)))
            }
        }
    }

    pub fn objects(&self) -> usize {
        match self {
            Self::Resident(frame) => frame.object_count(),
            Self::Paged { objects, .. } => *objects,
        }
    }

    pub fn intensity_channels(&self) -> usize {
        match self {
            Self::Resident(frame) => frame.objects().channels(),
            Self::Paged { channels, .. } => *channels,
        }
    }

    pub fn ids(&self) -> grana_object::ObjectIds {
        match self {
            Self::Resident(frame) => frame.ids().clone(),
            Self::Paged { ids, .. } => ids.clone(),
        }
    }

    pub fn id_of(&self, object: usize) -> Option<grana_object::ObjectId> {
        self.ids().get(object)
    }

    pub fn index_of(&self, id: grana_object::ObjectId) -> Option<usize> {
        self.ids().index_of(id)
    }

    pub fn write_steps(&self) -> usize {
        match self {
            Self::Paged { .. } => 1,
            Self::Resident(frame) => match frame.as_ref() {
                ObjectFrame::Spots(_) => 1,
                ObjectFrame::Surfaces(set) => 2 + usize::from(set.topology().is_some()),
                ObjectFrame::Filaments(_) => 2,
                ObjectFrame::Cells(set) => 2 + usize::from(set.bodies().topology().is_some()),
            },
        }
    }

    pub fn store(&self) -> Option<Arc<SpillStore>> {
        match self {
            Self::Resident(_) => None,
            Self::Paged { page, .. } => Some(page.store()),
        }
    }

    pub fn shared(&self) -> Arc<ObjectFrame> {
        match self {
            Self::Resident(frame) => Arc::clone(frame),
            Self::Paged { page, .. } => {
                let page = self.load(page);
                Arc::new(ObjectFrame::Spots(page.spots()))
            }
        }
    }

    pub fn spot_frame(&self) -> Option<Arc<SpotSet>> {
        match self {
            Self::Resident(frame) => match frame.as_ref() {
                ObjectFrame::Spots(spots) => Some(Arc::clone(spots)),
                ObjectFrame::Surfaces(_) | ObjectFrame::Filaments(_) | ObjectFrame::Cells(_) => {
                    None
                }
            },
            Self::Paged { page, .. } => Some(self.load(page).spots()),
        }
    }

    fn load(&self, page: &Page<SpotPage>) -> Arc<SpotPage> {
        page.load()
            .unwrap_or_else(|error| panic!("a paged localization frame cannot load: {error}"))
    }
}

pub fn spot_store() -> Arc<SpillStore> {
    SpillStore::temporary(SPOT_BUDGET)
        .unwrap_or_else(|error| panic!("a localization set needs a spill store: {error}"))
}

pub(crate) fn open_store() -> Arc<SpillStore> {
    spot_store()
}

pub(crate) fn place(store: Option<&Arc<SpillStore>>, frame: Arc<ObjectFrame>) -> Frame {
    match (frame.as_ref(), store) {
        (ObjectFrame::Spots(spots), Some(store)) => Frame::paged(store, Arc::clone(spots)),
        (ObjectFrame::Spots(_), None) => Frame::resident(frame),
        (ObjectFrame::Surfaces(_), _) => Frame::resident(frame),
        (ObjectFrame::Filaments(_), _) => Frame::resident(frame),
        (ObjectFrame::Cells(_), _) => Frame::resident(frame),
    }
}

impl std::fmt::Debug for Frame {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Resident(frame) => formatter.debug_tuple("Resident").field(frame).finish(),
            Self::Paged { objects, .. } => formatter
                .debug_struct("Paged")
                .field("objects", objects)
                .finish(),
        }
    }
}

impl PartialEq for Frame {
    fn eq(&self, other: &Self) -> bool {
        if self.objects() != other.objects() {
            return false;
        }
        match (self, other) {
            (Self::Resident(left), Self::Resident(right)) => {
                Arc::ptr_eq(left, right) || left == right
            }
            (Self::Paged { page: left, .. }, Self::Paged { page: right, .. }) => {
                Arc::ptr_eq(left, right) || left.digest() == right.digest()
            }
            (Self::Resident(frame), Self::Paged { page, .. })
            | (Self::Paged { page, .. }, Self::Resident(frame)) => match frame.as_ref() {
                ObjectFrame::Spots(spots) => {
                    page.digest() == Digest::of(&SpotPage::new(Arc::clone(spots)).encode())
                }
                ObjectFrame::Surfaces(_) | ObjectFrame::Filaments(_) | ObjectFrame::Cells(_) => {
                    false
                }
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use grana_object::{IntensityTable, ObjectId, ObjectIds, SampleStatistics, Spot};

    fn spots(seed: f32) -> Arc<SpotSet> {
        let ids = ObjectIds::new(vec![ObjectId::new(1)]);
        let spot = Spot::new([seed, 2.0, 3.0], 1.5, 0.5);
        let statistics = SampleStatistics::new(1.0, 0.5, 2.0, 0.25, 4.0);
        let intensities = IntensityTable::new(1, vec![Some(statistics)]);
        Arc::new(SpotSet::new(0, ids, vec![spot], intensities))
    }

    #[test]
    fn frames_compare_paged_and_resident_spots_by_content() {
        let store = SpillStore::temporary(1).expect("a byte of spill budget holds");
        let left = Frame::paged(&store, spots(1.0));
        let right = Frame::paged(&store, spots(1.0));
        let other = Frame::paged(&store, spots(2.0));
        assert!(store.stats().spilled() > 0);
        assert_eq!(left, right);
        assert_ne!(left, other);
        let resident = Frame::resident(Arc::new(ObjectFrame::Spots(spots(1.0))));
        assert_eq!(left, resident);
        assert_eq!(resident, left);
        assert_ne!(other, resident);
    }
}
