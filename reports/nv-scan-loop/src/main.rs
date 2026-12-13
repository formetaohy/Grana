use std::env;
use std::process::ExitCode;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const UNIFORM_SIZE: usize = 688;
const LEVEL_LIMIT: usize = 8;
const PIXELS: u32 = 4096;
const WORKGROUPS: u32 = 64;
const DEADLINE: Duration = Duration::from_secs(12);

struct Options {
    mode: String,
    shader: Option<String>,
    pixels: u32,
    workgroups: u32,
    rounds: u32,
    frames: u32,
    nojitter: bool,
}

fn parse() -> Result<Options, String> {
    let mut options = Options {
        mode: String::new(),
        shader: None,
        pixels: PIXELS,
        workgroups: WORKGROUPS,
        rounds: 3,
        frames: 1,
        nojitter: false,
    };
    let mut positional: Vec<String> = Vec::new();
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        if let Some(value) = arg.strip_prefix("--shader=") {
            options.shader = Some(value.to_string());
        } else if arg == "--shader" {
            options.shader = Some(
                args.next()
                    .ok_or_else(|| "--shader expects a path".to_string())?,
            );
        } else if let Some(value) = arg.strip_prefix("--mode=") {
            options.mode = value.to_string();
        } else if arg == "--mode" {
            options.mode = args
                .next()
                .ok_or_else(|| "--mode expects a value".to_string())?;
        } else if let Some(value) = arg.strip_prefix("--pixels=") {
            options.pixels = value
                .parse()
                .map_err(|_| "--pixels expects an integer".to_string())?;
        } else if arg == "--pixels" {
            options.pixels = args
                .next()
                .ok_or_else(|| "--pixels expects a value".to_string())?
                .parse()
                .map_err(|_| "--pixels expects an integer".to_string())?;
        } else if let Some(value) = arg.strip_prefix("--workgroups=") {
            options.workgroups = value
                .parse()
                .map_err(|_| "--workgroups expects an integer".to_string())?;
        } else if arg == "--workgroups" {
            options.workgroups = args
                .next()
                .ok_or_else(|| "--workgroups expects a value".to_string())?
                .parse()
                .map_err(|_| "--workgroups expects an integer".to_string())?;
        } else if let Some(value) = arg.strip_prefix("--rounds=") {
            options.rounds = value
                .parse()
                .map_err(|_| "--rounds expects an integer".to_string())?;
        } else if arg == "--rounds" {
            options.rounds = args
                .next()
                .ok_or_else(|| "--rounds expects a value".to_string())?
                .parse()
                .map_err(|_| "--rounds expects an integer".to_string())?;
        } else if let Some(value) = arg.strip_prefix("--frames=") {
            options.frames = value
                .parse()
                .map_err(|_| "--frames expects an integer".to_string())?;
        } else if arg == "--frames" {
            options.frames = args
                .next()
                .ok_or_else(|| "--frames expects a value".to_string())?
                .parse()
                .map_err(|_| "--frames expects an integer".to_string())?;
        } else if arg == "--nojitter" {
            options.nojitter = true;
        } else if !arg.starts_with('-') {
            positional.push(arg);
        } else {
            return Err(format!("unknown argument {arg}"));
        }
    }
    if options.mode.is_empty() {
        if let Some(first) = positional.first() {
            options.mode = first.clone();
        }
    }
    if options.mode.is_empty() {
        return Err(
            "usage: nv-scan-loop <crash|control|watch> [--shader path] [--pixels N] [--workgroups N] [--rounds N]"
                .to_string(),
        );
    }
    Ok(options)
}

fn push_u32(bytes: &mut Vec<u8>, value: u32) {
    bytes.extend_from_slice(&value.to_le_bytes());
}

fn push_f32(bytes: &mut Vec<u8>, value: f32) {
    bytes.extend_from_slice(&value.to_le_bytes());
}

fn scan_uniform(count: u32, base: f32, scale: f32) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(UNIFORM_SIZE);
    for level in 0..LEVEL_LIMIT as u32 {
        let weight = (level + 1) * 16;
        push_f32(&mut bytes, 2.0);
        push_f32(&mut bytes, 0.0);
        push_f32(&mut bytes, 0.0);
        push_f32(&mut bytes, 0.0);
        push_f32(&mut bytes, 0.0);
        push_f32(&mut bytes, 0.0);
        push_f32(&mut bytes, 0.0);
        push_f32(&mut bytes, 0.0);
        push_u32(&mut bytes, 64);
        push_u32(&mut bytes, 64);
        push_u32(&mut bytes, 64);
        push_u32(&mut bytes, weight);
        push_f32(&mut bytes, 1024.0);
        push_f32(&mut bytes, 1024.0);
        push_f32(&mut bytes, 1024.0);
        push_f32(&mut bytes, 0.0);
        push_u32(&mut bytes, 4);
        push_u32(&mut bytes, 1);
        push_u32(&mut bytes, 0);
        push_u32(&mut bytes, 0);
    }
    push_u32(&mut bytes, count);
    push_u32(&mut bytes, 0);
    push_u32(&mut bytes, 1);
    push_u32(&mut bytes, 0);
    push_u32(&mut bytes, 1);
    push_u32(&mut bytes, 0);
    push_u32(&mut bytes, 0);
    push_u32(&mut bytes, 0);
    push_f32(&mut bytes, base);
    push_f32(&mut bytes, scale);
    push_f32(&mut bytes, 0.0);
    push_f32(&mut bytes, 0.0);
    assert_eq!(bytes.len(), UNIFORM_SIZE, "uniform layout drifted");
    bytes
}

fn control_uniform(pixels: u32) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(16);
    push_u32(&mut bytes, 0);
    push_u32(&mut bytes, 0);
    push_u32(&mut bytes, 0);
    push_u32(&mut bytes, pixels);
    bytes
}

fn put_f32(bytes: &mut [u8], offset: usize, value: f32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn put_u32(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn put_vec4f(bytes: &mut [u8], offset: usize, x: f32, y: f32, z: f32, w: f32) {
    put_f32(bytes, offset, x);
    put_f32(bytes, offset + 4, y);
    put_f32(bytes, offset + 8, z);
    put_f32(bytes, offset + 12, w);
}

fn put_vec4u(bytes: &mut [u8], offset: usize, x: u32, y: u32, z: u32, w: u32) {
    put_u32(bytes, offset, x);
    put_u32(bytes, offset + 4, y);
    put_u32(bytes, offset + 8, z);
    put_u32(bytes, offset + 12, w);
}

fn orthographic_projection(width: f32, height: f32, near: f32, far: f32) -> [f32; 16] {
    [
        2.0 / width,
        0.0,
        0.0,
        0.0,
        0.0,
        2.0 / height,
        0.0,
        0.0,
        0.0,
        0.0,
        1.0 / (far - near),
        0.0,
        0.0,
        0.0,
        -near / (far - near),
        1.0,
    ]
}

fn probe_frame(tag: u32, width: u32, height: u32) -> Vec<u8> {
    let mut bytes = vec![0u8; 2496];
    let view = orthographic_projection(2048.0, 1024.0, -4096.0, 4096.0);
    for at in 0..16 {
        put_f32(&mut bytes, at * 4, view[at]);
        put_f32(&mut bytes, 64 + at * 4, view[at]);
    }
    put_vec4f(&mut bytes, 128, 0.0, 0.0, -2048.0, 1.0);
    put_vec4f(&mut bytes, 144, 0.0, 0.0, -1.0, 0.0);
    put_vec4f(&mut bytes, 160, 1.0, 0.0, 0.0, 0.0);
    put_vec4f(&mut bytes, 176, 0.0, 1.0, 0.0, 0.0);
    put_vec4f(&mut bytes, 192, 0.0, 0.0, 1.0, 0.0);
    put_vec4f(&mut bytes, 288, 1.0, 0.0, 0.0, 0.0);
    put_vec4f(&mut bytes, 320, 0.5, 0.0, 0.0, 0.0);
    put_vec4f(&mut bytes, 336, 0.0, width as f32, height as f32, 0.0);
    put_vec4f(&mut bytes, 368, 0.5, 0.5, 0.5, 1.0);
    for plane in 0..6 {
        put_vec4f(&mut bytes, 384 + plane * 16, 0.0, 0.0, 0.0, 1.0e20);
    }
    for at in 0..16 {
        put_f32(&mut bytes, 448 + at * 4, if at % 5 == 0 { 1.0 } else { 0.0 });
        put_f32(&mut bytes, 512 + at * 4, if at % 5 == 0 { 1.0 } else { 0.0 });
    }
    put_vec4f(&mut bytes, 576, 1000.0, 1000.0, 1000.0, 0.0);
    put_vec4u(&mut bytes, 624, 16, 16, 16, 16);
    put_vec4f(&mut bytes, 640, 1024.0, 512.0, 512.0, 0.0);
    put_vec4f(&mut bytes, 656, -1024.0, -512.0, -512.0, 0.0);
    put_vec4f(&mut bytes, 672, 2.0, 0.0, 0.0, 0.0);
    put_vec4f(&mut bytes, 688, 0.0, 2.0, 0.0, 0.0);
    put_vec4f(&mut bytes, 704, 0.0, 0.0, 2.0, 0.0);
    put_vec4f(&mut bytes, 720, 0.5, 0.0, 0.0, 0.0);
    put_vec4f(&mut bytes, 736, 0.0, 0.5, 0.0, 0.0);
    put_vec4f(&mut bytes, 752, 0.0, 0.0, 0.5, 0.0);
    put_vec4f(&mut bytes, 784, 0.0, 0.0, 1.0, 0.0);
    put_vec4f(&mut bytes, 800, 1.0, 1.0, 1.0, 1.0);
    put_vec4f(&mut bytes, 848, 0.0, 1.0e-3, 0.0, 0.0);
    put_vec4u(&mut bytes, 864, tag, 48, 1, 4096);
    put_vec4u(&mut bytes, 880, 0, 0, 0, 0);
    for level in 0..8u32 {
        let base = 896 + level as usize * 80;
        let shrink = 2f32.powi(level as i32);
        put_vec4f(&mut bytes, base, shrink, shrink, shrink, 0.0);
        put_vec4f(&mut bytes, base + 16, 0.0, 0.0, 0.0, 0.0);
        put_vec4u(&mut bytes, base + 32, 64, 64, 64, level * 1024);
        put_vec4f(&mut bytes, base + 48, 1024.0 / shrink, 512.0 / shrink, 512.0 / shrink, 0.0);
        put_vec4u(&mut bytes, base + 64, 4, 4, 64, 0);
    }
    put_vec4u(&mut bytes, 2176, 4, 0, 1, 0);
    put_vec4u(&mut bytes, 2192, 16, 0, 0, 0);
    put_vec4f(&mut bytes, 2208, 1.0, 1.0, 1.0, 1.0);
    put_vec4f(&mut bytes, 2224, 0.0, 0.0, 0.0, 0.0);
    for pack in 0..16u32 {
        put_vec4u(&mut bytes, 2240 + pack as usize * 16, pack, pack, pack, pack);
    }
    bytes
}

struct Lost {
    shared: Arc<Mutex<Option<String>>>,
}

impl Lost {
    fn watch(device: &wgpu::Device) -> Self {
        let shared: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let held = Arc::clone(&shared);
        device.set_device_lost_callback(move |reason, message| {
            if let Ok(mut slot) = held.lock() {
                if slot.is_none() {
                    *slot = Some(format!("{reason:?}: {message}"));
                }
            }
        });
        let held = Arc::clone(&shared);
        device.on_uncaptured_error(Arc::new(move |error| {
            match error {
                wgpu::Error::Internal { .. } => {
                    if let Ok(mut slot) = held.lock() {
                        if slot.is_none() {
                            *slot = Some(format!("internal error: {error}"));
                        }
                    }
                }
                other => {
                    eprintln!("UNCAPTURED-VALIDATION {other}");
                }
            }
        }));
        Self { shared }
    }

    fn detail(&self) -> Option<String> {
        self.shared.lock().ok().and_then(|slot| slot.clone())
    }
}

const FINISHED: i32 = 0;
const DEVICE_LOST: i32 = 2;
const HANG: i32 = 3;
const ERROR: i32 = 4;

fn shader_source(options: &Options) -> Result<String, String> {
    if let Some(path) = &options.shader {
        return std::fs::read_to_string(path)
            .map(|text| text.trim_start_matches('\u{feff}').to_string())
            .map_err(|error| format!("cannot read shader {path}: {error}"));
    }
    match options.mode.as_str() {
        "crash" | "probe-crash" => Ok(include_str!("../shaders/crash.wgsl").to_string()),
        "control" | "probe-control" => {
            Ok(include_str!("../shaders/control.wgsl").to_string())
        }
        other => Err(format!("no built-in shader for mode {other}")),
    }
}

fn storage_buffer(device: &wgpu::Device, label: &str, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage: wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_DST
            | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    })
}

fn declared_bindings(source: &str) -> Vec<(u32, u32, String)> {
    let mut found = Vec::new();
    for line in source.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with("@group(") {
            continue;
        }
        let Some(group_start) = trimmed.strip_prefix("@group(") else {
            continue;
        };
        let Some((group_text, rest)) = group_start.split_once(')') else {
            continue;
        };
        let Ok(group) = group_text.trim().parse::<u32>() else {
            continue;
        };
        let Some(binding_text) = rest.trim().strip_prefix("@binding(") else {
            continue;
        };
        let Some((binding_text, rest)) = binding_text.split_once(')') else {
            continue;
        };
        let Ok(binding) = binding_text.trim().parse::<u32>() else {
            continue;
        };
        let rest = rest.trim();
        let name = if let Some(after_var) = rest.strip_prefix("var<") {
            after_var
                .split_once('>')
                .map(|(_, tail)| tail.trim().split_whitespace().next().unwrap_or(""))
                .unwrap_or("")
        } else if let Some(after_var) = rest.strip_prefix("var ") {
            after_var.split_whitespace().next().unwrap_or("")
        } else {
            continue;
        };
        let name = name.trim_end_matches(':').to_string();
        if !name.is_empty() {
            found.push((group, binding, name));
        }
    }
    found
}

fn identifier_positions(text: &str, name: &str) -> Vec<usize> {
    let bytes = text.as_bytes();
    let needle = name.as_bytes();
    let mut positions = Vec::new();
    let mut at = 0usize;
    while at + needle.len() <= bytes.len() {
        if &bytes[at..at + needle.len()] == needle {
            let before_ok = at == 0
                || !(bytes[at - 1].is_ascii_alphanumeric() || bytes[at - 1] == b'_');
            let after = at + needle.len();
            let after_ok = after >= bytes.len()
                || !(bytes[after].is_ascii_alphanumeric() || bytes[after] == b'_');
            if before_ok && after_ok {
                positions.push(at);
            }
            at = after;
        } else {
            at += 1;
        }
    }
    positions
}

fn function_spans(source: &str) -> Vec<(String, String)> {
    let mut spans = Vec::new();
    let bytes = source.as_bytes();
    let mut at = 0usize;
    while at + 3 <= bytes.len() {
        if &bytes[at..at + 3] == b"fn " {
            let before_ok = at == 0
                || !(bytes[at - 1].is_ascii_alphanumeric() || bytes[at - 1] == b'_' || bytes[at - 1] == b'@');
            if before_ok {
                let tail = &source[at + 3..];
                let name: String = tail
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                    .collect();
                if !name.is_empty() {
                    if let Some(open) = source[at..].find('{') {
                        let mut depth = 0i32;
                        let mut end = None;
                        for (offset, ch) in source[at + open..].char_indices() {
                            match ch {
                                '{' => depth += 1,
                                '}' => {
                                    depth -= 1;
                                    if depth == 0 {
                                        end = Some(at + open + offset + 1);
                                        break;
                                    }
                                }
                                _ => {}
                            }
                        }
                        if let Some(end) = end {
                            let mut start = at;
                            loop {
                                if start == 0 {
                                    break;
                                }
                                let before = &source[..start];
                                let Some(newline) = before.rfind('\n') else {
                                    break;
                                };
                                let prev_end = newline;
                                if prev_end == 0 {
                                    break;
                                }
                                let prev_start = before[..prev_end].rfind('\n').map(|p| p + 1).unwrap_or(0);
                                let prev_line = before[prev_start..prev_end].trim().to_string();
                                if prev_line.starts_with('@') {
                                    start = prev_start;
                                    continue;
                                }
                                if prev_line.is_empty() {
                                    start = prev_start;
                                    continue;
                                }
                                break;
                            }
                            spans.push((name, source[start..end].to_string()));
                            at = end;
                            continue;
                        }
                    }
                }
            }
        }
        at += 1;
    }
    spans
}

fn used_bindings(source: &str, declared: &[(u32, u32, String)]) -> std::collections::BTreeSet<String> {
    let functions = function_spans(source);
    let binding_names: Vec<String> = declared.iter().map(|(_, _, name)| name.clone()).collect();
    let mut edges: std::collections::BTreeMap<String, std::collections::BTreeSet<String>> =
        std::collections::BTreeMap::new();
    let function_names: Vec<String> = functions.iter().map(|(name, _)| name.clone()).collect();
    let mut all_names: Vec<String> = function_names.clone();
    all_names.extend(binding_names.iter().cloned());
    for (name, body) in &functions {
        let mut targets = std::collections::BTreeSet::new();
        for other in &all_names {
            if other == name {
                continue;
            }
            if !identifier_positions(body, other).is_empty() {
                targets.insert(other.clone());
            }
        }
        edges.insert(name.clone(), targets);
    }
    let mut reachable: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut stack = vec!["cs_main".to_string()];
    while let Some(current) = stack.pop() {
        if !reachable.insert(current.clone()) {
            continue;
        }
        if let Some(targets) = edges.get(&current) {
            for target in targets {
                stack.push(target.clone());
            }
        }
    }
    binding_names
        .into_iter()
        .filter(|name| reachable.contains(name))
        .collect()
}

struct ProbeWait {
    mapped: mpsc::Receiver<Result<(), wgpu::BufferAsyncError>>,
    staging: wgpu::Buffer,
}

fn probe_finish(
    device: &wgpu::Device,
    lost: &Lost,
    wait: ProbeWait,
    submission: wgpu::SubmissionIndex,
    deadline_at: Instant,
) -> i32 {
    loop {
        if let Some(detail) = lost.detail() {
            println!("RESULT=device-lost detail={detail}");
            return DEVICE_LOST;
        }
        match wait.mapped.try_recv() {
            Ok(Ok(())) => {
                let mut words = [0u32; 4];
                match wait.staging.slice(..).get_mapped_range() {
                    Ok(view) => {
                        for (at, word) in words.iter_mut().enumerate() {
                            let from = at * 4;
                            *word = u32::from_le_bytes([
                                view[from],
                                view[from + 1],
                                view[from + 2],
                                view[from + 3],
                            ]);
                        }
                    }
                    Err(error) => {
                        println!("RESULT=error detail=map range failed: {error}");
                        return ERROR;
                    }
                }
                wait.staging.unmap();
                println!(
                    "RESULT=finished sink0={} sink1={} sink2={} sink3={}",
                    words[0], words[1], words[2], words[3]
                );
                return FINISHED;
            }
            Ok(Err(error)) => {
                if let Some(detail) = lost.detail() {
                    println!("RESULT=device-lost detail={detail}");
                    return DEVICE_LOST;
                }
                println!("RESULT=error detail=map failed: {error}");
                return ERROR;
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => {
                println!("RESULT=error detail=map channel disconnected");
                return ERROR;
            }
        }
        if Instant::now() >= deadline_at {
            println!(
                "RESULT=timeout detail=no completion within {}s, device-lost callback never fired",
                DEADLINE.as_secs()
            );
            return HANG;
        }
        match device.poll(wgpu::PollType::Wait {
            submission_index: Some(submission.clone()),
            timeout: Some(Duration::from_millis(250)),
        }) {
            Ok(_) => {}
            Err(wgpu::PollError::Timeout) => {}
            Err(error) => {
                if let Some(detail) = lost.detail() {
                    println!("RESULT=device-lost detail={detail}");
                    return DEVICE_LOST;
                }
                println!("RESULT=error detail=poll failed: {error}");
                return ERROR;
            }
        }
    }
}

fn run_probe(options: &Options, tag: u32) -> i32 {
    let probe_path = options.shader.as_deref().unwrap_or("shaders/probe.wgsl").to_string();
    let source = match std::fs::read_to_string(&probe_path) {
        Ok(text) => text.trim_start_matches('\u{feff}').to_string(),
        Err(error) => {
            eprintln!("RESULT=error detail=cannot read {probe_path}: {error}");
            return ERROR;
        }
    };
    let width = 256u32;
    let height = 160u32;
    let pixels = width * height;
    println!(
        "SETUP mode={} pixels={} tag={} shader=probe (assembled production module)",
        options.mode, pixels, tag
    );
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::VULKAN,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let adapter = match pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: false,
        compatible_surface: None,
        apply_limit_buckets: false,
    })) {
        Ok(adapter) => adapter,
        Err(error) => {
            eprintln!("RESULT=error detail=no adapter: {error}");
            return ERROR;
        }
    };
    let info = adapter.get_info();
    println!(
        "ADAPTER name={} vendor={:#x} device={:#x} backend={:?} driver={} ({})",
        info.name, info.vendor, info.device, info.backend, info.driver, info.driver_info
    );
    let features = wgpu::Features::TEXTURE_BINDING_ARRAY
        .union(wgpu::Features::SAMPLED_TEXTURE_AND_STORAGE_BUFFER_ARRAY_NON_UNIFORM_INDEXING)
        .union(wgpu::Features::TEXTURE_FORMAT_16BIT_NORM)
        .union(wgpu::Features::MULTI_DRAW_INDIRECT_COUNT);
    if !adapter.features().contains(features) {
        eprintln!("RESULT=error detail=adapter lacks production features");
        return ERROR;
    }
    let (device, queue) = match pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("nv-scan-loop-probe"),
        required_features: features,
        required_limits: adapter.limits(),
        experimental_features: wgpu::ExperimentalFeatures::disabled(),
        memory_hints: wgpu::MemoryHints::MemoryUsage,
        trace: wgpu::Trace::Off,
    })) {
        Ok(pair) => pair,
        Err(error) => {
            eprintln!("RESULT=error detail=request_device failed: {error}");
            return ERROR;
        }
    };
    let lost = Lost::watch(&device);
    println!("DEVICE ready (production feature set)");

    let frame_bytes = probe_frame(tag, width, height);
    let frame_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("frame"),
        size: frame_bytes.len() as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&frame_buffer, 0, &frame_bytes);
    let channels = storage_buffer(&device, "channels", 16 * 64);
    let palette = storage_buffer(&device, "palette", 256 * 16);
    let labels = storage_buffer(&device, "labels", 256 * 8);
    let bricks = storage_buffer(&device, "bricks", 4096 * 16);
    let brick_samples = storage_buffer(&device, "brick-samples", 4096 * 4);
    let occupied = storage_buffer(&device, "occupied", 4096 * 4);
    let lane_records = storage_buffer(&device, "lane-records", pixels as u64 * 16);
    let settle_states = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("settle-states"),
        size: pixels as u64 * 4,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let wavefront = storage_buffer(&device, "wavefront", pixels as u64 * 4);
    let control_bytes = control_uniform(pixels);
    let control_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("control"),
        size: 36,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut padded_control = control_bytes.clone();
    padded_control.resize(36, 0);
    queue.write_buffer(&control_buffer, 0, &padded_control);
    let volume_write = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("volume-write"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R32Float,
        usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let volume_view = volume_write.create_view(&wgpu::TextureViewDescriptor::default());
    let object_depth = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("object-depth"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth32Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let depth_view = object_depth.create_view(&wgpu::TextureViewDescriptor::default());
    let atlases = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("atlases"),
        size: wgpu::Extent3d {
            width: 68,
            height: 68,
            depth_or_array_layers: 68 * 16,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format: wgpu::TextureFormat::R32Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let atlas_view = atlases.create_view(&wgpu::TextureViewDescriptor::default());
    let _sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("atlas-sampler"),
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    });

    let keep: std::collections::BTreeSet<String> = source
        .lines()
        .filter_map(|line| line.trim().strip_prefix("// KEEP "))
        .flat_map(|rest| {
            rest.split_whitespace()
                .map(|name| name.to_string())
                .collect::<Vec<_>>()
        })
        .collect();
    let declared = declared_bindings(&source);
    let module_scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("probe-shader"),
        source: wgpu::ShaderSource::Wgsl(source.clone().into()),
    });
    if let Some(error) = pollster::block_on(module_scope.pop()) {
        eprintln!("RESULT=error detail=probe shader module invalid");
        eprintln!("VALIDATION-BEGIN");
        eprintln!("{error:?}");
        eprintln!("VALIDATION-END");
        return ERROR;
    }
    let pipeline_scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("probe-pipeline"),
        layout: None,
        module: &module,
        entry_point: Some("cs_main"),
        compilation_options: wgpu::PipelineCompilationOptions::default(),
        cache: None,
    });
    if let Some(error) = pollster::block_on(pipeline_scope.pop()) {
        eprintln!("RESULT=error detail=probe pipeline creation failed");
        eprintln!("VALIDATION-BEGIN");
        eprintln!("{error:?}");
        eprintln!("VALIDATION-END");
        return ERROR;
    }
    if let Some(detail) = lost.detail() {
        println!("RESULT=device-lost detail={detail}");
        return DEVICE_LOST;
    }
    println!("PIPELINE ready (auto layout)");

    let mut group_members: std::collections::BTreeMap<u32, Vec<(u32, wgpu::BindingResource<'_>)>> =
        std::collections::BTreeMap::new();
    let used = used_bindings(&source, &declared);
    for (group, binding, name) in &declared {
        if !used.contains(name) {
            continue;
        }
        if !keep.is_empty() && !keep.contains(name) {
            continue;
        }
        let resource = match name.as_str() {
            "frame" => frame_buffer.as_entire_binding(),
            "channels" => channels.as_entire_binding(),
            "palette" => palette.as_entire_binding(),
            "labels" => labels.as_entire_binding(),
            "bricks" => bricks.as_entire_binding(),
            "brick_samples" => brick_samples.as_entire_binding(),
            "atlases" => wgpu::BindingResource::TextureView(&atlas_view),
            "atlas_sampler" => wgpu::BindingResource::Sampler(&_sampler),
            "object_depth" => wgpu::BindingResource::TextureView(&depth_view),
            "occupied" => occupied.as_entire_binding(),
            "lane_records" => lane_records.as_entire_binding(),
            "settle_states" => settle_states.as_entire_binding(),
            "wavefront" => wavefront.as_entire_binding(),
            "control" => control_buffer.as_entire_binding(),
            "volume_write" => wgpu::BindingResource::TextureView(&volume_view),
            other => {
                println!("RESULT=error detail=unhandled probe binding {other}");
                return ERROR;
            }
        };
        group_members.entry(*group).or_default().push((*binding, resource));
    }
    let mut group_ids: Vec<u32> = Vec::new();
    let mut groups: Vec<wgpu::BindGroup> = Vec::new();
    println!(
        "LAYOUT declared={} keep={} members={}",
        declared.len(),
        keep.len(),
        group_members.len()
    );
    for (group, members) in &group_members {
        let entries: Vec<wgpu::BindGroupEntry<'_>> = members
            .iter()
            .map(|(binding, resource)| wgpu::BindGroupEntry {
                binding: *binding,
                resource: resource.clone(),
            })
            .collect();
        let label = format!("group{group}");
        let mut entries = entries;
        let bind_group = loop {
            let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
            let candidate = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(&label),
                layout: &pipeline.get_bind_group_layout(*group),
                entries: &entries,
            });
            match pollster::block_on(scope.pop()) {
                None => break candidate,
                Some(error) => {
                    let message = format!("{error}");
                    let mut removed = false;
                    if let Some(marker) = message.find("binding ").and_then(|at| {
                        message[at + 8..]
                            .split_whitespace()
                            .next()
                            .and_then(|token| token.trim_end_matches(',').parse::<u32>().ok())
                    }) {
                        if entries.iter().any(|entry| entry.binding == marker) {
                            entries.retain(|entry| entry.binding != marker);
                            removed = true;
                        }
                    }
                    if !removed {
                        if let Some(at) = entries.iter().position(|entry| {
                            !matches!(entry.resource, wgpu::BindingResource::TextureView(_) | wgpu::BindingResource::Sampler(_))
                        }) {
                            entries.remove(at);
                            removed = true;
                        }
                    }
                    if !removed || entries.is_empty() {
                        eprintln!("RESULT=error detail=bind group {group} cannot be satisfied: {error}");
                        return ERROR;
                    }
                }
            }
        };
        println!("LAYOUT group{group} entries={}", entries.len());
        group_ids.push(*group);
        groups.push(bind_group);
    }

    let sink_size = pixels as u64 * 4;
    let staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("probe-staging"),
        size: sink_size,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let total = options.frames.max(1);
    for frame_index in 0..total {
        if total > 1 && !options.nojitter {
            let mut jittered = frame_bytes.clone();
            put_f32(&mut jittered, 352 + 12, (frame_index % 1024) as f32 + 0.5);
            queue.write_buffer(&frame_buffer, 0, &jittered);
        }
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("probe-encoder"),
        });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("probe-pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&pipeline);
            for (index, group) in group_ids.iter().enumerate() {
                pass.set_bind_group(*group, &groups[index], &[]);
            }
            pass.dispatch_workgroups(64, 1, 1);
        }
        if frame_index + 1 == total {
            encoder.copy_buffer_to_buffer(&settle_states, 0, &staging, 0, sink_size);
        }
        let submission = queue.submit([encoder.finish()]);
        if let Some(detail) = lost.detail() {
            println!("RESULT=device-lost detail={detail} (frame {frame_index})");
            return DEVICE_LOST;
        }
        match device.poll(wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: Some(Duration::from_secs(8)),
        }) {
            Ok(_) => {}
            Err(wgpu::PollError::Timeout) => {
                println!(
                    "RESULT=timeout detail=frame {frame_index} did not finish within 8s (TDR hang signature)"
                );
                return HANG;
            }
            Err(error) => {
                if let Some(detail) = lost.detail() {
                    println!("RESULT=device-lost detail={detail} (frame {frame_index})");
                    return DEVICE_LOST;
                }
                println!("RESULT=error detail=poll failed at frame {frame_index}: {error}");
                return ERROR;
            }
        }
        if frame_index % 32 == 0 {
            println!("FRAME {frame_index}/{total} completed");
        }
    }
    println!("SUBMITTED frames={total} dispatch=64x1x1 each");

    let (mapped_tx, mapped_rx) = mpsc::channel();
    staging
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            let _ = mapped_tx.send(result);
        });
    let deadline_at = Instant::now() + DEADLINE;
    probe_finish(
        &device,
        &lost,
        ProbeWait {
            mapped: mapped_rx,
            staging,
        },
        queue.submit([]),
        deadline_at,
    )
}

fn strip_shader(input: &str, output: &str) -> i32 {
    let source = match std::fs::read_to_string(input) {
        Ok(text) => text.trim_start_matches('\u{feff}').to_string(),
        Err(error) => {
            eprintln!("cannot read {input}: {error}");
            return ERROR;
        }
    };
    let declared = declared_bindings(&source);
    let used = used_bindings(&source, &declared);
    let functions = function_spans(&source);
    let reachable_functions: std::collections::BTreeSet<String> = {
        let mut edges: std::collections::BTreeMap<String, std::collections::BTreeSet<String>> =
            std::collections::BTreeMap::new();
        let function_names: Vec<String> = functions.iter().map(|(name, _)| name.clone()).collect();
        for (name, body) in &functions {
            let mut targets = std::collections::BTreeSet::new();
            for other in &function_names {
                if other != name && !identifier_positions(body, other).is_empty() {
                    targets.insert(other.clone());
                }
            }
            edges.insert(name.clone(), targets);
        }
        let mut reachable = std::collections::BTreeSet::new();
        let mut stack = vec!["cs_main".to_string()];
        while let Some(current) = stack.pop() {
            if !reachable.insert(current.clone()) {
                continue;
            }
            if let Some(targets) = edges.get(&current) {
                for target in targets {
                    stack.push(target.clone());
                }
            }
        }
        reachable
    };
    let mut dropped_functions: Vec<String> = Vec::new();
    let mut result = source.clone();
    for (name, body) in functions.iter().rev() {
        if reachable_functions.contains(name) {
            println!("STRIP-KEEP {name}");
            continue;
        }
        dropped_functions.push(name.clone());
        let before = result.len();
        result = result.replacen(body, "", 1);
        if result.len() == before {
            println!("STRIP-MISS {name} span-len={}", body.len());
        } else {
            println!("STRIP-DROPPED {name}");
        }
    }
    let declared_after = declared_bindings(&result);
    let mut cleaned = String::new();
    for line in result.lines() {
        let trimmed = line.trim();
        let mut drop_line = false;
        if trimmed.starts_with("@group(") {
            for (_, _, name) in &declared_after {
                if used.contains(name) {
                    continue;
                }
                if identifier_positions(line, name).len() == 1 && trimmed.contains("var") {
                    drop_line = true;
                    dropped_functions.push(format!("binding:{name}"));
                }
            }
        }
        if !drop_line {
            cleaned.push_str(line);
            cleaned.push('\n');
        }
    }
    let used_final = used_bindings(&cleaned, &declared_bindings(&cleaned));
    let keep_line = format!(
        "// KEEP {}\n",
        used_final.iter().cloned().collect::<Vec<_>>().join(" ")
    );
    let banner = format!("// stripped by nv-scan-loop strip\n{keep_line}");
    let final_text = format!("{banner}{cleaned}");
    if let Err(error) = std::fs::write(output, &final_text) {
        eprintln!("cannot write {output}: {error}");
        return ERROR;
    }
    println!(
        "STRIPPED output-lines={} removals={}",
        final_text.lines().count(),
        dropped_functions.len()
    );
    FINISHED
}

fn run(options: &Options) -> i32 {
    let source = match shader_source(options) {
        Ok(source) => source,
        Err(detail) => {
            eprintln!("RESULT=error detail={detail}");
            return ERROR;
        }
    };
    println!(
        "SETUP mode={} pixels={} workgroups={} shader={}",
        options.mode,
        options.pixels,
        options.workgroups,
        options.shader.as_deref().unwrap_or("<builtin>")
    );
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::VULKAN,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let adapter = match pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: false,
        compatible_surface: None,
        apply_limit_buckets: false,
    })) {
        Ok(adapter) => adapter,
        Err(error) => {
            eprintln!("RESULT=error detail=no adapter: {error}");
            return ERROR;
        }
    };
    let info = adapter.get_info();
    println!(
        "ADAPTER name={} vendor={:#x} device={:#x} backend={:?} driver={} ({})",
        info.name, info.vendor, info.device, info.backend, info.driver, info.driver_info
    );
    let (device, queue) = match pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("nv-scan-loop"),
        required_features: wgpu::Features::empty(),
        required_limits: wgpu::Limits::default(),
        experimental_features: wgpu::ExperimentalFeatures::disabled(),
        memory_hints: wgpu::MemoryHints::MemoryUsage,
        trace: wgpu::Trace::Off,
    })) {
        Ok(pair) => pair,
        Err(error) => {
            eprintln!("RESULT=error detail=request_device failed: {error}");
            return ERROR;
        }
    };
    let lost = Lost::watch(&device);
    println!("DEVICE ready");

    let uniform = if source.contains("pack_channels") {
        probe_frame(0, 256, 160)
    } else {
        scan_uniform(4, 2.2, 0.9)
    };
    let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("scan-params"),
        size: uniform.len() as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&uniform_buffer, 0, &uniform);
    let control_bytes = control_uniform(options.pixels);
    let control_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("scan-control"),
        size: control_bytes.len() as u64,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&control_buffer, 0, &control_bytes);
    let sink_size = u64::from(options.pixels) * 4;
    let sink_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("scan-sink"),
        size: sink_size,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("scan-staging"),
        size: sink_size,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut table_bytes = Vec::with_capacity(4096 * 4);
    for index in 0..4096u32 {
        let mut mixed = index.wrapping_mul(1664525).wrapping_add(1013904223);
        mixed ^= mixed >> 13;
        mixed = mixed.wrapping_mul(0x21f0aaad);
        table_bytes.extend_from_slice(&(mixed % 1024).to_le_bytes());
    }
    let table_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("scan-table"),
        size: table_bytes.len() as u64,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&table_buffer, 0, &table_bytes);

    let module_scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("scan-shader"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    if let Some(error) = pollster::block_on(module_scope.pop()) {
        eprintln!("RESULT=error detail=shader module invalid");
        eprintln!("VALIDATION-BEGIN");
        eprintln!("{error:?}");
        eprintln!("VALIDATION-END");
        return ERROR;
    }
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("scan-layout"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: false },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 3,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
        ],
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("scan-pipeline-layout"),
        bind_group_layouts: &[Some(&layout)],
        immediate_size: 0,
    });
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("scan-pipeline"),
        layout: Some(&pipeline_layout),
        module: &module,
        entry_point: Some("cs_main"),
        compilation_options: wgpu::PipelineCompilationOptions::default(),
        cache: None,
    });
    if let Some(error) = pollster::block_on(scope.pop()) {
        eprintln!("RESULT=error detail=pipeline creation failed");
        eprintln!("VALIDATION-BEGIN");
        eprintln!("{error:?}");
        eprintln!("VALIDATION-END");
        return ERROR;
    }
    if let Some(detail) = lost.detail() {
        println!("RESULT=device-lost detail={detail}");
        return DEVICE_LOST;
    }
    println!("PIPELINE ready");

    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("scan-bind-group"),
        layout: &layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: control_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: sink_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: table_buffer.as_entire_binding(),
            },
        ],
    });
    let mut submission: Option<wgpu::SubmissionIndex> = None;
    for frame in 0..options.frames.max(1) {
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("scan-encoder"),
        });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("scan-pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.dispatch_workgroups(options.workgroups, 1, 1);
        }
        if frame + 1 == options.frames.max(1) {
            encoder.copy_buffer_to_buffer(&sink_buffer, 0, &staging, 0, sink_size);
        }
        submission = Some(queue.submit([encoder.finish()]));
        if let Some(detail) = lost.detail() {
            println!("RESULT=device-lost detail={detail} frame={frame}");
            return DEVICE_LOST;
        }
    }
    println!("SUBMITTED frames={}", options.frames.max(1));
    let submission = submission.expect("at least one frame was submitted");

    let (mapped_tx, mapped_rx) = mpsc::channel();
    staging
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            let _ = mapped_tx.send(result);
        });
    let deadline = Instant::now() + DEADLINE;
    loop {
        if let Some(detail) = lost.detail() {
            println!("RESULT=device-lost detail={detail}");
            return DEVICE_LOST;
        }
        match mapped_rx.try_recv() {
            Ok(Ok(())) => {
                let mut words = [0u32; 4];
                match staging.slice(..).get_mapped_range() {
                    Ok(view) => {
                        for (at, word) in words.iter_mut().enumerate() {
                            let from = at * 4;
                            *word = u32::from_le_bytes([
                                view[from],
                                view[from + 1],
                                view[from + 2],
                                view[from + 3],
                            ]);
                        }
                    }
                    Err(error) => {
                        println!("RESULT=error detail=map range failed: {error}");
                        return ERROR;
                    }
                }
                staging.unmap();
                println!(
                    "RESULT=finished sink0={} sink1={} sink2={} sink3={}",
                    words[0], words[1], words[2], words[3]
                );
                return FINISHED;
            }
            Ok(Err(error)) => {
                if let Some(detail) = lost.detail() {
                    println!("RESULT=device-lost detail={detail}");
                    return DEVICE_LOST;
                }
                println!("RESULT=error detail=map failed: {error}");
                return ERROR;
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => {
                println!("RESULT=error detail=map channel disconnected");
                return ERROR;
            }
        }
        if Instant::now() >= deadline {
            println!(
                "RESULT=timeout detail=no completion within {}s, device-lost callback never fired",
                DEADLINE.as_secs()
            );
            return HANG;
        }
        match device.poll(wgpu::PollType::Wait {
            submission_index: Some(submission.clone()),
            timeout: Some(Duration::from_millis(250)),
        }) {
            Ok(_) => {}
            Err(wgpu::PollError::Timeout) => {}
            Err(error) => {
                if let Some(detail) = lost.detail() {
                    println!("RESULT=device-lost detail={detail}");
                    return DEVICE_LOST;
                }
                println!("RESULT=error detail=poll failed: {error}");
                return ERROR;
            }
        }
    }
}

fn run_label(code: Option<i32>, killed: bool) -> &'static str {
    if killed {
        return "killed";
    }
    match code {
        Some(FINISHED) => "finished",
        Some(DEVICE_LOST) => "device-lost",
        Some(HANG) => "hang-timeout",
        Some(ERROR) => "error",
        Some(_) => "other",
        None => "terminated",
    }
}

fn watch_round(mode: &str, timeout: Duration) -> (Option<i32>, bool, Duration, String) {
    let exe = match env::current_exe() {
        Ok(exe) => exe,
        Err(error) => {
            println!("WATCH cannot resolve current exe: {error}");
            return (None, false, Duration::ZERO, "error".to_string());
        }
    };
    let mut command = std::process::Command::new(exe);
    command.arg(mode);
    command.arg("--shader").arg(match mode {
        "probe-crash" | "probe-control" => "shaders/probe.wgsl".to_string(),
        "crash" => "shaders/crash.wgsl".to_string(),
        _ => "shaders/control.wgsl".to_string(),
    });
    command.arg("--frames").arg(match mode {
        "probe-control" => "30".to_string(),
        _ => "3".to_string(),
    });
    command.stdin(std::process::Stdio::null());
    command.stdout(std::process::Stdio::piped());
    command.stderr(std::process::Stdio::piped());
    let started = Instant::now();
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            println!("WATCH failed to spawn {mode}: {error}");
            return (None, false, Duration::ZERO, "error".to_string());
        }
    };
    let mut killed = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                if started.elapsed() >= timeout {
                    killed = true;
                    let _ = child.kill();
                    break child.wait().ok();
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(error) => {
                println!("WATCH wait failed for {mode}: {error}");
                break None;
            }
        }
    };
    let elapsed = started.elapsed();
    let mut output = String::new();
    if let Some(mut stdout) = child.stdout.take() {
        use std::io::Read;
        let mut text = String::new();
        let _ = stdout.read_to_string(&mut text);
        output.push_str(&text);
    }
    if let Some(mut stderr) = child.stderr.take() {
        use std::io::Read;
        let mut text = String::new();
        let _ = stderr.read_to_string(&mut text);
        output.push_str(&text);
    }
    for line in output.lines() {
        println!("  [{mode}] {line}");
    }
    let code = status.and_then(|status| status.code());
    (code, killed, elapsed, run_label(code, killed).to_string())
}

fn watch(options: &Options) -> i32 {
    let timeout = Duration::from_secs(30);
    println!(
        "WATCH rounds={} timeout={}s (crash mode may trigger a real TDR; the display may flicker)",
        options.rounds,
        timeout.as_secs()
    );
    let mut rows: Vec<(u32, String, String, Duration, String, String, Duration)> = Vec::new();
    for round in 1..=options.rounds {
        println!("ROUND {round} control");
        let (code, killed, elapsed, label) = watch_round("probe-control", timeout);
        let control_line = format!("exit={}", code.map_or("-".to_string(), |c| c.to_string()));
        if killed {
            println!("ROUND {round} control child exceeded timeout and was killed");
        }
        std::thread::sleep(Duration::from_secs(2));
        println!("ROUND {round} crash");
        let (crash_code, crash_killed, crash_elapsed, crash_label) =
            watch_round("probe-crash", timeout);
        let crash_line = format!(
            "exit={}",
            crash_code.map_or("-".to_string(), |c| c.to_string())
        );
        if crash_killed {
            println!("ROUND {round} crash child exceeded timeout and was killed");
        }
        rows.push((
            round,
            control_line,
            label,
            elapsed,
            crash_line,
            crash_label,
            crash_elapsed,
        ));
        if round < options.rounds {
            println!("ROUND {round} done; letting the display driver settle before the next round");
            std::thread::sleep(Duration::from_secs(8));
        }
    }
    println!();
    println!("CONCLUSION-TABLE");
    println!("round | control ({}) | crash ({})", "expected: finished", "expected: device-lost/hang");
    for (round, control_exit, control_label, control_time, crash_exit, crash_label, crash_time) in &rows {
        println!(
            "{round:>5} | {control_label} {control_exit} in {:.1}s | {crash_label} {crash_exit} in {:.1}s",
            control_time.as_secs_f32(),
            crash_time.as_secs_f32()
        );
    }
    FINISHED
}

fn main() -> ExitCode {
    let options = match parse() {
        Ok(options) => options,
        Err(detail) => {
            eprintln!("{detail}");
            return ExitCode::from(ERROR as u8);
        }
    };
    let code = match options.mode.as_str() {
        "crash" | "control" => run(&options),
        "probe-crash" => run_probe(&options, 982),
        "probe-control" => run_probe(&options, 981),
        "watch" => watch(&options),
        "strip" => {
            let input = options
                .shader
                .clone()
                .unwrap_or_else(|| "shaders/probe.wgsl".to_string());
            strip_shader(&input, "shaders/stripped.wgsl")
        }
        other => {
            eprintln!("unknown mode {other}; expected crash, control, probe-crash, probe-control, watch or strip");
            ERROR
        }
    };
    ExitCode::from(code as u8)
}
