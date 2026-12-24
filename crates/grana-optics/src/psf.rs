use grana_core::Spacing;

use crate::bessel;

const DEPTH_STEP: f32 = 4.0;
const KERNEL_LIMIT: u32 = 16;
const LAYER_LIMIT: u32 = 16;
const GENEROUS_HALF: [u32; 3] = [9, 9, 6];
const HALF_LIMIT: [u32; 3] = [6, 6, 4];
const QUADRATURE: usize = 512;
const ENCLOSED_ENERGY: f64 = 0.99;
const HASH_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const HASH_PRIME: u64 = 0x0000_0100_0000_01b3;

fn mix(hash: u64, value: u64) -> u64 {
    (hash ^ value).wrapping_mul(HASH_PRIME)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PsfParams {
    numerical_aperture: f32,
    wavelength: f32,
    immersion: f32,
    sample: f32,
    depth: f32,
}

impl PsfParams {
    pub fn new(
        numerical_aperture: f32,
        wavelength: f32,
        immersion: f32,
        sample: f32,
        depth: f32,
    ) -> Self {
        Self::checked(numerical_aperture, wavelength, immersion, sample, depth).expect(
            "the point spread parameters lie inside their physical ranges: a numerical aperture \
             between zero and the widest dry objective, an emission wavelength in microns \
             between 0.2 and 2.0, refractive indices above vacuum and below diamond, and an \
             emitter depth in microns between zero and 1e4",
        )
    }

    pub fn checked(
        numerical_aperture: f32,
        wavelength: f32,
        immersion: f32,
        sample: f32,
        depth: f32,
    ) -> Option<Self> {
        if numerical_aperture.is_finite()
            && numerical_aperture > 0.0
            && numerical_aperture <= 1.6
            && wavelength.is_finite()
            && (0.2..=2.0).contains(&wavelength)
            && immersion.is_finite()
            && (1.0..=2.0).contains(&immersion)
            && sample.is_finite()
            && (1.0..=2.0).contains(&sample)
            && depth.is_finite()
            && (0.0..=1.0e4).contains(&depth)
        {
            Some(Self {
                numerical_aperture,
                wavelength,
                immersion,
                sample,
                depth,
            })
        } else {
            None
        }
    }

    pub fn numerical_aperture(self) -> f32 {
        self.numerical_aperture
    }

    pub fn wavelength(self) -> f32 {
        self.wavelength
    }

    pub fn immersion(self) -> f32 {
        self.immersion
    }

    pub fn sample(self) -> f32 {
        self.sample
    }

    pub fn depth(self) -> f32 {
        self.depth
    }

    pub(crate) fn with_depth(self, depth: f32) -> Self {
        Self::new(
            self.numerical_aperture,
            self.wavelength,
            self.immersion,
            self.sample,
            depth,
        )
    }

    fn pupil(self) -> f64 {
        let aperture = f64::from(self.numerical_aperture);
        let immersion = f64::from(self.immersion) / aperture;
        let sample = f64::from(self.sample) / aperture;
        immersion.min(sample).min(1.0)
    }

    fn intensity_at(self, pupil: &Pupil, radius: f64, height: f64) -> f64 {
        let aperture = f64::from(self.numerical_aperture);
        let immersion = f64::from(self.immersion);
        let sample = f64::from(self.sample);
        let depth = f64::from(self.depth);
        let mut real = 0.0;
        let mut imaginary = 0.0;
        for index in 0..=QUADRATURE {
            let rho = index as f64 * pupil.step;
            let weight = simpson(index) * pupil.step;
            let transverse = pupil.wave * aperture * radius * rho;
            let axial = immersion * immersion - (aperture * rho).powi(2);
            let specimen = sample * sample - (aperture * rho).powi(2);
            let phase = pupil.wave
                * (depth * (specimen.max(0.0).sqrt() - sample)
                    + height * (axial.max(0.0).sqrt() - immersion));
            let amplitude = weight * rho * bessel::j0(transverse);
            real += amplitude * phase.cos();
            imaginary += amplitude * phase.sin();
        }
        real * real + imaginary * imaginary
    }
}

struct Pupil {
    wave: f64,
    step: f64,
}

impl Pupil {
    fn of(params: PsfParams) -> Self {
        let limit = params.pupil();
        Self {
            wave: 2.0 * std::f64::consts::PI / f64::from(params.wavelength),
            step: limit / QUADRATURE as f64,
        }
    }
}

fn simpson(index: usize) -> f64 {
    if index == 0 || index == QUADRATURE {
        1.0
    } else if index.is_multiple_of(2) {
        2.0
    } else {
        4.0
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Kernel {
    dims: [u32; 3],
    values: Vec<f32>,
}

impl Kernel {
    pub fn new(params: PsfParams, spacing: Spacing) -> Self {
        let sampled = samples(params, spacing, GENEROUS_HALF);
        let (radius, height) = enclosure(sampled.dims, &sampled.values, spacing);
        let half = [
            clamp_half(radius / spacing.x(), HALF_LIMIT[0]),
            clamp_half(radius / spacing.y(), HALF_LIMIT[1]),
            clamp_half(height / spacing.z(), HALF_LIMIT[2]),
        ];
        let dims = [2 * half[0] + 1, 2 * half[1] + 1, 2 * half[2] + 1];
        let center = [
            (sampled.dims[0] / 2) as f32,
            (sampled.dims[1] / 2) as f32,
            (sampled.dims[2] / 2) as f32,
        ];
        let mut mass = 0.0f64;
        let mut moment = 0.0f64;
        for z in 0..sampled.dims[2] {
            let mut slice = 0.0f64;
            for y in 0..sampled.dims[1] {
                for x in 0..sampled.dims[0] {
                    slice += f64::from(
                        sampled.values[(x + sampled.dims[0] * (y + sampled.dims[1] * z)) as usize],
                    );
                }
            }
            mass += slice;
            moment += slice * f64::from(z);
        }
        let axial_center = if mass > 0.0 {
            (moment / mass) as f32
        } else {
            center[2]
        };
        let mut values = vec![0.0f32; (dims[0] * dims[1] * dims[2]) as usize];
        for z in 0..dims[2] {
            for y in 0..dims[1] {
                for x in 0..dims[0] {
                    let at = [
                        center[0] + (x as f32 - half[0] as f32),
                        center[1] + (y as f32 - half[1] as f32),
                        axial_center + (z as f32 - half[2] as f32),
                    ];
                    values[(x + dims[0] * (y + dims[1] * z)) as usize] =
                        sample_grid(sampled.dims, &sampled.values, at);
                }
            }
        }
        Self::from_values(dims, values)
    }

    pub fn from_values(dims: [u32; 3], values: Vec<f32>) -> Self {
        assert!(
            dims.iter().all(|extent| *extent % 2 == 1),
            "a point spread function carries an odd extent on every axis"
        );
        assert_eq!(
            values.len(),
            dims[0] as usize * dims[1] as usize * dims[2] as usize,
            "a point spread function holds every voxel of its extent"
        );
        let total: f32 = values.iter().sum();
        assert!(
            values
                .iter()
                .all(|value| value.is_finite() && *value >= 0.0)
                && total.is_finite()
                && total > 0.0,
            "a point spread function carries finite non negative energy"
        );
        let values = values.into_iter().map(|value| value / total).collect();
        Self { dims, values }
    }

    pub fn resample(&self, from: Spacing, to: Spacing) -> Self {
        let source = self.dims;
        let half = [
            resampled_half(source[0], from.x(), to.x()),
            resampled_half(source[1], from.y(), to.y()),
            resampled_half(source[2], from.z(), to.z()),
        ];
        let dims = [2 * half[0] + 1, 2 * half[1] + 1, 2 * half[2] + 1];
        let centre = [
            (source[0] / 2) as f32,
            (source[1] / 2) as f32,
            (source[2] / 2) as f32,
        ];
        let scale = [to.x() / from.x(), to.y() / from.y(), to.z() / from.z()];
        let mut values = vec![0.0f32; (dims[0] * dims[1] * dims[2]) as usize];
        for z in 0..dims[2] {
            for y in 0..dims[1] {
                for x in 0..dims[0] {
                    let position = [x, y, z];
                    let at = [0, 1, 2].map(|axis| {
                        centre[axis] + (position[axis] as f32 - half[axis] as f32) * scale[axis]
                    });
                    let value = self.sample(at);
                    values[(x + dims[0] * (y + dims[1] * z)) as usize] = value;
                }
            }
        }
        Self::from_values(dims, values)
    }

    pub fn trimmed(&self, energy: f32) -> Self {
        assert!(
            energy.is_finite() && energy > 0.0 && energy <= 1.0,
            "a trimmed point spread function keeps a fraction of its energy"
        );
        let total: f32 = self.values.iter().sum();
        let half = [0, 1, 2].map(|axis| {
            let centre = self.dims[axis] / 2;
            let mut mass = 0.0f32;
            let mut half = 0;
            loop {
                for z in 0..self.dims[2] {
                    for y in 0..self.dims[1] {
                        for x in 0..self.dims[0] {
                            let offset = [x, y, z][axis].abs_diff(centre);
                            if offset == half {
                                mass += self.values
                                    [(x + self.dims[0] * (y + self.dims[1] * z)) as usize];
                            }
                        }
                    }
                }
                if mass >= total * energy || half >= centre {
                    break;
                }
                half += 1;
            }
            half.max(1)
        });
        let dims = [2 * half[0] + 1, 2 * half[1] + 1, 2 * half[2] + 1];
        let source = self.dims;
        let mut values = vec![0.0f32; (dims[0] * dims[1] * dims[2]) as usize];
        for z in 0..dims[2] {
            for y in 0..dims[1] {
                for x in 0..dims[0] {
                    let from = x + source[0] / 2 - half[0]
                        + source[0] * (y + source[1] / 2 - half[1])
                        + source[0] * source[1] * (z + source[2] / 2 - half[2]);
                    values[(x + dims[0] * (y + dims[1] * z)) as usize] = self.values[from as usize];
                }
            }
        }
        Self::from_values(dims, values)
    }

    pub fn pad(&self, dims: [u32; 3]) -> Self {
        assert!(
            (0..3).all(|axis| dims[axis] >= self.dims[axis] && dims[axis] % 2 == 1),
            "a padded point spread function grows to an odd extent"
        );
        Self::from_values(dims, self.padded(dims))
    }

    pub fn dims(&self) -> [u32; 3] {
        self.dims
    }

    pub fn values(&self) -> &[f32] {
        &self.values
    }

    pub fn voxels(&self) -> usize {
        self.values.len()
    }

    fn sample(&self, at: [f32; 3]) -> f32 {
        sample_grid(self.dims, &self.values, at)
    }

    fn padded(&self, dims: [u32; 3]) -> Vec<f32> {
        let source = self.dims;
        let offset = [0, 1, 2].map(|axis| (dims[axis] - source[axis]) / 2);
        let mut values = vec![0.0f32; (dims[0] * dims[1] * dims[2]) as usize];
        for z in 0..source[2] {
            for y in 0..source[1] {
                for x in 0..source[0] {
                    let from = (x + source[0] * (y + source[1] * z)) as usize;
                    let to = (x + offset[0] + dims[0] * (y + offset[1] + dims[1] * (z + offset[2])))
                        as usize;
                    values[to] = self.values[from];
                }
            }
        }
        values
    }
}

fn resampled_half(extent: u32, from: f32, to: f32) -> u32 {
    let half = extent / 2;
    let cells = (half as f32 * from / to).ceil().max(1.0);
    (cells as u32).min(KERNEL_LIMIT)
}

#[derive(Clone, Debug, PartialEq)]
pub struct KernelBank {
    dims: [u32; 3],
    values: Vec<f32>,
    band: u32,
    layers: u32,
}

impl KernelBank {
    pub fn single(kernel: Kernel, planes: u32) -> Self {
        assert!(planes > 0, "a kernel bank covers at least one plane");
        Self {
            dims: kernel.dims(),
            values: kernel.values().to_vec(),
            band: planes,
            layers: 1,
        }
    }

    pub fn new(params: PsfParams, spacing: Spacing, planes: u32) -> Self {
        assert!(planes > 0, "a kernel bank covers at least one plane");
        let span = (planes - 1) as f32 * spacing.z();
        let layers = (span / DEPTH_STEP).ceil().max(1.0) as u32;
        let layers = layers.min(LAYER_LIMIT).min(planes);
        let band = planes.div_ceil(layers);
        let middle = 0.5 * (planes - 1) as f32;
        let kernels = (0..layers)
            .map(|layer| {
                let start = layer * band;
                let end = ((layer + 1) * band).min(planes);
                let centre = 0.5 * (start + end - 1) as f32;
                let depth = if layers == 1 {
                    params.depth()
                } else {
                    (params.depth() + (centre - middle) * spacing.z()).max(0.0)
                };
                Kernel::new(params.with_depth(depth), spacing)
            })
            .collect::<Vec<_>>();
        let dims = kernels.iter().fold([1u32; 3], |dims, kernel| {
            [0, 1, 2].map(|axis| dims[axis].max(kernel.dims()[axis]))
        });
        let mut values =
            Vec::with_capacity((dims[0] * dims[1] * dims[2]) as usize * layers as usize);
        for kernel in &kernels {
            values.extend(kernel.padded(dims));
        }
        Self {
            dims,
            values,
            band,
            layers,
        }
    }

    pub(crate) fn from_kernels(kernels: &[Kernel], planes: u32) -> Self {
        assert!(
            !kernels.is_empty() && kernels.len() <= LAYER_LIMIT as usize,
            "a kernel bank holds one to {LAYER_LIMIT} point spread functions"
        );
        assert!(planes > 0, "a kernel bank covers at least one plane");
        let dims = kernels.iter().fold([1u32; 3], |dims, kernel| {
            [0, 1, 2].map(|axis| dims[axis].max(kernel.dims()[axis]))
        });
        let layers = kernels.len() as u32;
        let band = planes.div_ceil(layers).max(1);
        let mut values = Vec::with_capacity((dims[0] * dims[1] * dims[2]) as usize * kernels.len());
        for kernel in kernels {
            values.extend(kernel.padded(dims));
        }
        Self {
            dims,
            values,
            band,
            layers,
        }
    }

    pub fn dims(&self) -> [u32; 3] {
        self.dims
    }

    pub fn layers(&self) -> u32 {
        self.layers
    }

    pub fn band(&self) -> u32 {
        self.band
    }

    pub fn voxels(&self) -> usize {
        self.dims[0] as usize * self.dims[1] as usize * self.dims[2] as usize
    }

    pub fn taps(&self, layer: u32) -> &[f32] {
        assert!(layer < self.layers, "a kernel bank names one of its layers");
        let voxels = self.voxels();
        &self.values[layer as usize * voxels..(layer as usize + 1) * voxels]
    }

    pub fn values(&self) -> &[f32] {
        &self.values
    }

    pub fn layer(&self, first_plane: u32, plane: u32) -> u32 {
        ((first_plane + plane) / self.band).min(self.layers - 1)
    }
}

#[derive(Clone, Debug)]
pub struct MeasuredPsf {
    spacing: Spacing,
    kernels: Vec<Kernel>,
    physical_spacing: bool,
    digest: u64,
}

impl PartialEq for MeasuredPsf {
    fn eq(&self, other: &Self) -> bool {
        self.digest == other.digest && self.physical_spacing == other.physical_spacing
    }
}

impl MeasuredPsf {
    pub fn new(spacing: Spacing, kernels: Vec<Kernel>) -> Self {
        Self::build(spacing, kernels, true)
    }

    pub fn on_voxel_grid(kernels: Vec<Kernel>) -> Self {
        Self::build(Spacing::new(1.0, 1.0, 1.0), kernels, false)
    }

    fn build(spacing: Spacing, kernels: Vec<Kernel>, physical_spacing: bool) -> Self {
        assert!(
            !kernels.is_empty() && kernels.len() <= LAYER_LIMIT as usize,
            "a measured point spread function holds one to {LAYER_LIMIT} depth bands"
        );
        let dims = kernels[0].dims();
        assert!(
            kernels.iter().all(|kernel| kernel.dims() == dims),
            "the depth bands of a measured point spread function share one extent"
        );
        let digest = digest(spacing, &kernels) ^ if physical_spacing { 0 } else { 0x9e37_79b9 };
        Self {
            spacing,
            kernels,
            physical_spacing,
            digest,
        }
    }

    pub fn digest(&self) -> u64 {
        self.digest
    }

    pub fn spacing(&self) -> Spacing {
        self.spacing
    }

    pub fn kernels(&self) -> &[Kernel] {
        &self.kernels
    }

    pub fn layers(&self) -> u32 {
        self.kernels.len() as u32
    }

    pub fn dims(&self) -> [u32; 3] {
        self.kernels[0].dims()
    }

    pub fn bank(&self, spacing: Spacing, planes: u32) -> KernelBank {
        let kernels = if !self.physical_spacing || spacing == self.spacing {
            self.kernels.clone()
        } else {
            self.kernels
                .iter()
                .map(|kernel| kernel.resample(self.spacing, spacing))
                .collect::<Vec<_>>()
        };
        KernelBank::from_kernels(&kernels, planes)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Psf {
    Theoretical(PsfParams),
    Measured(MeasuredPsf),
}

impl Psf {
    pub fn theoretical(params: PsfParams) -> Self {
        Self::Theoretical(params)
    }

    pub fn measured(psf: MeasuredPsf) -> Self {
        Self::Measured(psf)
    }

    pub fn params(&self) -> Option<PsfParams> {
        match self {
            Self::Theoretical(params) => Some(*params),
            Self::Measured(_) => None,
        }
    }

    pub fn bank(&self, spacing: Spacing, planes: u32) -> KernelBank {
        match self {
            Self::Theoretical(params) => KernelBank::new(*params, spacing, planes),
            Self::Measured(psf) => psf.bank(spacing, planes),
        }
    }

    pub fn digest(&self) -> u64 {
        match self {
            Self::Theoretical(params) => params_digest(*params),
            Self::Measured(psf) => psf.digest(),
        }
    }
}

fn params_digest(params: PsfParams) -> u64 {
    let mut hash = HASH_OFFSET;
    for value in [
        params.numerical_aperture(),
        params.wavelength(),
        params.immersion(),
        params.sample(),
        params.depth(),
    ] {
        hash = mix(hash, u64::from(value.to_bits()));
    }
    hash
}

fn digest(spacing: Spacing, kernels: &[Kernel]) -> u64 {
    let mut hash = HASH_OFFSET;
    for value in [spacing.x(), spacing.y(), spacing.z()] {
        hash = mix(hash, u64::from(value.to_bits()));
    }
    hash = mix(hash, kernels.len() as u64);
    for kernel in kernels {
        for value in kernel.dims() {
            hash = mix(hash, u64::from(value));
        }
        hash = mix(hash, kernel.values().len() as u64);
        for value in kernel.values() {
            hash = mix(hash, u64::from(value.to_bits()));
        }
    }
    hash
}

struct Sampled {
    dims: [u32; 3],
    values: Vec<f32>,
}

fn samples(params: PsfParams, spacing: Spacing, half: [u32; 3]) -> Sampled {
    let dims = [2 * half[0] + 1, 2 * half[1] + 1, 2 * half[2] + 1];
    let mut values = vec![0.0f32; (dims[0] * dims[1] * dims[2]) as usize];
    let pupil = Pupil::of(params);
    for z in 0..dims[2] {
        let height = f64::from(z as f32 - half[2] as f32) * f64::from(spacing.z());
        let mut known: Vec<(f64, f64)> = Vec::new();
        for y in 0..dims[1] {
            let offset = f64::from(y as f32 - half[1] as f32) * f64::from(spacing.y());
            for x in 0..dims[0] {
                let lateral = f64::from(x as f32 - half[0] as f32) * f64::from(spacing.x());
                let radius = lateral.hypot(offset);
                let intensity = match known.iter().find(|(seen, _)| *seen == radius) {
                    Some((_, value)) => *value,
                    None => {
                        let value = params.intensity_at(&pupil, radius, height);
                        known.push((radius, value));
                        value
                    }
                };
                values[(x + dims[0] * (y + dims[1] * z)) as usize] = intensity as f32;
            }
        }
    }
    Sampled { dims, values }
}

fn sample_grid(dims: [u32; 3], values: &[f32], at: [f32; 3]) -> f32 {
    let low = [0, 1, 2].map(|axis| at[axis].floor() as i64);
    let weight = [0, 1, 2].map(|axis| at[axis] - at[axis].floor());
    let mut total = 0.0f32;
    for z in 0..2 {
        for y in 0..2 {
            for x in 0..2 {
                let corner = [low[0] + x, low[1] + y, low[2] + z];
                if corner
                    .iter()
                    .enumerate()
                    .any(|(axis, value)| *value < 0 || *value >= i64::from(dims[axis]))
                {
                    continue;
                }
                let corner_weight = [
                    if x == 0 { 1.0 - weight[0] } else { weight[0] },
                    if y == 0 { 1.0 - weight[1] } else { weight[1] },
                    if z == 0 { 1.0 - weight[2] } else { weight[2] },
                ];
                let index = (corner[0]
                    + i64::from(dims[0]) * (corner[1] + i64::from(dims[1]) * corner[2]))
                    as usize;
                total += values[index] * corner_weight.iter().product::<f32>();
            }
        }
    }
    total
}

fn enclosure(dims: [u32; 3], values: &[f32], spacing: Spacing) -> (f32, f32) {
    let [width, height, depth] = dims;
    let mut lateral = Vec::with_capacity(values.len());
    let mut axial = Vec::with_capacity(depth as usize);
    let mut total = 0.0f64;
    for z in 0..depth {
        let mut slice = 0.0f64;
        for y in 0..height {
            for x in 0..width {
                let value = f64::from(values[(x + width * (y + height * z)) as usize]);
                let dx = (x as f32 - (width / 2) as f32) * spacing.x();
                let dy = (y as f32 - (height / 2) as f32) * spacing.y();
                lateral.push((f64::from(dx.abs().max(dy.abs())), value));
                slice += value;
            }
        }
        let dz = (z as f32 - (depth / 2) as f32) * spacing.z();
        axial.push((f64::from(dz.abs()), slice));
        total += slice;
    }
    (quantile(lateral, total), quantile(axial, total))
}

fn quantile(mut bins: Vec<(f64, f64)>, total: f64) -> f32 {
    if total <= 0.0 {
        return 0.0;
    }
    bins.sort_by(|left, right| left.0.total_cmp(&right.0));
    let mut enclosed = 0.0;
    for (distance, weight) in bins {
        enclosed += weight;
        if enclosed >= total * ENCLOSED_ENERGY {
            return distance as f32;
        }
    }
    0.0
}

fn clamp_half(half: f32, limit: u32) -> u32 {
    assert!(half.is_finite(), "a kernel half extent is finite");
    half.ceil().max(1.0).min(limit as f32) as u32
}
