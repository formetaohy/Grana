use grana_i18n::Language;
use grana_i18n::report as copy;
use grana_i18n::task::Label;
use grana_i18n::what::What;
use grana_sync::Cancel;
use std::collections::{HashMap, HashSet};
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use grana_interop::Crate;
use grana_measure::{Aggregate, Table};
use grana_pipeline::{Capture, CaptureKind, CaptureRequest, Channels};
use grana_project::{Project, Source as ProjectSource, ViewState};
use grana_protocol::Protocol;
use grana_report::share;
use grana_scene::{Provenance, Scene, TableRequest, TableRequestOutcome, Trace};

use super::*;

use crate::task::Progress;

use grana_i18n::notice::Notice;
const COPY_SHARE: usize = 70;
const PROJECT_SHARE: usize = 12;
const TABLE_SHARE: usize = 10;
const REPORT_SHARE: usize = 8;
const TOTAL: usize = 100;
const BUFFER: usize = 1 << 20;
const PROJECT_FILE: &str = "analysis.grana";
const PROTOCOL_FILE: &str = grana_protocol::Protocol::FILE;
const REPORT_FILE: &str = "report.html";
const THUMBNAIL_FILE: &str = "thumbnail.png";
const METADATA_FILE: &str = "ro-crate-metadata.json";
const DATA_FOLDER: &str = "data";
const IMPORTS_FOLDER: &str = "imports";
const MEASUREMENT_FOLDER: &str = "measurements";
const THUMBNAIL_SIZE: [u32; 2] = [1440, 960];

pub(super) struct Export {
    task: Progress<Result<PathBuf, Fault>>,
}

pub(super) struct Request {
    pub root: PathBuf,
    pub name: String,
    pub fingerprint: Fingerprint,
    pub project: Project,
    pub protocol: Option<Protocol>,
    pub sets: Vec<Set>,
    pub source: PathBuf,
    pub data: PathBuf,
    pub external: Vec<(PathBuf, PathBuf)>,
    pub scene: Scene,
    pub channels: Option<Arc<Channels>>,
    pub capture: Option<Arc<dyn Capture>>,
    pub view: ViewState,
    pub series: (usize, usize),
    pub language: Language,
    pub clock: grana_interop::Clock,
}

pub(super) struct Set {
    pub key: String,
    pub label: String,
    pub kind: &'static str,
    pub trace: Trace,
    pub tracks: Option<usize>,
    pub table: TableRequest,
}

struct Measured {
    label: String,
    kind: &'static str,
    origin: String,
    objects: usize,
    tracks: Option<usize>,
    file: String,
    table: Table,
}

impl Export {
    pub(crate) fn start(request: Request) -> Self {
        let task = Progress::spawn(grana_exec::Role::Write, move |cancel, progress| {
            write(request, cancel, progress)
        });
        Self { task }
    }

    pub(crate) fn label(&self) -> Label {
        Label::Package
    }

    pub(crate) fn progress(&self) -> (usize, usize) {
        self.task.progress()
    }

    pub(crate) fn stepped(&mut self) -> bool {
        self.task.stepped()
    }

    pub(crate) fn poll(&mut self) -> Poll<Result<PathBuf, Fault>> {
        let outcome = crate::task::folded(self.task.poll(), "the package export");
        match &outcome {
            Poll::Event(Ok(path)) => {
                grana_log::info!(target: "grana::session", path = %path.display(), "the share package was written");
            }
            Poll::Event(Err(detail)) => {
                grana_log::error!(target: "grana::session", %detail, "the share package failed");
            }
            Poll::Empty | Poll::Closed => {}
        }
        outcome
    }
}

fn write(
    request: Request,
    cancel: &Cancel,
    progress: &mut dyn FnMut(usize, usize),
) -> Result<PathBuf, Fault> {
    let root = request.root.clone();
    if root.exists() {
        return Err(Fault::PackageExists {
            path: root.display().to_string(),
        });
    }
    std::fs::create_dir_all(&root).map_err(|error| Fault::Create {
        path: root.display().to_string(),
        detail: error.to_string(),
    })?;
    match assemble(request, cancel, progress) {
        Ok(()) => Ok(root),
        Err(detail) => {
            if let Err(error) = std::fs::remove_dir_all(&root) {
                grana_log::error!(
                    target: "grana::session",
                    path = %root.display(),
                    %error,
                    "the failed share package could not be removed and blocks later exports to the same path"
                );
            }
            Err(detail)
        }
    }
}

fn assemble(
    request: Request,
    cancel: &Cancel,
    progress: &mut dyn FnMut(usize, usize),
) -> Result<(), Fault> {
    let Request {
        root,
        name,
        fingerprint,
        project,
        protocol,
        sets,
        source,
        data,
        external,
        scene,
        channels,
        capture,
        view,
        series,
        language,
        clock,
    } = request;
    let bytes = measure(&source, cancel)?;
    let extra = external.iter().try_fold(0u64, |total, (path, _)| {
        measure(path, cancel).map(|size| total + size)
    })?;
    let copy_total = bytes + extra;
    let mut copied = 0u64;
    copy_entry(
        &source,
        &root.join(&data),
        copy_total,
        &mut copied,
        cancel,
        progress,
    )?;
    for (path, target) in &external {
        copy_entry(
            path,
            &root.join(target),
            copy_total,
            &mut copied,
            cancel,
            progress,
        )?;
    }
    progress(COPY_SHARE, TOTAL);
    let analysis = root.join(PROJECT_FILE);
    let written = COPY_SHARE + PROJECT_SHARE;
    let mut steps = |done: usize, total: usize| {
        let share = PROJECT_SHARE * done / total.max(1);
        progress(COPY_SHARE + share, TOTAL);
    };
    project
        .write(&analysis, cancel, &mut steps)
        .map_err(|error| Fault::external(error.to_string()))?;
    if stopped(cancel) {
        return Err(Fault::Cancelled);
    }
    progress(written, TOTAL);
    let mut record = Crate::new(
        &name,
        &copy::crate_description(language),
        "Grana",
        env!("CARGO_PKG_VERSION"),
    );
    record.fingerprint(&fingerprint.hex(), grana_image::FINGERPRINT_COVERAGE);
    record.part(
        PROJECT_FILE,
        PROJECT_FILE,
        "application/octet-stream",
        &copy::crate_project(language),
    );
    let reproduced = match protocol.as_ref() {
        Some(protocol) => {
            let path = root.join(PROTOCOL_FILE);
            protocol
                .write(&path)
                .map_err(|error| Fault::external(error.to_string()))?;
            record.part(
                PROTOCOL_FILE,
                PROTOCOL_FILE,
                grana_protocol::Protocol::MEDIA_TYPE,
                &copy::crate_protocol(language),
            );
            Some(PROTOCOL_FILE.to_string())
        }
        None => None,
    };
    let entry = relative(&data);
    record.collection(
        &entry,
        &name,
        &copy::crate_dataset(language),
        None,
        Some(bytes),
    );
    let imports = !external.is_empty();
    if imports {
        record.collection(
            IMPORTS_FOLDER,
            IMPORTS_FOLDER,
            &copy::crate_imports(language),
            None,
            Some(extra),
        );
    }
    let count = sets.len().max(1);
    let mut measured = Vec::with_capacity(sets.len());
    for (index, set) in sets.into_iter().enumerate() {
        if stopped(cancel) {
            return Err(Fault::Cancelled);
        }
        let Set {
            key,
            label,
            kind,
            trace,
            tracks,
            table,
        } = set;
        let table = table.build()?;
        let file = format!("{MEASUREMENT_FOLDER}/{key}-objects.csv");
        let path = root.join(&file);
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder).map_err(|error| Fault::Create {
                path: folder.display().to_string(),
                detail: error.to_string(),
            })?;
        }
        super::export::write_whole(&path, &table)?;
        record.part(
            &file,
            &format!("{key}-objects.csv"),
            "text/csv",
            &copy::crate_objects(language, &label),
        );
        let mut results = vec![file.clone()];
        results.extend(reproduced.clone());
        record.action(
            &format!("#create-{key}"),
            &copy::crate_action(language, trace.algorithm().title(), &label),
            &copy::crate_action_description(
                language,
                trace.algorithm().title(),
                trace.version(),
                trace.objects(),
            ),
            &results,
        );
        measured.push(Measured {
            label,
            kind,
            origin: format!("{} · v{}", trace.algorithm().title(), trace.version()),
            objects: trace.objects(),
            tracks,
            file,
            table,
        });
        let newest = written + TABLE_SHARE * (index + 1) / count;
        progress(newest.min(written + TABLE_SHARE), TOTAL);
    }
    let thumbnail = match (channels.as_deref(), capture.as_deref()) {
        (Some(channels), Some(capture)) => {
            thumbnail(&root, &scene, channels, capture, &view, cancel)?
        }
        _ => None,
    };
    progress(TOTAL - REPORT_SHARE, TOTAL);
    let created = clock.now();
    let document = document(ReportInput {
        scene: &scene,
        fingerprint,
        measured: &measured,
        protocol: protocol.as_ref(),
        data: &entry,
        imports,
        series,
        thumbnail: thumbnail.is_some(),
        language,
    });
    let page = share::html(&share::Report {
        title: &document.title,
        facts: &document.facts,
        thumbnail: thumbnail.as_deref(),
        sections: &document.sections,
        steps: &document.steps,
        files: &document.files,
        version: env!("CARGO_PKG_VERSION"),
        created: &created,
        language,
    })
    .map_err(Fault::external)?;
    let path = root.join(REPORT_FILE);
    std::fs::write(&path, page).map_err(|error| Fault::Write {
        path: path.display().to_string(),
        detail: error.to_string(),
    })?;
    record.date(&created);
    record.part(
        REPORT_FILE,
        REPORT_FILE,
        "text/html",
        &copy::crate_report(language),
    );
    if thumbnail.is_some() {
        record.part(
            THUMBNAIL_FILE,
            THUMBNAIL_FILE,
            "image/png",
            &copy::crate_thumbnail(language),
        );
    }
    record
        .write(&root)
        .map_err(|error| Fault::external(error.to_string()))?;
    progress(TOTAL, TOTAL);
    Ok(())
}

fn thumbnail(
    root: &Path,
    scene: &Scene,
    channels: &Channels,
    capture: &dyn Capture,
    view: &ViewState,
    cancel: &Cancel,
) -> Result<Option<Vec<u8>>, Fault> {
    if stopped(cancel) {
        return Err(Fault::Cancelled);
    }
    let path = root.join(THUMBNAIL_FILE);
    let render = Channels::render(channels.image_shared(), scene);
    let request = CaptureRequest {
        view: view.clone(),
        size: THUMBNAIL_SIZE,
        transparent: false,
        kind: CaptureKind::Still { time: scene.time() },
    };
    capture.capture(&render, scene, &request, cancel, &path)?;
    std::fs::read(&path).map(Some).map_err(|error| Fault::Read {
        path: path.display().to_string(),
        detail: error.to_string(),
    })
}

struct Document<'a> {
    title: String,
    facts: Vec<(String, String)>,
    sections: Vec<share::Section<'a>>,
    steps: Vec<String>,
    files: Vec<String>,
}

struct ReportInput<'a> {
    scene: &'a Scene,
    fingerprint: Fingerprint,
    measured: &'a [Measured],
    protocol: Option<&'a Protocol>,
    data: &'a str,
    imports: bool,
    series: (usize, usize),
    thumbnail: bool,
    language: Language,
}

fn document<'a>(input: ReportInput<'a>) -> Document<'a> {
    let ReportInput {
        scene,
        fingerprint,
        measured,
        protocol,
        data,
        imports,
        series,
        thumbnail,
        language,
    } = input;
    let dataset = &scene.dataset;
    let sections = measured
        .iter()
        .map(|measured| share::Section {
            name: &measured.label,
            kind: measured.kind,
            origin: &measured.origin,
            objects: measured.objects,
            tracks: measured.tracks,
            table: &measured.table,
            file: &measured.file,
        })
        .collect::<Vec<_>>();
    let steps = protocol
        .map(|protocol| {
            protocol
                .summary()
                .split(" · ")
                .filter(|clause| !clause.is_empty())
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let mut files = vec![
        copy::file_dataset(language, data),
        copy::file_project(language, PROJECT_FILE),
        copy::file_report(language, REPORT_FILE),
        copy::file_manifest(language, METADATA_FILE),
    ];
    if imports {
        files.push(copy::file_imports(language, IMPORTS_FOLDER));
    }
    if thumbnail {
        files.push(copy::file_thumbnail(language, THUMBNAIL_FILE));
    }
    if protocol.is_some() {
        files.push(copy::file_protocol(language, PROTOCOL_FILE));
    }
    for measured in measured {
        files.push(copy::file_objects(
            language,
            &measured.file,
            &measured.label,
        ));
    }
    Document {
        title: dataset.name().to_string(),
        facts: facts(scene, fingerprint, measured, series, language),
        sections,
        steps,
        files,
    }
}

fn facts(
    scene: &Scene,
    fingerprint: Fingerprint,
    measured: &[Measured],
    series: (usize, usize),
    language: Language,
) -> Vec<(String, String)> {
    let dataset = &scene.dataset;
    let extent = dataset.extent();
    let spacing = dataset.spacing();
    let world = dataset.world_size();
    let length = grana_measure::Unit::length(scene.space()).suffix();
    let channels = dataset
        .channels()
        .iter()
        .map(|channel| channel.name().to_string())
        .collect::<Vec<_>>()
        .join(", ");
    let frames = dataset.frame_count();
    let objects = measured
        .iter()
        .map(|measured| measured.objects)
        .sum::<usize>();
    let mut facts = vec![
        (
            copy::dimensions(language).to_string(),
            copy::dimensions_value(
                language,
                &extent.x().to_string(),
                &extent.y().to_string(),
                &extent.z().to_string(),
            ),
        ),
        (
            copy::voxel_size(language).to_string(),
            copy::spacing_value(
                language,
                &grana_measure::number(f64::from(spacing.x()), 3),
                &grana_measure::number(f64::from(spacing.y()), 3),
                &grana_measure::number(f64::from(spacing.z()), 3),
                length,
            ),
        ),
        (
            copy::field_of_view(language).to_string(),
            copy::spacing_value(
                language,
                &grana_measure::number(f64::from(world.x), 2),
                &grana_measure::number(f64::from(world.y), 2),
                &grana_measure::number(f64::from(world.z), 2),
                length,
            ),
        ),
        (
            copy::time(language).to_string(),
            if frames > 1 {
                copy::frames_value(
                    language,
                    frames,
                    &grana_measure::number(f64::from(dataset.frame_interval()), 3),
                )
            } else {
                copy::one_frame(language)
            },
        ),
        (copy::channels(language).to_string(), channels),
        (
            copy::object_sets_label(language).to_string(),
            copy::object_sets_value(language, measured.len(), &objects.to_string()),
        ),
        (
            copy::stored_levels(language).to_string(),
            copy::ratio_value(language, dataset.stored_levels(), dataset.level_count()),
        ),
    ];
    if series.1 > 1 {
        facts.push((
            copy::series(language).to_string(),
            copy::ratio_value(language, series.0 + 1, series.1),
        ));
    }
    if scene.calibration_origin() == CalibrationOrigin::Project {
        facts.push((
            copy::calibration(language).to_string(),
            copy::calibration_project(language).to_string(),
        ));
    } else if !dataset.pyramid().calibration().recorded() {
        facts.push((
            copy::calibration(language).to_string(),
            match dataset.pyramid().calibration() {
                Calibration::Inferred => copy::calibration_inferred(language),
                Calibration::Assumed => copy::calibration_assumed(language),
                Calibration::Declared => copy::calibration_declared(language),
                Calibration::Uncalibrated => copy::calibration_uncalibrated(language),
                Calibration::Recorded => unreachable!(),
            }
            .to_string(),
        ));
    }
    facts.push((
        copy::source_fingerprint(language).to_string(),
        format!(
            "{}…",
            fingerprint.hex().chars().take(16).collect::<String>()
        ),
    ));
    facts
}

fn stopped(cancel: &Cancel) -> bool {
    cancel.cancelled()
}

fn reject_link(path: &Path) -> Result<(), Fault> {
    let kind = std::fs::symlink_metadata(path).map_err(|error| Fault::Read {
        path: path.display().to_string(),
        detail: error.to_string(),
    })?;
    if kind.file_type().is_symlink() {
        return Err(Fault::Read {
            path: path.display().to_string(),
            detail: "a share package cannot carry symbolic links".to_string(),
        });
    }
    Ok(())
}

fn measure(path: &Path, cancel: &Cancel) -> Result<u64, Fault> {
    if stopped(cancel) {
        return Err(Fault::Cancelled);
    }
    let metadata = std::fs::metadata(path).map_err(|error| Fault::Read {
        path: path.display().to_string(),
        detail: error.to_string(),
    })?;
    if !metadata.is_dir() {
        return Ok(metadata.len());
    }
    let entries = std::fs::read_dir(path).map_err(|error| Fault::Read {
        path: path.display().to_string(),
        detail: error.to_string(),
    })?;
    let mut total = 0;
    for entry in entries {
        let entry = entry.map_err(|error| Fault::Read {
            path: path.display().to_string(),
            detail: error.to_string(),
        })?;
        reject_link(&entry.path())?;
        total += measure(&entry.path(), cancel)?;
    }
    Ok(total)
}

struct ExternalFiles {
    source: PathBuf,
    source_is_dir: bool,
    data: PathBuf,
    mapping: HashMap<PathBuf, PathBuf>,
    imports: HashSet<PathBuf>,
    copies: Vec<(PathBuf, PathBuf)>,
}

impl ExternalFiles {
    fn new(source: &Path, data: &Path) -> Result<Self, Fault> {
        let metadata = std::fs::symlink_metadata(source).map_err(|error| Fault::Read {
            path: source.display().to_string(),
            detail: error.to_string(),
        })?;
        if metadata.file_type().is_symlink() {
            return Err(Fault::external(format!(
                "the dataset {} is a symbolic link",
                source.display()
            )));
        }
        let canonical = std::fs::canonicalize(source).map_err(|error| Fault::Read {
            path: source.display().to_string(),
            detail: error.to_string(),
        })?;
        Ok(Self {
            source: canonical,
            source_is_dir: metadata.is_dir(),
            data: data.to_path_buf(),
            mapping: HashMap::new(),
            imports: HashSet::new(),
            copies: Vec::new(),
        })
    }

    fn register(&mut self, text: &str) -> Result<String, Fault> {
        if text.trim().is_empty() {
            return Err(Fault::external(
                "an external file reference names no file".to_string(),
            ));
        }
        let path = Path::new(text);
        let absolute = if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::path::absolute(path).map_err(|error| Fault::Read {
                path: text.to_string(),
                detail: error.to_string(),
            })?
        };
        let metadata = std::fs::symlink_metadata(&absolute).map_err(|error| Fault::Read {
            path: absolute.display().to_string(),
            detail: error.to_string(),
        })?;
        if metadata.file_type().is_symlink() {
            return Err(Fault::external(format!(
                "the external file {} is a symbolic link",
                absolute.display()
            )));
        }
        let canonical = std::fs::canonicalize(&absolute).map_err(|error| Fault::Read {
            path: absolute.display().to_string(),
            detail: error.to_string(),
        })?;
        if let Some(target) = self.mapping.get(&canonical) {
            return Ok(relative(target));
        }
        let target = if canonical == self.source {
            self.data.clone()
        } else if self.source_is_dir
            && let Ok(inner) = canonical.strip_prefix(&self.source)
        {
            self.data.join(inner)
        } else {
            let name = canonical
                .file_name()
                .ok_or_else(|| {
                    Fault::external(format!(
                        "the external file {} names no file",
                        canonical.display()
                    ))
                })?
                .to_string_lossy()
                .into_owned();
            let target = self.unique_import(&name, metadata.is_dir());
            self.imports.insert(target.clone());
            self.copies.push((canonical.clone(), target.clone()));
            target
        };
        self.mapping.insert(canonical, target.clone());
        Ok(relative(&target))
    }

    fn unique_import(&self, name: &str, directory: bool) -> PathBuf {
        let candidate = PathBuf::from(IMPORTS_FOLDER).join(name);
        if !self.imports.contains(&candidate) {
            return candidate;
        }
        let path = Path::new(name);
        let (stem, extension) = match path.extension().and_then(|value| value.to_str()) {
            Some(extension) if !directory && !extension.is_empty() => (
                path.file_stem()
                    .and_then(|value| value.to_str())
                    .unwrap_or(name)
                    .to_string(),
                Some(extension.to_string()),
            ),
            _ => (name.to_string(), None),
        };
        let mut ordinal = 2usize;
        loop {
            let candidate_name = match &extension {
                Some(extension) => format!("{stem}-{ordinal}.{extension}"),
                None => format!("{stem}-{ordinal}"),
            };
            let candidate = PathBuf::from(IMPORTS_FOLDER).join(candidate_name);
            if !self.imports.contains(&candidate) {
                return candidate;
            }
            ordinal += 1;
        }
    }
}

fn copy_entry(
    source: &Path,
    target: &Path,
    total: u64,
    copied: &mut u64,
    cancel: &Cancel,
    progress: &mut dyn FnMut(usize, usize),
) -> Result<(), Fault> {
    if stopped(cancel) {
        return Err(Fault::Cancelled);
    }
    let metadata = std::fs::metadata(source).map_err(|error| Fault::Read {
        path: source.display().to_string(),
        detail: error.to_string(),
    })?;
    if metadata.is_dir() {
        std::fs::create_dir_all(target).map_err(|error| Fault::Create {
            path: target.display().to_string(),
            detail: error.to_string(),
        })?;
        let entries = std::fs::read_dir(source).map_err(|error| Fault::Read {
            path: source.display().to_string(),
            detail: error.to_string(),
        })?;
        for entry in entries {
            let entry = entry.map_err(|error| Fault::Read {
                path: source.display().to_string(),
                detail: error.to_string(),
            })?;
            reject_link(&entry.path())?;
            copy_entry(
                &entry.path(),
                &target.join(entry.file_name()),
                total,
                copied,
                cancel,
                progress,
            )?;
        }
        return Ok(());
    }
    copy_file(source, target, total, copied, cancel, progress)
}

fn copy_file(
    source: &Path,
    target: &Path,
    total: u64,
    copied: &mut u64,
    cancel: &Cancel,
    progress: &mut dyn FnMut(usize, usize),
) -> Result<(), Fault> {
    let mut reader = std::fs::File::open(source).map_err(|error| Fault::Read {
        path: source.display().to_string(),
        detail: error.to_string(),
    })?;
    if let Some(folder) = target.parent() {
        std::fs::create_dir_all(folder).map_err(|error| Fault::Create {
            path: folder.display().to_string(),
            detail: error.to_string(),
        })?;
    }
    let mut writer = std::fs::File::create(target).map_err(|error| Fault::Create {
        path: target.display().to_string(),
        detail: error.to_string(),
    })?;
    let mut buffer = vec![0u8; BUFFER];
    loop {
        if stopped(cancel) {
            return Err(Fault::Cancelled);
        }
        let read = reader.read(&mut buffer).map_err(|error| Fault::Read {
            path: source.display().to_string(),
            detail: error.to_string(),
        })?;
        if read == 0 {
            break;
        }
        writer
            .write_all(&buffer[..read])
            .map_err(|error| Fault::Write {
                path: target.display().to_string(),
                detail: error.to_string(),
            })?;
        *copied += read as u64;
        let share = COPY_SHARE * (*copied).min(total) as usize / total.max(1) as usize;
        progress(share.min(COPY_SHARE), TOTAL);
    }
    writer.sync_all().map_err(|error| Fault::Write {
        path: target.display().to_string(),
        detail: error.to_string(),
    })?;
    Ok(())
}

fn relative(path: &Path) -> String {
    path.components()
        .map(|component| component.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

impl Session {
    pub(super) fn export_package(&mut self) {
        self.ask(
            Inquiry::folder(grana_i18n::dialog::export_package(self.language)),
            |session, path| {
                if let Some(parent) = path {
                    session.package_into(parent);
                }
            },
        );
    }

    pub(crate) fn package_into(&mut self, parent: PathBuf) -> bool {
        if self.writing() {
            self.notices.say(Message::error(Notice::ExportRunning));
            return false;
        }
        if self.document.scene.is_none() {
            self.notices
                .say(Message::info(Notice::OpenDatasetExportingSharePackage));
            return false;
        }
        let Some(source) = self
            .source
            .as_ref()
            .and_then(|loader| loader.source().path().map(Path::to_path_buf))
        else {
            self.notices
                .say(Message::error(Notice::SharePackageNeedsLocalDataset));
            return false;
        };
        let Some(fingerprint) = self.fingerprint else {
            self.notices.say(Message::error(
                if self.fingerprint_pending || self.fingerprint_failed {
                    Notice::DatasetFingerprintPending
                } else {
                    Notice::LoadedDatasetCarriesFingerprintShare
                },
            ));
            return false;
        };
        let Some(view) = self.document.current_view.clone() else {
            self.notices
                .say(Message::error(Notice::CurrentViewReadySharePackage));
            return false;
        };
        let Some(name) = source.file_name().map(|name| name.to_os_string()) else {
            self.notices.say(Message::error(Notice::NoDatasetNamed(
                source.display().to_string(),
            )));
            return false;
        };
        let protocol = self.captured_protocol();
        let Some(scene) = self.document.scene.as_ref() else {
            return false;
        };
        let mut sets = Vec::new();
        for set in scene.objects.iter() {
            if set.provenance().is_attached() {
                continue;
            }
            let table = match TableRequest::of(scene, set.id(), Group::Object, Aggregate::MEAN) {
                Ok(TableRequestOutcome::Ready(table)) => *table,
                Ok(TableRequestOutcome::Missing | TableRequestOutcome::Ungrouped) => continue,
                Err(fault) => {
                    self.notices.say(Message::error(Notice::fault(fault)));
                    return false;
                }
            };
            sets.push(Set {
                key: crate::slug(set.key().as_str()),
                label: set.name().to_string(),
                kind: set.kind().name(),
                trace: Trace::of(set, Some(fingerprint)),
                tracks: set.tracks().map(|layer| layer.set().len()),
                table,
            });
        }
        let data = PathBuf::from(DATA_FOLDER).join(&name);
        let mut scene = scene.snapshot().into_scene();
        let mut external = match ExternalFiles::new(&source, &data) {
            Ok(external) => external,
            Err(fault) => {
                self.notices.say(Message::error(Notice::fault(fault)));
                return false;
            }
        };
        let exports = scene
            .objects
            .iter()
            .filter_map(|set| set.label_export().map(|export| (set.id(), export.clone())))
            .collect::<Vec<_>>();
        for (id, export) in exports {
            let path = Path::new(export.path());
            let relative = path.strip_prefix(&source).map_err(|_| {
                Fault::external(format!(
                    "the label store {} lies outside the dataset {}",
                    path.display(),
                    source.display()
                ))
            });
            let relative = match relative {
                Ok(relative) => relative,
                Err(fault) => {
                    self.notices.say(Message::error(Notice::fault(fault)));
                    return false;
                }
            };
            let packaged = data.join(relative);
            let text = packaged
                .components()
                .map(|component| component.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            scene.set_label_export(
                id,
                Some(grana_scene::LabelExport::new(
                    text,
                    export.frames(),
                    export.labels(),
                )),
            );
        }
        let mut provenances = Vec::new();
        for set in scene.objects.iter() {
            if let Provenance::Interop { file, related } = set.provenance() {
                let mapped = match external.register(file) {
                    Ok(mapped) => mapped,
                    Err(fault) => {
                        self.notices.say(Message::error(Notice::fault(fault)));
                        return false;
                    }
                };
                provenances.push((
                    set.id(),
                    Provenance::Interop {
                        file: mapped,
                        related: related.clone(),
                    },
                ));
            }
        }
        for (id, provenance) in provenances {
            scene.set_object_provenance(id, provenance);
        }
        let protocol = match protocol {
            Some(protocol) => {
                let mut mapped = HashMap::new();
                for file in protocol.external_files() {
                    if mapped.contains_key(&file) {
                        continue;
                    }
                    let target = match external.register(&file) {
                        Ok(target) => target,
                        Err(fault) => {
                            self.notices.say(Message::error(Notice::fault(fault)));
                            return false;
                        }
                    };
                    mapped.insert(file, target);
                }
                match protocol.with_external_files(|file| {
                    mapped
                        .get(file)
                        .cloned()
                        .unwrap_or_else(|| file.to_string())
                }) {
                    Ok(protocol) => Some(protocol),
                    Err(error) => {
                        self.notices
                            .say(Message::error(Notice::fault(Fault::external(
                                error.to_string(),
                            ))));
                        return false;
                    }
                }
            }
            None => None,
        };
        let (group, selection) = self
            .source
            .as_ref()
            .map(|loader| {
                let source = loader.source();
                (
                    source.group().map(str::to_string),
                    source.selection().paths(),
                )
            })
            .unwrap_or_default();
        let package = Project::capture(
            &scene,
            &self.document.measure,
            ProjectSource::File {
                name: scene.dataset.name().to_string(),
                path: data.clone(),
                series: self.series_index,
                group,
                selection,
            },
            view.clone(),
            self.document.views.clone(),
            self.document.panes.clone(),
            fingerprint,
        )
        .with_animations(self.document.animations.clone())
        .with_figure(self.document.figure.clone())
        .with_localizations(self.localization.records());
        let root = parent.join(format!(
            "{}.{}",
            crate::slug(scene.dataset.name()),
            grana_project::PACKAGE_EXTENSION
        ));
        let title = scene.dataset.name().to_string();
        self.tasks.package = Some(Export::start(Request {
            root,
            name: title,
            fingerprint,
            project: package,
            protocol,
            sets,
            source,
            data,
            external: external.copies,
            scene,
            channels: self.channels.clone(),
            capture: self.capturer.as_ref().map(|factory| factory()),
            view,
            series: (self.series_index, self.series.len()),
            language: self.language,
            clock: self.clock.clone(),
        }));
        true
    }

    pub(super) fn finish_package(&mut self, outcome: Result<PathBuf, Fault>) {
        let subject = self.dataset_name();
        self.notices.say(match outcome {
            Ok(path) => Message::info(Notice::SharePackageAt(path.display().to_string())),
            Err(fault) => Message::error(Notice::context(
                What::Writing,
                subject,
                Notice::fault(fault),
            )),
        });
    }
}
