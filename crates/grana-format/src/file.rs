use std::fs::File;
use std::path::{Path, PathBuf};

use crate::error::{Error, Format};

pub(crate) struct Store {
    format: Format,
    path: PathBuf,
    file: File,
    length: u64,
    identity: u64,
}

impl Store {
    pub(crate) fn open(format: Format, path: &Path) -> Result<Self, Error> {
        let file =
            File::open(path).map_err(|error| Error::open(format, path, error.to_string()))?;
        let metadata = file
            .metadata()
            .map_err(|error| Error::open(format, path, error.to_string()))?;
        Ok(Self {
            format,
            path: path.to_path_buf(),
            file,
            length: metadata.len(),
            identity: grana_file::identity(path, &metadata),
        })
    }

    pub(crate) fn identity(&self) -> u64 {
        self.identity
    }

    pub(crate) fn length(&self) -> u64 {
        self.length
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn read(&self, offset: u64, length: usize) -> Result<Vec<u8>, Error> {
        self.range(offset, length as u64)?;
        let mut buffer = vec![0u8; length];
        self.read_into(&mut buffer, offset)?;
        Ok(buffer)
    }

    fn range(&self, offset: u64, length: u64) -> Result<(), Error> {
        range(self.format, &self.path, self.length, offset, length)
    }

    pub(crate) fn read_into(&self, buffer: &mut [u8], offset: u64) -> Result<(), Error> {
        self.range(offset, buffer.len() as u64)?;
        read_into(self.format, &self.path, &self.file, buffer, offset)
    }
}

pub(crate) fn range(
    format: Format,
    path: &Path,
    length: u64,
    offset: u64,
    span: u64,
) -> Result<(), Error> {
    let inside = offset.checked_add(span).is_some_and(|end| end <= length);
    if inside {
        return Ok(());
    }
    Err(Error::read(
        format,
        path,
        "the requested range lies outside the file",
    ))
}

pub(crate) fn read_into(
    format: Format,
    path: &Path,
    file: &File,
    buffer: &mut [u8],
    offset: u64,
) -> Result<(), Error> {
    let mut read = 0;
    while read < buffer.len() {
        let at = offset + read as u64;
        let count = read_at(file, &mut buffer[read..], at)
            .map_err(|error| Error::read(format, path, error.to_string()))?;
        if count == 0 {
            return Err(Error::read(
                format,
                path,
                "the file ended before the requested range",
            ));
        }
        read += count;
    }
    Ok(())
}

#[cfg(windows)]
pub(crate) fn read_at(file: &File, buffer: &mut [u8], offset: u64) -> std::io::Result<usize> {
    use std::os::windows::fs::FileExt;
    file.seek_read(buffer, offset)
}

#[cfg(unix)]
pub(crate) fn read_at(file: &File, buffer: &mut [u8], offset: u64) -> std::io::Result<usize> {
    use std::os::unix::fs::FileExt;
    file.read_at(buffer, offset)
}
