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
        let h5 = open_hdf5(&file, path)?;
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

fn open_hdf5(file: &crate::file::Store, path: &Path) -> Result<H5File, Error> {
    let legacy = if file.length() >= 16 {
        let head = file.read(0, 16)?;
        head[..8] == super::HDF5_SIGNATURE && head[8] <= 1
    } else {
        false
    };
    if legacy {
        let length = usize::try_from(file.length()).map_err(|_| {
            Error::unsupported(
                Format::Ims,
                path,
                format!(
                    "the {} byte file exceeds the host address space",
                    file.length()
                ),
            )
        })?;
        let mut bytes = file.read(0, length)?;
        super::layout::upgrade_legacy(&mut bytes);
        return H5File::from_bytes(bytes)
            .map_err(|error| Error::open(Format::Ims, path, error.to_string()));
    }
    H5File::open(path).map_err(|error| Error::open(Format::Ims, path, error.to_string()))
}
