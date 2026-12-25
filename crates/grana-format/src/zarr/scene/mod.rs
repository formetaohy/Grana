mod assemble;
mod graph;
mod grid;
mod member;
mod report;

use std::ops::Range;

use grana_core::{Level, Pyramid, VoxelData};
use serde_json::{Map, Value};

use crate::zarr::Error;
use crate::zarr::hcs;
use crate::zarr::image::GroupImage;
use crate::zarr::metadata;
use crate::zarr::root::Root;
use crate::zarr::witness;

use self::assemble::{calibration, channels, frames, interval};
use self::graph::{display, endpoints, groups_of, intrinsic, links, nodes, reference, spatial};
use self::grid::grid;
use self::member::Member;
pub use self::report::{SceneAxis, SceneInfo, SceneMember, SceneSystem, SceneTransform};
use self::report::{SceneMember as ReportMember, SceneTransform as ReportTransform, steps};

pub(crate) struct Scene {
    root: Root,
    group: String,
    name: String,
    members: Vec<Member>,
    levels: Vec<Level>,
    pyramid: Pyramid,
    systems: Vec<metadata::System>,
    transforms: usize,
    info: SceneInfo,
}

impl Scene {
    pub(crate) fn open(
        root: Root,
        group: &str,
        attributes: &Map<String, Value>,
        measured: bool,
    ) -> Result<Self, Error> {
        let tag = root.tag(group);
        let fields = hcs::fields(attributes);
        let declared = fields
            .get("scene")
            .ok_or_else(|| grid::metadata_error(&tag, "the group carries no scene metadata"))?;
        let scene = declared
            .as_object()
            .ok_or_else(|| grid::metadata_error(&tag, "the scene metadata is not a json object"))?;
        let systems = metadata::coordinate_systems(&tag, declared)?;
        let transforms = scene
            .get("coordinateTransformations")
            .and_then(Value::as_array)
            .filter(|transforms| !transforms.is_empty())
            .ok_or_else(|| {
                grid::metadata_error(&tag, "the scene lists no coordinate transformation")
            })?;
        let endpoints = endpoints(&tag, group, transforms)?;
        let groups = groups_of(&endpoints);
        let images = match root.is_remote() && groups.len() > 1 {
            true => {
                use rayon::prelude::*;

                root.parallel(groups.len(), || {
                    groups
                        .par_iter()
                        .map(|member| GroupImage::open_member(&root, member, measured))
                        .collect::<Result<Vec<_>, Error>>()
                })?
            }
            false => groups
                .iter()
                .map(|member| GroupImage::open_member(&root, member, measured))
                .collect::<Result<Vec<_>, Error>>()?,
        };
        let nodes = nodes(&systems, &groups, &images);
        let matrices = crate::zarr::matrix::Source::new(&root, group);
        let mut resolved = links(&tag, transforms, &endpoints, &nodes, &matrices)?;
        resolved.extend(graph::member_links(&tag, &nodes, &groups, &images)?);
        let reference = reference(&images)?;
        let display = display(&systems, &nodes, &groups, &images, reference)?;
        for (index, node) in nodes.iter().enumerate() {
            if node.path.is_empty() && graph::route(&resolved, &nodes, index, display).is_none() {
                return Err(grid::metadata_error(
                    &tag,
                    format!(
                        "the coordinate system `{}` of the scene is not connected to the scene",
                        node.name
                    ),
                ));
            }
        }
        let mut sources = Vec::with_capacity(groups.len());
        for (index, image) in images.iter().enumerate() {
            sources.push(intrinsic(&nodes, &groups[index], image)?);
        }
        let reported_transforms = transforms
            .iter()
            .zip(endpoints.chunks(2))
            .map(|(transform, pair)| {
                ReportTransform::new(
                    pair[0].path.clone(),
                    pair[0].name.clone(),
                    pair[1].path.clone(),
                    pair[1].name.clone(),
                    steps(transform),
                )
            })
            .collect::<Vec<_>>();
        let reported_members = groups
            .iter()
            .enumerate()
            .map(|(index, group)| {
                let source = sources[index];
                let connected = graph::route(&resolved, &nodes, source, display).is_some();
                ReportMember::new(group.clone(), nodes[source].name.clone(), connected)
            })
            .collect::<Vec<_>>();
        let info = SceneInfo::new(systems.clone(), reported_transforms, reported_members);
        let mut members = Vec::with_capacity(groups.len());
        for (index, image) in images.into_iter().enumerate() {
            let source = sources[index];
            let route = graph::route(&resolved, &nodes, source, display).ok_or_else(|| {
                grid::metadata_error(
                    &tag,
                    format!(
                        "the coordinate system `{}` of `{}` is not connected to the scene",
                        nodes[source].name, groups[index]
                    ),
                )
            })?;
            let placement = spatial(&tag, &nodes[display], &nodes[source], &route)?;
            members.push(Member::new(&tag, groups[index].clone(), image, placement)?);
        }
        let stored = members
            .iter()
            .map(|member| member.geometry.len())
            .min()
            .expect("a scene holds at least one member");
        let grid = grid(&tag, &members, reference, stored)?;
        for member in &mut members {
            member.index(&tag, &grid.levels, grid.shift)?;
        }
        let channels = channels(&tag, &members)?;
        let frames = frames(&tag, &members)?;
        let interval = interval(&tag, &members)?;
        let calibration = calibration(&tag, &members, reference)?;
        let name = root.name_at(group);
        let orientations = members
            .first()
            .map(|member| member.image.pyramid().orientations())
            .unwrap_or([None; 3]);
        let pyramid = Pyramid::placed(
            grid.levels.clone(),
            stored,
            channels,
            frames,
            interval,
            grid.placement,
            calibration,
        )
        .with_orientations(orientations);
        Ok(Self {
            root,
            group: group.to_string(),
            name,
            members,
            levels: grid.levels,
            pyramid,
            systems,
            transforms: transforms.len(),
            info,
        })
    }

    pub(crate) fn systems(&self) -> &[metadata::System] {
        &self.systems
    }

    pub(crate) fn transforms(&self) -> usize {
        self.transforms
    }

    pub(crate) fn info(&self) -> &SceneInfo {
        &self.info
    }

    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    pub(crate) fn pyramid(&self) -> &Pyramid {
        &self.pyramid
    }

    pub(crate) fn warp(&self) -> &grana_warp::Warp {
        static IDENTITY: grana_warp::Warp = grana_warp::Warp::IDENTITY;
        &IDENTITY
    }

    pub(crate) fn decode(&self) -> crate::zarr::tile::Decode {
        self.members
            .iter()
            .fold(crate::zarr::tile::Decode::default(), |held, member| {
                held.merged(member.image.decode())
            })
    }

    pub(crate) fn transfer(&self) -> Option<std::sync::Arc<grana_net::Transfer>> {
        self.root.transfer()
    }

    pub(crate) fn identity(&self) -> Option<u64> {
        let mut hash = witness::START;
        hash = witness::mix(hash, self.group.as_bytes());
        hash = witness::mix(hash, &(self.levels.len() as u64).to_le_bytes());
        for member in &self.members {
            hash = witness::mix(hash, member.group.as_bytes());
            hash = witness::mix(hash, &member.image.identity()?.to_le_bytes());
            hash = witness::mix(hash, &member.frames.to_le_bytes());
            for level in &member.placements {
                for column in level.linear {
                    for value in column {
                        hash = witness::mix(hash, &value.to_bits().to_le_bytes());
                    }
                }
                for value in level.offset {
                    hash = witness::mix(hash, &value.to_bits().to_le_bytes());
                }
            }
        }
        Some(hash)
    }

    pub(crate) fn stamps(
        &self,
        level: usize,
        time: u32,
        channel: usize,
        x: Range<u32>,
        y: Range<u32>,
        z: Range<u32>,
    ) -> Result<Option<u64>, Error> {
        let mut hash = witness::START;
        hash = witness::mix(hash, &(level as u64).to_le_bytes());
        hash = witness::mix(hash, &u64::from(time).to_le_bytes());
        hash = witness::mix(hash, &(channel as u64).to_le_bytes());
        for member in &self.members {
            let stamp = match member.coverage(level, &[x.clone(), y.clone(), z.clone()]) {
                Some(ranges) => member.image.stamps(
                    level,
                    member.time(time),
                    channel,
                    ranges[0].clone(),
                    ranges[1].clone(),
                    ranges[2].clone(),
                )?,
                None => Some(witness::START),
            };
            let Some(stamp) = stamp else {
                return Ok(None);
            };
            hash = witness::mix(hash, &stamp.to_le_bytes());
        }
        Ok(Some(hash))
    }

    pub(crate) fn read_region(
        &self,
        time: u32,
        level: usize,
        channel: usize,
        x: Range<u32>,
        y: Range<u32>,
        z: Range<u32>,
    ) -> Result<VoxelData, Error> {
        let origin = self.root.tag(&self.group);
        let Some(geometry) = self.levels.get(level) else {
            return Err(Error::Region {
                array: origin,
                detail: "the requested resolution level does not exist".to_string(),
            });
        };
        let extent = geometry.extent();
        if time >= self.pyramid.frame_count() {
            return Err(Error::Region {
                array: origin,
                detail: "the requested frame does not exist".to_string(),
            });
        }
        if channel >= self.pyramid.channel_count() {
            return Err(Error::Region {
                array: origin,
                detail: format!(
                    "the channel {channel} lies outside the {} available channels",
                    self.pyramid.channel_count()
                ),
            });
        }
        if x.start >= x.end
            || x.end > extent.x()
            || y.start >= y.end
            || y.end > extent.y()
            || z.start >= z.end
            || z.end > extent.z()
        {
            return Err(Error::Region {
                array: origin,
                detail: "the region lies outside the array extent".to_string(),
            });
        }
        let info = &self.pyramid.channels()[channel];
        let count = [&x, &y, &z]
            .iter()
            .map(|range| (range.end - range.start) as usize)
            .product();
        let mut output = VoxelData::filled(info.fill(), count);
        let ranges = [x, y, z];
        for member in &self.members {
            member.paint(&mut output, &ranges, level, time, channel)?;
        }
        Ok(output)
    }
}
