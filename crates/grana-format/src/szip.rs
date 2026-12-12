// Copyright 2024 Mathis Rosenhauer, Moritz Hanke, Joerg Behrens, Luis Kornblueh
// All rights reserved.
//
// Redistribution and use in source and binary forms, with or without
// modification, are permitted provided that the following conditions
// are met:
//
// 1. Redistributions of source code must retain the above copyright
//    notice, this list of conditions and the following disclaimer.
// 2. Redistributions in binary form must reproduce the above
//    copyright notice, this list of conditions and the following
//    disclaimer in the documentation and/or other materials provided
//    with the distribution.
//
// THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS
// "AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT
// LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS
// FOR A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE
// COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT,
// INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES
// (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
// SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION)
// HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT,
// STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE)
// ARISING IN ANY WAY OUT OF THE USE OF THIS SOFTWARE, EVEN IF ADVISED
// OF THE POSSIBILITY OF SUCH DAMAGE.

const SZ_MSB_OPTION_MASK: u32 = 16;
const SZ_NN_OPTION_MASK: u32 = 32;

const AEC_DATA_MSB: u32 = 4;
const AEC_DATA_PREPROCESS: u32 = 8;

const ROS_DEC: u32 = 5;
const SE_TABLE_SIZE: usize = 90;

const MAX_PIXELS_PER_BLOCK: u32 = 32;
const MAX_PIXELS_PER_SCANLINE: u32 = 4096;

fn convert_options(options_mask: u32) -> u32 {
    let mut flags = 0;
    if options_mask & SZ_MSB_OPTION_MASK != 0 {
        flags |= AEC_DATA_MSB;
    }
    if options_mask & SZ_NN_OPTION_MASK != 0 {
        flags |= AEC_DATA_PREPROCESS;
    }
    flags
}

fn bits_to_bytes(bits: u32) -> usize {
    if bits > 16 {
        4
    } else if bits > 8 {
        2
    } else {
        1
    }
}

struct Parameters {
    options_mask: u32,
    pixels_per_block: u32,
    bits_per_pixel: u32,
    pixels_per_scanline: u32,
}

fn parameters(client_data: &[u32]) -> Result<Parameters, String> {
    if client_data.len() != 4 {
        return Err(format!(
            "the SZIP filter carries {} parameters instead of 4",
            client_data.len()
        ));
    }
    let [
        options_mask,
        pixels_per_block,
        bits_per_pixel,
        pixels_per_scanline,
    ] = [
        client_data[0],
        client_data[1],
        client_data[2],
        client_data[3],
    ];
    if pixels_per_block == 0 || pixels_per_block & 1 != 0 {
        return Err(format!(
            "the SZIP pixels per block {pixels_per_block} is not a positive even value"
        ));
    }
    if pixels_per_block > MAX_PIXELS_PER_BLOCK {
        return Err(format!(
            "the SZIP pixels per block {pixels_per_block} exceeds the limit of {MAX_PIXELS_PER_BLOCK}"
        ));
    }
    if bits_per_pixel == 0 || (bits_per_pixel > 32 && bits_per_pixel != 64) {
        return Err(format!(
            "the SZIP bits per pixel {bits_per_pixel} is outside 1..=32 and 64"
        ));
    }
    if pixels_per_scanline == 0 {
        return Err("the SZIP pixels per scanline is zero".to_string());
    }
    if pixels_per_scanline > MAX_PIXELS_PER_SCANLINE {
        return Err(format!(
            "the SZIP pixels per scanline {pixels_per_scanline} exceeds the limit of {MAX_PIXELS_PER_SCANLINE}"
        ));
    }
    Ok(Parameters {
        options_mask,
        pixels_per_block,
        bits_per_pixel,
        pixels_per_scanline,
    })
}

pub(crate) fn decode(input: &[u8], client_data: &[u32], limit: usize) -> Result<Vec<u8>, String> {
    let parameters = parameters(client_data)?;
    if input.len() < 4 {
        return Err("the SZIP chunk is too short for its length header".to_string());
    }
    let declared = u32::from_le_bytes(input[0..4].try_into().expect("four header bytes")) as usize;
    if declared > limit {
        return Err(format!(
            "the SZIP chunk declares {declared} decoded bytes past the {limit}-byte chunk"
        ));
    }
    if declared == 0 {
        return Ok(Vec::new());
    }
    let bitstream = &input[4..];

    let flags = convert_options(parameters.options_mask);
    let block_size = parameters.pixels_per_block;
    let rsi = parameters.pixels_per_scanline.div_ceil(block_size);
    let deinterleave = parameters.bits_per_pixel == 32 || parameters.bits_per_pixel == 64;
    let bits_per_sample = if deinterleave {
        8
    } else {
        parameters.bits_per_pixel
    };
    let pixel_size = bits_to_bytes(bits_per_sample);
    let scanlines = (declared / pixel_size).div_ceil(parameters.pixels_per_scanline as usize);
    let padded_line = rsi as usize * block_size as usize * pixel_size;
    let decode_bytes = padded_line
        .checked_mul(scanlines)
        .ok_or_else(|| "the SZIP padded output overflows".to_string())?;

    let decoder = Decoder::new(bits_per_sample, block_size, rsi, flags);
    let samples = decoder.decode(bitstream, decode_bytes / pixel_size)?;
    let mut bytes = write_samples(&samples, bits_per_sample, flags, decode_bytes);

    let line_size = parameters.pixels_per_scanline as usize * pixel_size;
    let padding_size = padded_line - line_size;
    remove_padding(&mut bytes, line_size, padding_size);
    bytes.truncate(declared);

    if deinterleave {
        Ok(deinterleave_buffer(
            &bytes,
            (parameters.bits_per_pixel / 8) as usize,
        ))
    } else {
        Ok(bytes)
    }
}

fn deinterleave_buffer(src: &[u8], wordsize: usize) -> Vec<u8> {
    let count = src.len() / wordsize;
    let mut dest = vec![0u8; src.len()];
    for element in 0..count {
        for byte in 0..wordsize {
            dest[element * wordsize + byte] = src[byte * count + element];
        }
    }
    dest
}

fn remove_padding(buf: &mut Vec<u8>, line_size: usize, padding_size: usize) {
    let padded = line_size + padding_size;
    if padding_size == 0 {
        return;
    }
    let mut dst = line_size;
    let mut src_off = padded;
    while src_off < buf.len() {
        let copy_len = line_size.min(buf.len() - src_off);
        buf.copy_within(src_off..src_off + copy_len, dst);
        dst += copy_len;
        src_off += padded;
    }
    buf.truncate(dst);
}

fn id_len(bits_per_sample: u32) -> u32 {
    if bits_per_sample > 16 {
        5
    } else if bits_per_sample > 8 {
        4
    } else {
        3
    }
}

struct StreamEnd;

struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
    acc: u64,
    bitp: i32,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            acc: 0,
            bitp: 0,
        }
    }

    fn fill(&mut self) {
        while self.bitp <= 56 && self.pos < self.data.len() {
            self.acc = (self.acc << 8) | u64::from(self.data[self.pos]);
            self.pos += 1;
            self.bitp += 8;
        }
    }

    fn get_bits(&mut self, n: i32) -> Result<u32, StreamEnd> {
        while self.bitp < n {
            if self.pos >= self.data.len() {
                return Err(StreamEnd);
            }
            self.acc = (self.acc << 8) | u64::from(self.data[self.pos]);
            self.pos += 1;
            self.bitp += 8;
        }
        self.bitp -= n;
        Ok(((self.acc >> self.bitp) & ((1u64 << n) - 1)) as u32)
    }

    fn get_fs(&mut self) -> Result<u32, StreamEnd> {
        let mut fs = 0u32;
        if self.bitp > 0 {
            self.acc &= (1u64 << self.bitp) - 1;
        } else {
            self.acc = 0;
        }
        while self.acc == 0 {
            fs += self.bitp as u32;
            self.acc = 0;
            self.bitp = 0;
            let to_read = 7usize.min(self.data.len() - self.pos);
            if to_read == 0 {
                return Err(StreamEnd);
            }
            for _ in 0..to_read {
                self.acc = (self.acc << 8) | u64::from(self.data[self.pos]);
                self.pos += 1;
                self.bitp += 8;
            }
        }
        let highest = 63 - self.acc.leading_zeros() as i32;
        fs += (self.bitp - highest - 1) as u32;
        self.bitp = highest;
        Ok(fs)
    }
}

enum BlockError {
    StreamEnd,
    Corrupt(String),
}

impl From<StreamEnd> for BlockError {
    fn from(StreamEnd: StreamEnd) -> Self {
        BlockError::StreamEnd
    }
}

fn se_table() -> [i32; 2 * (SE_TABLE_SIZE + 1)] {
    let mut table = [0i32; 2 * (SE_TABLE_SIZE + 1)];
    let mut k = 0usize;
    for i in 0..13i32 {
        let ms = k as i32;
        for _ in 0..=i {
            if k <= SE_TABLE_SIZE {
                table[2 * k] = i;
                table[2 * k + 1] = ms;
            }
            k += 1;
        }
    }
    table
}

fn postprocess(rsi_buf: &[u32], xmax: u32) -> Vec<u32> {
    let mut out = Vec::with_capacity(rsi_buf.len());
    let Some((&first, rest)) = rsi_buf.split_first() else {
        return out;
    };
    out.push(first);
    let med = xmax / 2 + 1;
    let mut data = first;
    for &d in rest {
        let half_d = (d >> 1) + (d & 1);
        let mask = if data >= med { xmax } else { 0 };
        if half_d <= (mask ^ data) {
            data = data.wrapping_add((d >> 1) ^ (!(d & 1).wrapping_sub(1)));
        } else {
            data = mask ^ d;
        }
        out.push(data);
    }
    out
}

struct Decoder {
    bits_per_sample: u32,
    block_size: u32,
    rsi: u32,
    flags: u32,
    id_len: u32,
    xmax: u32,
}

impl Decoder {
    fn new(bits_per_sample: u32, block_size: u32, rsi: u32, flags: u32) -> Self {
        let xmax = u32::try_from((1u64 << bits_per_sample) - 1).unwrap_or(u32::MAX);
        Self {
            bits_per_sample,
            block_size,
            rsi,
            flags,
            id_len: id_len(bits_per_sample),
            xmax,
        }
    }

    fn decode(&self, compressed: &[u8], output_samples: usize) -> Result<Vec<u32>, String> {
        let mut reader = BitReader::new(compressed);
        reader.fill();
        let table = se_table();
        let rsi_samples = (self.rsi * self.block_size) as usize;
        let preprocess = self.flags & AEC_DATA_PREPROCESS != 0;
        let mut all_output: Vec<u32> = Vec::new();
        all_output.try_reserve_exact(output_samples).map_err(|_| {
            format!("the SZIP stream cannot reserve {output_samples} declared samples")
        })?;
        while all_output.len() < output_samples {
            let mut rsi_buf: Vec<u32> = Vec::with_capacity(rsi_samples);
            let mut first_block_in_rsi = true;
            while rsi_buf.len() < rsi_samples {
                let has_ref = preprocess && first_block_in_rsi;
                let block_start = rsi_buf.len();
                match self.decode_block(&mut reader, &mut rsi_buf, has_ref, &table) {
                    Ok(()) => first_block_in_rsi = false,
                    Err(BlockError::Corrupt(message)) => return Err(message),
                    Err(BlockError::StreamEnd) => {
                        rsi_buf.truncate(block_start);
                        if all_output.len() + rsi_buf.len() >= output_samples {
                            break;
                        }
                        return Err(format!(
                            "the SZIP stream ends after {} of {output_samples} samples",
                            all_output.len() + rsi_buf.len()
                        ));
                    }
                }
            }
            if preprocess {
                all_output.extend_from_slice(&postprocess(&rsi_buf, self.xmax));
            } else {
                all_output.extend_from_slice(&rsi_buf);
            }
        }
        all_output.truncate(output_samples);
        Ok(all_output)
    }

    fn decode_block(
        &self,
        reader: &mut BitReader<'_>,
        rsi_buf: &mut Vec<u32>,
        has_ref: bool,
        table: &[i32; 2 * (SE_TABLE_SIZE + 1)],
    ) -> Result<(), BlockError> {
        let encoded_block_size = if has_ref {
            self.block_size - 1
        } else {
            self.block_size
        } as usize;
        let id = reader.get_bits(self.id_len as i32)?;
        if id == 0 {
            let sub_id = reader.get_bits(1)?;
            if sub_id == 1 {
                if has_ref {
                    rsi_buf.push(reader.get_bits(self.bits_per_sample as i32)?);
                }
                let mut index = usize::from(has_ref);
                while index < self.block_size as usize {
                    let m = reader.get_fs()?;
                    if m as usize > SE_TABLE_SIZE {
                        return Err(BlockError::Corrupt(
                            "the SZIP second extension code overflows its table".to_string(),
                        ));
                    }
                    let d1 = m as i32 - table[2 * m as usize + 1];
                    if (index & 1) == 0 {
                        rsi_buf.push((table[2 * m as usize] - d1) as u32);
                        index += 1;
                    }
                    rsi_buf.push(d1 as u32);
                    index += 1;
                }
            } else {
                if has_ref {
                    rsi_buf.push(reader.get_bits(self.bits_per_sample as i32)?);
                }
                let fs = reader.get_fs()?;
                let mut zero_blocks = fs + 1;
                if zero_blocks == ROS_DEC {
                    let done = rsi_buf.len() / self.block_size as usize;
                    let remaining = self.rsi as usize - done;
                    let boundary = 64 - (done % 64);
                    zero_blocks = remaining.min(boundary) as u32;
                } else if zero_blocks > ROS_DEC {
                    zero_blocks -= 1;
                }
                let zero_samples = (zero_blocks as usize * self.block_size as usize)
                    .saturating_sub(usize::from(has_ref))
                    .min(
                        (self.rsi as usize * self.block_size as usize)
                            .saturating_sub(rsi_buf.len()),
                    );
                rsi_buf.extend(std::iter::repeat_n(0, zero_samples));
            }
        } else if id == (1u32 << self.id_len) - 1 {
            for _ in 0..self.block_size {
                rsi_buf.push(reader.get_bits(self.bits_per_sample as i32)?);
            }
        } else {
            let k = id - 1;
            if has_ref {
                rsi_buf.push(reader.get_bits(self.bits_per_sample as i32)?);
            }
            let base = rsi_buf.len();
            for _ in 0..encoded_block_size {
                let fs = reader.get_fs()?;
                rsi_buf.push(fs << k);
            }
            if k > 0 {
                for sample in 0..encoded_block_size {
                    let bits = reader.get_bits(k as i32)?;
                    rsi_buf[base + sample] += bits;
                }
            }
        }
        Ok(())
    }
}

fn write_samples(samples: &[u32], bits_per_sample: u32, flags: u32, output_size: usize) -> Vec<u8> {
    let width = bits_to_bytes(bits_per_sample);
    let msb = flags & AEC_DATA_MSB != 0;
    let mut out = Vec::with_capacity(output_size);
    for &sample in samples {
        match width {
            1 => out.push(sample as u8),
            2 => {
                if msb {
                    out.push((sample >> 8) as u8);
                    out.push(sample as u8);
                } else {
                    out.push(sample as u8);
                    out.push((sample >> 8) as u8);
                }
            }
            4 => {
                if msb {
                    out.push((sample >> 24) as u8);
                    out.push((sample >> 16) as u8);
                    out.push((sample >> 8) as u8);
                    out.push(sample as u8);
                } else {
                    out.push(sample as u8);
                    out.push((sample >> 8) as u8);
                    out.push((sample >> 16) as u8);
                    out.push((sample >> 24) as u8);
                }
            }
            other => unreachable!("a sample width is one, two or four bytes, not {other}"),
        }
        if out.len() >= output_size {
            break;
        }
    }
    out.truncate(output_size);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn fixtures() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
    }

    #[test]
    fn oracle_vectors_decode_to_their_source() {
        let dir = fixtures();
        let mut names: Vec<String> = std::fs::read_dir(&dir)
            .expect("the fixture directory exists")
            .map(|entry| {
                entry
                    .expect("the fixture entry reads")
                    .file_name()
                    .into_string()
                    .expect("the fixture name is unicode")
            })
            .filter(|name| name.starts_with("szipvec-") && name.ends_with(".bin"))
            .collect();
        names.sort();
        assert!(
            names.len() >= 13,
            "the libaec oracle vectors are generated: found {}",
            names.len()
        );
        for name in names {
            let stem = name.trim_end_matches(".bin");
            let parts: Vec<&str> = stem.split('-').collect();
            assert_eq!(parts.len(), 6, "{stem} names its parameters");
            let bits: u32 = parts[1].parse().expect("the bits per pixel parses");
            let mask: u32 = parts[2].parse().expect("the options mask parses");
            let ppb: u32 = parts[3].parse().expect("the pixels per block parse");
            let pps: u32 = parts[4].parse().expect("the pixels per scanline parse");
            let chunk = std::fs::read(dir.join(&name)).expect("the compressed fixture reads");
            let raw =
                std::fs::read(dir.join(format!("{stem}.raw"))).expect("the raw fixture reads");
            let client_data = [mask, ppb, bits, pps];
            let decoded = decode(&chunk, &client_data, raw.len())
                .unwrap_or_else(|detail| panic!("{stem} decodes: {detail}"));
            assert_eq!(decoded.len(), raw.len(), "{stem} decoded length");
            assert_eq!(decoded, raw, "{stem} decoded bytes");
        }
    }

    #[test]
    fn malformed_client_data_is_rejected() {
        let chunk = [0u8; 16];
        assert!(decode(&chunk, &[40, 8, 8], 64).is_err(), "three parameters");
        assert!(
            decode(&chunk, &[40, 8, 8, 10, 0], 64).is_err(),
            "five parameters"
        );
        assert!(decode(&chunk, &[40, 0, 8, 10], 64).is_err(), "zero block");
        assert!(decode(&chunk, &[40, 7, 8, 10], 64).is_err(), "odd block");
        assert!(
            decode(&chunk, &[40, 34, 8, 10], 64).is_err(),
            "block past 32"
        );
        assert!(decode(&chunk, &[40, 8, 0, 10], 64).is_err(), "zero bits");
        assert!(decode(&chunk, &[40, 8, 33, 10], 64).is_err(), "33 bits");
        assert!(decode(&chunk, &[40, 8, 48, 10], 64).is_err(), "48 bits");
        assert!(decode(&chunk, &[40, 8, 8, 0], 64).is_err(), "zero scanline");
        assert!(
            decode(&chunk, &[40, 8, 8, 4097], 64).is_err(),
            "scanline past 4096"
        );
    }

    #[test]
    fn a_short_or_inflated_header_is_rejected() {
        assert!(
            decode(&[1u8, 2, 3], &[40, 8, 8, 10], 64).is_err(),
            "short header"
        );
        let mut chunk = Vec::new();
        chunk.extend_from_slice(&128u32.to_le_bytes());
        chunk.extend_from_slice(&[0u8; 8]);
        let rejected = decode(&chunk, &[40, 8, 8, 10], 64);
        assert!(
            rejected.is_err(),
            "a declaration past the chunk size is refused"
        );
    }

    #[test]
    fn an_empty_declaration_decodes_to_nothing() {
        let chunk = 0u32.to_le_bytes();
        assert_eq!(
            decode(&chunk, &[40, 8, 8, 10], 64).expect("an empty chunk decodes"),
            Vec::<u8>::new()
        );
    }

    #[test]
    fn a_truncated_bitstream_is_rejected() {
        let dir = fixtures();
        let chunk = std::fs::read(dir.join("szipvec-8-40-8-10-mixed.bin"))
            .expect("the compressed fixture reads");
        let raw =
            std::fs::read(dir.join("szipvec-8-40-8-10-mixed.raw")).expect("the raw fixture reads");
        let client_data = [40u32, 8, 8, 10];
        assert_eq!(
            decode(&chunk, &client_data, raw.len()).expect("the full stream decodes"),
            raw
        );
        let cut = chunk.len() / 2 + 2;
        let rejected = decode(&chunk[..cut], &client_data, raw.len());
        assert!(rejected.is_err(), "half the stream cannot cover the output");
    }

    #[test]
    fn padding_removal_and_deinterleaving() {
        let mut padded = Vec::new();
        for line in 0..3u8 {
            padded.extend_from_slice(&[line * 10, line * 10 + 1]);
            padded.extend_from_slice(&[0xff; 2]);
        }
        remove_padding(&mut padded, 2, 2);
        assert_eq!(padded, vec![0, 1, 10, 11, 20, 21]);
        let interleaved: Vec<u8> = (0..12u8).collect();
        let restored = deinterleave_buffer(&interleaved, 4);
        assert_eq!(restored, vec![0, 3, 6, 9, 1, 4, 7, 10, 2, 5, 8, 11]);
    }
}
