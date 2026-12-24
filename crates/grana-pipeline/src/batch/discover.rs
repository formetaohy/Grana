use std::path::{Path, PathBuf};

use grana_image::Selection;
use grana_protocol::StitchSpec;
use grana_scene::slug;
use serde::{Deserialize, Serialize};

const DEFAULT_JOBS: usize = 4;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WellKey {
    label: String,
    row: usize,
    column: usize,
    field: usize,
}

impl WellKey {
    pub fn new(label: impl Into<String>, row: usize, column: usize, field: usize) -> Self {
        Self {
            label: label.into(),
            row,
            column,
            field,
        }
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn row(&self) -> usize {
        self.row
    }

    pub fn column(&self) -> usize {
        self.column
    }

    pub fn field(&self) -> usize {
        self.field
    }
}

#[derive(Clone, Debug)]
pub struct DatasetEntry {
    path: PathBuf,
    stitched: Option<PathBuf>,
    group: String,
    scene: usize,
    scenes: usize,
    scene_name: Option<String>,
    well: Option<WellKey>,
    plate_label: Option<String>,
    scope: Vec<PathBuf>,
    scan: Option<grana_base::fault::Fault>,
    image_group: Option<String>,
    selection: Selection,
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
            scope: Vec::new(),
            scan: None,
            image_group: None,
            selection: Selection::new(),
        }
    }

    pub fn broken(path: PathBuf, group: String, fault: grana_base::fault::Fault) -> Self {
        Self {
            scan: Some(fault),
            ..Self::new(path, group)
        }
    }

    pub(crate) fn scene_of(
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
            scope: Vec::new(),
            scan: None,
            image_group: None,
            selection: Selection::new(),
        }
    }

    pub fn well(
        path: PathBuf,
        group: String,
        key: WellKey,
        field: String,
        scene: usize,
        scenes: usize,
        scope: Vec<PathBuf>,
    ) -> Self {
        assert!(
            scenes >= 1 && scene < scenes,
            "a plate field names a series of its plate dataset"
        );
        Self {
            path,
            stitched: None,
            group,
            scene,
            scenes,
            scene_name: None,
            well: Some(key),
            plate_label: Some(field),
            scope,
            scan: None,
            image_group: None,
            selection: Selection::new(),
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
            scope: Vec::new(),
            scan: None,
            image_group: None,
            selection: Selection::new(),
        }
    }

    pub fn with_selection(mut self, image_group: Option<String>, selection: Selection) -> Self {
        self.image_group = image_group;
        self.selection = selection;
        self
    }

    pub fn image_group(&self) -> Option<&str> {
        self.image_group.as_deref()
    }

    pub fn selection(&self) -> &Selection {
        &self.selection
    }

    pub fn scan_fault(&self) -> Option<&grana_base::fault::Fault> {
        self.scan.as_ref()
    }

    pub fn identity(&self) -> (PathBuf, String, usize) {
        (self.path.clone(), self.group.clone(), self.scene)
    }

    pub fn override_for(&self, protocol: grana_protocol::Protocol) -> grana_protocol::OverrideSpec {
        grana_protocol::OverrideSpec::from_parts(grana_protocol::OverrideParts {
            group: (!self.group.is_empty()).then(|| self.group.clone()),
            scene_name: self.scene_name.clone(),
            scene: Some(self.scene),
            well_row: self.well.as_ref().map(WellKey::row),
            well_column: self.well.as_ref().map(WellKey::column),
            well_field: self.well.as_ref().map(WellKey::field),
            plate: self.plate_label.clone(),
            protocol,
        })
    }

    pub fn matches_override(&self, entry: &grana_protocol::OverrideSpec) -> bool {
        entry.group().is_none_or(|group| group == self.group())
            && entry
                .scene_name()
                .is_none_or(|name| self.scene_name.as_deref() == Some(name))
            && entry.scene().is_none_or(|scene| scene == self.scene)
            && entry
                .well_row()
                .is_none_or(|row| self.well.as_ref().map(WellKey::row) == Some(row))
            && entry
                .well_column()
                .is_none_or(|column| self.well.as_ref().map(WellKey::column) == Some(column))
            && entry
                .well_field()
                .is_none_or(|field| self.well.as_ref().map(WellKey::field) == Some(field))
            && entry
                .plate()
                .is_none_or(|plate| self.plate_label.as_deref() == Some(plate))
    }

    pub(crate) fn at_stitched(mut self, path: Option<PathBuf>) -> Self {
        self.stitched = path;
        self
    }

    pub fn stitched(&self) -> Option<&Path> {
        self.stitched.as_deref()
    }

    pub(crate) fn image_path(&self) -> &Path {
        self.stitched.as_deref().unwrap_or(&self.path)
    }

    pub(crate) fn image_scene(&self) -> usize {
        if self.stitched.is_some() {
            0
        } else {
            self.scene
        }
    }

    pub(crate) fn set_stitched(&mut self, path: PathBuf) {
        self.stitched = Some(path);
    }

    pub fn scenes(&self) -> usize {
        self.scenes
    }

    pub(crate) fn scene_name(&self) -> Option<String> {
        self.scene_name.clone()
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn scope(&self) -> &[PathBuf] {
        &self.scope
    }

    pub fn group(&self) -> &str {
        &self.group
    }

    pub fn scene(&self) -> usize {
        self.scene
    }

    pub(crate) fn scene_label(&self) -> String {
        match self.scenes {
            1 => String::new(),
            _ => self
                .scene_name
                .clone()
                .unwrap_or_else(|| self.scene.to_string()),
        }
    }

    pub fn well_key(&self) -> Option<&WellKey> {
        self.well.as_ref()
    }

    pub fn well_label(&self) -> Option<&str> {
        self.well.as_ref().map(WellKey::label)
    }

    pub(crate) fn well_row(&self) -> Option<usize> {
        self.well.as_ref().map(WellKey::row)
    }

    pub(crate) fn well_column(&self) -> Option<usize> {
        self.well.as_ref().map(WellKey::column)
    }

    pub(crate) fn well_field(&self) -> Option<usize> {
        self.well.as_ref().map(WellKey::field)
    }

    pub(crate) fn plate_label(&self) -> Option<&str> {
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

pub fn discover(
    root: &Path,
    stitch: Option<&StitchSpec>,
) -> Result<Vec<DatasetEntry>, grana_base::fault::Fault> {
    if let Some(location) = root.to_str()
        && grana_image::is_remote(location)
    {
        return discover_remote(location, stitch);
    }
    if let Some(plate) =
        grana_image::plate_at(root).map_err(|error| grana_base::fault::Fault::Read {
            path: root.display().to_string(),
            detail: error.to_string(),
        })?
    {
        return Ok(plate_entries(root, &plate));
    }
    if stitch.is_some() && tiles_of(root)? > 1 {
        return Ok(vec![DatasetEntry::new(root.to_path_buf(), String::new())]);
    }
    if grana_image::is_image(root) {
        return Ok(entries_of(root, ""));
    }
    let mut datasets = Vec::new();
    walk(root, root, &mut datasets, stitch)?;
    datasets.sort_by(|left, right| {
        left.group
            .cmp(&right.group)
            .then_with(|| left.well.cmp(&right.well))
            .then_with(|| left.path.cmp(&right.path))
            .then_with(|| left.scene.cmp(&right.scene))
    });
    Ok(datasets)
}

fn tiles_of(folder: &Path) -> Result<usize, grana_base::fault::Fault> {
    let entries = std::fs::read_dir(folder).map_err(|error| grana_base::fault::Fault::Read {
        path: folder.display().to_string(),
        detail: error.to_string(),
    })?;
    let mut count = 0;
    for entry in entries {
        let entry = entry.map_err(|error| grana_base::fault::Fault::Read {
            path: folder.display().to_string(),
            detail: error.to_string(),
        })?;
        if grana_image::is_image(&entry.path()) {
            count += 1;
        }
    }
    Ok(count)
}

fn plate_entries(root: &Path, plate: &grana_image::Plate) -> Vec<DatasetEntry> {
    let mut entries = Vec::with_capacity(plate.len());
    for well in plate.wells() {
        for field in well.fields() {
            let (path, scene, scenes, image_group) = match field.group() {
                Some(group) if root.is_file() => (
                    root.to_path_buf(),
                    field.series(),
                    plate.len(),
                    Some(group.to_string()),
                ),
                Some(group) => {
                    let mut path = root.to_path_buf();
                    for segment in group
                        .trim_start_matches('/')
                        .split('/')
                        .filter(|segment| !segment.is_empty())
                    {
                        path.push(segment);
                    }
                    (path, 0, 1, None)
                }
                None => (root.to_path_buf(), field.series(), plate.len(), None),
            };
            entries.push(
                DatasetEntry::well(
                    path,
                    plate.name().to_string(),
                    WellKey::new(well.label(), well.row(), well.column(), field.index()),
                    field.name().to_string(),
                    scene,
                    scenes,
                    plate.field_files(field.series()).to_vec(),
                )
                .with_selection(image_group, Selection::new()),
            );
        }
    }
    entries
}

fn entries_of(path: &Path, group: &str) -> Vec<DatasetEntry> {
    let unreadable = |error: grana_image::Error| {
        vec![DatasetEntry::broken(
            path.to_path_buf(),
            group.to_string(),
            grana_base::fault::Fault::Read {
                path: path.display().to_string(),
                detail: error.to_string(),
            },
        )]
    };
    let scenes = match grana_image::series_count(path) {
        Ok(scenes) => scenes,
        Err(error) => return unreadable(error),
    };
    if scenes < 2 {
        return vec![DatasetEntry::new(path.to_path_buf(), group.to_string())];
    }
    let names = match grana_image::series_names(path) {
        Ok(names) => names,
        Err(error) => return unreadable(error),
    };
    (0..scenes)
        .map(|scene| {
            DatasetEntry::scene_of(
                path.to_path_buf(),
                group.to_string(),
                scene,
                scenes,
                names.get(scene).cloned().flatten(),
            )
        })
        .collect()
}

fn discover_remote(
    root: &str,
    stitch: Option<&StitchSpec>,
) -> Result<Vec<DatasetEntry>, grana_base::fault::Fault> {
    if stitch.is_some() {
        return Err(grana_base::fault::Fault::Read {
            path: root.to_string(),
            detail: "a batch cannot stitch a remote dataset".to_string(),
        });
    }
    let root = root.trim_end_matches('/').to_string();
    let target =
        grana_net::Target::parse(&root).map_err(|error| grana_base::fault::Fault::Read {
            path: root.clone(),
            detail: error.to_string(),
        })?;
    let Some((_, _)) = target.s3_parts() else {
        return Ok(entries_of_remote(root, ""));
    };
    let listed = grana_net::Client::shared()
        .list_objects(&root)
        .map_err(|error| grana_base::fault::Fault::Read {
            path: root.clone(),
            detail: error.to_string(),
        })?;
    let (_, root_key) = target.s3_parts().expect("the target names an s3 bucket");
    let prefix = if root_key.is_empty() {
        String::new()
    } else {
        format!("{}/", root_key.trim_end_matches('/'))
    };
    let mut has_root = false;
    let mut groups: Vec<String> = Vec::new();
    for object in &listed {
        let Some(relative) = object.key.strip_prefix(&prefix) else {
            continue;
        };
        if relative == "zarr.json" || relative == ".zgroup" {
            has_root = true;
            continue;
        }
        for marker in ["/zarr.json", "/.zgroup"] {
            if let Some(group) = relative.strip_suffix(marker) {
                groups.push(group.to_string());
            }
        }
    }
    if has_root {
        return Ok(entries_of_remote(root, ""));
    }
    groups.sort_by(|left, right| {
        left.matches('/')
            .count()
            .cmp(&right.matches('/').count())
            .then_with(|| left.cmp(right))
    });
    let mut roots: Vec<String> = Vec::new();
    for group in groups {
        if roots.iter().any(|held| {
            group == *held
                || group
                    .strip_prefix(held.as_str())
                    .is_some_and(|rest| rest.starts_with('/'))
        }) {
            continue;
        }
        roots.push(group);
    }
    roots.sort();
    let mut datasets = Vec::new();
    for group in roots {
        let url = format!("{root}/{group}");
        let label = group
            .rsplit_once('/')
            .map_or_else(String::new, |(parent, _)| parent.to_string());
        datasets.extend(entries_of_remote(url, &label));
    }
    datasets.sort_by(|left, right| {
        left.group
            .cmp(&right.group)
            .then_with(|| left.well.cmp(&right.well))
            .then_with(|| left.path.cmp(&right.path))
            .then_with(|| left.scene.cmp(&right.scene))
    });
    Ok(datasets)
}

fn entries_of_remote(url: String, group: &str) -> Vec<DatasetEntry> {
    let path = PathBuf::from(&url);
    let unreadable = |error: grana_image::Error| {
        vec![DatasetEntry::broken(
            path.clone(),
            group.to_string(),
            grana_base::fault::Fault::Read {
                path: url.clone(),
                detail: error.to_string(),
            },
        )]
    };
    let scenes = match grana_image::remote_series_count(&url) {
        Ok(scenes) => scenes,
        Err(error) => return unreadable(error),
    };
    if scenes < 2 {
        return vec![DatasetEntry::new(path, group.to_string())];
    }
    let names = match grana_image::remote_series_names(&url) {
        Ok(names) => names,
        Err(error) => return unreadable(error),
    };
    (0..scenes)
        .map(|scene| {
            DatasetEntry::scene_of(
                path.clone(),
                group.to_string(),
                scene,
                scenes,
                names.get(scene).cloned().flatten(),
            )
        })
        .collect()
}

fn walk(
    root: &Path,
    folder: &Path,
    datasets: &mut Vec<DatasetEntry>,
    stitch: Option<&StitchSpec>,
) -> Result<(), grana_base::fault::Fault> {
    fn fault(path: &Path, error: &std::io::Error) -> grana_base::fault::Fault {
        grana_base::fault::Fault::Read {
            path: path.display().to_string(),
            detail: error.to_string(),
        }
    }
    struct Frame {
        folder: PathBuf,
        entries: std::vec::IntoIter<Result<std::fs::DirEntry, std::io::Error>>,
    }
    fn frame(
        root: &Path,
        folder: &Path,
        datasets: &mut Vec<DatasetEntry>,
    ) -> Result<Option<Frame>, grana_base::fault::Fault> {
        match std::fs::read_dir(folder) {
            Ok(entries) => {
                let mut entries = entries.collect::<Vec<_>>();
                entries.sort_by_key(|entry| {
                    entry
                        .as_ref()
                        .map_or_else(|_| std::ffi::OsString::new(), std::fs::DirEntry::file_name)
                });
                Ok(Some(Frame {
                    folder: folder.to_path_buf(),
                    entries: entries.into_iter(),
                }))
            }
            Err(error) if folder == root => Err(fault(folder, &error)),
            Err(error) => {
                datasets.push(DatasetEntry::broken(
                    folder.to_path_buf(),
                    group_of(root, folder),
                    fault(folder, &error),
                ));
                Ok(None)
            }
        }
    }
    let mut stack = Vec::new();
    if let Some(first) = frame(root, folder, datasets)? {
        stack.push(first);
    }
    while let Some(top) = stack.last_mut() {
        let Some(entry) = top.entries.next() else {
            stack.pop();
            continue;
        };
        let folder = top.folder.clone();
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                datasets.push(DatasetEntry::broken(
                    folder.clone(),
                    group_of(root, &folder),
                    fault(&folder, &error),
                ));
                continue;
            }
        };
        let path = entry.path();
        match grana_image::plate_at(&path) {
            Ok(Some(plate)) => {
                datasets.extend(plate_entries(&path, &plate));
                continue;
            }
            Ok(None) => {}
            Err(error) => {
                datasets.push(DatasetEntry::broken(
                    path.clone(),
                    group_of(root, &path),
                    grana_base::fault::Fault::Read {
                        path: path.display().to_string(),
                        detail: error.to_string(),
                    },
                ));
                continue;
            }
        }
        if grana_image::is_image(&path) {
            datasets.extend(entries_of(&path, &group_of(root, &entry.path())));
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let directory = entry.file_type().is_ok_and(|kind| kind.is_dir())
            && !name.starts_with('.')
            && name != "__MACOSX"
            && !name.ends_with("_GT")
            && !name.ends_with("_ST")
            && !name.ends_with("_ERR_SEG");
        if directory {
            if stitch.is_some() {
                match tiles_of(&path) {
                    Ok(count) if count > 1 => {
                        datasets.push(DatasetEntry::new(path.clone(), group_of(root, &path)));
                        continue;
                    }
                    Ok(_) => {}
                    Err(error) => {
                        datasets.push(DatasetEntry::broken(
                            path.clone(),
                            group_of(root, &path),
                            error,
                        ));
                        continue;
                    }
                }
            }
            if let Some(next) = frame(root, &path, datasets)? {
                stack.push(next);
            }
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
