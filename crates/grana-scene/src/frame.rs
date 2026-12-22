use std::sync::Arc;

use grana_geometry::Bounds;
use grana_object::{ObjectAnchor, ObjectIds, SpotPage, SpotSet};
use grana_store::{Digest, Page, SpillStore, SpilledWriter};

use grana_core::Stretch;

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
        level: usize,
        sourced: bool,
        polygons: bool,
    },
}

fn fault(error: grana_store::Error) -> grana_base::fault::Fault {
    grana_base::fault::Fault::external(error.to_string())
}

impl Frame {
    pub fn resident(frame: Arc<ObjectFrame>) -> Self {
        Self::Resident(frame)
    }

    pub(crate) fn paged(
        store: &Arc<SpillStore>,
        spots: Arc<SpotSet>,
    ) -> Result<Self, grana_base::fault::Fault> {
        Ok(Self::Paged {
            page: Page::stored(store, SpotPage::new(Arc::clone(&spots))).map_err(fault)?,
            objects: spots.len(),
            ids: spots.ids().clone(),
            channels: spots.intensities().channels(),
            level: spots.level(),
            sourced: !spots.sources().is_empty(),
            polygons: spots.polygons().iter().any(Option::is_some),
        })
    }

    pub fn paged_spilled(writer: SpilledWriter) -> Result<Self, grana_store::Error> {
        let mut source = writer.reader();
        let (level, channels, ids, sourced, polygons) =
            SpotPage::probe_reader(&mut source).ok_or(grana_store::Error::Corrupt)?;
        let objects = ids.len();
        let store = writer.store();
        let id = writer.finish::<SpotPage>()?;
        Ok(Self::Paged {
            page: Page::from_spill(&store, id),
            objects,
            ids,
            channels,
            level,
            sourced,
            polygons,
        })
    }

    pub fn kind(&self) -> ObjectKind {
        match self {
            Self::Resident(frame) => frame.kind(),
            Self::Paged { .. } => ObjectKind::Spots,
        }
    }

    pub fn scaled(&self, stretch: Stretch) -> Result<Self, grana_base::fault::Fault> {
        match self {
            Self::Resident(frame) => Ok(Self::Resident(Arc::new(frame.scaled(stretch)?))),
            Self::Paged { page, .. } => {
                let spots = self.load(page)?.spots().scaled(stretch);
                Self::paged(&page.store(), Arc::new(spots))
            }
        }
    }

    pub fn objects(&self) -> usize {
        match self {
            Self::Resident(frame) => frame.object_count(),
            Self::Paged { objects, .. } => *objects,
        }
    }

    pub fn has_contours(&self) -> bool {
        match self {
            Self::Resident(frame) => match frame.as_ref() {
                ObjectFrame::Spots(spots) => spots.polygons().iter().any(Option::is_some),
                ObjectFrame::Surfaces(_)
                | ObjectFrame::Filaments(_)
                | ObjectFrame::Cells(_)
                | ObjectFrame::Spines(_) => false,
            },
            Self::Paged { polygons, .. } => *polygons,
        }
    }

    pub fn intensity_channels(&self) -> usize {
        match self {
            Self::Resident(frame) => frame.objects().channels(),
            Self::Paged { channels, .. } => *channels,
        }
    }

    pub fn level(&self) -> usize {
        match self {
            Self::Resident(frame) => frame.level(),
            Self::Paged { level, .. } => *level,
        }
    }

    pub fn ids(&self) -> grana_object::ObjectIds {
        match self {
            Self::Resident(frame) => frame.ids().clone(),
            Self::Paged { ids, .. } => ids.clone(),
        }
    }

    pub fn id_of(&self, object: usize) -> Option<grana_object::ObjectId> {
        match self {
            Self::Resident(frame) => frame.id_of(object),
            Self::Paged { ids, .. } => ids.get(object),
        }
    }

    pub fn index_of(&self, id: grana_object::ObjectId) -> Option<usize> {
        match self {
            Self::Resident(frame) => frame.index_of(id),
            Self::Paged { ids, .. } => ids.index_of(id),
        }
    }

    pub fn resident_frame(&self) -> Option<&ObjectFrame> {
        match self {
            Self::Resident(frame) => Some(frame),
            Self::Paged { .. } => None,
        }
    }

    pub fn write_steps(&self) -> usize {
        match self {
            Self::Paged { .. } => 1,
            Self::Resident(frame) => match frame.as_ref() {
                ObjectFrame::Spots(_) => 1,
                ObjectFrame::Surfaces(set) => 2 + usize::from(set.topology().is_some()),
                ObjectFrame::Filaments(_) => 2,
                ObjectFrame::Cells(set) => 2 + usize::from(set.bodies().topology().is_some()),
                ObjectFrame::Spines(_) => 2,
            },
        }
    }

    pub fn store(&self) -> Option<Arc<SpillStore>> {
        match self {
            Self::Resident(_) => None,
            Self::Paged { page, .. } => Some(page.store()),
        }
    }

    pub fn retain_spots(
        &self,
        keep: &[bool],
    ) -> Result<(Self, Vec<ObjectAnchor>), grana_base::fault::Fault> {
        assert_eq!(
            keep.len(),
            self.objects(),
            "the kept objects cover every spot"
        );
        assert_eq!(self.kind(), ObjectKind::Spots, "a spot frame retains spots");
        match self {
            Self::Resident(frame) => match frame.as_ref() {
                ObjectFrame::Spots(spots) => Ok((
                    Self::Resident(Arc::new(ObjectFrame::Spots(Arc::new(spots.retain(keep))))),
                    frame.anchors(),
                )),
                ObjectFrame::Surfaces(_)
                | ObjectFrame::Filaments(_)
                | ObjectFrame::Cells(_)
                | ObjectFrame::Spines(_) => {
                    unreachable!("a spots frame holds spot objects")
                }
            },
            Self::Paged {
                page,
                ids,
                channels,
                level,
                sourced,
                polygons,
                ..
            } => {
                if keep.iter().all(|kept| *kept) {
                    return Ok((self.clone(), Vec::new()));
                }
                if *polygons {
                    let spots = self.load(page)?.spots();
                    let kept = Arc::new(spots.retain(keep));
                    let anchors = (0..kept.len())
                        .map(|index| {
                            let spot = kept.spots()[index];
                            let center = spot.center();
                            let reach = spot.radii();
                            ObjectAnchor::new(
                                center,
                                Bounds::new(
                                    [0, 1, 2].map(|axis| center[axis] - reach[axis]),
                                    [0, 1, 2].map(|axis| center[axis] + reach[axis]),
                                ),
                            )
                        })
                        .collect::<Vec<_>>();
                    let frame = Self::paged(&page.store(), kept)?;
                    return Ok((frame, anchors));
                }
                let Some((length, mut source)) = page.source().map_err(fault)? else {
                    return Err(fault(grana_store::Error::Corrupt));
                };
                let kept = keep.iter().filter(|kept| **kept).count();
                let Some(size) = SpotPage::encoded_len(kept, *channels, *sourced) else {
                    return Err(fault(grana_store::Error::Corrupt));
                };
                let mut writer = page.store().spill_writer(size as u64).map_err(fault)?;
                let Some(anchors) =
                    SpotPage::retain_spilled(&mut source, length as usize, keep, &mut writer)
                else {
                    return Err(fault(grana_store::Error::Corrupt));
                };
                let store = writer.store();
                let id = writer.finish::<SpotPage>().map_err(fault)?;
                let anchors = anchors
                    .into_iter()
                    .map(|(center, sigma)| {
                        let reach =
                            [0, 1, 2].map(|axis| sigma[axis] * grana_object::RADIUS_PER_SIGMA);
                        ObjectAnchor::new(
                            center,
                            Bounds::new(
                                [0, 1, 2].map(|axis| center[axis] - reach[axis]),
                                [0, 1, 2].map(|axis| center[axis] + reach[axis]),
                            ),
                        )
                    })
                    .collect::<Vec<_>>();
                Ok((
                    Self::Paged {
                        page: Page::from_spill(&store, id),
                        objects: kept,
                        ids: ids.retained(keep),
                        channels: *channels,
                        level: *level,
                        sourced: *sourced,
                        polygons: *polygons,
                    },
                    anchors,
                ))
            }
        }
    }

    pub fn shared(&self) -> Result<Arc<ObjectFrame>, grana_base::fault::Fault> {
        match self {
            Self::Resident(frame) => Ok(Arc::clone(frame)),
            Self::Paged { page, .. } => {
                let page = self.load(page)?;
                Ok(Arc::new(ObjectFrame::Spots(page.spots())))
            }
        }
    }

    pub fn spot_frame(&self) -> Result<Option<Arc<SpotSet>>, grana_base::fault::Fault> {
        match self {
            Self::Resident(frame) => match frame.as_ref() {
                ObjectFrame::Spots(spots) => Ok(Some(Arc::clone(spots))),
                ObjectFrame::Surfaces(_)
                | ObjectFrame::Filaments(_)
                | ObjectFrame::Cells(_)
                | ObjectFrame::Spines(_) => Ok(None),
            },
            Self::Paged { page, .. } => Ok(Some(self.load(page)?.spots())),
        }
    }

    fn load(&self, page: &Page<SpotPage>) -> Result<Arc<SpotPage>, grana_base::fault::Fault> {
        page.load().map_err(fault)
    }
}

pub(crate) fn spot_store() -> Result<Arc<SpillStore>, grana_base::fault::Fault> {
    SpillStore::temporary(SPOT_BUDGET).map_err(fault)
}

pub(crate) fn open_store() -> Result<Arc<SpillStore>, grana_base::fault::Fault> {
    spot_store()
}

pub(crate) fn place(
    store: Option<&Arc<SpillStore>>,
    frame: Arc<ObjectFrame>,
) -> Result<Frame, grana_base::fault::Fault> {
    match (frame.as_ref(), store) {
        (ObjectFrame::Spots(spots), Some(store)) => Frame::paged(store, Arc::clone(spots)),
        (ObjectFrame::Spots(_), None) => Ok(Frame::resident(frame)),
        (ObjectFrame::Surfaces(_), _) => Ok(Frame::resident(frame)),
        (ObjectFrame::Filaments(_), _) => Ok(Frame::resident(frame)),
        (ObjectFrame::Cells(_), _) => Ok(Frame::resident(frame)),
        (ObjectFrame::Spines(_), _) => Ok(Frame::resident(frame)),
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

fn digests_equal(left: &Page<SpotPage>, right: &Page<SpotPage>) -> bool {
    match (left.digest(), right.digest()) {
        (Ok(wanted), Ok(held)) => wanted == held,
        (Err(error), _) | (_, Err(error)) => {
            grana_base::alert!("the spot frames cannot be compared: {error}");
            false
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
                Arc::ptr_eq(left, right) || digests_equal(left, right)
            }
            (Self::Resident(frame), Self::Paged { page, .. })
            | (Self::Paged { page, .. }, Self::Resident(frame)) => match frame.as_ref() {
                ObjectFrame::Spots(spots) => match page.digest() {
                    Ok(wanted) => match Digest::of_payload(&SpotPage::new(Arc::clone(spots))) {
                        Ok(held) => wanted == held,
                        Err(error) => {
                            grana_base::alert!("the spot frames cannot be compared: {error}");
                            false
                        }
                    },
                    Err(error) => {
                        grana_base::alert!("the spot frames cannot be compared: {error}");
                        false
                    }
                },
                ObjectFrame::Surfaces(_)
                | ObjectFrame::Filaments(_)
                | ObjectFrame::Cells(_)
                | ObjectFrame::Spines(_) => false,
            },
        }
    }
}
