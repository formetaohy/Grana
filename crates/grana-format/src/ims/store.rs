use std::path::{Path, PathBuf};

use hdf5_pure::File as H5File;

use crate::error::{Error, Format};

pub(crate) struct Store {
    path: PathBuf,
    file: crate::file::Store,
    h5: H5File,
}

impl Store {
    pub(crate) fn open(path: &Path) -> Result<Self, Error> {
        let file = crate::file::Store::open(Format::Ims, path)?;
        let h5 = H5File::open(path)
            .map_err(|error| Error::open(Format::Ims, path, error.to_string()))?;
        Ok(Self {
            path: path.to_path_buf(),
            file,
            h5,
        })
    }

    pub(crate) fn h5(&self) -> &H5File {
        &self.h5
    }

    pub(crate) fn identity(&self) -> u64 {
        self.file.identity()
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn length(&self) -> u64 {
        self.file.length()
    }

    pub(crate) fn read(&self, offset: u64, length: usize) -> Result<Vec<u8>, Error> {
        self.file.read(offset, length)
    }
}
