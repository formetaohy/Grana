use grana_base::codec::Encoder;
use grana_core::Region;
use grana_localization::{
    ClusterSpec, Frc, GroupStat, Groups, LocalizationDepth, LocalizationFilter,
    LocalizationGeometry, LocalizationImage, LocalizationReport, LocalizationReportParts,
    LocalizationSpec, LocalizationStack, NeNa,
};

use crate::codec::{Decode, Encode, Reader};
use crate::project::LocalizationRecord;

const FAULT_VALUE: &str = "the project data carries a value outside its domain";
const LAYER_LIMIT: usize = 1024;
const FLOAT_LIMIT: usize = 1 << 20;

impl Encode for LocalizationRecord {
    fn encode(&self, writer: &mut Encoder<'_>) {
        writer.u64(self.set());
        writer.u32(self.layer());
        encode_report(self.report(), writer);
    }
}

impl Decode for LocalizationRecord {
    fn decode(reader: &mut Reader<'_>) -> Result<Self, &'static str> {
        let set = reader.u64()?;
        let layer = reader.u32()?;
        let report = decode_report(reader)?;
        if layer >= report.stack().count() as u32 {
            return Err(FAULT_VALUE);
        }
        Ok(Self::new(set, layer, report))
    }
}

fn encode_report(report: &LocalizationReport, writer: &mut Encoder<'_>) {
    let spec = report.spec();
    writer.u32(spec.frames()[0]);
    writer.u32(spec.frames()[1]);
    writer.f32(spec.pixel());
    writer.f32(spec.blur());
    writer.f32(spec.depth());
    let filter = report.filter();
    writer.f32(filter.photons());
    writer.f32(filter.precision());
    report.region().encode(writer);
    writer.f32(report.pixel());
    for value in report.origin() {
        writer.f32(value);
    }
    for value in report.extent() {
        writer.f32(value);
    }
    writer.u64(report.localizations());
    writer.f32(report.density());
    encode_geometry(report.geometry(), writer);
    match report.nena() {
        Some(nena) => {
            writer.bool(true);
            encode_floats(nena.bins(), writer);
            encode_floats(nena.counts(), writer);
            encode_floats(nena.fit(), writer);
            writer.f32(nena.precision());
        }
        None => writer.bool(false),
    }
    let frc = report.frc();
    match frc.resolution() {
        Some(resolution) => {
            writer.bool(true);
            writer.f32(resolution);
        }
        None => writer.bool(false),
    }
    writer.bool(frc.scoped());
    encode_floats(frc.frequencies(), writer);
    encode_floats(frc.curve(), writer);
    encode_floats(frc.smooth(), writer);
    let groups = report.groups();
    writer.count(groups.total());
    writer.count(groups.stats().len());
    for stat in groups.stats() {
        match stat.group() {
            Some(group) => {
                writer.bool(true);
                writer.u32(group);
            }
            None => writer.bool(false),
        }
        writer.u64(stat.localizations());
        writer.f32(stat.precision());
        writer.f32(stat.photons());
        for value in stat.tint() {
            writer.f32(value);
        }
    }
    let suggested = report.suggested_clusters();
    writer.f32(suggested.radius());
    writer.u32(suggested.dark());
    writer.u32(suggested.minimum());
    let stack = report.stack();
    encode_geometry(stack.geometry(), writer);
    let depth = stack.depth();
    writer.f32(depth.origin());
    writer.f32(depth.step());
    writer.u32(depth.layers());
    writer.count(stack.count());
    for layer in stack.layers() {
        writer.blob(layer.pixels());
    }
}

fn decode_report(reader: &mut Reader<'_>) -> Result<LocalizationReport, &'static str> {
    let frames = [reader.u32()?, reader.u32()?];
    let spec_pixel = finite(reader.f32()?)?;
    let blur = finite(reader.f32()?)?;
    let depth = finite(reader.f32()?)?;
    let photons = finite(reader.f32()?)?;
    let precision = finite(reader.f32()?)?;
    if frames[0] > frames[1]
        || spec_pixel <= 0.0
        || blur < 0.0
        || !(0.0..=LocalizationSpec::DEPTH_MAXIMUM).contains(&depth)
        || !(0.0..=LocalizationFilter::PHOTONS_MAXIMUM).contains(&photons)
        || !(0.0..=LocalizationFilter::PRECISION_MAXIMUM).contains(&precision)
    {
        return Err(FAULT_VALUE);
    }
    let filter = LocalizationFilter::new(photons, precision);
    let spec = LocalizationSpec::new(frames, spec_pixel, blur)
        .at_depth(depth)
        .at_filter(filter);
    let region = Option::<Region>::decode(reader)?;
    let pixel = finite(reader.f32()?)?;
    let origin = [reader.f32()?, reader.f32()?];
    let extent = [reader.f32()?, reader.f32()?];
    let localizations = reader.u64()?;
    let density = reader.f32()?;
    let geometry = decode_geometry(reader)?;
    let nena = match reader.bool()? {
        true => {
            let bins = decode_floats(reader)?;
            let counts = decode_floats(reader)?;
            let fit = decode_floats(reader)?;
            let precision = finite(reader.f32()?)?;
            Some(NeNa::checked(bins, counts, fit, precision).ok_or(FAULT_VALUE)?)
        }
        false => None,
    };
    let resolution = match reader.bool()? {
        true => Some(finite(reader.f32()?)?),
        false => None,
    };
    let scoped = reader.bool()?;
    let frequencies = decode_floats(reader)?;
    let curve = decode_floats(reader)?;
    let smooth = decode_floats(reader)?;
    let frc = Frc::checked(frequencies, curve, smooth, resolution, scoped).ok_or(FAULT_VALUE)?;
    let total = reader.count(1)?;
    let count = reader.count(1)?;
    if count > Groups::MAXIMUM {
        return Err(FAULT_VALUE);
    }
    let mut stats = Vec::with_capacity(count);
    for _ in 0..count {
        let group = match reader.bool()? {
            true => Some(reader.u32()?),
            false => None,
        };
        let localizations = reader.u64()?;
        let precision = finite(reader.f32()?)?;
        let photons = finite(reader.f32()?)?;
        let tint = [
            finite(reader.f32()?)?,
            finite(reader.f32()?)?,
            finite(reader.f32()?)?,
        ];
        stats.push(
            GroupStat::checked(group, localizations, precision, photons, tint)
                .ok_or(FAULT_VALUE)?,
        );
    }
    let groups = Groups::checked(stats, total).ok_or(FAULT_VALUE)?;
    let radius = finite(reader.f32()?)?;
    let dark = reader.u32()?;
    let minimum = reader.u32()?;
    if radius <= 0.0 || minimum == 0 {
        return Err(FAULT_VALUE);
    }
    let suggested = ClusterSpec::new(radius, dark, minimum);
    let stack = decode_stack(reader)?;
    LocalizationReport::restore(LocalizationReportParts {
        spec,
        filter,
        region,
        pixel,
        origin,
        extent,
        localizations,
        geometry,
        density,
        nena,
        frc,
        groups,
        suggested,
        stack,
    })
    .ok_or(FAULT_VALUE)
}

fn encode_geometry(geometry: LocalizationGeometry, writer: &mut Encoder<'_>) {
    for value in geometry.origin() {
        writer.f32(value);
    }
    writer.f32(geometry.pixel());
    for value in geometry.size() {
        writer.u32(value);
    }
    writer.f32(geometry.blur());
    writer.u32(geometry.border());
}

fn decode_geometry(reader: &mut Reader<'_>) -> Result<LocalizationGeometry, &'static str> {
    let origin = [reader.f32()?, reader.f32()?];
    let pixel = reader.f32()?;
    let size = [reader.u32()?, reader.u32()?];
    let blur = reader.f32()?;
    let border = reader.u32()?;
    LocalizationGeometry::checked(origin, pixel, size, blur, border).ok_or(FAULT_VALUE)
}

fn decode_stack(reader: &mut Reader<'_>) -> Result<LocalizationStack, &'static str> {
    let geometry = decode_geometry(reader)?;
    let origin = finite(reader.f32()?)?;
    let step = finite(reader.f32()?)?;
    let layers = reader.u32()?;
    let depth = LocalizationDepth::checked(origin, step, layers).ok_or(FAULT_VALUE)?;
    let count = reader.count(1)?;
    if count == 0 || count != depth.layers() as usize || count > LAYER_LIMIT {
        return Err(FAULT_VALUE);
    }
    let size = geometry.size();
    if size[0] > LocalizationStack::MAXIMUM_SIDE || size[1] > LocalizationStack::MAXIMUM_SIDE {
        return Err(FAULT_VALUE);
    }
    let bytes = u64::from(size[0])
        .checked_mul(u64::from(size[1]))
        .and_then(|value| value.checked_mul(4))
        .ok_or(FAULT_VALUE)?;
    let total = bytes.checked_mul(count as u64).ok_or(FAULT_VALUE)?;
    if total > LocalizationStack::BYTE_LIMIT {
        return Err(FAULT_VALUE);
    }
    let expected = usize::try_from(bytes).map_err(|_| FAULT_VALUE)?;
    let mut images = Vec::with_capacity(count);
    for _ in 0..count {
        let length = reader.blob_length()?;
        if length != expected {
            return Err(FAULT_VALUE);
        }
        let mut pixels = vec![0u8; length];
        let mut sink: &mut [u8] = &mut pixels;
        reader.blob_body(&mut sink, length)?;
        images.push(LocalizationImage::checked(size, pixels).ok_or(FAULT_VALUE)?);
    }
    LocalizationStack::checked(geometry, depth, images).ok_or(FAULT_VALUE)
}

fn encode_floats(values: &[f32], writer: &mut Encoder<'_>) {
    writer.count(values.len());
    for value in values {
        writer.f32(*value);
    }
}

fn decode_floats(reader: &mut Reader<'_>) -> Result<Vec<f32>, &'static str> {
    let count = reader.count(4)?;
    if count > FLOAT_LIMIT {
        return Err(FAULT_VALUE);
    }
    let mut values = Vec::with_capacity(count);
    for _ in 0..count {
        values.push(finite(reader.f32()?)?);
    }
    Ok(values)
}

fn finite(value: f32) -> Result<f32, &'static str> {
    value.is_finite().then_some(value).ok_or(FAULT_VALUE)
}

#[cfg(test)]
mod tests {
    use grana_base::codec::Encoder;
    use grana_base::sync::Cancel;
    use grana_localization::{
        ClusterSpec, Frc, Groups, LocalizationDepth, LocalizationGeometry, LocalizationImage,
        LocalizationReport, LocalizationReportParts, LocalizationSpec, LocalizationStack,
    };
    use grana_store::SpillStore;

    use super::*;

    fn report() -> LocalizationReport {
        let spec = LocalizationSpec::cover(2);
        let geometry = LocalizationGeometry::checked([0.0, 0.0], 0.01, [3, 3], 0.0, 1).unwrap();
        let depth = LocalizationDepth::projection(0.0);
        let image = LocalizationImage::checked([3, 3], vec![255; 36]).unwrap();
        let stack = LocalizationStack::checked(geometry, depth, vec![image]).unwrap();
        LocalizationReport::restore(LocalizationReportParts {
            spec,
            filter: spec.filter(),
            region: None,
            pixel: 10.0,
            origin: [0.0, 0.0],
            extent: [0.3, 0.3],
            localizations: 4,
            geometry,
            density: 2.0,
            nena: None,
            frc: Frc::checked(vec![0.5], vec![0.8], vec![0.7], Some(0.2), false).unwrap(),
            groups: Groups::checked(Vec::new(), 0).unwrap(),
            suggested: ClusterSpec::default(),
            stack,
        })
        .unwrap()
    }

    #[test]
    fn localization_record_round_trips_through_the_project_codec() {
        let record = LocalizationRecord::new(7, 0, report());
        let mut bytes = Vec::new();
        record.encode(&mut Encoder::memory(&mut bytes));
        let store = SpillStore::memory();
        let cancel = Cancel::new();
        let mut source: &[u8] = &bytes;
        let mut progress = |_| {};
        let mut reader = Reader::new(&mut source, bytes.len(), store, &cancel, &mut progress);
        let decoded = LocalizationRecord::decode(&mut reader).unwrap();
        assert_eq!(decoded, record);
    }
}
