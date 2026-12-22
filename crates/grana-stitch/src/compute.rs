use std::io::Write;
use std::path::{Path, PathBuf};

use grana_artifact::checkpoint::{Checkpoint, Ledger};
use grana_restore::Spill;

use crate::Error;

fn directory(output: &Path, purpose: &str) -> PathBuf {
    let name = output.file_name().map_or_else(
        || "output".to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    output.with_file_name(format!(".{name}.grana-{purpose}"))
}

fn registration_key(time: u32) -> String {
    format!("frame-{time:04}")
}

fn checkpoint_error(error: grana_artifact::checkpoint::Error) -> Error {
    Error::new(error.to_string())
}

fn io_error(path: &Path, error: std::io::Error) -> Error {
    Error::new(format!("{}: {error}", path.display()))
}

pub fn saved_registration(output: &Path, fingerprint: &str) -> usize {
    let directory = directory(output, "registration");
    grana_artifact::checkpoint::peek_ledger(&directory, &directory, fingerprint)
        .map_or(0, |report| report.saved())
}

pub fn saved_iterations(output: &Path, fingerprint: &str, channel: u32) -> Option<u32> {
    let directory = directory(output, &format!("iterations-{channel}"));
    let report = grana_artifact::checkpoint::peek(&directory, &directory, fingerprint)?;
    if report.stale() {
        return None;
    }
    report.last_index().map(|index| index as u32)
}

pub(crate) struct RegistrationCheckpoint {
    ledger: Ledger,
    directory: PathBuf,
    frames: PathBuf,
}

impl RegistrationCheckpoint {
    pub(crate) fn open(output: &Path, fingerprint: &str, resume: bool) -> Result<Self, Error> {
        let directory = directory(output, "registration");
        let ledger =
            Ledger::open(&directory, &directory, fingerprint, resume).map_err(checkpoint_error)?;
        Ok(Self {
            ledger,
            frames: directory.join("frames"),
            directory,
        })
    }

    pub(crate) fn contains(&self, time: u32) -> bool {
        self.ledger.contains(&registration_key(time))
    }

    pub(crate) fn value(&self, time: u32) -> Result<String, Error> {
        let key = registration_key(time);
        let record = self
            .ledger
            .records()
            .iter()
            .find(|record| record.key() == key)
            .ok_or_else(|| Error::new(format!("the registration checkpoint holds no {key}")))?;
        let file = record.files().first().ok_or_else(|| {
            Error::new(format!(
                "the registration checkpoint holds no frame file for {key}"
            ))
        })?;
        let path = self.directory.join(file.path());
        std::fs::read_to_string(&path).map_err(|error| io_error(&path, error))
    }

    pub(crate) fn record(&mut self, time: u32, value: &str) -> Result<(), Error> {
        std::fs::create_dir_all(&self.frames).map_err(|error| io_error(&self.frames, error))?;
        let path = self.frames.join(format!("frame-{time:04}.txt"));
        grana_file::write(&path, value.as_bytes()).map_err(|error| io_error(&path, error))?;
        self.ledger
            .record(&registration_key(time), None, std::slice::from_ref(&path))
            .map_err(checkpoint_error)
    }

    pub(crate) fn complete(mut self) -> Result<(), Error> {
        self.ledger.complete().map_err(checkpoint_error)
    }
}

pub(crate) struct IterationCheckpoint {
    checkpoint: Checkpoint,
    directory: PathBuf,
}

impl IterationCheckpoint {
    pub(crate) fn open(
        output: &Path,
        fingerprint: &str,
        resume: bool,
        channel: u32,
    ) -> Result<Self, Error> {
        let directory = directory(output, &format!("iterations-{channel}"));
        let mut checkpoint = Checkpoint::open(&directory, &directory, fingerprint, resume)
            .map_err(checkpoint_error)?;
        if checkpoint.blocks().len() > 1 {
            checkpoint.retain_last().map_err(checkpoint_error)?;
        }
        Ok(Self {
            checkpoint,
            directory,
        })
    }

    pub(crate) fn load(&self, spill: &mut Spill) -> Result<Option<u32>, Error> {
        let Some(block) = self.checkpoint.blocks().last() else {
            return Ok(None);
        };
        let Some(file) = block.files().first() else {
            return Err(Error::new(
                "the deconvolution checkpoint holds a state without its values",
            ));
        };
        let path = self.directory.join(file.path());
        let file = std::fs::File::open(&path).map_err(|error| io_error(&path, error))?;
        let mut reader = std::io::BufReader::new(file);
        spill.read_from(&mut reader).map_err(Error::new)?;
        Ok(Some(block.index() as u32))
    }

    pub(crate) fn record(&mut self, iteration: u32, state: &Spill) -> Result<(), Error> {
        let path = self.directory.join(format!("state-{iteration:04}.bin"));
        let atomic = grana_file::Atomic::file(&path).map_err(|error| io_error(&path, error))?;
        let file = std::fs::File::create(atomic.staging())
            .map_err(|error| io_error(atomic.staging(), error))?;
        let mut writer = std::io::BufWriter::new(file);
        state.write_to(&mut writer).map_err(Error::new)?;
        writer.flush().map_err(|error| io_error(&path, error))?;
        drop(writer);
        atomic.commit().map_err(|error| io_error(&path, error))?;
        self.checkpoint
            .record(iteration as usize, None, std::slice::from_ref(&path))
            .map_err(checkpoint_error)?;
        self.checkpoint.retain_last().map_err(checkpoint_error)?;
        Ok(())
    }

    pub(crate) fn complete(self) -> Result<(), Error> {
        self.checkpoint.complete().map_err(checkpoint_error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace(name: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("grana-compute-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn iteration_checkpoint_retains_latest_state_and_clears_stale_runs() {
        let root = workspace("iteration");
        let output = root.join("volume.ome.zarr");
        let dims = [2, 2, 1];
        let mut values = Spill::create(dims).unwrap();
        values
            .write_region([0, 0, 0], dims, &[1.0, 2.0, 3.0, 4.0])
            .unwrap();
        {
            let mut checkpoint = IterationCheckpoint::open(&output, "fp-one", false, 0).unwrap();
            checkpoint.record(0, &values).unwrap();
            let mut next = Spill::create(dims).unwrap();
            next.write_region([0, 0, 0], dims, &[5.0, 6.0, 7.0, 8.0])
                .unwrap();
            checkpoint.record(1, &next).unwrap();
        }
        {
            let checkpoint = IterationCheckpoint::open(&output, "fp-one", true, 0).unwrap();
            let mut loaded = Spill::create(dims).unwrap();
            let iteration = checkpoint.load(&mut loaded).unwrap().unwrap();
            assert_eq!(iteration, 1);
            assert_eq!(
                loaded.read_region([0, 0, 0], dims).unwrap(),
                vec![5.0, 6.0, 7.0, 8.0]
            );
            let directory = directory(&output, "iterations-0");
            assert_eq!(std::fs::read_dir(&directory).unwrap().count(), 2);
        }
        {
            let checkpoint = IterationCheckpoint::open(&output, "fp-two", true, 0).unwrap();
            let mut loaded = Spill::create(dims).unwrap();
            assert!(checkpoint.load(&mut loaded).unwrap().is_none());
        }
        let directory = directory(&output, "iterations-0");
        let mut checkpoint = IterationCheckpoint::open(&output, "fp-three", false, 0).unwrap();
        checkpoint.record(0, &values).unwrap();
        checkpoint.complete().unwrap();
        assert!(!directory.exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn registration_checkpoint_resumes_keyed_frames_and_cleans_orphans() {
        let root = workspace("registration");
        let output = root.join("mosaic.ome.zarr");
        {
            let mut checkpoint = RegistrationCheckpoint::open(&output, "fp-one", false).unwrap();
            checkpoint.record(0, "10,20;30,40").unwrap();
            checkpoint.record(1, "blank").unwrap();
        }
        let directory = directory(&output, "registration");
        std::fs::write(directory.join("orphan.tmp"), b"orphan").unwrap();
        {
            let checkpoint = RegistrationCheckpoint::open(&output, "fp-one", true).unwrap();
            assert!(checkpoint.contains(0));
            assert_eq!(checkpoint.value(0).unwrap(), "10,20;30,40");
            assert_eq!(checkpoint.value(1).unwrap(), "blank");
            assert!(!directory.join("orphan.tmp").exists());
            checkpoint.complete().unwrap();
        }
        assert!(!directory.exists());
        let _ = std::fs::remove_dir_all(&root);
    }
}
