use grana_base::sync::Cancel;
use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};

use grana_base::fault::Fault;
use grana_geometry::export::{Format, Material};
use grana_scene::{ObjectSetId, ObjectSource, Scene};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Export {
    Empty,
    Written,
}

pub struct Job {
    set: ObjectSetId,
    object: ObjectSource,
    name: String,
    key: String,
    time: u32,
    format: Format,
    colors: Option<Vec<[f32; 3]>>,
    color: [f32; 3],
    opacity: f32,
    surface: grana_display::Material,
    target: PathBuf,
}

impl Job {
    pub fn new(
        scene: &Scene,
        set: ObjectSetId,
        time: u32,
        format: Format,
        target: PathBuf,
    ) -> Result<Self, Fault> {
        let object = scene.objects.get(set).ok_or(Fault::MeshNoSet)?;
        Ok(Self {
            set,
            object: object.source(),
            name: object.name().to_string(),
            key: object.key().as_str().to_string(),
            time,
            format,
            colors: scene.object_colors(object)?,
            color: object.color(),
            opacity: object.opacity(),
            surface: object.material(),
            target,
        })
    }

    pub fn set(&self) -> ObjectSetId {
        self.set
    }

    pub fn target(&self) -> &Path {
        &self.target
    }

    pub fn write(self, cancel: &Cancel) -> Result<Export, Fault> {
        let Self {
            object,
            name,
            key,
            time,
            format,
            target,
            ..
        } = &self;
        let frame = match object.frame(*time)? {
            Some(frame) => frame,
            None => {
                return Err(Fault::MeshFrame {
                    name: name.clone(),
                    time: *time,
                });
            }
        };
        let geometry = match frame
            .export_mesh()
            .map_err(|error| Fault::external(error.to_string()))?
        {
            Some(geometry) if geometry.object_count() > 0 => geometry,
            _ => return Ok(Export::Empty),
        };
        match format {
            Format::Obj => atomic(target, |file| {
                grana_geometry::export::write_obj(BufWriter::new(file), &geometry, key)
            })?,
            Format::Glb => {
                let materials = self.materials(geometry.object_count());
                atomic(target, |file| {
                    grana_geometry::export::write_glb(
                        BufWriter::new(file),
                        &geometry,
                        key,
                        &materials,
                    )
                })?
            }
            Format::Stl => {
                let atomic =
                    grana_file::Atomic::directory(target).map_err(|error| failed(target, error))?;
                for index in 0..geometry.object_count() {
                    if cancel.cancelled() {
                        return Err(Fault::Cancelled);
                    }
                    let path = atomic.staging().join(format!("{index:06}.stl"));
                    let file = File::create(&path).map_err(|error| failed(&path, error))?;
                    grana_geometry::export::write_stl(BufWriter::new(file), &geometry, index)
                        .map_err(|error| failed(&path, mesh_error(error)))?;
                }
                atomic.commit().map_err(|error| failed(target, error))?;
            }
        }
        Ok(Export::Written)
    }

    fn materials(&self, objects: usize) -> Vec<Material> {
        (0..objects)
            .map(|index| {
                let color = self
                    .colors
                    .as_ref()
                    .and_then(|colors| colors.get(index).copied())
                    .unwrap_or(self.color);
                Material::new(
                    grana_core::srgb_to_linear(color),
                    self.opacity,
                    self.surface,
                )
            })
            .collect()
    }
}

pub fn write(
    scene: &Scene,
    set: ObjectSetId,
    time: u32,
    format: Format,
    target: &Path,
) -> Result<Export, Fault> {
    Job::new(scene, set, time, format, target.to_path_buf())?.write(&Cancel::new())
}

fn atomic(
    target: &Path,
    write: impl FnOnce(File) -> Result<(), grana_geometry::export::Error>,
) -> Result<(), Fault> {
    let atomic = grana_file::Atomic::file(target).map_err(|error| failed(target, error))?;
    let file = File::create(atomic.staging()).map_err(|error| failed(target, error))?;
    write(file).map_err(|error| failed(target, mesh_error(error)))?;
    atomic.commit().map_err(|error| failed(target, error))
}

fn mesh_error(error: grana_geometry::export::Error) -> std::io::Error {
    std::io::Error::other(error.to_string())
}

fn failed(path: &Path, error: std::io::Error) -> Fault {
    Fault::Write {
        path: path.display().to_string(),
        detail: error.to_string(),
    }
}
