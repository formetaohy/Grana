use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::Arc;

use grana_base::codec::Encoder;
use grana_base::sync::Cancel;
use grana_measure::{
    ColocPair, ColocSeries, ColocSettings, ColocThresholds, ObjectColoc, RelationField,
};
use grana_object::{RelationFrame, TrackSet};
use grana_scene::{
    ColocState, DistanceProfileEntry, Drifts, LabelExport, LocalizationSource, MaskFilter,
    MorphProfile, ObjectSetId, Registration, SetState,
};
use grana_store::SpillStore;

use crate::codec::{Decode, Encode, Reader};
use crate::error::Error;
use crate::project::LocalizationRecord;

const MAGIC: &[u8; 9] = b"granastep";
const VERSION: u32 = 3;
const VERSION_BYTES: usize = size_of::<u32>();
const LENGTH: usize = size_of::<u64>();
const HEADER: usize = MAGIC.len() + VERSION_BYTES + LENGTH;
const RAW_LIMIT: u64 = 16 << 30;
const COMPRESSION_LEVEL: i32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StepPosition {
    pub cursor: u32,
    pub track: Option<u64>,
}

impl StepPosition {
    pub fn enter(cursor: usize) -> Self {
        Self {
            cursor: cursor as u32,
            track: None,
        }
    }

    pub fn tracking(cursor: usize, set: u64) -> Self {
        Self {
            cursor: cursor as u32,
            track: Some(set),
        }
    }

    pub fn cursor(self) -> usize {
        self.cursor as usize
    }
}

#[derive(Debug, PartialEq)]
pub struct TrackPatch {
    pub set: u64,
    pub tracks: Option<TrackSet>,
}

#[derive(Debug, PartialEq)]
pub struct RelationFramePatch {
    pub time: u32,
    pub frame: RelationFrame,
}

#[derive(Debug, PartialEq)]
pub struct RelationPatch {
    pub source: u64,
    pub target: u64,
    pub shift: i32,
    pub frames: Vec<RelationFramePatch>,
}

#[derive(Debug, PartialEq)]
pub struct ColocPatch {
    pub pair: ColocPair,
    pub settings: ColocSettings,
    pub thresholds: ColocThresholds,
    pub series: ColocSeries,
}

#[derive(Debug, PartialEq)]
pub struct ObjectColocPatch {
    pub set: u64,
    pub coloc: ObjectColoc,
}

#[derive(Debug, PartialEq)]
pub struct LabelExportPatch {
    pub set: u64,
    pub export: LabelExport,
}

#[derive(Debug, PartialEq)]
pub struct StepPatch {
    pub from: StepPosition,
    pub to: StepPosition,
    pub summary: String,
    pub sets: Vec<SetState>,
    pub tracks: Vec<TrackPatch>,
    pub localization_sources: Vec<(u64, LocalizationSource)>,
    pub localizations: Vec<LocalizationRecord>,
    pub drifts: Option<Drifts>,
    pub registration: Option<Registration>,
    pub coloc: Option<ColocState>,
    pub coloc_steps: Vec<ColocPatch>,
    pub relations: Vec<RelationPatch>,
    pub object_colocs: Vec<ObjectColocPatch>,
    pub label_exports: Vec<LabelExportPatch>,
    pub distance_profiles: Option<Vec<DistanceProfileEntry>>,
    pub profiles: Option<Vec<MorphProfile>>,
    pub mask: Option<u64>,
    pub mask_radius: f32,
    pub mask_filter: Option<MaskFilter>,
}

impl StepPatch {
    pub fn new(from: StepPosition, to: StepPosition, summary: String) -> Self {
        Self {
            from,
            to,
            summary,
            sets: Vec::new(),
            tracks: Vec::new(),
            localization_sources: Vec::new(),
            localizations: Vec::new(),
            drifts: None,
            registration: None,
            coloc: None,
            coloc_steps: Vec::new(),
            relations: Vec::new(),
            object_colocs: Vec::new(),
            label_exports: Vec::new(),
            distance_profiles: None,
            profiles: None,
            mask: None,
            mask_radius: 0.0,
            mask_filter: None,
        }
    }
}

impl Encode for StepPosition {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.u32(self.cursor);
        match self.track {
            Some(set) => {
                writer.bool(true);
                writer.u64(set);
            }
            None => writer.bool(false),
        }
    }
}

impl Decode for StepPosition {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let cursor = reader.u32()?;
        let track = match reader.bool()? {
            true => Some(reader.u64()?),
            false => None,
        };
        Ok(Self { cursor, track })
    }
}

impl Encode for TrackPatch {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.u64(self.set);
        self.tracks.encode(writer);
    }
}

impl Decode for TrackPatch {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        Ok(Self {
            set: reader.u64()?,
            tracks: Option::<TrackSet>::decode(reader)?,
        })
    }
}

impl Encode for RelationFramePatch {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.u32(self.time);
        self.frame.encode(writer);
    }
}

impl Decode for RelationFramePatch {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        Ok(Self {
            time: reader.u32()?,
            frame: RelationFrame::decode(reader)?,
        })
    }
}

impl Encode for RelationPatch {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.u64(self.source);
        writer.u64(self.target);
        writer.i32(self.shift);
        self.frames.encode(writer);
    }
}

impl Decode for RelationPatch {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let source = reader.u64()?;
        let target = reader.u64()?;
        if source == 0 || target == 0 {
            return Err("a relation patch names a zero object set");
        }
        Ok(Self {
            source,
            target,
            shift: reader.i32()?,
            frames: Vec::<RelationFramePatch>::decode(reader)?,
        })
    }
}

impl Encode for ColocPatch {
    fn encode(&self, writer: &mut Encoder<'_>) {
        self.pair.encode(writer);
        self.settings.encode(writer);
        self.thresholds.encode(writer);
        self.series.encode(writer);
    }
}

impl Decode for ColocPatch {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let pair = ColocPair::decode(reader)?;
        let settings = ColocSettings::decode(reader)?;
        let thresholds = ColocThresholds::decode(reader)?;
        let series = ColocSeries::decode(reader)?;
        if series.pair() != pair {
            return Err("a colocalization patch names two different channel pairs");
        }
        Ok(Self {
            pair,
            settings,
            thresholds,
            series,
        })
    }
}

impl Encode for ObjectColocPatch {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.u64(self.set);
        self.coloc.encode(writer);
    }
}

impl Decode for ObjectColocPatch {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let set = reader.u64()?;
        if set == 0 {
            return Err("an object colocalization patch names a zero object set");
        }
        Ok(Self {
            set,
            coloc: ObjectColoc::decode(reader)?,
        })
    }
}

impl Encode for LabelExportPatch {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.u64(self.set);
        self.export.encode(writer);
    }
}

impl Decode for LabelExportPatch {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let set = reader.u64()?;
        if set == 0 {
            return Err("a label export patch names a zero object set");
        }
        Ok(Self {
            set,
            export: LabelExport::decode(reader)?,
        })
    }
}

impl Encode for MaskFilter {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.u64(self.target().raw());
        writer.i32(self.shift());
        writer.u8(self.field().index());
        for value in self.range() {
            writer.f64(value);
        }
    }
}

impl Decode for MaskFilter {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        const FAULT: &str = "the step checkpoint carries a mask filter outside its domain";
        let target = ObjectSetId::from_raw(reader.u64()?).ok_or(FAULT)?;
        let shift = reader.i32()?;
        let field = RelationField::from_index(reader.u8()?).ok_or(FAULT)?;
        let minimum = reader.f64()?;
        let maximum = reader.f64()?;
        if !RelationField::CONTINUOUS.contains(&field)
            || !minimum.is_finite()
            || !maximum.is_finite()
            || minimum > maximum
        {
            return Err(FAULT);
        }
        Ok(MaskFilter::new(target, shift, field, minimum, maximum))
    }
}

impl Encode for StepPatch {
    fn encode(&self, writer: &mut Encoder<'_>) {
        self.from.encode(writer);
        self.to.encode(writer);
        writer.string(&self.summary);
        self.sets.encode(writer);
        self.tracks.encode(writer);
        writer.count(self.localization_sources.len());
        for (set, source) in &self.localization_sources {
            writer.u64(*set);
            source.encode(writer);
        }
        self.localizations.encode(writer);
        self.drifts.encode(writer);
        self.registration.encode(writer);
        self.coloc.encode(writer);
        self.coloc_steps.encode(writer);
        self.relations.encode(writer);
        self.object_colocs.encode(writer);
        self.label_exports.encode(writer);
        self.distance_profiles.encode(writer);
        self.profiles.encode(writer);
        match self.mask {
            Some(mask) => {
                writer.bool(true);
                writer.u64(mask);
            }
            None => writer.bool(false),
        }
        writer.f32(self.mask_radius);
        self.mask_filter.encode(writer);
    }
}

impl Decode for StepPatch {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let from = StepPosition::decode(reader)?;
        let to = StepPosition::decode(reader)?;
        let summary = reader.string()?;
        let sets = Vec::<SetState>::decode(reader)?;
        let tracks = Vec::<TrackPatch>::decode(reader)?;
        let source_count = reader.count(8)?;
        let mut localization_sources = Vec::with_capacity(source_count.min(64));
        for _ in 0..source_count {
            let set = reader.u64()?;
            let source = LocalizationSource::decode(reader)?;
            localization_sources.push((set, source));
        }
        let localizations = Vec::<LocalizationRecord>::decode(reader)?;
        let drifts = Option::<Drifts>::decode(reader)?;
        let registration = Option::<Registration>::decode(reader)?;
        let coloc = Option::<ColocState>::decode(reader)?;
        let coloc_steps = Vec::<ColocPatch>::decode(reader)?;
        let relations = Vec::<RelationPatch>::decode(reader)?;
        let object_colocs = Vec::<ObjectColocPatch>::decode(reader)?;
        let label_exports = Vec::<LabelExportPatch>::decode(reader)?;
        let distance_profiles = Option::<Vec<DistanceProfileEntry>>::decode(reader)?;
        let profiles = Option::<Vec<MorphProfile>>::decode(reader)?;
        let mask = match reader.bool()? {
            true => Some(reader.u64()?),
            false => None,
        };
        let mask_radius = reader.f32()?;
        let mask_filter = Option::<MaskFilter>::decode(reader)?;
        Ok(Self {
            from,
            to,
            summary,
            sets,
            tracks,
            localization_sources,
            localizations,
            drifts,
            registration,
            coloc,
            coloc_steps,
            relations,
            object_colocs,
            label_exports,
            distance_profiles,
            profiles,
            mask,
            mask_radius,
            mask_filter,
        })
    }
}

pub fn write_patch(path: &Path, patch: &StepPatch) -> Result<(), Error> {
    let write = |detail: String| Error::Write {
        path: path.to_path_buf(),
        detail,
    };
    match write_patch_within(path, patch, RAW_LIMIT as usize)? {
        true => Ok(()),
        false => Err(write(format!(
            "the step checkpoint payload exceeds the {RAW_LIMIT} byte limit"
        ))),
    }
}

pub fn write_patch_within(path: &Path, patch: &StepPatch, limit: usize) -> Result<bool, Error> {
    let write = |detail: String| Error::Write {
        path: path.to_path_buf(),
        detail,
    };
    let atomic = grana_file::Atomic::file(path).map_err(|error| write(error.to_string()))?;
    let mut file =
        std::fs::File::create(atomic.staging()).map_err(|error| write(error.to_string()))?;
    file.write_all(MAGIC)
        .map_err(|error| write(error.to_string()))?;
    file.write_all(&VERSION.to_le_bytes())
        .map_err(|error| write(error.to_string()))?;
    file.write_all(&[0u8; LENGTH])
        .map_err(|error| write(error.to_string()))?;
    let mut encoder =
        zstd::Encoder::new(file, COMPRESSION_LEVEL).map_err(|error| write(error.to_string()))?;
    encoder
        .include_checksum(true)
        .map_err(|error| write(error.to_string()))?;
    let cancel = Cancel::new();
    let raw = {
        let mut progress = |_: usize| {};
        let mut writer = Encoder::stream(&mut encoder, &cancel, &mut progress).bounded(limit);
        patch.encode(&mut writer);
        if writer.limited() {
            return Ok(false);
        }
        if let Some(fault) = writer.fault() {
            return Err(write(fault.to_string()));
        }
        writer.len()
    };
    if raw > limit {
        return Ok(false);
    }
    let mut file = encoder.finish().map_err(|error| write(error.to_string()))?;
    file.seek(SeekFrom::Start((MAGIC.len() + VERSION_BYTES) as u64))
        .map_err(|error| write(error.to_string()))?;
    file.write_all(&(raw as u64).to_le_bytes())
        .map_err(|error| write(error.to_string()))?;
    file.flush().map_err(|error| write(error.to_string()))?;
    file.sync_all().map_err(|error| write(error.to_string()))?;
    drop(file);
    atomic.commit().map_err(|error| write(error.to_string()))?;
    Ok(true)
}

pub fn read_patch(
    path: &Path,
    store: Arc<SpillStore>,
    cancel: &Cancel,
) -> Result<StepPatch, Error> {
    let format = |detail: &str| {
        if cancel.cancelled() {
            return Error::Cancelled;
        }
        Error::Format {
            path: path.to_path_buf(),
            detail: detail.to_string(),
        }
    };
    let read = |detail: String| {
        if cancel.cancelled() {
            return Error::Cancelled;
        }
        Error::Read {
            path: path.to_path_buf(),
            detail,
        }
    };
    let mut file = std::fs::File::open(path).map_err(|error| read(error.to_string()))?;
    let mut header = [0u8; HEADER];
    file.read_exact(&mut header)
        .map_err(|_| format("the file does not carry a grana step checkpoint header"))?;
    if &header[..MAGIC.len()] != MAGIC {
        return Err(format(
            "the file does not carry a grana step checkpoint header",
        ));
    }
    let mut version = [0u8; VERSION_BYTES];
    version.copy_from_slice(&header[MAGIC.len()..MAGIC.len() + VERSION_BYTES]);
    let version = u32::from_le_bytes(version);
    if version != VERSION {
        return Err(format(&format!(
            "the step checkpoint was written by schema {version}, and this build reads schema {VERSION}"
        )));
    }
    let start = MAGIC.len() + VERSION_BYTES;
    let mut length = [0u8; LENGTH];
    length.copy_from_slice(&header[start..start + LENGTH]);
    let raw_length = u64::from_le_bytes(length);
    if raw_length > RAW_LIMIT {
        return Err(format(
            "the step checkpoint declares an impossible payload size",
        ));
    }
    let raw_length = usize::try_from(raw_length)
        .map_err(|_| format("the step checkpoint declares an impossible payload size"))?;
    let mut decoder = zstd::Decoder::new(file)
        .map_err(|error| format(&format!("the payload does not decompress: {error}")))?;
    let mut report = |_: usize| {};
    let mut reader = Reader::new(&mut decoder, raw_length, store, cancel, &mut report);
    let patch = StepPatch::decode(&mut reader).map_err(format)?;
    reader.done().map_err(format)?;
    Ok(patch)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn step_patch_round_trips_positions_mask_and_summary() {
        let root =
            std::env::temp_dir().join(format!("grana-step-patch-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("step.bin");
        let mut patch = StepPatch::new(
            StepPosition::enter(0),
            StepPosition::tracking(0, 1),
            "from=StepPosition { cursor: 0, track: None }|summary".to_string(),
        );
        patch.mask = Some(3);
        patch.mask_radius = 1.5;
        patch.mask_filter = Some(MaskFilter::new(
            ObjectSetId::from_raw(2).unwrap(),
            1,
            RelationField::Distance,
            1.0,
            2.0,
        ));
        patch.relations.push(RelationPatch {
            source: 1,
            target: 2,
            shift: 1,
            frames: vec![RelationFramePatch {
                time: 0,
                frame: RelationFrame::empty(
                    grana_object::ObjectIds::empty(),
                    grana_object::ObjectIds::empty(),
                ),
            }],
        });
        patch.label_exports.push(LabelExportPatch {
            set: 1,
            export: LabelExport::new("labels/out.ome.zarr", 2, 3),
        });
        write_patch(&path, &patch).unwrap();
        let store = SpillStore::memory();
        let cancel = Cancel::new();
        let decoded = read_patch(&path, store, &cancel).unwrap();
        assert_eq!(decoded, patch);
        let _ = std::fs::remove_dir_all(&root);
    }
}
