use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Once};

use grana_format::zarr::{Cell, Embed, Image, Matrix};
use serde_json::{Map, Value, json};
use zarrs::array::data_type::{float32, int64, string, uint8};
use zarrs::array::{ArrayBuilder, ArraySubset, FillValue};
use zarrs::filesystem::FilesystemStore;
use zarrs::group::GroupBuilder;
use zarrs::storage::ReadableWritableStorageTraits;

fn ledger() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| grana_store::Budget::shared().set_total(1 << 30));
}

fn directory(name: &str) -> PathBuf {
    let path =
        std::env::temp_dir().join(format!("grana-zarr-tables-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("the fixture directory is created");
    path.join("image.ome.zarr")
}

type Store = Arc<dyn ReadableWritableStorageTraits>;

fn group(store: &Store, path: &str, attributes: Value) {
    let mut builder = GroupBuilder::new();
    let mut map = Map::new();
    if let Value::Object(object) = attributes {
        map = object;
    }
    builder.attributes(map);
    builder
        .build(store.clone(), path)
        .expect("the fixture group builds")
        .store_metadata()
        .expect("the fixture group metadata writes");
}

fn fill<T>(
    store: &Store,
    path: &str,
    shape: &[u64],
    dtype: zarrs::array::DataType,
    fill: FillValue,
    values: &[T],
) where
    T: zarrs::array::Element,
{
    let array = ArrayBuilder::new(shape.to_vec(), shape.to_vec(), dtype, fill)
        .build(store.clone(), path)
        .expect("the fixture array builds");
    array.store_metadata().expect("the array metadata writes");
    let ranges: Vec<_> = shape.iter().map(|extent| 0..*extent).collect();
    array
        .store_array_subset(&ArraySubset::new_with_ranges(&ranges), values)
        .expect("the values write");
}

fn write_fixture(root: &Path) {
    let store: Store = Arc::new(FilesystemStore::new(root).expect("the fixture store opens"));
    group(
        &store,
        "/",
        json!({
            "ome": {
                "version": "0.5",
                "multiscales": [{
                    "name": "fixture",
                    "axes": [
                        { "name": "c", "type": "channel" },
                        { "name": "z", "type": "space", "unit": "micrometer" },
                        { "name": "y", "type": "space", "unit": "micrometer" },
                        { "name": "x", "type": "space", "unit": "micrometer" },
                    ],
                    "datasets": [{
                        "path": "0",
                        "coordinateTransformations": [
                            { "type": "scale", "scale": [1.0, 1.0, 1.0, 1.0] },
                        ],
                    }],
                }],
            },
        }),
    );
    fill::<u8>(
        &store,
        "/0",
        &[1, 2, 2, 2],
        uint8(),
        FillValue::from(0u8),
        &[3u8; 8],
    );
    group(&store, "/tables", json!({ "tables": ["cells"] }));
    group(
        &store,
        "/tables/cells",
        json!({
            "encoding-type": "anndata",
            "encoding-version": "0.1.0",
            "type": "feature_table",
            "instance_key": "label",
            "region": { "path": "../labels/cells" },
        }),
    );
    group(
        &store,
        "/tables/cells/obs",
        json!({
            "_index": "_index",
            "column-order": ["label", "state"],
            "encoding-type": "dataframe",
            "encoding-version": "0.2.0",
        }),
    );
    fill::<i64>(
        &store,
        "/tables/cells/obs/_index",
        &[2],
        int64(),
        FillValue::from(0i64),
        &[10, 20],
    );
    fill::<String>(
        &store,
        "/tables/cells/obs/label",
        &[2],
        string(),
        FillValue::from(String::new()),
        &["10".to_string(), "20".to_string()],
    );
    group(
        &store,
        "/tables/cells/obs/state",
        json!({ "encoding-type": "categorical", "encoding-version": "0.2.0" }),
    );
    fill::<String>(
        &store,
        "/tables/cells/obs/state/categories",
        &[2],
        string(),
        FillValue::from(String::new()),
        &["live".to_string(), "dead".to_string()],
    );
    fill::<i64>(
        &store,
        "/tables/cells/obs/state/codes",
        &[2],
        int64(),
        FillValue::from(-1i64),
        &[1, -1],
    );
    group(
        &store,
        "/tables/cells/var",
        json!({
            "_index": "_index",
            "column-order": [],
            "encoding-type": "dataframe",
            "encoding-version": "0.2.0",
        }),
    );
    fill::<String>(
        &store,
        "/tables/cells/var/_index",
        &[2],
        string(),
        FillValue::from(String::new()),
        &["area".to_string(), "mean".to_string()],
    );
    fill::<f32>(
        &store,
        "/tables/cells/X",
        &[2, 2],
        float32(),
        FillValue::from(0.0f32),
        &[1.5, 2.5, 3.5, 4.5],
    );
    group(
        &store,
        "/tables/cells/layers",
        json!({ "encoding-type": "dict", "encoding-version": "0.1.0" }),
    );
    group(
        &store,
        "/tables/cells/layers/counts",
        json!({
            "encoding-type": "csr_matrix",
            "encoding-version": "0.1.0",
            "shape": [2, 2],
        }),
    );
    fill::<f32>(
        &store,
        "/tables/cells/layers/counts/data",
        &[1],
        float32(),
        FillValue::from(0.0f32),
        &[5.0],
    );
    fill::<i64>(
        &store,
        "/tables/cells/layers/counts/indices",
        &[1],
        int64(),
        FillValue::from(0i64),
        &[1],
    );
    fill::<i64>(
        &store,
        "/tables/cells/layers/counts/indptr",
        &[3],
        int64(),
        FillValue::from(0i64),
        &[0, 0, 1],
    );
    group(
        &store,
        "/tables/cells/obsm",
        json!({ "encoding-type": "dict", "encoding-version": "0.1.0" }),
    );
    fill::<f32>(
        &store,
        "/tables/cells/obsm/spatial",
        &[2, 2],
        float32(),
        FillValue::from(0.0f32),
        &[1.0, 2.0, 3.0, 4.0],
    );
    group(
        &store,
        "/tables/cells/varm",
        json!({ "encoding-type": "dict", "encoding-version": "0.1.0" }),
    );
    fill::<f32>(
        &store,
        "/tables/cells/varm/pcs",
        &[2, 2],
        float32(),
        FillValue::from(0.0f32),
        &[7.0, 8.0, 9.0, 10.0],
    );
    group(
        &store,
        "/tables/cells/varp",
        json!({ "encoding-type": "dict", "encoding-version": "0.1.0" }),
    );
    group(
        &store,
        "/tables/cells/varp/corr",
        json!({
            "encoding-type": "csr_matrix",
            "encoding-version": "0.1.0",
            "shape": [2, 2],
        }),
    );
    fill::<f32>(
        &store,
        "/tables/cells/varp/corr/data",
        &[1],
        float32(),
        FillValue::from(0.0f32),
        &[0.5],
    );
    fill::<i64>(
        &store,
        "/tables/cells/varp/corr/indices",
        &[1],
        int64(),
        FillValue::from(0i64),
        &[1],
    );
    fill::<i64>(
        &store,
        "/tables/cells/varp/corr/indptr",
        &[3],
        int64(),
        FillValue::from(0i64),
        &[0, 0, 1],
    );
    group(
        &store,
        "/tables/cells/obsp",
        json!({ "encoding-type": "dict", "encoding-version": "0.1.0" }),
    );
    fill::<f32>(
        &store,
        "/tables/cells/obsp/knn",
        &[2, 2],
        float32(),
        FillValue::from(0.0f32),
        &[0.0, 1.0, 1.0, 0.0],
    );
}

#[test]
fn an_anndata_table_reads_with_its_columns_and_regions() {
    ledger();
    let root = directory("cells");
    write_fixture(&root);
    let image = Image::open(&root).expect("the table fixture opens");
    let tables = image.tables().expect("the tables read");
    assert_eq!(tables.tables().len(), 1);
    let table = tables.get("cells").expect("the cells table is listed");
    assert_eq!(table.kind.as_deref(), Some("feature_table"));
    assert_eq!(table.region_path.as_deref(), Some("labels/cells"));
    assert_eq!(table.instance_key.as_deref(), Some("label"));
    assert_eq!(table.row_count(), 2);
    assert_eq!(table.var.index_name, "_index");
    assert_eq!(
        table.instance_values(),
        Some(vec![
            Cell::Text("10".to_string()),
            Cell::Text("20".to_string())
        ])
    );
    assert_eq!(
        table.obs.column("state"),
        Some([Cell::Text("dead".to_string()), Cell::Missing].as_slice())
    );
    let x = table.x.as_ref().expect("the dense X reads");
    assert_eq!(x.value(1, 1), 4.5);
    assert_eq!(table.x_column("mean"), Some(vec![2.5, 4.5]));
    let layer = &table.layers[0].1;
    assert!(matches!(layer, Matrix::Csr { .. }));
    assert_eq!(layer.value(1, 1), 5.0);
    assert_eq!(layer.value(0, 1), 0.0);
    let spatial = &table.obsm[0].1;
    assert!(matches!(spatial, Embed::Matrix(_)));
    assert_eq!(spatial.rows(), 2);
    assert_eq!(table.varm.len(), 1);
    assert_eq!(table.varm[0].0, "pcs");
    assert!(matches!(table.varm[0].1, Embed::Matrix(ref matrix) if matrix.value(1, 0) == 9.0));
    assert_eq!(table.varp.len(), 1);
    assert_eq!(table.varp[0].0, "corr");
    assert!(matches!(table.varp[0].1, Matrix::Csr { .. }));
    assert_eq!(table.varp[0].1.value(1, 1), 0.5);
    assert_eq!(table.varp[0].1.value(0, 1), 0.0);
    assert_eq!(table.obsp.len(), 1);
    assert_eq!(table.obsp[0].0, "knn");
    assert_eq!(table.obsp[0].1.value(0, 1), 1.0);
    assert_eq!(table.obsp[0].1.value(1, 1), 0.0);
}

#[test]
fn an_image_without_tables_reads_an_empty_set() {
    ledger();
    let root = directory("bare");
    let store: Store = Arc::new(FilesystemStore::new(&root).expect("the fixture store opens"));
    group(
        &store,
        "/",
        json!({
            "ome": {
                "version": "0.5",
                "multiscales": [{
                    "name": "fixture",
                    "axes": [
                        { "name": "c", "type": "channel" },
                        { "name": "z", "type": "space", "unit": "micrometer" },
                        { "name": "y", "type": "space", "unit": "micrometer" },
                        { "name": "x", "type": "space", "unit": "micrometer" },
                    ],
                    "datasets": [{
                        "path": "0",
                        "coordinateTransformations": [
                            { "type": "scale", "scale": [1.0, 1.0, 1.0, 1.0] },
                        ],
                    }],
                }],
            },
        }),
    );
    fill::<u8>(
        &store,
        "/0",
        &[1, 2, 2, 2],
        uint8(),
        FillValue::from(0u8),
        &[1u8; 8],
    );
    let image = Image::open(&root).expect("the bare fixture opens");
    assert!(image.tables().expect("the empty tables read").is_empty());
}

#[test]
fn the_plate_sample_tables_match_their_deposited_values() {
    ledger();
    let root =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/data/plate_labels.ome.zarr");
    let image = Image::open_group(&root, "/B/03/0").expect("the plate field opens");
    let tables = image.tables().expect("the plate tables read");
    let names: Vec<&str> = tables
        .tables()
        .iter()
        .map(|table| table.name.as_str())
        .collect();
    assert_eq!(
        names,
        [
            "FOV_ROI_table",
            "well_ROI_table",
            "nuclei_ROI_table",
            "nuclei"
        ]
    );
    let nuclei = tables.get("nuclei").expect("the nuclei feature table");
    assert_eq!(nuclei.kind.as_deref(), Some("feature_table"));
    assert_eq!(nuclei.region_path.as_deref(), Some("labels/nuclei"));
    assert_eq!(nuclei.instance_key.as_deref(), Some("label"));
    assert_eq!(nuclei.row_count(), 1497);
    assert_eq!(
        nuclei.var.index.first(),
        Some(&Cell::Text("area".to_string()))
    );
    assert_eq!(
        nuclei
            .instance_values()
            .and_then(|values| values.first().cloned()),
        Some(Cell::Text("1".to_string()))
    );
    let mean = nuclei.x_column("mean_intensity").expect("the mean column");
    assert!(
        (mean[0] - 184.58).abs() < 0.01,
        "the first mean intensity: {mean:?}"
    );
    let roi = tables
        .get("nuclei_ROI_table")
        .expect("the nuclei roi table");
    assert_eq!(roi.kind.as_deref(), Some("masking_roi_table"));
    let x = roi.x_column("x_micrometer").expect("the roi x column");
    assert!((x[0] - 105.95).abs() < 0.01, "the first roi x: {x:?}");
    let fov = tables.get("FOV_ROI_table").expect("the fov roi table");
    assert_eq!(fov.row_count(), 2);
    let original = fov
        .x_column("x_micrometer_original")
        .expect("the fov origin");
    assert!(
        (original[0] + 1448.3).abs() < 0.1,
        "the first fov origin: {original:?}"
    );
    let well = tables.get("well_ROI_table").expect("the well roi table");
    assert_eq!(well.row_count(), 1);
}

fn write_broken_fixture(root: &Path) {
    let store: Store = Arc::new(FilesystemStore::new(root).expect("the fixture store opens"));
    group(
        &store,
        "/",
        json!({
            "ome": {
                "version": "0.5",
                "multiscales": [{
                    "name": "fixture",
                    "axes": [
                        { "name": "c", "type": "channel" },
                        { "name": "z", "type": "space" },
                        { "name": "y", "type": "space" },
                        { "name": "x", "type": "space" },
                    ],
                    "datasets": [{
                        "path": "0",
                        "coordinateTransformations": [
                            { "type": "scale", "scale": [1.0, 1.0, 1.0, 1.0] },
                        ],
                    }],
                }],
            },
        }),
    );
    fill::<u8>(
        &store,
        "/0",
        &[1, 2, 2, 2],
        uint8(),
        FillValue::from(0u8),
        &[3u8; 8],
    );
    group(&store, "/tables", json!({ "tables": ["cells"] }));
    group(
        &store,
        "/tables/cells",
        json!({ "encoding-type": "anndata", "encoding-version": "0.1.0" }),
    );
    for frame in ["obs", "var"] {
        group(
            &store,
            &format!("/tables/cells/{frame}"),
            json!({
                "_index": "_index",
                "column-order": [],
                "encoding-type": "dataframe",
                "encoding-version": "0.2.0",
            }),
        );
    }
    fill::<i64>(
        &store,
        "/tables/cells/obs/_index",
        &[2],
        int64(),
        FillValue::from(0i64),
        &[10, 20],
    );
    fill::<String>(
        &store,
        "/tables/cells/var/_index",
        &[1],
        string(),
        FillValue::from(String::new()),
        &["area".to_string()],
    );
    group(
        &store,
        "/tables/cells/obsp",
        json!({ "encoding-type": "dict", "encoding-version": "0.1.0" }),
    );
    fill::<f32>(
        &store,
        "/tables/cells/obsp/knn",
        &[3, 2],
        float32(),
        FillValue::from(0.0f32),
        &[0.0, 1.0, 1.0, 0.0, 0.0, 0.0],
    );
}

#[test]
fn an_obsp_entry_with_the_wrong_extent_is_rejected() {
    ledger();
    let root = directory("broken");
    write_broken_fixture(&root);
    let image = Image::open(&root).expect("the broken fixture opens");
    let error = image.tables().expect_err("the mismatched obsp is rejected");
    assert!(
        error.to_string().contains("knn"),
        "the rejection names the entry: {error}"
    );
}

fn serve(root: PathBuf) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("the fixture server binds");
    let port = listener.local_addr().expect("the fixture port").port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else {
                continue;
            };
            let root = root.clone();
            std::thread::spawn(move || {
                let mut received = Vec::new();
                let mut byte = [0u8; 1];
                while !received.ends_with(b"\r\n\r\n") && received.len() < 1 << 16 {
                    match stream.read(&mut byte) {
                        Ok(0) | Err(_) => return,
                        Ok(_) => received.push(byte[0]),
                    }
                }
                let head = String::from_utf8_lossy(&received).into_owned();
                let mut parts = head.split_whitespace();
                let method = parts.next().unwrap_or_default();
                let target = parts.next().unwrap_or_default();
                let key = target.split('?').next().unwrap_or_default();
                let relative = key.trim_start_matches('/');
                let path = root.join(
                    relative
                        .split('/')
                        .filter(|part| !part.is_empty() && *part != "..")
                        .collect::<PathBuf>(),
                );
                let (status, body) = match std::fs::read(&path) {
                    Ok(bytes) => ("200 OK", bytes),
                    Err(_) => ("404 Not Found", Vec::new()),
                };
                let head = format!(
                    "HTTP/1.1 {status}\r\ncontent-length: {}\r\ncontent-type: application/octet-stream\r\netag: \"fixture\"\r\nconnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                if method != "HEAD" {
                    let _ = stream.write_all(&body);
                }
            });
        }
    });
    format!("http://127.0.0.1:{port}/image.ome.zarr")
}

fn consolidate(root: &Path) {
    fn walk(directory: &Path, root: &Path, metadata: &mut Map<String, Value>) {
        for entry in std::fs::read_dir(directory).expect("the fixture lists") {
            let path = entry.expect("the fixture entry").path();
            if path.is_dir() {
                walk(&path, root, metadata);
            } else if path.file_name().and_then(|name| name.to_str()) == Some("zarr.json")
                && path != root.join("zarr.json")
            {
                let key = path
                    .strip_prefix(root)
                    .expect("the metadata lies under the fixture")
                    .components()
                    .map(|part| part.as_os_str().to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join("/");
                let value: Value = serde_json::from_str(
                    &std::fs::read_to_string(&path).expect("the metadata reads"),
                )
                .expect("the metadata parses");
                metadata.insert(key, value);
            }
        }
    }

    let mut metadata = Map::new();
    walk(root, root, &mut metadata);
    let path = root.join("zarr.json");
    let mut document: Value =
        serde_json::from_str(&std::fs::read_to_string(&path).expect("the root metadata reads"))
            .expect("the root metadata parses");
    document
        .as_object_mut()
        .expect("the root metadata is an object")
        .insert(
            "consolidated_metadata".to_string(),
            json!({
                "kind": "inline",
                "must_understand": false,
                "metadata": metadata,
            }),
        );
    std::fs::write(
        &path,
        serde_json::to_string_pretty(&document).expect("the consolidated metadata serializes"),
    )
    .expect("the consolidated metadata writes");
}

#[test]
fn a_remote_table_reads_every_mapping_from_consolidated_metadata() {
    ledger();
    let root = directory("remote");
    write_fixture(&root);
    consolidate(&root);
    let served = root.parent().expect("the fixture parent").to_path_buf();
    let url = serve(served);
    let store = grana_format::zarr::Root::remote(&url).expect("the remote root opens");
    let image = Image::open_root(store, "/").expect("the remote fixture opens");
    let tables = image.tables().expect("the remote tables read");
    let table = tables.get("cells").expect("the cells table is listed");
    assert_eq!(table.x_column("mean"), Some(vec![2.5, 4.5]));
    assert_eq!(
        table.obs.column("state"),
        Some([Cell::Text("dead".to_string()), Cell::Missing].as_slice())
    );
    assert_eq!(table.layers.len(), 1);
    assert_eq!(table.layers[0].0, "counts");
    assert_eq!(table.varm.len(), 1);
    assert_eq!(table.varp.len(), 1);
    assert_eq!(table.obsp.len(), 1);
    assert_eq!(table.obsm.len(), 1);
    assert_eq!(table.obsm[0].0, "spatial");
}

#[test]
fn a_remote_table_without_consolidated_metadata_is_refused() {
    ledger();
    let root = directory("remote-open");
    write_fixture(&root);
    let served = root.parent().expect("the fixture parent").to_path_buf();
    let url = serve(served);
    let store = grana_format::zarr::Root::remote(&url).expect("the remote root opens");
    let image = Image::open_root(store, "/").expect("the remote fixture opens");
    let error = image
        .tables()
        .expect_err("a remote store without consolidated metadata cannot list tables");
    assert!(
        error.to_string().contains("consolidated metadata"),
        "the refusal names the metadata gap: {error}"
    );
}
