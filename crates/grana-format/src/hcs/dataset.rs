//! `Dataset` over a parsed plate: one image per field of view, planes read lazily from the
//! plate's TIFF files, `check` against the index, the plate layout for `info` → `plate`.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use crate::core::experiment::{
    Acquisition, Experiment, ExperimentInstrument, Method, Origin, Sample,
};
use crate::core::model::{
    CheckReport, FileInfo, Finding, FormatDescriptor, ImageInfo, LsEntry, PhysicalSize,
};
use crate::core::plate::{PlateSummary, PlateWell, row_name, well_name};
use crate::core::reader::{Dataset, PlaneIndex};
use crate::core::region::Region;
use crate::core::{Error, Fs, PixelType, Plane, ProvenanceMap, Result, Source};
use serde_json::{Value, json};

use crate::hcs::model::{HcsPlate, PlaneSlot, list_names, mark_missing};
use crate::hcs::planes::{blank_plane, check_file, page_shape, read_file_plane, read_file_region};

/// Plates kept parsed for further opens of the same index (parallel reads open one handle per
/// worker thread; the MCP server opens the same plate for every call).
const CACHE_PLATES: usize = 4;

type CacheKey = (
    String,
    PathBuf,
    u64,
    Option<std::time::SystemTime>,
    Option<std::time::SystemTime>,
);

static CACHE: Mutex<Vec<(CacheKey, Arc<HcsPlate>)>> = Mutex::new(Vec::new());

/// A parsed plate from the cache, or `parse()`'s result (then cached). The key covers the
/// index's size and modification time and the plate folder's modification time, so a plate
/// that changes on disk is parsed again. Sources without modification times are not cached.
pub fn cached(
    format: &str,
    fs: &Fs,
    index: &Path,
    root: &Path,
    parse: impl FnOnce() -> Result<HcsPlate>,
) -> Result<Arc<HcsPlate>> {
    let meta = fs.metadata(index).ok();
    let key: Option<CacheKey> = meta.as_ref().and_then(|m| {
        let mt = m.modified().ok()?;
        let dt = fs.metadata(root).ok().and_then(|d| d.modified().ok());
        Some((
            format.to_string(),
            index.to_path_buf(),
            m.len(),
            Some(mt),
            dt,
        ))
    });
    if let Some(k) = &key {
        let c = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, p)) = c.iter().find(|(ck, _)| ck == k) {
            return Ok(Arc::clone(p));
        }
    }
    let p = Arc::new(parse()?);
    if let Some(k) = key {
        let mut c = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
        c.retain(|(ck, _)| ck != &k);
        c.push((k, Arc::clone(&p)));
        if c.len() > CACHE_PLATES {
            c.remove(0);
        }
    }
    Ok(p)
}

fn path_of(root: &Path, name: &str) -> PathBuf {
    let mut path = root.to_path_buf();
    for part in name
        .split(['/', '\\'])
        .filter(|s| !s.is_empty() && *s != "..")
    {
        path.push(part);
    }
    path
}

/// Finish a freshly parsed plate: find which plane files exist (one listing of the plate
/// folder, plus one per sub-folder the index names), and take the sample type from one plane
/// file's header when the index does not say it.
pub fn finish(mut plate: HcsPlate, fs: &Fs, plane_name_test: fn(&str) -> bool) -> Result<HcsPlate> {
    let mut dirs: BTreeSet<String> = BTreeSet::new();
    for f in &plate.fields {
        for s in &f.planes {
            for pf in s.files() {
                dirs.insert(
                    pf.name
                        .rsplit_once('/')
                        .map_or(String::new(), |(d, _)| d.to_string()),
                );
            }
        }
    }
    let mut present: HashSet<String> = HashSet::new();
    let mut listed_root = HashSet::new();
    for d in &dirs {
        let names = list_names(fs, &plate.path_of(d));
        for n in names {
            if d.is_empty() {
                listed_root.insert(n.clone());
                present.insert(n);
            } else {
                present.insert(format!("{d}/{n}"));
            }
        }
    }
    mark_missing(&mut plate, &present);
    if plate.unindexed_files.is_empty() && !dirs.is_empty() {
        let named: HashSet<String> = plate
            .fields
            .iter()
            .flat_map(|f| f.planes.iter())
            .flat_map(|slot| slot.files())
            .map(|pf| pf.name.clone())
            .collect();
        let mut extra: Vec<String> = listed_root
            .iter()
            .filter(|n| plane_name_test(n) && !named.contains(*n))
            .cloned()
            .collect();
        extra.sort();
        plate.unindexed_files = extra;
    }
    let mut tiled_fields = 0u64;
    let mut tile_files = 0u64;
    let format_id = plate.format_id;
    let root = plate.root.clone();
    let pixel_size = plate.pixel_size_um;
    let plate_width = plate.size_x;
    let plate_height = plate.size_y;
    for f in &mut plate.fields {
        if !f.planes.iter().any(PlaneSlot::is_tiled) {
            continue;
        }
        tiled_fields += 1;
        let [Some(pixel_x), Some(pixel_y)] = pixel_size else {
            return Err(Error::corrupt(
                format_id,
                "a tiled field needs the index's pixel size to place its tiles",
            ));
        };
        if pixel_x <= 0.0 || pixel_y <= 0.0 {
            return Err(Error::corrupt(
                format_id,
                "a tiled field has a non-positive pixel size",
            ));
        }
        let mut tile_shape: Option<(u32, u32, PixelType)> = None;
        let mut positions: Vec<[f64; 2]> = Vec::new();
        for slot in &f.planes {
            let PlaneSlot::Tiled { tiles, .. } = slot else {
                continue;
            };
            for tile in tiles {
                let [Some(x), Some(y), _] = tile.position_um else {
                    return Err(Error::corrupt(
                        format_id,
                        format!(
                            "a tile ({}) of a tiled field records no stage position",
                            tile.name
                        ),
                    ));
                };
                positions.push([x, y]);
                if tile_shape.is_none()
                    && !tile.missing
                    && let Ok(shape) = page_shape(fs, &path_of(&root, &tile.name), tile.page)
                {
                    tile_shape = Some((shape.width, shape.height, shape.pixel_type));
                }
            }
        }
        if positions.is_empty() {
            continue;
        }
        let (tile_width, tile_height) = match tile_shape {
            Some((w, h, _)) => (w, h),
            None if plate_width > 0 && plate_height > 0 => (plate_width, plate_height),
            None => {
                return Err(Error::corrupt(
                    format_id,
                    "no tile file of a tiled field is readable and the plate records no tile size",
                ));
            }
        };
        let min_x = positions
            .iter()
            .map(|position| position[0])
            .fold(f64::INFINITY, f64::min);
        let max_y = positions
            .iter()
            .map(|position| position[1])
            .fold(f64::NEG_INFINITY, f64::max);
        let offset = |position: [f64; 2]| -> Result<[u32; 2]> {
            let x = ((position[0] - min_x) / pixel_x).round();
            let y = ((max_y - position[1]) / pixel_y).round();
            let fit = |value: f64| -> Result<u32> {
                if !value.is_finite() || value < 0.0 || value > f64::from(u32::MAX) {
                    return Err(Error::corrupt(
                        format_id,
                        "tile stage positions cannot be placed on a pixel canvas with the index's pixel size",
                    ));
                }
                Ok(value as u32)
            };
            Ok([fit(x)?, fit(y)?])
        };
        let mut canvas_width = 0u32;
        let mut canvas_height = 0u32;
        for slot in &f.planes {
            let PlaneSlot::Tiled { tiles, .. } = slot else {
                continue;
            };
            for tile in tiles {
                let [Some(x), Some(y), _] = tile.position_um else {
                    unreachable!("tile positions were checked above");
                };
                let [ox, oy] = offset([x, y])?;
                let right = ox.checked_add(tile_width).ok_or_else(|| {
                    Error::corrupt(format_id, "a stitched field is wider than u32")
                })?;
                let bottom = oy.checked_add(tile_height).ok_or_else(|| {
                    Error::corrupt(format_id, "a stitched field is taller than u32")
                })?;
                canvas_width = canvas_width.max(right);
                canvas_height = canvas_height.max(bottom);
            }
        }
        for slot in &mut f.planes {
            let PlaneSlot::Tiled {
                width,
                height,
                tiles,
            } = slot
            else {
                continue;
            };
            *width = canvas_width;
            *height = canvas_height;
            for tile in tiles.iter_mut() {
                let [Some(x), Some(y), _] = tile.position_um else {
                    unreachable!("tile positions were checked above");
                };
                tile.offset = offset([x, y])?;
            }
            tiles.sort_by(|a, b| {
                (a.offset[1], a.offset[0], &a.name).cmp(&(b.offset[1], b.offset[0], &b.name))
            });
            tile_files += tiles.len() as u64;
        }
        f.size_x = canvas_width;
        f.size_y = canvas_height;
    }
    if tiled_fields > 0 {
        plate.notes.push(format!(
            "{tiled_fields} tiled field(s) stitched from {tile_files} tile plane file(s)"
        ));
    }
    if plate.pixel_type.is_none()
        || plate.size_x == 0
        || plate
            .pixel_source
            .as_deref()
            .is_some_and(|s| !s.starts_with("plane"))
    {
        let first = plate
            .fields
            .iter()
            .flat_map(|f| f.planes.iter())
            .flat_map(|slot| slot.files())
            .find(|pf| !pf.missing)
            .cloned();
        if let Some(pf) = first
            && let Ok(shape) = page_shape(fs, &plate.path_of(&pf.name), pf.page)
        {
            if plate.size_x != 0 && (plate.size_x != shape.width || plate.size_y != shape.height) {
                plate.notes.push(format!(
                    "the index says {}x{} pixels but plane file {} is {}x{}; the file's size is used",
                    plate.size_x, plate.size_y, pf.name, shape.width, shape.height
                ));
            }
            plate.size_x = shape.width;
            plate.size_y = shape.height;
            plate.pixel_type = Some(shape.pixel_type);
            plate.pixel_source = Some(format!("plane file header ({})", pf.name));
        }
    }
    if plate.pixel_type.is_none() {
        plate.pixel_type = Some(PixelType::Uint16);
        plate.pixel_source = Some("assumed".into());
        plate.notes.push(
            "no plane file of the plate is on disk: the sample type is assumed to be uint16".into(),
        );
    }
    for field in &mut plate.fields {
        if field.size_x == 0 {
            field.size_x = plate.size_x;
        }
        if field.size_y == 0 {
            field.size_y = plate.size_y;
        }
    }
    Ok(plate)
}

/// An open plate.
pub struct HcsDataset {
    plate: Arc<HcsPlate>,
    fs: Fs,
    descriptor: FormatDescriptor,
}

impl std::fmt::Debug for HcsDataset {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HcsDataset")
            .field("format", &self.plate.format_id)
            .field("source", &self.plate.source)
            .field("fields", &self.plate.fields.len())
            .finish_non_exhaustive()
    }
}

/// Counts of plane states over the plate.
#[derive(Debug, Default, Clone, Copy)]
struct Counts {
    present: u64,
    missing: u64,
    not_recorded: u64,
    not_acquired: u64,
}

impl HcsDataset {
    /// Wrap a parsed plate.
    pub fn new(plate: Arc<HcsPlate>, fs: Fs, descriptor: FormatDescriptor) -> Self {
        HcsDataset {
            plate,
            fs,
            descriptor,
        }
    }

    /// The parsed plate.
    pub fn plate_model(&self) -> &HcsPlate {
        &self.plate
    }

    fn counts(&self) -> Counts {
        let mut c = Counts::default();
        for f in &self.plate.fields {
            for s in &f.planes {
                match s {
                    PlaneSlot::File(_) => c.present += 1,
                    PlaneSlot::Tiled { tiles, .. } => {
                        if tiles.iter().any(|tile| tile.missing) {
                            c.missing += 1;
                        } else {
                            c.present += 1;
                        }
                    }
                    PlaneSlot::Missing { .. } => c.missing += 1,
                    PlaneSlot::NotRecorded => c.not_recorded += 1,
                    PlaneSlot::NotAcquired => c.not_acquired += 1,
                }
            }
        }
        c
    }

    #[allow(clippy::many_single_char_names)] // c, z, t: plane coordinates
    fn image_info(&self, i: usize) -> ImageInfo {
        let p = &*self.plate;
        let f = &p.fields[i];
        let pt = p.pixel_type.unwrap_or(PixelType::Uint16);
        let width = if f.size_x > 0 { f.size_x } else { p.size_x };
        let height = if f.size_y > 0 { f.size_y } else { p.size_y };
        let mut im = ImageInfo::new(i as u32, width, height, pt);
        let well = well_name(f.row, f.column);
        im.name = Some(format!("{well} field {}", f.field));
        im.size_c = p.channels.len() as u32;
        im.size_z = p.size_z;
        im.size_t = p.size_t;
        im.channels = p.channels.clone();
        im.physical_size = PhysicalSize::micrometres(
            p.pixel_size_um[0],
            p.pixel_size_um[1],
            p.z_step_um.filter(|_| p.size_z > 1),
        );
        im.time_increment_s = p.time_increment_s.filter(|_| p.size_t > 1);
        im.objective.clone_from(&p.objective);
        im.instrument = Some(p.instrument.clone());
        im.acquired_at = f.acquired_at.clone().or_else(|| p.started_at.clone());
        let mut im = im.finish();
        let ex = &mut im.extra;
        if let Some(id) = &p.id {
            ex.insert("plate".into(), json!(id));
        }
        ex.insert("well".into(), json!(well));
        ex.insert("row".into(), json!(row_name(f.row)));
        ex.insert("column".into(), json!(f.column + 1));
        ex.insert("row_index".into(), json!(f.row));
        ex.insert("column_index".into(), json!(f.column));
        ex.insert("field".into(), json!(f.field));
        ex.insert("field_index".into(), json!(f.field_index));
        if f.planes.iter().any(PlaneSlot::is_tiled) {
            let tiles = f
                .planes
                .iter()
                .find_map(|slot| match slot {
                    PlaneSlot::Tiled { tiles, .. } => Some(tiles.len()),
                    _ => None,
                })
                .unwrap_or(0);
            ex.insert("tiled".into(), json!(true));
            ex.insert("tiles_per_plane".into(), json!(tiles));
            if p.size_x > 0 && p.size_y > 0 {
                ex.insert("tile_size".into(), json!([p.size_x, p.size_y]));
            }
        }
        if let Some(x) = f.position_um[0] {
            ex.insert("position_x_um".into(), json!(x));
        }
        if let Some(y) = f.position_um[1] {
            ex.insert("position_y_um".into(), json!(y));
        }
        let mut missing = Vec::new();
        let mut absent = Vec::new();
        let mut not_recorded = 0u64;
        for (s, slot) in f.planes.iter().enumerate() {
            let (c, z, t) = p.plane_of(s);
            match slot {
                PlaneSlot::Missing { .. } => missing.push(json!([c, z, t])),
                PlaneSlot::Tiled { tiles, .. } if tiles.iter().any(|tile| tile.missing) => {
                    missing.push(json!([c, z, t]));
                }
                PlaneSlot::NotRecorded => {
                    not_recorded += 1;
                    absent.push(json!([c, z, t]));
                }
                PlaneSlot::NotAcquired => absent.push(json!([c, z, t])),
                PlaneSlot::File(_) | PlaneSlot::Tiled { .. } => {}
            }
        }
        if !missing.is_empty() {
            ex.insert("planes_missing".into(), json!(missing.len()));
            if (missing.len() as u64) < im.plane_count {
                ex.insert("missing_planes".into(), Value::Array(missing));
            }
        }
        if !absent.is_empty() {
            ex.insert("absent_planes".into(), Value::Array(absent));
        }
        if not_recorded > 0 {
            ex.insert("planes_not_recorded".into(), json!(not_recorded));
        }
        im
    }

    fn slot(&self, image: u32, index: PlaneIndex) -> Result<&PlaneSlot> {
        let p = &*self.plate;
        let f = p.fields.get(image as usize).ok_or_else(|| {
            Error::Usage(format!(
                "image {image} does not exist (the plate has {} fields of view)",
                p.fields.len()
            ))
        })?;
        if index.c >= p.channels.len() as u32 || index.z >= p.size_z || index.t >= p.size_t {
            return Err(Error::Usage(format!(
                "plane c={} z={} t={} is out of range (c < {}, z < {}, t < {})",
                index.c,
                index.z,
                index.t,
                p.channels.len(),
                p.size_z,
                p.size_t
            )));
        }
        Ok(&f.planes[p.slot(index.c, index.z, index.t)])
    }

    fn where_is(&self, image: u32, index: PlaneIndex) -> String {
        let f = &self.plate.fields[image as usize];
        format!(
            "well {} field {}, c={} z={} t={}",
            well_name(f.row, f.column),
            f.field,
            index.c,
            index.z,
            index.t
        )
    }
}

fn check_plate_board(p: &HcsPlate, r: &mut CheckReport) {
    r.performed(
        "every field lies inside the declared plate bounds, every declared well holds images and every field carries the full channel/z/time plane grid",
    );
    if p.fields.is_empty() {
        r.push(Finding::error(
            "empty_plate",
            "the plate index names no field of view with image data",
        ));
    }
    let expected_planes = p.planes_per_field();
    let mut out_of_bounds = 0u64;
    let mut wrong_grid = 0u64;
    let mut first_oob: Option<String> = None;
    let mut first_grid: Option<String> = None;
    for f in &p.fields {
        if (p.rows > 0 && f.row >= p.rows) || (p.columns > 0 && f.column >= p.columns) {
            out_of_bounds += 1;
            first_oob.get_or_insert_with(|| {
                format!(
                    "well {} field {} outside {}x{}",
                    well_name(f.row, f.column),
                    f.field,
                    p.rows,
                    p.columns
                )
            });
        }
        if f.planes.len() != expected_planes {
            wrong_grid += 1;
            first_grid.get_or_insert_with(|| {
                format!(
                    "well {} field {} holds {} of {expected_planes} planes",
                    well_name(f.row, f.column),
                    f.field,
                    f.planes.len()
                )
            });
        }
    }
    if out_of_bounds > 0 {
        r.push(Finding::error(
            "plate_bounds",
            format!(
                "{out_of_bounds} field(s) lie outside the declared {}x{} plate (e.g. {})",
                p.rows,
                p.columns,
                first_oob.unwrap_or_default()
            ),
        ));
    }
    if wrong_grid > 0 {
        r.push(Finding::error(
            "incomplete_plane_grid",
            format!(
                "{wrong_grid} field(s) do not carry every channel/z/time plane (e.g. {})",
                first_grid.unwrap_or_default()
            ),
        ));
    }
    let imaged: BTreeSet<(u32, u32)> = p.fields.iter().map(|f| (f.row, f.column)).collect();
    let missing_wells: Vec<String> = p
        .declared_wells
        .iter()
        .filter(|well| !imaged.contains(well))
        .map(|(row, column)| well_name(*row, *column))
        .collect();
    if !missing_wells.is_empty() {
        r.push(Finding::warning(
            "well_not_imaged",
            format!(
                "{} declared well(s) hold no field of view: {}{}",
                missing_wells.len(),
                missing_wells
                    .iter()
                    .take(8)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", "),
                match missing_wells.len() > 8 {
                    true => " ...",
                    false => "",
                }
            ),
        ));
    }
}

impl Dataset for HcsDataset {
    fn info(&self) -> Result<FileInfo> {
        let p = &*self.plate;
        let images: Vec<ImageInfo> = (0..p.fields.len()).map(|i| self.image_info(i)).collect();
        let plane_count = images.iter().map(|i| i.plane_count).sum();
        let mut notes = p.notes.clone();
        let c = self.counts();
        let wells: BTreeSet<(u32, u32)> = p.fields.iter().map(|f| (f.row, f.column)).collect();
        notes.insert(
            0,
            format!(
                "plate {}: {} x {} wells ({}), {} wells imaged, {} fields of view (one image each), {} channel(s), {} plane(s) per field",
                p.id.as_deref().unwrap_or("(no id)"),
                p.rows,
                p.columns,
                p.plate_type.as_deref().unwrap_or("plate type not recorded"),
                wells.len(),
                p.fields.len(),
                p.channels.len(),
                p.planes_per_field()
            ),
        );
        if c.missing > 0 {
            notes.push(format!(
                "{} of {} plane files named by the index are not on disk (the copy is incomplete); reading them fails; `check` lists them",
                c.missing,
                c.missing + c.present
            ));
        }
        if c.not_recorded > 0 {
            notes.push(format!(
                "{} planes are listed by the index without an image (not recorded); they read as blank and are left out of statistics",
                c.not_recorded
            ));
        }
        if c.not_acquired > 0 {
            notes.push(format!(
                "{} planes were never acquired (channels imaged at fewer Z planes or time points than others: images[].extra.absent_planes); they read as blank and are left out of statistics",
                c.not_acquired
            ));
        }
        if !p.unindexed_files.is_empty() {
            notes.push(format!(
                "{} plane-like file(s) in the folder are not named by the index and are not read",
                p.unindexed_files.len()
            ));
        }
        let size_bytes = p.index_bytes;
        Ok(FileInfo {
            path: p.source.display().to_string(),
            size_bytes,
            format: self.descriptor.clone(),
            format_version: p.format_version.clone(),
            images,
            tables: Vec::new(),
            spectra: Vec::new(),
            traces: Vec::new(),
            plane_count,
            notes,
        })
    }

    fn vendor_metadata(&self) -> Result<Value> {
        Ok(self.plate.vendor.clone())
    }

    fn image_files(&self, image: u32) -> Option<Vec<std::path::PathBuf>> {
        let field = self.plate.fields.get(image as usize)?;
        let mut files = Vec::new();
        if self.plate.source.is_file() {
            files.push(self.plate.source.clone());
        }
        files.extend(self.plate.sidecars.iter().cloned());
        for slot in &field.planes {
            for file in slot.files() {
                if !file.missing {
                    files.push(self.plate.path_of(&file.name));
                }
            }
        }
        files.sort();
        files.dedup();
        Some(files)
    }

    fn provenance(&self) -> ProvenanceMap {
        let mut m = ProvenanceMap::new();
        for (k, s) in [
            ("images[].size_x", Source::Spec),
            ("images[].size_y", Source::Spec),
            ("images[].pixel_type", Source::Spec),
            ("images[].size_c", Source::Inferred),
            ("images[].size_z", Source::Inferred),
            ("images[].size_t", Source::Inferred),
            ("images[].name", Source::Inferred),
            ("images[].channels", Source::Inferred),
            ("images[].physical_size", Source::Inferred),
            ("images[].objective", Source::Inferred),
            ("images[].instrument", Source::Inferred),
            ("images[].acquired_at", Source::Inferred),
            ("images[].extra.well", Source::Inferred),
            ("images[].extra.field", Source::Inferred),
            ("images[].extra.position_x_um", Source::Inferred),
            ("images[].extra.position_y_um", Source::Inferred),
            ("plate", Source::Inferred),
        ] {
            m.insert(k.into(), s);
        }
        m
    }

    fn entries(&self) -> Result<Vec<LsEntry>> {
        let p = &*self.plate;
        let mut out = vec![LsEntry {
            kind: "index".into(),
            name: p.source.display().to_string(),
            offset: None,
            size: Some(p.index_bytes),
            image: None,
            details: json!({"format_version": p.format_version}),
        }];
        for s in &p.sidecars {
            out.push(LsEntry {
                kind: "metadata".into(),
                name: s.display().to_string(),
                offset: None,
                size: self.fs.metadata(s).ok().map(|m| m.len()),
                image: None,
                details: Value::Null,
            });
        }
        let mut wells: BTreeMap<(u32, u32), Vec<u32>> = BTreeMap::new();
        for (i, f) in p.fields.iter().enumerate() {
            wells.entry((f.row, f.column)).or_default().push(i as u32);
        }
        for ((r, c), imgs) in &wells {
            out.push(LsEntry {
                kind: "well".into(),
                name: well_name(*r, *c),
                offset: None,
                size: None,
                image: None,
                details: json!({"images": imgs}),
            });
        }
        for (i, f) in p.fields.iter().enumerate() {
            for (s, slot) in f.planes.iter().enumerate() {
                let (c, z, t) = p.plane_of(s);
                if matches!(slot, PlaneSlot::NotAcquired) {
                    continue;
                }
                if let PlaneSlot::Tiled {
                    width,
                    height,
                    tiles,
                } = slot
                {
                    for tile in tiles {
                        out.push(LsEntry {
                            kind: "plane-file".into(),
                            name: tile.name.clone(),
                            offset: None,
                            size: None,
                            image: Some(i as u32),
                            details: json!({
                                "well": well_name(f.row, f.column),
                                "field": f.field,
                                "c": c,
                                "z": z,
                                "t": t,
                                "state": if tile.missing { "missing" } else { "present" },
                                "tiled": true,
                                "canvas": [width, height],
                                "offset": tile.offset,
                            }),
                        });
                    }
                    continue;
                }
                out.push(LsEntry {
                    kind: "plane-file".into(),
                    name: slot.file_name().unwrap_or("").to_string(),
                    offset: None,
                    size: None,
                    image: Some(i as u32),
                    details: json!({"well": well_name(f.row, f.column), "field": f.field, "c": c, "z": z, "t": t, "state": slot.state()}),
                });
            }
        }
        for u in &p.unindexed_files {
            out.push(LsEntry {
                kind: "unindexed-file".into(),
                name: u.clone(),
                offset: None,
                size: None,
                image: None,
                details: Value::Null,
            });
        }
        Ok(out)
    }

    fn read_plane(&mut self, image: u32, index: PlaneIndex) -> Result<Plane> {
        let p = Arc::clone(&self.plate);
        let pt = p.pixel_type.unwrap_or(PixelType::Uint16);
        let slot = self.slot(image, index)?;
        let field = &p.fields[image as usize];
        let width = if field.size_x > 0 {
            field.size_x
        } else {
            p.size_x
        };
        let height = if field.size_y > 0 {
            field.size_y
        } else {
            p.size_y
        };
        match slot {
            PlaneSlot::File(pf) => {
                let path = p.path_of(&pf.name);
                let plane = read_file_plane(&self.fs, &path, pf.page)?;
                if plane.width != width
                    || plane.height != height
                    || plane.pixel_type != pt
                    || plane.samples_per_pixel != 1
                {
                    return Err(Error::corrupt(
                        p.format_id,
                        format!(
                            "plane file {} ({}) is {}x{} {} x{}, the plate is {}x{} {}",
                            pf.name,
                            self.where_is(image, index),
                            plane.width,
                            plane.height,
                            plane.pixel_type.ome_name(),
                            plane.samples_per_pixel,
                            width,
                            height,
                            pt.ome_name()
                        ),
                    ));
                }
                Ok(plane)
            }
            PlaneSlot::Tiled {
                width: canvas_width,
                height: canvas_height,
                tiles,
            } => {
                if let Some(tile) = tiles.iter().find(|tile| tile.missing) {
                    let path = p.path_of(&tile.name);
                    return Err(Error::io(
                        path,
                        std::io::Error::new(
                            std::io::ErrorKind::NotFound,
                            format!(
                                "the tile file {} of {} is not on disk: this copy of the plate is incomplete (`grana validate` reports every missing file)",
                                tile.name,
                                self.where_is(image, index)
                            ),
                        ),
                    ));
                }
                let mut out = blank_plane(*canvas_width, *canvas_height, pt)?;
                let sample_bytes = pt.bytes_per_sample();
                let out_row = out.row_bytes();
                for tile in tiles {
                    let plane = read_file_plane(&self.fs, &p.path_of(&tile.name), tile.page)?;
                    if plane.width != p.size_x
                        || plane.height != p.size_y
                        || plane.pixel_type != pt
                        || plane.samples_per_pixel != 1
                    {
                        return Err(Error::corrupt(
                            p.format_id,
                            format!(
                                "tile file {} ({}) is {}x{} {} x{}, expected a {}x{} {} tile of the {}x{} field",
                                tile.name,
                                self.where_is(image, index),
                                plane.width,
                                plane.height,
                                plane.pixel_type.ome_name(),
                                plane.samples_per_pixel,
                                p.size_x,
                                p.size_y,
                                pt.ome_name(),
                                canvas_width,
                                canvas_height
                            ),
                        ));
                    }
                    let right = tile.offset[0].checked_add(plane.width);
                    let bottom = tile.offset[1].checked_add(plane.height);
                    if right.is_none_or(|right| right > *canvas_width)
                        || bottom.is_none_or(|bottom| bottom > *canvas_height)
                    {
                        return Err(Error::corrupt(
                            p.format_id,
                            format!(
                                "tile file {} at offset {:?} falls outside its {}x{} field canvas",
                                tile.name, tile.offset, canvas_width, canvas_height
                            ),
                        ));
                    }
                    let row_bytes = plane.row_bytes();
                    for row in 0..plane.height as usize {
                        let source = if let Some(end) = (row + 1).checked_mul(row_bytes) {
                            &plane.data[row * row_bytes..end]
                        } else {
                            return Err(Error::corrupt(
                                p.format_id,
                                format!("tile file {} has a short pixel buffer", tile.name),
                            ));
                        };
                        let target_row = tile.offset[1] as usize + row;
                        let target = target_row * out_row + tile.offset[0] as usize * sample_bytes;
                        out.data[target..target + row_bytes].copy_from_slice(source);
                    }
                }
                Ok(out)
            }
            PlaneSlot::NotAcquired | PlaneSlot::NotRecorded => {
                if width == 0 || height == 0 {
                    return Err(Error::unsupported(
                        p.format_id,
                        "a blank plane of a plate whose image size is unknown",
                        "No plane file of this plate is on disk and the index records no image size.",
                    ));
                }
                blank_plane(width, height, pt)
            }
            PlaneSlot::Missing { name } => {
                let path = name
                    .as_deref()
                    .map_or_else(|| p.root.clone(), |n| p.path_of(n));
                Err(Error::io(
                    path,
                    std::io::Error::new(
                        std::io::ErrorKind::NotFound,
                        format!(
                            "the plane file of {} {} is not on disk: this copy of the plate is incomplete (`grana validate` reports every missing file; images[].extra.missing_planes says which planes of an image can be read)",
                            self.where_is(image, index),
                            name.as_deref().map_or_else(
                                || "(no file found for it)".to_string(),
                                |n| format!("({n})")
                            )
                        ),
                    ),
                ))
            }
        }
    }

    fn read_region(
        &mut self,
        image: u32,
        index: PlaneIndex,
        level: u32,
        region: Region,
    ) -> Result<Plane> {
        if level != 0 {
            let plane = self.read_plane(image, index)?;
            return crate::core::region::crop(plane, region, &self.where_is(image, index));
        }
        let p = Arc::clone(&self.plate);
        let pt = p.pixel_type.unwrap_or(PixelType::Uint16);
        let field = p.fields.get(image as usize).ok_or_else(|| {
            Error::Usage(format!(
                "image {image} does not exist (the plate has {} fields of view)",
                p.fields.len()
            ))
        })?;
        let width = if field.size_x > 0 {
            field.size_x
        } else {
            p.size_x
        };
        let height = if field.size_y > 0 {
            field.size_y
        } else {
            p.size_y
        };
        match self.slot(image, index)?.clone() {
            PlaneSlot::File(file) => {
                let plane = read_file_region(
                    &self.fs,
                    &p.path_of(&file.name),
                    file.page,
                    region,
                    width,
                    height,
                    pt,
                )?;
                if plane.samples_per_pixel != 1 {
                    return Err(Error::corrupt(
                        p.format_id,
                        format!(
                            "plane file {} ({}) stores {} samples per pixel, expected 1",
                            file.name,
                            self.where_is(image, index),
                            plane.samples_per_pixel
                        ),
                    ));
                }
                Ok(plane)
            }
            PlaneSlot::Tiled {
                width: canvas_width,
                height: canvas_height,
                tiles,
            } => {
                let what = self.where_is(image, index);
                region.check_within(canvas_width, canvas_height, &what)?;
                if let Some(tile) = tiles.iter().find(|tile| tile.missing) {
                    let path = p.path_of(&tile.name);
                    return Err(Error::io(
                        path,
                        std::io::Error::new(
                            std::io::ErrorKind::NotFound,
                            format!(
                                "the tile file {} of {what} is not on disk: this copy of the plate is incomplete (`grana validate` reports every missing file)",
                                tile.name
                            ),
                        ),
                    ));
                }
                let mut out = blank_plane(region.width, region.height, pt)?;
                let sample_bytes = pt.bytes_per_sample();
                let out_row = out.row_bytes();
                for tile in tiles {
                    let [ox, oy] = tile.offset;
                    let Some((x0, y0, x1, y1)) = region.overlap(
                        i64::from(ox),
                        i64::from(oy),
                        u64::from(p.size_x),
                        u64::from(p.size_y),
                    ) else {
                        continue;
                    };
                    let local = Region::new(
                        (x0 - i64::from(ox)) as u32,
                        (y0 - i64::from(oy)) as u32,
                        (x1 - x0) as u32,
                        (y1 - y0) as u32,
                    );
                    let plane = read_file_region(
                        &self.fs,
                        &p.path_of(&tile.name),
                        tile.page,
                        local,
                        p.size_x,
                        p.size_y,
                        pt,
                    )?;
                    if plane.samples_per_pixel != 1 {
                        return Err(Error::corrupt(
                            p.format_id,
                            format!(
                                "tile file {} ({what}) stores {} samples per pixel, expected 1",
                                tile.name, plane.samples_per_pixel
                            ),
                        ));
                    }
                    let row_bytes = plane.row_bytes();
                    let target_x = (x0 - i64::from(region.x)) as usize * sample_bytes;
                    for row in 0..plane.height as usize {
                        let source = row * row_bytes;
                        let target =
                            ((y0 - i64::from(region.y)) as usize + row) * out_row + target_x;
                        out.data[target..target + row_bytes]
                            .copy_from_slice(&plane.data[source..source + row_bytes]);
                    }
                }
                Ok(out)
            }
            PlaneSlot::NotAcquired | PlaneSlot::NotRecorded => {
                blank_plane(region.width, region.height, pt)
            }
            PlaneSlot::Missing { name } => {
                let path = name
                    .as_deref()
                    .map_or_else(|| p.root.clone(), |n| p.path_of(n));
                Err(Error::io(
                    path,
                    std::io::Error::new(
                        std::io::ErrorKind::NotFound,
                        format!(
                            "the plane file of {} {} is not on disk: this copy of the plate is incomplete (`grana validate` reports every missing file; images[].extra.missing_planes says which planes of an image can be read)",
                            self.where_is(image, index),
                            name.as_deref().map_or_else(
                                || "(no file found for it)".to_string(),
                                |n| format!("({n})")
                            )
                        ),
                    ),
                ))
            }
        }
    }

    fn check(&mut self) -> Result<CheckReport> {
        let mut report = self.check_headers()?;
        let p = Arc::clone(&self.plate);
        let want = p.pixel_type.map(|pt| (p.size_x, p.size_y, pt));
        let mut decoded = 0u64;
        let mut bytes = 0u64;
        let mut failed = 0u64;
        for field in &p.fields {
            for slot in &field.planes {
                for file in slot.files() {
                    if file.missing {
                        continue;
                    }
                    match read_file_plane(&self.fs, &p.path_of(&file.name), file.page) {
                        Ok(plane) => {
                            let geometry_ok = want.is_none_or(|(width, height, pixel_type)| {
                                plane.width == width
                                    && plane.height == height
                                    && plane.pixel_type == pixel_type
                            }) && plane.samples_per_pixel == 1;
                            let expected = (plane.width as usize)
                                .checked_mul(plane.height as usize)
                                .and_then(|pixels| {
                                    pixels.checked_mul(plane.samples_per_pixel as usize)
                                })
                                .and_then(|samples| {
                                    samples.checked_mul(plane.pixel_type.bytes_per_sample())
                                });
                            if !geometry_ok || expected != Some(plane.data.len()) {
                                failed += 1;
                                if failed <= 50 {
                                    report.push(Finding::error(
                                        "plane_decode_mismatch",
                                        format!(
                                            "{} (well {} field {}): decoded pixels measure {}x{} {} x{} and {} bytes, where the plate geometry expects {}x{} {} x1 and {:?} bytes",
                                            file.name,
                                            well_name(field.row, field.column),
                                            field.field,
                                            plane.width,
                                            plane.height,
                                            plane.pixel_type.ome_name(),
                                            plane.samples_per_pixel,
                                            plane.data.len(),
                                            p.size_x,
                                            p.size_y,
                                            p.pixel_type.map_or("(unknown)", |pt| pt.ome_name()),
                                            expected
                                        ),
                                    ));
                                }
                            } else {
                                decoded += 1;
                                bytes += plane.data.len() as u64;
                            }
                        }
                        Err(error) => {
                            failed += 1;
                            if failed <= 50 {
                                let offset = match &error {
                                    crate::core::Error::Corrupt { offset, .. } => *offset,
                                    _ => None,
                                };
                                let mut finding = Finding::error(
                                    "plane_decode_failed",
                                    format!(
                                        "{} (well {} field {}): pixel blocks failed to decode: {error}",
                                        file.name,
                                        well_name(field.row, field.column),
                                        field.field
                                    ),
                                );
                                if let Some(offset) = offset {
                                    finding = finding.at(offset);
                                }
                                report.push(finding);
                            }
                        }
                    }
                }
            }
        }
        if failed > 50 {
            report.push(Finding::error(
                "plane_decode_failed",
                format!("... {} more plane files failed to decode", failed - 50),
            ));
        }
        report.performed(format!(
            "every present plane file decoded block by block and its pixel buffer verified ({decoded} planes, {bytes} bytes)"
        ));
        Ok(report)
    }

    fn check_headers(&mut self) -> Result<CheckReport> {
        let p = Arc::clone(&self.plate);
        let mut r = CheckReport::new(p.source.display().to_string(), p.format_id);
        let c = self.counts();
        r.performed(format!(
            "the plate index parses: {} fields of view in {} wells, {} channel(s), {} Z plane(s), {} time point(s)",
            p.fields.len(),
            p.fields.iter().map(|f| (f.row, f.column)).collect::<BTreeSet<_>>().len(),
            p.channels.len(),
            p.size_z,
            p.size_t
        ));
        r.performed(format!(
            "every plane file the index names exists ({} named, one folder listing)",
            c.present + c.missing
        ));
        r.performed(
            "every plane file present has a readable TIFF header with the plate's image size and sample type, and its strips lie inside the file".to_string(),
        );
        check_plate_board(&p, &mut r);
        for n in &p.notes {
            r.push(Finding::info("index_note", n.clone()));
        }
        // missing files, grouped by well
        if c.missing > 0 {
            let mut per_well: BTreeMap<(u32, u32), (u64, Vec<String>)> = BTreeMap::new();
            for f in &p.fields {
                for s in &f.planes {
                    match s {
                        PlaneSlot::Missing { name } => {
                            let e = per_well.entry((f.row, f.column)).or_default();
                            e.0 += 1;
                            if e.1.len() < 3 {
                                e.1.push(
                                    name.clone().unwrap_or_else(|| format!("field {}", f.field)),
                                );
                            }
                        }
                        PlaneSlot::Tiled { tiles, .. } => {
                            let missing: Vec<&str> = tiles
                                .iter()
                                .filter(|tile| tile.missing)
                                .map(|tile| tile.name.as_str())
                                .collect();
                            if !missing.is_empty() {
                                let e = per_well.entry((f.row, f.column)).or_default();
                                e.0 += 1;
                                for name in missing.into_iter().take(3 - e.1.len().min(3)) {
                                    e.1.push(name.to_string());
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            let expected = c.missing + c.present;
            r.push(Finding::error(
                "missing_plane_files",
                format!(
                    "{} of {} plane files named by the index are not on disk, in {} of {} wells: this copy of the plate is incomplete",
                    c.missing,
                    expected,
                    per_well.len(),
                    p.fields.iter().map(|f| (f.row, f.column)).collect::<BTreeSet<_>>().len()
                ),
            ));
            for (i, ((row, col), (n, ex))) in per_well.iter().enumerate() {
                if i >= 24 {
                    r.push(Finding::error(
                        "missing_plane_files",
                        format!(
                            "... and {} more wells with missing files",
                            per_well.len() - 24
                        ),
                    ));
                    break;
                }
                r.push(Finding::error(
                    "missing_plane_files",
                    format!(
                        "well {}: {n} plane file(s) missing (e.g. {})",
                        well_name(*row, *col),
                        ex.join(", ")
                    ),
                ));
            }
        }
        if c.not_recorded > 0 {
            let mut per_well: BTreeMap<(u32, u32), BTreeSet<u32>> = BTreeMap::new();
            for f in &p.fields {
                if f.planes.iter().any(|s| matches!(s, PlaneSlot::NotRecorded)) {
                    per_well
                        .entry((f.row, f.column))
                        .or_default()
                        .insert(f.field);
                }
            }
            let list: Vec<String> = per_well
                .iter()
                .take(12)
                .map(|((r, c), fs)| format!("{} fields {:?}", well_name(*r, *c), fs))
                .collect();
            r.push(Finding::warning(
                "planes_not_recorded",
                format!(
                    "{} planes are listed by the index without an image file (the instrument recorded no image): {}",
                    c.not_recorded,
                    list.join("; ")
                ),
            ));
        }
        if c.not_acquired > 0 {
            r.push(Finding::info(
                "planes_not_acquired",
                format!(
                    "{} (channel, z, t) combinations were never acquired (a channel imaged at fewer Z planes or time points than the others); they read as blank",
                    c.not_acquired
                ),
            ));
        }
        if !p.unindexed_files.is_empty() {
            r.push(Finding::info(
                "unindexed_plane_files",
                format!(
                    "{} plane-like file(s) in the plate folder are not named by the index (e.g. {})",
                    p.unindexed_files.len(),
                    p.unindexed_files.iter().take(4).cloned().collect::<Vec<_>>().join(", ")
                ),
            ));
        }
        // headers of the present files
        let want = p.pixel_type.map(|pt| (p.size_x, p.size_y, pt));
        let mut bad = 0u64;
        for f in &p.fields {
            for s in &f.planes {
                for pf in s.files() {
                    if pf.missing {
                        continue;
                    }
                    let problems = check_file(&self.fs, &p.path_of(&pf.name), pf.page, want);
                    if !problems.is_empty() {
                        bad += 1;
                        if bad <= 50 {
                            let code = if problems
                                .iter()
                                .any(|problem| problem.code == "plane_file_truncated")
                            {
                                "plane_file_truncated"
                            } else if problems
                                .iter()
                                .any(|problem| problem.code == "plane_file_mismatch")
                            {
                                "plane_file_mismatch"
                            } else {
                                "plane_file_unreadable"
                            };
                            let detail = problems
                                .iter()
                                .map(|problem| problem.detail.as_str())
                                .collect::<Vec<_>>()
                                .join("; ");
                            let mut finding = Finding::error(
                                code,
                                format!(
                                    "{} (well {} field {}): {detail}",
                                    pf.name,
                                    well_name(f.row, f.column),
                                    f.field
                                ),
                            );
                            if let Some(offset) = problems.iter().find_map(|problem| problem.offset)
                            {
                                finding = finding.at(offset);
                            }
                            r.push(finding);
                        }
                    }
                }
            }
        }
        if bad > 50 {
            r.push(Finding::error(
                "plane_file_unreadable",
                format!("... {} more plane files have problems", bad - 50),
            ));
        }
        Ok(r)
    }

    fn member_files(&self) -> Vec<PathBuf> {
        let p = &*self.plate;

        let mut out: Vec<PathBuf> = p.sidecars.clone();
        for f in &p.fields {
            for s in &f.planes {
                for pf in s.files() {
                    if !pf.missing {
                        out.push(p.path_of(&pf.name));
                    }
                }
            }
        }
        if p.source.is_dir() {
            out.retain(|x| x != &p.source);
        }
        out
    }

    #[allow(clippy::many_single_char_names)] // c, z, t: plane coordinates
    fn frames(&self, image: u32, limit: Option<usize>) -> Result<(u64, Vec<Value>)> {
        let p = &*self.plate;
        let Some(f) = p.fields.get(image as usize) else {
            return Ok((0, Vec::new()));
        };
        let total = f
            .planes
            .iter()
            .filter(|s| !matches!(s, PlaneSlot::NotAcquired))
            .count() as u64;
        let mut out = Vec::new();
        for (s, slot) in f.planes.iter().enumerate() {
            if matches!(slot, PlaneSlot::NotAcquired) {
                continue;
            }
            if limit.is_some_and(|l| out.len() >= l) {
                break;
            }
            let (c, z, t) = p.plane_of(s);
            let mut rec = serde_json::Map::new();
            rec.insert("c".into(), json!(c));
            rec.insert("z".into(), json!(z));
            rec.insert("t".into(), json!(t));
            rec.insert("state".into(), json!(slot.state()));
            if let Some(n) = slot.file_name() {
                rec.insert("file".into(), json!(n));
            }
            let files = slot.files();
            if let PlaneSlot::Tiled {
                width,
                height,
                tiles,
            } = slot
            {
                rec.insert("tiled".into(), json!(true));
                rec.insert("tiles".into(), json!(tiles.len()));
                rec.insert("canvas".into(), json!([width, height]));
                rec.insert(
                    "tile_files".into(),
                    json!(tiles.iter().map(|t| &t.name).collect::<Vec<_>>()),
                );
            }
            if let Some(pf) = files.first() {
                let (mut at, mut pos, mut exp) =
                    (pf.acquired_at.clone(), pf.position_um, pf.exposure_ms);
                if p.format_id == crate::hcs::imagexpress::IMAGEXPRESS_FORMAT_ID
                    && let Some((a, ps, e)) =
                        crate::hcs::imagexpress::plane_meta(&self.fs, &p.path_of(&pf.name))
                {
                    at = at.or(a);
                    pos = [pos[0].or(ps[0]), pos[1].or(ps[1]), pos[2].or(ps[2])];
                    exp = exp.or(e);
                }
                if let Some(a) = at {
                    rec.insert("acquired_at".into(), json!(a));
                }
                for (k, v) in ["stage_x_um", "stage_y_um", "stage_z_um"].iter().zip(pos) {
                    if let Some(v) = v {
                        rec.insert((*k).into(), json!(v));
                    }
                }
                if let Some(e) = exp {
                    rec.insert("exposure_ms".into(), json!(e));
                }
            }
            out.push(Value::Object(rec));
        }
        Ok((total, out))
    }

    fn experiment(&self) -> Option<Experiment> {
        let p = &*self.plate;
        let index_name = p.source.file_name().map_or_else(
            || p.source.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        let from = |what: &str| format!("{index_name} {what}");
        let mut e = Experiment::default();
        let origin = |e: &mut Experiment, key: &str, what: &str| {
            e.provenance.insert(
                key.into(),
                Origin {
                    source: Source::Inferred,
                    from: from(what),
                },
            );
        };
        if let Some(id) = &p.id {
            e.sample = Some(Sample {
                id: Some(id.clone()),
                name: p.name.clone(),
                well: None,
                barcode: Some(id.clone()),
                sequence_position: None,
                source_field: Some("plate.id".into()),
            });
            origin(&mut e, "sample.id", "plate id / barcode");
            origin(&mut e, "sample.barcode", "plate id / barcode");
            if p.name.is_some() {
                origin(&mut e, "sample.name", "plate name");
            }
        }
        let serial = p
            .plate_extra
            .get("instrument_serial")
            .and_then(Value::as_str)
            .map(str::to_string);
        let inst = ExperimentInstrument {
            vendor: p.instrument.manufacturer.clone(),
            model: p.instrument.model.clone(),
            serial: serial.clone(),
            software: p.instrument.software.clone(),
            software_version: p.instrument.software_version.clone(),
            kind: None,
        };
        if inst != ExperimentInstrument::default() {
            for (k, v) in [
                ("instrument.vendor", &inst.vendor),
                ("instrument.model", &inst.model),
                ("instrument.serial", &inst.serial),
                ("instrument.software", &inst.software),
                ("instrument.software_version", &inst.software_version),
            ] {
                if v.is_some() {
                    origin(&mut e, k, "instrument");
                }
            }
            e.instrument = Some(inst);
        }
        if let Some(m) = &p.method {
            e.method = Some(Method {
                name: Some(m.clone()),
                ..Method::default()
            });
            origin(&mut e, "method.name", "measurement setting");
        }
        let duration = match (
            p.started_at
                .as_deref()
                .and_then(crate::core::time::iso8601_to_unix),
            p.ended_at
                .as_deref()
                .and_then(crate::core::time::iso8601_to_unix),
        ) {
            (Some(a), Some(b)) if b >= a => Some(b - a),
            _ => None,
        };
        let acq = Acquisition {
            started_at: p.started_at.clone(),
            ended_at: p.ended_at.clone(),
            operator: p.operator.clone(),
            duration_s: duration,
            comment: p.description.clone(),
            saved_at: None,
        };
        if acq != Acquisition::default() {
            for (k, ok) in [
                ("acquisition.started_at", acq.started_at.is_some()),
                ("acquisition.ended_at", acq.ended_at.is_some()),
                ("acquisition.operator", acq.operator.is_some()),
                ("acquisition.duration_s", acq.duration_s.is_some()),
                ("acquisition.comment", acq.comment.is_some()),
            ] {
                if ok {
                    origin(&mut e, k, "measurement times and user");
                }
            }
            e.acquisition = Some(acq);
        }
        let wells: BTreeSet<(u32, u32)> = p.fields.iter().map(|f| (f.row, f.column)).collect();
        e.notes.push(format!(
            "a multi-well plate: sample.id is the plate id; each image is one field of view of one well (images[].extra.well), {} wells imaged",
            wells.len()
        ));
        Some(e)
    }

    fn plate(&self) -> Option<PlateSummary> {
        let p = &*self.plate;
        let mut wells: BTreeMap<(u32, u32), PlateWell> = BTreeMap::new();
        let mut expected = 0u64;
        let mut absent = 0u64;
        let mut missing = 0u64;
        for (i, f) in p.fields.iter().enumerate() {
            let w = wells.entry((f.row, f.column)).or_insert_with(|| PlateWell {
                well: well_name(f.row, f.column),
                row: row_name(f.row),
                column: f.column + 1,
                row_index: f.row,
                column_index: f.column,
                images: Vec::new(),
                planes_missing: 0,
            });
            w.images.push(i as u32);
            for s in &f.planes {
                expected += 1;
                match s {
                    PlaneSlot::Missing { .. } => {
                        missing += 1;
                        w.planes_missing += 1;
                    }
                    PlaneSlot::Tiled { tiles, .. } => {
                        if tiles.iter().any(|tile| tile.missing) {
                            missing += 1;
                            w.planes_missing += 1;
                        }
                    }
                    PlaneSlot::NotAcquired | PlaneSlot::NotRecorded => absent += 1,
                    PlaneSlot::File(_) => {}
                }
            }
        }
        let field_count = wells.values().map(|w| w.images.len()).max().unwrap_or(0) as u32;
        let mut extra = p.plate_extra.clone();
        let declared: BTreeSet<(u32, u32)> = p.declared_wells.iter().copied().collect();
        let not_imaged: Vec<String> = declared
            .iter()
            .filter(|k| !wells.contains_key(k))
            .map(|(r, c)| well_name(*r, *c))
            .collect();
        if !not_imaged.is_empty() {
            extra.insert("selected_wells_without_images".into(), json!(not_imaged));
        }
        if !p.unindexed_files.is_empty() {
            extra.insert("unindexed_files".into(), json!(p.unindexed_files.len()));
        }
        if p.channel_extra.iter().any(|c| !c.is_empty()) {
            let chans: Vec<Value> = p
                .channel_extra
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    let mut o: serde_json::Map<String, Value> =
                        c.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
                    o.insert("c".into(), json!(i));
                    Value::Object(o)
                })
                .collect();
            extra.insert("channels".into(), Value::Array(chans));
        }
        let complete_wells = wells.values().filter(|w| w.planes_missing == 0).count();
        extra.insert("wells_complete".into(), json!(complete_wells));
        Some(PlateSummary {
            id: p.id.clone(),
            name: p.name.clone(),
            plate_type: p.plate_type.clone(),
            rows: p.rows,
            columns: p.columns,
            wells: wells.into_values().collect(),
            field_count,
            planes_expected: expected,
            planes_absent: absent,
            planes_missing: missing,
            complete: missing == 0,
            extra,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hcs::model::HcsField;

    fn tiny_tiff_with(path: &Path, values: [u16; 16]) {
        let data_offset = 8 + 2 + 10 * 12 + 4;
        let mut bytes = Vec::new();
        bytes.extend(*b"II");
        bytes.extend(42u16.to_le_bytes());
        bytes.extend(8u32.to_le_bytes());
        bytes.extend(10u16.to_le_bytes());
        let entry = |bytes: &mut Vec<u8>, tag: u16, kind: u16, value: u32| {
            bytes.extend(tag.to_le_bytes());
            bytes.extend(kind.to_le_bytes());
            bytes.extend(1u32.to_le_bytes());
            if kind == 3 {
                bytes.extend((value as u16).to_le_bytes());
                bytes.extend(0u16.to_le_bytes());
            } else {
                bytes.extend(value.to_le_bytes());
            }
        };
        entry(&mut bytes, 256, 3, 4);
        entry(&mut bytes, 257, 3, 4);
        entry(&mut bytes, 258, 3, 16);
        entry(&mut bytes, 259, 3, 1);
        entry(&mut bytes, 262, 3, 1);
        entry(&mut bytes, 273, 4, data_offset as u32);
        entry(&mut bytes, 277, 3, 1);
        entry(&mut bytes, 278, 3, 4);
        entry(&mut bytes, 279, 4, 32);
        entry(&mut bytes, 339, 3, 1);
        bytes.extend(0u32.to_le_bytes());
        for value in values {
            bytes.extend(value.to_le_bytes());
        }
        assert_eq!(bytes.len(), data_offset + 32);
        std::fs::write(path, bytes).unwrap();
    }

    fn tiny_tiff(path: &Path) {
        tiny_tiff_with(path, std::array::from_fn(|index| index as u16 + 1));
    }

    #[test]
    fn hcs_full_check_decodes_every_plane_and_headers_only_skips_pixels() {
        let root = std::env::temp_dir().join(format!(
            "grana-hcs-check-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let plane = root.join("plane.tif");
        tiny_tiff(&plane);
        let plate = HcsPlate {
            format_id: "test",
            source: root.join("Index.idx.xml"),
            root: root.clone(),
            rows: 1,
            columns: 1,
            size_z: 1,
            size_t: 1,
            size_x: 4,
            size_y: 4,
            pixel_type: Some(PixelType::Uint16),
            channels: vec![crate::core::ChannelInfo::default()],
            fields: vec![HcsField {
                row: 0,
                column: 0,
                field: 0,
                field_index: 0,
                position_um: [None; 2],
                acquired_at: None,
                planes: vec![PlaneSlot::File(crate::hcs::model::PlaneFile {
                    name: "plane.tif".to_string(),
                    ..crate::hcs::model::PlaneFile::default()
                })],
                size_x: 4,
                size_y: 4,
            }],
            ..HcsPlate::default()
        };
        let descriptor =
            <crate::hcs::HarmonyReader as crate::core::reader::FormatReader>::descriptor(
                &crate::hcs::HarmonyReader,
            );
        let mut dataset = HcsDataset::new(Arc::new(plate), Fs::local(), descriptor);
        let headers = dataset.check_headers().unwrap();
        assert!(headers.ok, "{:?}", headers.findings);
        assert!(
            headers
                .checks_performed
                .iter()
                .all(|check| !check.contains("decoded"))
        );
        let full = dataset.check().unwrap();
        assert!(full.ok, "{:?}", full.findings);
        assert!(
            full.checks_performed
                .iter()
                .any(|check| check.contains("1 planes, 32 bytes")),
            "{:?}",
            full.checks_performed
        );
        let bytes = std::fs::read(&plane).unwrap();
        std::fs::write(&plane, &bytes[..bytes.len() - 4]).unwrap();
        let corrupt = dataset.check().unwrap();
        assert!(!corrupt.ok);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn board_check_reports_bounds_and_unimaged_declared_wells() {
        let plate = HcsPlate {
            format_id: "test",
            source: PathBuf::from("Index.idx.xml"),
            root: PathBuf::from("."),
            rows: 2,
            columns: 2,
            declared_wells: vec![(0, 0), (1, 1)],
            size_z: 1,
            size_t: 1,
            fields: vec![HcsField {
                row: 3,
                column: 0,
                field: 0,
                field_index: 0,
                position_um: [None; 2],
                acquired_at: None,
                planes: Vec::new(),
                size_x: 0,
                size_y: 0,
            }],
            ..HcsPlate::default()
        };
        let mut report = CheckReport::new("Index.idx.xml", "test");
        check_plate_board(&plate, &mut report);
        assert!(report.checks_performed.len() == 1);
        assert!(
            report
                .findings
                .iter()
                .any(|finding| finding.code == "plate_bounds")
        );
        assert!(
            report
                .findings
                .iter()
                .any(|finding| finding.code == "well_not_imaged")
        );
        assert!(
            report
                .findings
                .iter()
                .all(|finding| finding.code != "incomplete_plane_grid")
        );
    }

    #[test]
    fn tiled_planes_stitch_into_one_canvas_by_stage_position() {
        let root = std::env::temp_dir().join(format!(
            "grana-hcs-tiles-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let tile = |name: &str, base: u16, x: f64, y: f64| {
            let path = root.join(name);
            tiny_tiff_with(&path, std::array::from_fn(|index| base + index as u16));
            PlaneSlot::File(crate::hcs::model::PlaneFile {
                name: name.to_string(),
                position_um: [Some(x), Some(y), Some(0.0)],
                ..crate::hcs::model::PlaneFile::default()
            })
        };
        let tiles = [
            tile("br.tif", 300, 4.0, 0.0),
            tile("tl.tif", 0, 0.0, 4.0),
            tile("bl.tif", 200, 0.0, 0.0),
            tile("tr.tif", 100, 4.0, 4.0),
        ];
        let files: Vec<_> = tiles
            .iter()
            .map(|slot| match slot {
                PlaneSlot::File(file) => file.clone(),
                _ => unreachable!(),
            })
            .collect();
        let plate = HcsPlate {
            format_id: "test",
            source: root.join("Index.idx.xml"),
            root: root.clone(),
            rows: 1,
            columns: 1,
            size_z: 1,
            size_t: 1,
            size_x: 4,
            size_y: 4,
            pixel_size_um: [Some(1.0), Some(1.0)],
            pixel_type: Some(PixelType::Uint16),
            channels: vec![crate::core::ChannelInfo::default()],
            fields: vec![HcsField {
                row: 0,
                column: 0,
                field: 1,
                field_index: 0,
                position_um: [Some(0.0), Some(0.0)],
                acquired_at: None,
                planes: vec![PlaneSlot::Tiled {
                    width: 0,
                    height: 0,
                    tiles: files,
                }],
                size_x: 0,
                size_y: 0,
            }],
            ..HcsPlate::default()
        };
        let plate = finish(plate, &Fs::local(), |_| false).unwrap();
        assert_eq!((plate.fields[0].size_x, plate.fields[0].size_y), (8, 8));
        let descriptor =
            <crate::hcs::HarmonyReader as crate::core::reader::FormatReader>::descriptor(
                &crate::hcs::HarmonyReader,
            );
        let mut dataset = HcsDataset::new(Arc::new(plate), Fs::local(), descriptor);
        let plane = dataset
            .read_plane(0, PlaneIndex { c: 0, z: 0, t: 0 })
            .unwrap();
        assert_eq!((plane.width, plane.height), (8, 8));
        let values: Vec<u16> = plane
            .data
            .as_chunks::<2>()
            .0
            .iter()
            .map(|bytes: &[u8; 2]| u16::from_le_bytes(*bytes))
            .collect();
        let pixel = |x: usize, y: usize| values[x + y * 8];
        assert_eq!(pixel(0, 0), 0);
        assert_eq!(pixel(3, 0), 3);
        assert_eq!(pixel(4, 0), 100);
        assert_eq!(pixel(0, 4), 200);
        assert_eq!(pixel(4, 4), 300);
        assert_eq!(pixel(7, 7), 315);
        for region in [
            Region::new(0, 0, 3, 2),
            Region::new(2, 2, 5, 4),
            Region::new(4, 4, 4, 4),
            Region::new(7, 7, 1, 1),
        ] {
            let got = dataset
                .read_region(0, PlaneIndex { c: 0, z: 0, t: 0 }, 0, region)
                .unwrap();
            let want = crate::core::region::crop(plane.clone(), region, "test").unwrap();
            assert_eq!(
                (got.width, got.height),
                (region.width, region.height),
                "region {region}"
            );
            assert_eq!(got.data, want.data, "region {region}");
        }
        std::fs::write(root.join("br.tif"), b"not a tiff").unwrap();
        let corner = dataset
            .read_region(
                0,
                PlaneIndex { c: 0, z: 0, t: 0 },
                0,
                Region::new(0, 0, 4, 4),
            )
            .unwrap();
        let corner_whole =
            crate::core::region::crop(plane.clone(), Region::new(0, 0, 4, 4), "test").unwrap();
        assert_eq!(corner.data, corner_whole.data);
        assert!(
            dataset
                .read_region(
                    0,
                    PlaneIndex { c: 0, z: 0, t: 0 },
                    0,
                    Region::new(4, 4, 4, 4),
                )
                .is_err(),
            "a window inside the damaged tile fails"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
