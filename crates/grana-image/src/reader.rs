use std::fs::File;
use std::io::Read;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use grana_core::{Extent, Pyramid, VoxelData};
use grana_format::zarr::Labels;
use grana_warp::Warp;

use crate::{Error, Plate, Series, Source};

#[derive(Clone, Copy)]
pub(crate) enum Sampling<'a> {
    Measured,
    Metadata,
    Channels(&'a [String]),
    Visible,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Zarr,
    Tiff,
    Bdv,
    Czi,
    Nd2,
    Lif,
    Mrc,
    Ims,
    Dicom,
    Png,
    Bmp,
    Readout,
    Sequence,
}

pub(crate) enum Reader {
    Zarr(grana_format::zarr::Image),
    Tiff(grana_format::tiff::Image),
    Bdv(grana_format::bdv::Image),
    Czi(grana_format::czi::Image),
    Nd2(grana_format::nd2::Image),
    Lif(grana_format::lif::Image),
    Mrc(grana_format::mrc::Image),
    Ims(grana_format::ims::Image),
    Dicom(grana_format::dicom::Image),
    Readout(grana_format::readout::Image),
}

impl Reader {
    pub(crate) fn open_file(
        path: &Path,
        series: usize,
        group: Option<&str>,
        selection: &grana_format::zarr::Selection,
        time_pages: bool,
        sampling: Sampling<'_>,
    ) -> Result<(Self, Vec<Series>), Error> {
        let channels = match sampling {
            Sampling::Channels(names) => Some(names),
            _ => None,
        };
        let folder = folder_volume(path);
        let path = folder.as_deref().unwrap_or(path);
        if path.is_dir() {
            if is_zarr(path) {
                let root = grana_format::zarr::Root::local(path)?.with_selection(selection.clone());
                let (image, series) = open_zarr(root, path, series, group, sampling)?;
                return Ok((Self::Zarr(image), series));
            }
            if grana_format::dicom::is_directory(path) {
                let image = grana_format::dicom::Image::open(path, series)?;
                let scenes = image
                    .scenes()
                    .iter()
                    .map(|scene| {
                        Series::new(
                            scene.extent(),
                            scene.channels(),
                            scene.frames(),
                            scene.name().map(str::to_string),
                        )
                    })
                    .collect();
                return Ok((Self::Dicom(image), scenes));
            }
            if grana_format::readout::is_supported(path) {
                let image = grana_format::readout::Image::open_selected(
                    path, series, time_pages, channels,
                )?;
                let scenes = image
                    .scenes()
                    .iter()
                    .map(|scene| {
                        Series::new(
                            scene.extent(),
                            scene.channels(),
                            scene.frames(),
                            scene.name().map(str::to_string),
                        )
                    })
                    .collect();
                return Ok((Self::Readout(image), scenes));
            }
            return Err(Error::Unsupported {
                path: path.to_path_buf(),
                detail: "the folder holds no image grana can read".to_string(),
            });
        }
        if grana_format::zarr::is_archive(path) {
            let root = grana_format::zarr::Root::local(path)?.with_selection(selection.clone());
            let (image, series) = open_zarr(root, path, series, group, sampling)?;
            return Ok((Self::Zarr(image), series));
        }
        if is_czi(path)? {
            let image = grana_format::czi::Image::open(path, series)?;
            let scenes = image
                .scenes()
                .iter()
                .map(|scene| {
                    Series::new(
                        scene.extent(),
                        scene.channels(),
                        scene.frames(),
                        scene.name().map(str::to_string),
                    )
                })
                .collect();
            return Ok((Self::Czi(image), scenes));
        }
        if is_nd2(path)? {
            let image = grana_format::nd2::Image::open(path, series)?;
            let scenes = image
                .scenes()
                .iter()
                .map(|scene| {
                    Series::new(
                        scene.extent(),
                        scene.channels(),
                        scene.frames(),
                        scene.name().map(str::to_string),
                    )
                })
                .collect();
            return Ok((Self::Nd2(image), scenes));
        }
        if grana_format::lif::is_lif(path) {
            let image = grana_format::lif::Image::open(path, series)?;
            let scenes = image
                .scenes()
                .iter()
                .map(|scene| {
                    Series::new(
                        scene.extent(),
                        scene.channels(),
                        scene.frames(),
                        scene.name().map(str::to_string),
                    )
                })
                .collect();
            return Ok((Self::Lif(image), scenes));
        }
        if grana_format::mrc::is_mrc(path) {
            let image = grana_format::mrc::Image::open(path, series)?;
            let scenes = image
                .scenes()
                .iter()
                .map(|scene| {
                    Series::new(
                        scene.extent(),
                        scene.channels(),
                        scene.frames(),
                        scene.name().map(str::to_string),
                    )
                })
                .collect();
            return Ok((Self::Mrc(image), scenes));
        }
        if grana_format::ims::is_ims(path) {
            let image = grana_format::ims::Image::open(path, series)?;
            let scenes = image
                .scenes()
                .iter()
                .map(|scene| {
                    Series::new(
                        scene.extent(),
                        scene.channels(),
                        scene.frames(),
                        scene.name().map(str::to_string),
                    )
                })
                .collect();
            return Ok((Self::Ims(image), scenes));
        }
        if grana_format::dicom::is_dicom(path) {
            let image = grana_format::dicom::Image::open(path, series)?;
            let scenes = image
                .scenes()
                .iter()
                .map(|scene| {
                    Series::new(
                        scene.extent(),
                        scene.channels(),
                        scene.frames(),
                        scene.name().map(str::to_string),
                    )
                })
                .collect();
            return Ok((Self::Dicom(image), scenes));
        }
        if grana_format::bdv::is_bdv(path) {
            let image = grana_format::bdv::Image::open(path, series)?;
            let scenes = image
                .scenes()
                .iter()
                .map(|scene| {
                    Series::new(
                        scene.extent(),
                        scene.channels() as usize,
                        scene.frames(),
                        scene.name().map(str::to_string),
                    )
                })
                .collect();
            return Ok((Self::Bdv(image), scenes));
        }
        if grana_format::readout::is_supported(path) {
            let image = grana_format::readout::Image::open_selected(path, series, false, channels)?;
            let scenes = image
                .scenes()
                .iter()
                .map(|scene| {
                    Series::new(
                        scene.extent(),
                        scene.channels(),
                        scene.frames(),
                        scene.name().map(str::to_string),
                    )
                })
                .collect();
            return Ok((Self::Readout(image), scenes));
        }
        if is_tiff(path)? {
            let image = if time_pages {
                grana_format::tiff::Image::open_time_pages(path, series)?
            } else {
                grana_format::tiff::Image::open(path, series)?
            };
            let series = image
                .series()
                .iter()
                .map(|series| {
                    Series::new(
                        series.extent(),
                        series.channels(),
                        series.frames(),
                        series.name().map(str::to_string),
                    )
                })
                .collect();
            return Ok((Self::Tiff(image), series));
        }
        Err(Error::Unsupported {
            path: path.to_path_buf(),
            detail: "the file stores no image grana can read".to_string(),
        })
    }

    pub(crate) fn open_remote(
        url: &str,
        series: usize,
        group: Option<&str>,
        selection: &grana_format::zarr::Selection,
        sampling: Sampling<'_>,
    ) -> Result<(Self, Vec<Series>), Error> {
        let root = grana_format::zarr::Root::remote(url)?.with_selection(selection.clone());
        let (image, series) = open_zarr(root, Path::new(url), series, group, sampling)?;
        Ok((Self::Zarr(image), series))
    }

    pub(crate) fn pyramid(&self) -> &Pyramid {
        match self {
            Self::Zarr(image) => image.pyramid(),
            Self::Tiff(image) => image.pyramid(),
            Self::Bdv(image) => image.pyramid(),
            Self::Czi(image) => image.pyramid(),
            Self::Nd2(image) => image.pyramid(),
            Self::Lif(image) => image.pyramid(),
            Self::Mrc(image) => image.pyramid(),
            Self::Ims(image) => image.pyramid(),
            Self::Dicom(image) => image.pyramid(),
            Self::Readout(image) => image.pyramid(),
        }
    }

    pub(crate) fn name(&self) -> &str {
        match self {
            Self::Zarr(image) => image.name(),
            Self::Tiff(image) => image.name(),
            Self::Bdv(image) => image.name(),
            Self::Czi(image) => image.name(),
            Self::Nd2(image) => image.name(),
            Self::Lif(image) => image.name(),
            Self::Mrc(image) => image.name(),
            Self::Ims(image) => image.name(),
            Self::Dicom(image) => image.name(),
            Self::Readout(image) => image.name(),
        }
    }

    pub(crate) fn format(&self) -> Option<Format> {
        match self {
            Self::Zarr(_) => Some(Format::Zarr),
            Self::Tiff(_) => Some(Format::Tiff),
            Self::Bdv(_) => Some(Format::Bdv),
            Self::Czi(_) => Some(Format::Czi),
            Self::Nd2(_) => Some(Format::Nd2),
            Self::Lif(_) => Some(Format::Lif),
            Self::Mrc(_) => Some(Format::Mrc),
            Self::Ims(_) => Some(Format::Ims),
            Self::Dicom(_) => Some(Format::Dicom),
            Self::Readout(image) => Some(match image.format_id() {
                grana_format::sequence::FORMAT_ID => Format::Sequence,
                grana_format::raster::FORMAT_ID => Format::Png,
                grana_format::bmp::FORMAT_ID => Format::Bmp,
                _ => Format::Readout,
            }),
        }
    }

    pub(crate) fn scene_info(&self) -> Option<grana_format::zarr::SceneInfo> {
        match self {
            Self::Zarr(image) => image.scene_info(),
            Self::Tiff(_)
            | Self::Bdv(_)
            | Self::Czi(_)
            | Self::Nd2(_)
            | Self::Lif(_)
            | Self::Mrc(_)
            | Self::Ims(_)
            | Self::Dicom(_)
            | Self::Readout(_) => None,
        }
    }

    pub(crate) fn family(&self) -> Option<grana_format::readout::Family> {
        match self {
            Self::Readout(image) => Some(image.family()),
            Self::Zarr(_)
            | Self::Tiff(_)
            | Self::Bdv(_)
            | Self::Czi(_)
            | Self::Nd2(_)
            | Self::Lif(_)
            | Self::Mrc(_)
            | Self::Ims(_)
            | Self::Dicom(_) => None,
        }
    }

    pub(crate) fn transfer(&self) -> Option<Arc<grana_format::zarr::Transfer>> {
        match self {
            Self::Zarr(image) => image.transfer(),
            Self::Tiff(_)
            | Self::Bdv(_)
            | Self::Czi(_)
            | Self::Nd2(_)
            | Self::Lif(_)
            | Self::Mrc(_)
            | Self::Ims(_)
            | Self::Dicom(_)
            | Self::Readout(_) => None,
        }
    }

    pub(crate) fn labels(&self) -> Result<Labels, Error> {
        match self {
            Self::Zarr(image) => Ok(image.labels()?),
            Self::Tiff(_)
            | Self::Bdv(_)
            | Self::Czi(_)
            | Self::Nd2(_)
            | Self::Lif(_)
            | Self::Mrc(_)
            | Self::Ims(_)
            | Self::Dicom(_)
            | Self::Readout(_) => Ok(Labels::empty()),
        }
    }

    pub(crate) fn tables(&self) -> Result<grana_format::zarr::Tables, Error> {
        match self {
            Self::Zarr(image) => Ok(image.tables()?),
            Self::Tiff(_)
            | Self::Bdv(_)
            | Self::Czi(_)
            | Self::Nd2(_)
            | Self::Lif(_)
            | Self::Mrc(_)
            | Self::Ims(_)
            | Self::Dicom(_)
            | Self::Readout(_) => Ok(grana_format::zarr::Tables::empty()),
        }
    }

    pub(crate) fn elements(&self) -> Result<grana_format::zarr::Elements, Error> {
        match self {
            Self::Zarr(image) => Ok(image.elements()?),
            Self::Tiff(_)
            | Self::Bdv(_)
            | Self::Czi(_)
            | Self::Nd2(_)
            | Self::Lif(_)
            | Self::Mrc(_)
            | Self::Ims(_)
            | Self::Dicom(_)
            | Self::Readout(_) => Ok(grana_format::zarr::Elements::empty()),
        }
    }

    pub(crate) fn is_spatial(&self) -> Result<bool, Error> {
        match self {
            Self::Zarr(image) => Ok(image.is_spatial()?),
            Self::Tiff(_)
            | Self::Bdv(_)
            | Self::Czi(_)
            | Self::Nd2(_)
            | Self::Lif(_)
            | Self::Mrc(_)
            | Self::Ims(_)
            | Self::Dicom(_)
            | Self::Readout(_) => Ok(false),
        }
    }

    pub(crate) fn spatial_system(&self) -> Option<&str> {
        match self {
            Self::Zarr(image) => image.spatial_system(),
            Self::Tiff(_)
            | Self::Bdv(_)
            | Self::Czi(_)
            | Self::Nd2(_)
            | Self::Lif(_)
            | Self::Mrc(_)
            | Self::Ims(_)
            | Self::Dicom(_)
            | Self::Readout(_) => None,
        }
    }

    pub(crate) fn spatial_shapes(&self, name: &str) -> Result<grana_format::zarr::Shapes, Error> {
        match self {
            Self::Zarr(image) => Ok(image.spatial_shapes(name)?),
            Self::Tiff(_)
            | Self::Bdv(_)
            | Self::Czi(_)
            | Self::Nd2(_)
            | Self::Lif(_)
            | Self::Mrc(_)
            | Self::Ims(_)
            | Self::Dicom(_)
            | Self::Readout(_) => Err(Error::Unsupported {
                path: PathBuf::new(),
                detail: "the dataset is not a SpatialData store".to_string(),
            }),
        }
    }

    pub(crate) fn spatial_points(&self, name: &str) -> Result<Vec<[f64; 3]>, Error> {
        match self {
            Self::Zarr(image) => Ok(image.spatial_points(name)?),
            Self::Tiff(_)
            | Self::Bdv(_)
            | Self::Czi(_)
            | Self::Nd2(_)
            | Self::Lif(_)
            | Self::Mrc(_)
            | Self::Ims(_)
            | Self::Dicom(_)
            | Self::Readout(_) => Err(Error::Unsupported {
                path: PathBuf::new(),
                detail: "the dataset is not a SpatialData store".to_string(),
            }),
        }
    }

    pub(crate) fn decode(&self) -> Option<grana_format::zarr::Decode> {
        match self {
            Self::Zarr(image) => Some(image.decode()),
            Self::Tiff(_)
            | Self::Bdv(_)
            | Self::Czi(_)
            | Self::Nd2(_)
            | Self::Lif(_)
            | Self::Mrc(_)
            | Self::Ims(_)
            | Self::Dicom(_)
            | Self::Readout(_) => None,
        }
    }

    pub(crate) fn digest(&self) -> Option<u64> {
        match self {
            Self::Zarr(image) => image.identity(),
            Self::Tiff(image) => Some(image.stamp()),
            Self::Bdv(image) => Some(image.stamp()),
            Self::Czi(image) => Some(image.stamp()),
            Self::Nd2(image) => Some(image.stamp()),
            Self::Lif(image) => Some(image.stamp()),
            Self::Mrc(image) => Some(image.stamp()),
            Self::Ims(image) => Some(image.stamp()),
            Self::Dicom(image) => Some(image.stamp()),
            Self::Readout(image) => Some(image.stamp()),
        }
    }

    pub(crate) fn empty(
        &self,
        time: u32,
        level: usize,
        coord: grana_core::BrickCoord,
    ) -> Result<Option<grana_core::NoData>, Error> {
        match self {
            Self::Zarr(image) => Ok(image.empty(time, level, coord)?),
            Self::Tiff(image) => Ok(image.empty(time, level, coord)?),
            Self::Bdv(_) => Ok(None),
            Self::Czi(_)
            | Self::Nd2(_)
            | Self::Lif(_)
            | Self::Mrc(_)
            | Self::Ims(_)
            | Self::Dicom(_)
            | Self::Readout(_) => Ok(None),
        }
    }

    pub(crate) fn read_region(
        &self,
        level: usize,
        time: u32,
        channel: usize,
        ranges: &[Range<u32>; 3],
    ) -> Result<VoxelData, Error> {
        let extent = self.stored_extent(level);
        let x = ranges[0].start..ranges[0].end.min(extent.x());
        let y = ranges[1].start..ranges[1].end.min(extent.y());
        let z = ranges[2].start..ranges[2].end.min(extent.z());
        match self {
            Self::Zarr(image) => Ok(image.read_region(time, level, channel, x, y, z)?),
            Self::Tiff(image) => Ok(image.read_region(time, level, channel, x, y, z)?),
            Self::Bdv(image) => Ok(image.read_region(time, level, channel, x, y, z)?),
            Self::Czi(image) => Ok(image.read_region(time, level, channel, x, y, z)?),
            Self::Nd2(image) => Ok(image.read_region(time, level, channel, x, y, z)?),
            Self::Lif(image) => Ok(image.read_region(time, level, channel, x, y, z)?),
            Self::Mrc(image) => Ok(image.read_region(time, level, channel, x, y, z)?),
            Self::Ims(image) => Ok(image.read_region(time, level, channel, x, y, z)?),
            Self::Dicom(image) => Ok(image.read_region(time, level, channel, x, y, z)?),
            Self::Readout(image) => Ok(image.read_region(time, level, channel, x, y, z)?),
        }
    }

    pub(crate) fn read_plane(
        &self,
        level: usize,
        time: u32,
        channel: usize,
        z: u32,
    ) -> Result<VoxelData, Error> {
        let extent = self.stored_extent(level);
        self.read_region(
            level,
            time,
            channel,
            &[0..extent.x(), 0..extent.y(), z..z + 1],
        )
    }

    pub(crate) fn warp(&self, time: u32) -> Warp {
        match self {
            Self::Zarr(image) => image.warp().clone(),
            Self::Bdv(image) => image.warp(time).clone(),
            Self::Tiff(_)
            | Self::Czi(_)
            | Self::Nd2(_)
            | Self::Lif(_)
            | Self::Mrc(_)
            | Self::Ims(_)
            | Self::Dicom(_)
            | Self::Readout(_) => Warp::IDENTITY,
        }
    }

    pub(crate) fn stamp(
        &self,
        level: usize,
        time: u32,
        channel: usize,
        z: Range<u32>,
    ) -> Result<Option<u64>, Error> {
        match self {
            Self::Zarr(image) => {
                let extent = self.stored_extent(level);
                Ok(image.stamps(level, time, channel, 0..extent.x(), 0..extent.y(), z)?)
            }
            Self::Tiff(image) => Ok(Some(image.stamp())),
            Self::Bdv(image) => Ok(Some(image.stamp())),
            Self::Czi(image) => Ok(Some(image.stamp())),
            Self::Nd2(image) => Ok(Some(image.stamp())),
            Self::Lif(image) => Ok(Some(image.stamp())),
            Self::Mrc(image) => Ok(Some(image.stamp())),
            Self::Ims(image) => Ok(Some(image.stamp())),
            Self::Dicom(image) => Ok(Some(image.stamp())),
            Self::Readout(image) => Ok(Some(image.stamp())),
        }
    }

    fn stored_extent(&self, level: usize) -> Extent {
        self.pyramid().level(level).extent()
    }
}

fn open_zarr(
    root: grana_format::zarr::Root,
    location: &Path,
    series: usize,
    group: Option<&str>,
    sampling: Sampling<'_>,
) -> Result<(grana_format::zarr::Image, Vec<Series>), Error> {
    let measured = !matches!(sampling, Sampling::Metadata);
    let names = grana_format::zarr::archive_names(&root)?;
    if !names.is_empty() {
        let selected = match group {
            Some(group) => {
                let name = group.trim_matches('/');
                names
                    .iter()
                    .position(|held| held == name)
                    .ok_or_else(|| Error::Unsupported {
                        path: location.to_path_buf(),
                        detail: format!(
                            "the label store holds no label image `{name}`; available: {}",
                            names.join(", ")
                        ),
                    })?
            }
            None => {
                if series >= names.len() {
                    return Err(Error::Unsupported {
                        path: location.to_path_buf(),
                        detail: format!(
                            "the label store holds {} label images and image {series} was requested",
                            names.len()
                        ),
                    });
                }
                series
            }
        };
        let mut listed = Vec::with_capacity(names.len());
        for held in &names {
            let group = format!("/{held}");
            let opened = open_image(root.clone(), &group, sampling)?;
            let pyramid = opened.pyramid();
            listed.push(Series::new(
                pyramid.level(0).extent(),
                pyramid.channel_count(),
                pyramid.frame_count(),
                Some(held.clone()),
            ));
        }
        let image = open_image(root, &format!("/{}", names[selected]), sampling)?;
        return Ok((image, listed));
    }
    let kind = grana_format::zarr::group_kind(&root)?;
    if kind == grana_format::zarr::GroupKind::Spatial {
        return open_spatial(root, location, series, group, measured);
    }
    let plate = kind == grana_format::zarr::GroupKind::Plate;
    if let Some(group) = group {
        let image = open_image(root.clone(), group, sampling)?;
        let listed = if plate {
            let name = plate_of_root(&root)?.and_then(|plate| {
                plate
                    .fields()
                    .iter()
                    .find(|field| field.path().trim_matches('/') == group.trim_matches('/'))
                    .or_else(|| plate.field(series))
                    .map(|field| field.name().to_string())
            });
            let pyramid = image.pyramid();
            vec![Series::new(
                pyramid.level(0).extent(),
                pyramid.channel_count(),
                pyramid.frame_count(),
                name,
            )]
        } else if let Some(collection) = collection_of_root(&root)? {
            collection_series(&root, &collection, series, &image)?
        } else {
            single_series(image.pyramid(), location, series)?
        };
        return Ok((image, listed));
    }
    if plate {
        let plate = plate_of_root(&root)?.ok_or_else(|| Error::Unsupported {
            path: location.to_path_buf(),
            detail: "the OME-Zarr plate holds no field of view".to_string(),
        })?;
        let field = plate.field(series).ok_or_else(|| Error::Unsupported {
            path: location.to_path_buf(),
            detail: format!(
                "the plate holds {} fields of view and field {series} was requested",
                plate.len()
            ),
        })?;
        let image = open_image(root.clone(), field.path(), sampling)?;
        let paths = plate
            .fields()
            .iter()
            .map(|field| field.path())
            .collect::<Vec<_>>();
        let outlines = grana_format::zarr::outlines(&root, &paths)?;
        let listed = plate
            .fields()
            .iter()
            .zip(outlines)
            .map(|(field, outline)| {
                Series::new(
                    outline.extent(),
                    outline.channels() as usize,
                    outline.frames(),
                    Some(field.name().to_string()),
                )
            })
            .collect();
        return Ok((image, listed));
    }
    let Some(collection) = collection_of_root(&root)? else {
        let image = open_image(root, "/", sampling)?;
        let listed = single_series(image.pyramid(), location, series)?;
        return Ok((image, listed));
    };
    let entry = collection
        .series_at(series)
        .ok_or_else(|| Error::Unsupported {
            path: location.to_path_buf(),
            detail: format!(
                "the collection holds {} series and series {series} was requested",
                collection.series().len()
            ),
        })?;
    let image = open_image(root.clone(), entry.path(), sampling)?;
    let listed = collection_series(&root, &collection, series, &image)?;
    Ok((image, listed))
}

fn open_image(
    root: grana_format::zarr::Root,
    group: &str,
    sampling: Sampling<'_>,
) -> Result<grana_format::zarr::Image, Error> {
    let opened = match sampling {
        Sampling::Metadata => grana_format::zarr::Image::open_root_metadata(root, group),
        Sampling::Channels(names) => {
            grana_format::zarr::Image::open_root_channels(root, group, names)
        }
        Sampling::Visible => grana_format::zarr::Image::open_root_visible(root, group),
        Sampling::Measured => grana_format::zarr::Image::open_root(root, group),
    };
    opened.map_err(Into::into)
}

fn open_spatial_image(
    root: grana_format::zarr::Root,
    group: &str,
    measured: bool,
) -> Result<grana_format::zarr::Image, Error> {
    let opened = match measured {
        true => grana_format::zarr::Image::open_spatial(root, group),
        false => grana_format::zarr::Image::open_spatial_metadata(root, group),
    };
    opened.map_err(Into::into)
}

fn open_spatial(
    root: grana_format::zarr::Root,
    location: &Path,
    series: usize,
    group: Option<&str>,
    measured: bool,
) -> Result<(grana_format::zarr::Image, Vec<Series>), Error> {
    if root.path().is_none()
        && let Some(group) = group
    {
        let unsupported = |detail: String| Error::Unsupported {
            path: location.to_path_buf(),
            detail,
        };
        let name = group
            .trim_matches('/')
            .strip_prefix("images/")
            .ok_or_else(|| {
                unsupported(format!(
                    "the group `{group}` is not an image of the SpatialData store"
                ))
            })?;
        let image = open_spatial_image(root.clone(), &format!("/images/{name}"), measured)?;
        let path = format!("/images/{name}");
        let refs = [path.as_str()];
        let outlines = grana_format::zarr::outlines(&root, &refs)?;
        let outline = outlines
            .into_iter()
            .next()
            .expect("the requested image was outlined");
        return Ok((
            image,
            vec![Series::new(
                outline.extent(),
                outline.channels() as usize,
                outline.frames(),
                Some(name.to_string()),
            )],
        ));
    }
    let names = grana_format::zarr::spatial_images(&root)?;
    let unsupported = |detail: String| Error::Unsupported {
        path: location.to_path_buf(),
        detail,
    };
    let selected = match group {
        Some(group) => {
            let name = group
                .trim_matches('/')
                .strip_prefix("images/")
                .ok_or_else(|| {
                    unsupported(format!(
                        "the group `{group}` is not an image of the SpatialData store"
                    ))
                })?;
            names.iter().position(|held| held == name).ok_or_else(|| {
                unsupported(format!("the SpatialData store holds no image `{name}`"))
            })?
        }
        None => {
            if series >= names.len() {
                return Err(unsupported(format!(
                    "the SpatialData store holds {} images and image {series} was requested",
                    names.len()
                )));
            }
            series
        }
    };
    let name = names
        .get(selected)
        .expect("the selected image was enumerated")
        .clone();
    let image = open_spatial_image(root.clone(), &format!("/images/{name}"), measured)?;
    let paths = names
        .iter()
        .map(|held| format!("/images/{held}"))
        .collect::<Vec<_>>();
    let refs = paths.iter().map(String::as_str).collect::<Vec<_>>();
    let outlines = grana_format::zarr::outlines(&root, &refs)?;
    let mut listed = Vec::with_capacity(names.len());
    for (held, outline) in names.iter().zip(&outlines) {
        listed.push(Series::new(
            outline.extent(),
            outline.channels() as usize,
            outline.frames(),
            Some(held.clone()),
        ));
    }
    Ok((image, listed))
}

fn collection_series(
    root: &grana_format::zarr::Root,
    collection: &grana_format::zarr::Collection,
    selected: usize,
    opened: &grana_format::zarr::Image,
) -> Result<Vec<Series>, Error> {
    let unresolved = collection
        .series()
        .iter()
        .enumerate()
        .filter(|(index, entry)| *index != selected && entry.outline().is_none())
        .map(|(_, entry)| entry.path())
        .collect::<Vec<_>>();
    let mut resolved = grana_format::zarr::outlines(root, &unresolved)?.into_iter();
    let mut listed = Vec::with_capacity(collection.series().len());
    for (index, entry) in collection.series().iter().enumerate() {
        let name = entry.name().map(str::to_string);
        if index == selected {
            let pyramid = opened.pyramid();
            listed.push(Series::new(
                pyramid.level(0).extent(),
                pyramid.channel_count(),
                pyramid.frame_count(),
                name,
            ));
            continue;
        }
        let outline = match entry.outline() {
            Some(outline) => outline,
            None => resolved
                .next()
                .expect("every unresolved series yields its outline in one batch"),
        };
        listed.push(Series::new(
            outline.extent(),
            outline.channels() as usize,
            outline.frames(),
            name,
        ));
    }
    Ok(listed)
}

fn single_series(pyramid: &Pyramid, path: &Path, series: usize) -> Result<Vec<Series>, Error> {
    if series > 0 {
        return Err(Error::Unsupported {
            path: path.to_path_buf(),
            detail: format!("the image holds a single series and series {series} was requested"),
        });
    }
    Ok(vec![Series::of(pyramid)])
}

pub(crate) fn plate_of_root(
    root: &grana_format::zarr::Root,
) -> Result<Option<grana_format::zarr::Plate>, Error> {
    if grana_format::zarr::group_kind(root)? != grana_format::zarr::GroupKind::Plate {
        return Ok(None);
    }
    let plate = grana_format::zarr::open_plate(root)?;
    if plate.is_empty() {
        return Err(Error::Unsupported {
            path: PathBuf::from(root.display()),
            detail: "the OME-Zarr plate holds no field of view".to_string(),
        });
    }
    Ok(Some(plate))
}

pub(crate) fn collection_of_root(
    root: &grana_format::zarr::Root,
) -> Result<Option<grana_format::zarr::Collection>, Error> {
    Ok(grana_format::zarr::collection(root)?)
}

fn is_tiff(path: &Path) -> Result<bool, Error> {
    magic(path, 4).map(|magic| {
        magic
            .as_deref()
            .is_some_and(|magic| matches!(magic, b"II*\0" | b"MM\0*" | b"II+\0" | b"MM\0+"))
    })
}

fn is_czi(path: &Path) -> Result<bool, Error> {
    magic(path, 10).map(|magic| magic.as_deref().is_some_and(|magic| magic == b"ZISRAWFILE"))
}

fn is_nd2(path: &Path) -> Result<bool, Error> {
    Ok(grana_format::nd2::is_nd2(path))
}

fn magic(path: &Path, length: usize) -> Result<Option<Vec<u8>>, Error> {
    let mut file = File::open(path).map_err(|error| Error::Open {
        path: path.to_path_buf(),
        detail: error.to_string(),
    })?;
    let mut bytes = vec![0u8; length];
    if file.read_exact(&mut bytes).is_err() {
        return Ok(None);
    }
    Ok(Some(bytes))
}

fn is_zarr(path: &Path) -> bool {
    [".zarray", ".zgroup", "zarr.json"]
        .iter()
        .any(|name| path.join(name).exists())
}

fn folder_volume(path: &Path) -> Option<PathBuf> {
    if !path.is_dir() || is_zarr(path) || grana_format::dicom::is_directory(path) {
        return None;
    }
    let mut found = None;
    for entry in std::fs::read_dir(path).ok()?.flatten() {
        if !entry.file_type().is_ok_and(|kind| kind.is_file()) {
            continue;
        }
        let candidate = entry.path();
        let known = candidate
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| {
                extension.eq_ignore_ascii_case("mrxs") || extension.eq_ignore_ascii_case("vsi")
            });
        if known {
            if found.is_some() {
                return None;
            }
            found = Some(candidate);
        }
    }
    found
}

pub fn is_image(path: &Path) -> bool {
    if path.is_dir() {
        return is_zarr(path)
            || grana_format::dicom::is_directory(path)
            || grana_format::readout::is_supported(path)
            || folder_volume(path).is_some();
    }
    if grana_format::zarr::is_archive(path) {
        return true;
    }
    if let Some(prefix) = prefix(path, 10)
        && recognised(&prefix)
    {
        return true;
    }
    if grana_format::lif::is_lif(path) {
        return true;
    }
    if grana_format::mrc::is_mrc(path) {
        return true;
    }
    if grana_format::ims::is_ims(path) {
        return true;
    }
    if grana_format::dicom::is_dicom(path) {
        return true;
    }
    if grana_format::nd2::is_nd2(path) {
        return true;
    }
    if grana_format::bdv::is_bdv(path) {
        return true;
    }
    grana_format::readout::has_extension(path) && grana_format::readout::is_supported(path)
}

fn recognised(prefix: &[u8]) -> bool {
    prefix.starts_with(b"ZISRAWFILE")
        || prefix.starts_with(&[0xDA, 0xCE, 0xBE, 0x0A])
        || matches!(
            prefix.get(..4),
            Some(b"II*\0" | b"MM\0*" | b"II+\0" | b"MM\0+")
        )
}

fn prefix(path: &Path, limit: usize) -> Option<Vec<u8>> {
    let mut file = File::open(path).ok()?;
    let mut bytes = vec![0u8; limit];
    let mut filled = 0;
    while filled < limit {
        match file.read(&mut bytes[filled..]) {
            Ok(0) => break,
            Ok(read) => filled += read,
            Err(_) => return None,
        }
    }
    bytes.truncate(filled);
    Some(bytes)
}

pub fn series_count(path: &Path) -> Result<usize, Error> {
    if path.is_dir() {
        if is_zarr(path) {
            return series_count_at(&grana_format::zarr::Root::local(path)?);
        }
        if grana_format::dicom::is_directory(path) {
            return Ok(grana_format::dicom::scene_count(path)?);
        }
        if grana_format::readout::is_supported(path) {
            return Ok(grana_format::readout::scene_count(path)?);
        }
        if let Some(file) = folder_volume(path) {
            return series_count(&file);
        }
        return Ok(1);
    }
    if grana_format::zarr::is_archive(path) {
        return series_count_at(&grana_format::zarr::Root::local(path)?);
    }
    if is_czi(path)? {
        return Ok(grana_format::czi::scene_count(path)?);
    }
    if is_nd2(path)? {
        return Ok(grana_format::nd2::scene_count(path)?);
    }
    if grana_format::lif::is_lif(path) {
        return Ok(grana_format::lif::scene_count(path)?);
    }
    if grana_format::mrc::is_mrc(path) {
        return Ok(grana_format::mrc::scene_count(path)?);
    }
    if grana_format::ims::is_ims(path) {
        return Ok(grana_format::ims::scene_count(path)?);
    }
    if grana_format::dicom::is_dicom(path) {
        return Ok(grana_format::dicom::scene_count(path)?);
    }
    if grana_format::bdv::is_bdv(path) {
        return Ok(grana_format::bdv::xml::parse(path)?.setups.len());
    }
    if grana_format::readout::is_supported(path) {
        return Ok(grana_format::readout::scene_count(path)?);
    }
    if is_tiff(path)? {
        return Ok(grana_format::tiff::series_count(path)?);
    }
    Ok(1)
}

fn series_count_at(root: &grana_format::zarr::Root) -> Result<usize, Error> {
    if let Some(plate) = plate_of_root(root)? {
        return Ok(plate.len().max(1));
    }
    if grana_format::zarr::group_kind(root)? == grana_format::zarr::GroupKind::Spatial {
        return Ok(grana_format::zarr::spatial_images(root)?.len().max(1));
    }
    Ok(collection_of_root(root)?.map_or(1, |collection| collection.series().len().max(1)))
}

pub fn series_names(path: &Path) -> Result<Vec<Option<String>>, Error> {
    if path.is_dir() {
        if is_zarr(path) {
            return series_names_at(&grana_format::zarr::Root::local(path)?);
        }
        if grana_format::dicom::is_directory(path) {
            return Ok(grana_format::dicom::scenes(path)?
                .into_iter()
                .map(|scene| scene.name().map(str::to_string))
                .collect());
        }
        if grana_format::readout::is_supported(path) {
            return Ok(grana_format::readout::scenes(path)?
                .into_iter()
                .map(|scene| scene.name().map(str::to_string))
                .collect());
        }
        if let Some(file) = folder_volume(path) {
            return series_names(&file);
        }
        return Ok(Vec::new());
    }
    if grana_format::zarr::is_archive(path) {
        return series_names_at(&grana_format::zarr::Root::local(path)?);
    }
    if is_czi(path)? {
        return Ok(grana_format::czi::scenes(path)?
            .into_iter()
            .map(|scene| scene.name().map(str::to_string))
            .collect());
    }
    if is_nd2(path)? {
        return Ok(grana_format::nd2::scenes(path)?
            .into_iter()
            .map(|scene| scene.name().map(str::to_string))
            .collect());
    }
    if grana_format::lif::is_lif(path) {
        return Ok(grana_format::lif::scenes(path)?
            .into_iter()
            .map(|scene| scene.name().map(str::to_string))
            .collect());
    }
    if grana_format::mrc::is_mrc(path) {
        return Ok(grana_format::mrc::scenes(path)?
            .into_iter()
            .map(|scene| scene.name().map(str::to_string))
            .collect());
    }
    if grana_format::ims::is_ims(path) {
        return Ok(grana_format::ims::scenes(path)?
            .into_iter()
            .map(|scene| scene.name().map(str::to_string))
            .collect());
    }
    if grana_format::dicom::is_dicom(path) {
        return Ok(grana_format::dicom::scenes(path)?
            .into_iter()
            .map(|scene| scene.name().map(str::to_string))
            .collect());
    }
    if grana_format::bdv::is_bdv(path) {
        return Ok(grana_format::bdv::xml::parse(path)?
            .setups
            .iter()
            .map(|setup| setup.name.clone())
            .collect());
    }
    if grana_format::readout::is_supported(path) {
        return Ok(grana_format::readout::scenes(path)?
            .into_iter()
            .map(|scene| scene.name().map(str::to_string))
            .collect());
    }
    if is_tiff(path)? {
        return Ok(grana_format::tiff::series_names(path)?);
    }
    Ok(Vec::new())
}

fn series_names_at(root: &grana_format::zarr::Root) -> Result<Vec<Option<String>>, Error> {
    if let Some(plate) = plate_of_root(root)? {
        return Ok(plate
            .fields()
            .iter()
            .map(|field| Some(field.name().to_string()))
            .collect());
    }
    if grana_format::zarr::group_kind(root)? == grana_format::zarr::GroupKind::Spatial {
        return Ok(grana_format::zarr::spatial_images(root)?
            .into_iter()
            .map(Some)
            .collect());
    }
    Ok(collection_of_root(root)?
        .map(|collection| {
            collection
                .series()
                .iter()
                .map(|series| series.name().map(str::to_string))
                .collect()
        })
        .unwrap_or_default())
}

pub fn series_group(path: &Path, series: usize) -> Result<Option<String>, Error> {
    let zarr = if path.is_dir() {
        is_zarr(path)
    } else {
        grana_format::zarr::is_archive(path)
    };
    if !zarr {
        return Ok(None);
    }
    series_group_at(&grana_format::zarr::Root::local(path)?, series)
}

pub fn remote_series_group(url: &str, series: usize) -> Result<Option<String>, Error> {
    series_group_at(&grana_format::zarr::Root::remote(url)?, series)
}

pub fn remote_series_count(url: &str) -> Result<usize, Error> {
    series_count_at(&grana_format::zarr::Root::remote(url)?)
}

pub fn remote_series_names(url: &str) -> Result<Vec<Option<String>>, Error> {
    series_names_at(&grana_format::zarr::Root::remote(url)?)
}

pub fn remote_digest(url: &str) -> Result<Option<(grana_core::Fingerprint, u64)>, Error> {
    use sha2::{Digest, Sha256};
    let root = grana_format::zarr::Root::remote(url).map_err(|error| Error::Unsupported {
        path: PathBuf::from(url),
        detail: error.to_string(),
    })?;
    let keys = root.keys().map_err(|error| Error::Unsupported {
        path: PathBuf::from(url),
        detail: error.to_string(),
    })?;
    use rayon::prelude::*;
    let client = grana_net::Client::shared();
    let mut entries = keys
        .into_par_iter()
        .map(|key| {
            let location = root.tag(&key);
            let presence = client
                .probe(&location)
                .map_err(|error| Error::Unsupported {
                    path: PathBuf::from(url),
                    detail: error.to_string(),
                })?;
            Ok(match presence {
                grana_net::Presence::Missing => (key, 0, None, None),
                grana_net::Presence::Object {
                    size,
                    etag,
                    last_modified,
                } => (key, size.unwrap_or(0), etag, last_modified),
            })
        })
        .collect::<Result<Vec<_>, Error>>()?;
    entries.sort_by(|left, right| left.0.cmp(&right.0));
    let mut hasher = Sha256::new();
    hasher.update((entries.len() as u64).to_le_bytes());
    let mut bytes = 0u64;
    for (key, size, etag, last_modified) in &entries {
        hasher.update((key.len() as u64).to_le_bytes());
        hasher.update(key.as_bytes());
        hasher.update(size.to_le_bytes());
        match etag.as_deref().or(last_modified.as_deref()) {
            Some(validator) => {
                hasher.update([1u8]);
                hasher.update((validator.len() as u64).to_le_bytes());
                hasher.update(validator.as_bytes());
            }
            None => hasher.update([0u8]),
        }
        bytes = bytes.saturating_add(*size);
    }
    Ok(Some((
        grana_core::Fingerprint::new(hasher.finalize().into()),
        bytes,
    )))
}

fn series_group_at(
    root: &grana_format::zarr::Root,
    series: usize,
) -> Result<Option<String>, Error> {
    if let Some(plate) = plate_of_root(root)? {
        let field = plate.field(series).ok_or_else(|| Error::Unsupported {
            path: PathBuf::from(root.display()),
            detail: format!(
                "the plate holds {} fields of view and field {series} was requested",
                plate.len()
            ),
        })?;
        return Ok(Some(field.path().to_string()));
    }
    let Some(collection) = collection_of_root(root)? else {
        return Ok(None);
    };
    let entry = collection
        .series_at(series)
        .ok_or_else(|| Error::Unsupported {
            path: PathBuf::from(root.display()),
            detail: format!(
                "the collection holds {} series and series {series} was requested",
                collection.series().len()
            ),
        })?;
    Ok(Some(entry.path().to_string()))
}

fn spatial_root(source: &Source) -> Result<Option<grana_format::zarr::Root>, Error> {
    let root = match source {
        Source::File {
            path, selection, ..
        } => {
            let zarr = if path.is_dir() {
                is_zarr(path)
            } else {
                grana_format::zarr::is_archive(path)
            };
            if !zarr {
                return Ok(None);
            }
            grana_format::zarr::Root::local(path)?.with_selection(selection.clone())
        }
        Source::Remote { url, selection, .. } => {
            grana_format::zarr::Root::remote(url)?.with_selection(selection.clone())
        }
    };
    if grana_format::zarr::group_kind(&root)? != grana_format::zarr::GroupKind::Spatial {
        return Ok(None);
    }
    Ok(Some(root))
}

pub fn spatial_inventory(source: &Source) -> Result<Option<grana_format::zarr::Inventory>, Error> {
    let Some(root) = spatial_root(source)? else {
        return Ok(None);
    };
    Ok(grana_format::zarr::spatial_inventory(&root)?)
}

pub fn spatial_tables(source: &Source) -> Result<Option<grana_format::zarr::Tables>, Error> {
    let Some(root) = spatial_root(source)? else {
        return Ok(None);
    };
    Ok(Some(grana_format::zarr::spatial_tables(&root)?))
}

pub fn plate(source: &Source) -> Result<Option<Plate>, Error> {
    match source {
        Source::File {
            path, selection, ..
        } => {
            let zarr = if path.is_dir() {
                is_zarr(path)
            } else {
                grana_format::zarr::is_archive(path)
            };
            if zarr {
                let root = grana_format::zarr::Root::local(path)?.with_selection(selection.clone());
                let Some(plate) = plate_of_root(&root)? else {
                    return Ok(None);
                };
                return Ok(Some(
                    Plate::from_zarr(&plate, Some(path.clone()), None)
                        .with_spacing(source.spacing()),
                ));
            }
            if path.is_dir() || grana_format::readout::has_extension(path) {
                let Some(dataset) = grana_format::readout::plate(path)? else {
                    return Ok(None);
                };
                return Ok(Some(
                    Plate::from_hcs(path.clone(), dataset)?.with_spacing(source.spacing()),
                ));
            }
            Ok(None)
        }
        Source::Remote { url, selection, .. } => {
            let root = grana_format::zarr::Root::remote(url)?.with_selection(selection.clone());
            let Some(plate) = plate_of_root(&root)? else {
                return Ok(None);
            };
            Ok(Some(
                Plate::from_zarr(&plate, None, Some(url.clone())).with_spacing(source.spacing()),
            ))
        }
    }
}

pub fn plate_at(path: &Path) -> Result<Option<Plate>, Error> {
    let zarr = if path.is_dir() {
        is_zarr(path)
    } else {
        grana_format::zarr::is_archive(path)
    };
    if zarr {
        let root = grana_format::zarr::Root::local(path)?;
        let Some(plate) = plate_of_root(&root)? else {
            return Ok(None);
        };
        return Ok(Some(Plate::from_zarr(
            &plate,
            Some(path.to_path_buf()),
            None,
        )));
    }
    if path.is_dir() || grana_format::readout::has_extension(path) {
        let Some(dataset) = grana_format::readout::plate(path)? else {
            return Ok(None);
        };
        return Ok(Some(Plate::from_hcs(path.to_path_buf(), dataset)?));
    }
    Ok(None)
}

pub fn is_remote(location: &str) -> bool {
    grana_format::zarr::Root::remote(location).is_ok()
}

pub fn supported_extensions() -> &'static [String] {
    static EXTENSIONS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    EXTENSIONS.get_or_init(|| {
        let mut held = Vec::<String>::new();
        let mut push = |extension: &str| {
            if !extension.is_empty()
                && !held
                    .iter()
                    .any(|known| known.eq_ignore_ascii_case(extension))
            {
                held.push(extension.to_string());
            }
        };
        for extension in [
            "czi", "nd2", "lif", "lof", "lifext", "ims", "xml", "tif", "tiff", "tf2", "tf8", "btf",
            "ome.tif", "ome.tiff", "lsm", "ndpi", "ndpis", "qptiff", "svs", "bif", "scn", "stk",
            "nd", "eer", "gel",
        ] {
            push(extension);
        }
        for extension in grana_format::mrc::EXTENSIONS {
            push(extension);
        }
        for extension in grana_format::dicom::EXTENSIONS {
            push(extension);
        }
        for extension in grana_format::readout::extensions() {
            push(extension);
        }
        held
    })
}

pub fn resolve_series(source: &Source) -> Result<Source, Error> {
    match source {
        Source::File {
            path,
            series,
            group,
            ..
        } => match group {
            Some(_) => Ok(source.clone()),
            None => Ok(match series_group(path, *series)? {
                Some(group) => Source::file_group(path.clone(), *series, group)
                    .with_selection(source.selection().clone())
                    .with_spacing(source.spacing()),
                None => source.clone(),
            }),
        },
        Source::Remote {
            url, series, group, ..
        } => match group {
            Some(_) => Ok(source.clone()),
            None => Ok(match remote_series_group(url, *series)? {
                Some(group) => Source::remote_group(url.clone(), *series, group)
                    .with_selection(source.selection().clone())
                    .with_spacing(source.spacing()),
                None => source.clone(),
            }),
        },
    }
}

pub fn dataset_name(path: &Path) -> String {
    if let Some(file) = folder_volume(path) {
        return dataset_name(&file);
    }
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return "dataset".to_string();
    };
    if let Some(stem) = name.strip_suffix(".zarr") {
        return stem.to_string();
    }
    if name.to_ascii_lowercase().ends_with(".czi") {
        return grana_format::czi::dataset_name(Path::new(name));
    }
    if name.to_ascii_lowercase().ends_with(".nd2") {
        return grana_format::nd2::dataset_name(Path::new(name));
    }
    if Path::new(name)
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            ["lif", "lof", "lifext"]
                .iter()
                .any(|known| known.eq_ignore_ascii_case(extension))
        })
    {
        return grana_format::lif::dataset_name(Path::new(name));
    }
    if Path::new(name)
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            grana_format::mrc::EXTENSIONS
                .iter()
                .any(|known| known.eq_ignore_ascii_case(extension))
        })
    {
        return grana_format::mrc::dataset_name(Path::new(name));
    }
    if name.to_ascii_lowercase().ends_with(".ims") {
        return grana_format::ims::dataset_name(Path::new(name));
    }
    if path.is_dir() && !is_zarr(path) && grana_format::dicom::is_directory(path) {
        return grana_format::dicom::dataset_name(path);
    }
    if path.is_dir() && !is_zarr(path) && grana_format::readout::is_supported(path) {
        return grana_format::readout::dataset_name(path);
    }
    if Path::new(name)
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            grana_format::dicom::EXTENSIONS
                .iter()
                .any(|known| known.eq_ignore_ascii_case(extension))
        })
    {
        return grana_format::dicom::dataset_name(Path::new(name));
    }
    if grana_format::readout::has_extension(Path::new(name)) {
        return grana_format::readout::dataset_name(Path::new(name));
    }
    grana_format::tiff::dataset_name(Path::new(name))
}
