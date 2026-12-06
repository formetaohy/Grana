use std::path::{Path, PathBuf};

use grana_scene::slug;
use serde::{Deserialize, Serialize};

use super::DiscoverError;

const DEFAULT_JOBS: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WellKey {
    row: usize,
    column: usize,
    field: usize,
}

impl WellKey {
    pub fn new(row: usize, column: usize, field: usize) -> Self {
        Self { row, column, field }
    }

    pub fn row(self) -> usize {
        self.row
    }

    pub fn column(self) -> usize {
        self.column
    }

    pub fn field(self) -> usize {
        self.field
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DatasetEntry {
    path: PathBuf,
    stitched: Option<PathBuf>,
    group: String,
    scene: usize,
    scenes: usize,
    scene_name: Option<String>,
    well: Option<WellKey>,
    plate_label: Option<String>,
}

impl DatasetEntry {
    pub fn new(path: PathBuf, group: String) -> Self {
        Self {
            path,
            stitched: None,
            group,
            scene: 0,
            scenes: 1,
            scene_name: None,
            well: None,
            plate_label: None,
        }
    }

    pub fn scene_of(
        path: PathBuf,
        group: String,
        scene: usize,
        scenes: usize,
        scene_name: Option<String>,
    ) -> Self {
        assert!(
            scene < scenes && scenes > 1,
            "a scene is one of the several scenes of its image"
        );
        Self {
            path,
            stitched: None,
            group,
            scene,
            scenes,
            scene_name,
            well: None,
            plate_label: None,
        }
    }

    pub fn well(path: PathBuf, group: String, key: WellKey, field: String) -> Self {
        Self {
            path,
            stitched: None,
            group,
            scene: 0,
            scenes: 1,
            scene_name: None,
            well: Some(key),
            plate_label: Some(field),
        }
    }

    pub fn restored(
        path: PathBuf,
        group: String,
        scene: usize,
        scenes: usize,
        scene_name: Option<String>,
        well: Option<WellKey>,
        plate_label: Option<String>,
    ) -> Self {
        assert!(
            scenes >= 1 && scene < scenes,
            "a restored dataset names a scene of its image"
        );
        Self {
            path,
            stitched: None,
            group,
            scene,
            scenes,
            scene_name,
            well,
            plate_label,
        }
    }

    pub fn at_stitched(mut self, path: Option<PathBuf>) -> Self {
        self.stitched = path;
        self
    }

    pub fn stitched(&self) -> Option<&Path> {
        self.stitched.as_deref()
    }

    pub fn image_path(&self) -> &Path {
        self.stitched.as_deref().unwrap_or(&self.path)
    }

    pub fn image_scene(&self) -> usize {
        if self.stitched.is_some() {
            0
        } else {
            self.scene
        }
    }

    pub fn with_stitched(mut self, path: PathBuf) -> Self {
        self.stitched = Some(path);
        self
    }

    pub fn set_stitched(&mut self, path: PathBuf) {
        self.stitched = Some(path);
    }

    pub fn scenes(&self) -> usize {
        self.scenes
    }

    pub fn scene_name(&self) -> Option<String> {
        self.scene_name.clone()
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn group(&self) -> &str {
        &self.group
    }

    pub fn scene(&self) -> usize {
        self.scene
    }

    pub fn scene_label(&self) -> String {
        match self.scenes {
            1 => String::new(),
            _ => self
                .scene_name
                .clone()
                .unwrap_or_else(|| self.scene.to_string()),
        }
    }

    pub fn well_key(&self) -> Option<WellKey> {
        self.well
    }

    pub fn well_row(&self) -> Option<usize> {
        self.well.map(|well| well.row())
    }

    pub fn well_column(&self) -> Option<usize> {
        self.well.map(|well| well.column())
    }

    pub fn well_field(&self) -> Option<usize> {
        self.well.map(|well| well.field())
    }

    pub fn plate_label(&self) -> Option<&str> {
        self.plate_label.as_deref()
    }

    pub fn name(&self) -> String {
        dataset_name(&self.path)
    }

    pub fn label(&self) -> String {
        let title = self.title();
        if self.group.is_empty() {
            title
        } else {
            format!("{}/{}", self.group, title)
        }
    }

    pub fn title(&self) -> String {
        if let Some(label) = self.plate_label.as_deref() {
            return label.to_string();
        }
        match self.scenes {
            1 => self.name(),
            _ => match &self.scene_name {
                Some(name) => format!("{} {}", self.name(), name),
                None => format!("{} scene {}", self.name(), self.scene + 1),
            },
        }
    }

    pub fn plate(&self) -> String {
        match self.well {
            Some(_) => self.group.clone(),
            None => self.label(),
        }
    }

    pub fn folder(&self) -> PathBuf {
        let mut folder = PathBuf::new();
        for group in self.group.split('/').filter(|group| !group.is_empty()) {
            folder.push(component(group, group));
        }
        let identity = format!("{}\u{1}{}", self.path.to_string_lossy(), self.scene);
        let leaf = if self.scenes > 1 || self.well.is_some() {
            format!(
                "{}-{:08x}",
                slug(&self.title()).to_ascii_lowercase(),
                digest(&identity) as u32
            )
        } else {
            component(&self.title(), &identity)
        };
        folder.push(leaf);
        folder
    }

    pub(super) fn key(&self) -> String {
        self.folder()
            .components()
            .map(|component| component.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("-")
    }
}

fn component(name: &str, identity: &str) -> String {
    let slug = slug(name);
    let lowered = slug.to_ascii_lowercase();
    if slug == name && lowered == name {
        slug
    } else {
        format!("{lowered}-{:08x}", digest(identity) as u32)
    }
}

fn digest(value: &str) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in value.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

pub fn default_jobs() -> usize {
    std::thread::available_parallelism()
        .map_or(DEFAULT_JOBS, |cores| cores.get())
        .min(DEFAULT_JOBS)
}

pub(super) fn dataset_workers(jobs: usize) -> usize {
    std::thread::available_parallelism()
        .map_or(1, |cores| cores.get())
        .div_ceil(jobs.max(1))
        .max(1)
}

pub fn discover(root: &Path, tiles: bool) -> Result<Vec<DatasetEntry>, DiscoverError> {
    if let Some(plate) = grana_image::plate_at(root).map_err(|error| DiscoverError::Read {
        path: root.display().to_string(),
        detail: error.to_string(),
    })? {
        return Ok(plate_entries(root, &plate));
    }
    if grana_image::is_image(root) {
        return entries_of(root, "");
    }
    if tiles {
        let found = tiles_of(root)?;
        if found > 1 {
            return tile_entries(root, "");
        }
    }
    let mut datasets = Vec::new();
    walk(root, root, &mut datasets, tiles)?;
    datasets.sort_by(|left, right| {
        left.group
            .cmp(&right.group)
            .then_with(|| left.well.cmp(&right.well))
            .then_with(|| left.path.cmp(&right.path))
            .then_with(|| left.scene.cmp(&right.scene))
    });
    Ok(datasets)
}

fn tiles_of(folder: &Path) -> Result<usize, DiscoverError> {
    let entries = std::fs::read_dir(folder).map_err(|error| DiscoverError::Read {
        path: folder.display().to_string(),
        detail: error.to_string(),
    })?;
    let mut count = 0;
    for entry in entries {
        let entry = entry.map_err(|error| DiscoverError::Read {
            path: folder.display().to_string(),
            detail: error.to_string(),
        })?;
        if grana_image::is_image(&entry.path()) {
            count += 1;
        }
    }
    Ok(count)
}

fn tile_entries(folder: &Path, group: &str) -> Result<Vec<DatasetEntry>, DiscoverError> {
    let scenes = grana_stitch::folder(folder)
        .map(|folder| folder.series())
        .map_err(|error| DiscoverError::Read {
            path: folder.display().to_string(),
            detail: error.to_string(),
        })?;
    if scenes < 2 {
        return Ok(vec![DatasetEntry::new(
            folder.to_path_buf(),
            group.to_string(),
        )]);
    }
    Ok((0..scenes)
        .map(|scene| {
            DatasetEntry::scene_of(folder.to_path_buf(), group.to_string(), scene, scenes, None)
        })
        .collect())
}

fn plate_entries(root: &Path, plate: &grana_image::Plate) -> Vec<DatasetEntry> {
    let mut entries = Vec::with_capacity(plate.len());
    for well in plate.wells() {
        for field in well.fields() {
            let segments = field
                .path()
                .trim_start_matches('/')
                .split('/')
                .filter(|segment| !segment.is_empty());
            let mut path = root.to_path_buf();
            for segment in segments {
                path.push(segment);
            }
            entries.push(DatasetEntry::well(
                path,
                plate.name().to_string(),
                WellKey::new(well.row(), well.column(), field.index()),
                field.name().to_string(),
            ));
        }
    }
    entries
}

fn entries_of(path: &Path, group: &str) -> Result<Vec<DatasetEntry>, DiscoverError> {
    let scenes = grana_image::series_count(path).map_err(|error| DiscoverError::Read {
        path: path.display().to_string(),
        detail: error.to_string(),
    })?;
    if scenes < 2 {
        return Ok(vec![DatasetEntry::new(
            path.to_path_buf(),
            group.to_string(),
        )]);
    }
    let names = grana_image::series_names(path).map_err(|error| DiscoverError::Read {
        path: path.display().to_string(),
        detail: error.to_string(),
    })?;
    Ok((0..scenes)
        .map(|scene| {
            DatasetEntry::scene_of(
                path.to_path_buf(),
                group.to_string(),
                scene,
                scenes,
                names.get(scene).cloned().flatten(),
            )
        })
        .collect())
}

fn walk(
    root: &Path,
    folder: &Path,
    datasets: &mut Vec<DatasetEntry>,
    tiles: bool,
) -> Result<(), DiscoverError> {
    let mut entries = std::fs::read_dir(folder)
        .map_err(|error| DiscoverError::Read {
            path: folder.display().to_string(),
            detail: error.to_string(),
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| DiscoverError::Read {
            path: folder.display().to_string(),
            detail: error.to_string(),
        })?;
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        let path = entry.path();
        if grana_image::is_image(&path) {
            datasets.extend(entries_of(&path, &group_of(root, &entry.path()))?);
            continue;
        }
        let directory = entry.file_type().is_ok_and(|kind| kind.is_dir())
            && !entry.file_name().to_string_lossy().starts_with('.');
        if directory {
            if tiles && tiles_of(&path)? > 1 {
                datasets.extend(tile_entries(&path, &group_of(root, &path))?);
                continue;
            }
            walk(root, &path, datasets, tiles)?;
        }
    }
    Ok(())
}

fn group_of(root: &Path, dataset: &Path) -> String {
    let Some(parent) = dataset.parent() else {
        return String::new();
    };
    let Ok(relative) = parent.strip_prefix(root) else {
        return String::new();
    };
    relative
        .components()
        .map(|component| component.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

pub fn dataset_name(path: &Path) -> String {
    grana_image::dataset_name(path)
}
