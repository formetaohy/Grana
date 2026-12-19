use std::fmt::Write as _;

use grana_canvas::{Color, Theme};
use grana_chart::{Chart, DistributionStyle, Gates, Heading, Page, describe};
use grana_i18n::{Language, measure, object, report};
use grana_measure::{Aggregate, Column, Mask, MeasureView, Table, Window};

mod batch;
pub use batch::{BatchRecord, BatchReport, html as batch_html};

const CHART_NAMESPACE: &str = "grana-report-";
const STATISTICS: usize = 5;
const TREND_FRAMES: usize = 3;

const AXES: [&str; 3] = ["x", "y", "z"];

pub struct Report<'a> {
    pub title: &'a str,
    pub facts: &'a [(String, String)],
    pub thumbnail: Option<&'a [u8]>,
    pub sections: &'a [Section<'a>],
    pub steps: &'a [String],
    pub files: &'a [String],
    pub version: &'a str,
    pub created: &'a str,
    pub language: Language,
}

pub struct Section<'a> {
    pub name: &'a str,
    pub kind: &'a str,
    pub origin: &'a str,
    pub objects: usize,
    pub tracks: Option<usize>,
    pub table: &'a Table,
    pub file: &'a str,
}

pub fn html(report: &Report<'_>) -> Result<String, String> {
    let language = report.language;
    let mut page = document_open(report.title, language, report::share_tag(language));
    hero(&mut page, report);
    for (index, held) in report.sections.iter().enumerate() {
        section(&mut page, held, index, language)?;
    }
    steps(
        &mut page,
        report.steps,
        report::reproduce_title(language),
        report::reproduce_note(language),
    );
    files(&mut page, report.files, report::holds_title(language));
    close(
        &mut page,
        &report::footer(language, report.version, report.created),
    );
    Ok(page)
}

pub(super) fn document_open(title: &str, language: Language, tag: &str) -> String {
    let palette = Theme::dark().palette;
    let mut page = String::with_capacity(64 << 10);
    let _ = write!(
        page,
        "<!doctype html>\n<html lang=\"{}\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n<title>{}</title>\n<style>\n{}</style>\n</head>\n<body>\n",
        language.tag(),
        escape(title),
        style(palette)
    );
    let _ = write!(
        page,
        "<header class=\"masthead\"><span class=\"mark\"></span><span class=\"wordmark\">Grana</span><span class=\"tag\">{}</span></header>\n<main>\n",
        escape(tag)
    );
    page
}

pub(super) fn close(page: &mut String, footer: &str) {
    let _ = write!(
        page,
        "</main>\n<footer>{}</footer>\n</body>\n</html>\n",
        escape(footer)
    );
}

pub(super) fn steps(page: &mut String, entries: &[String], title: &str, note: &str) {
    if entries.is_empty() {
        return;
    }
    let _ = writeln!(
        page,
        "<section class=\"card\"><h2>{}</h2><ol class=\"steps\">",
        escape(title)
    );
    for step in entries {
        let _ = writeln!(page, "<li>{}</li>", escape(step));
    }
    let _ = writeln!(
        page,
        "</ol><p class=\"note\">{}</p></section>",
        escape(note)
    );
}

pub(super) fn files(page: &mut String, entries: &[String], title: &str) {
    if entries.is_empty() {
        return;
    }
    let _ = writeln!(
        page,
        "<section class=\"card\"><h2>{}</h2><ul class=\"files\">",
        escape(title)
    );
    for file in entries {
        let _ = writeln!(page, "<li>{}</li>", escape(file));
    }
    page.push_str("</ul></section>\n");
}

pub(super) fn chart_html(page: &Page, namespace: &str) -> Result<String, String> {
    let canvas =
        grana_page::canvas(page.size(), &page.marks()).map_err(|fault| fault.to_string())?;
    Ok(format!(
        "<div class=\"chart\">{}</div>\n",
        grana_vector::write_svg_inline(&canvas, namespace)
    ))
}

fn hero(page: &mut String, report: &Report<'_>) {
    let language = report.language;
    page.push_str("<section class=\"hero\">\n");
    match report.thumbnail {
        Some(png) => {
            let _ = writeln!(
                page,
                "<figure class=\"preview\"><img alt=\"{}\" src=\"data:image/png;base64,{}\"></figure>",
                escape(report::recorded_view_alt(language)),
                grana_vector::encode_base64(png)
            );
        }
        None => {
            let _ = writeln!(
                page,
                "<figure class=\"preview empty\">{}</figure>",
                escape(report::no_view(language))
            );
        }
    }
    let _ = write!(
        page,
        "<div class=\"lede\">\n<h1>{}</h1>\n<dl class=\"facts\">\n",
        escape(report.title)
    );
    for (label, value) in report.facts {
        let _ = writeln!(
            page,
            "<div><dt>{}</dt><dd>{}</dd></div>",
            escape(label),
            escape(value)
        );
    }
    page.push_str("</dl>\n</div>\n</section>\n");
}

fn section(
    page: &mut String,
    section: &Section<'_>,
    index: usize,
    language: Language,
) -> Result<(), String> {
    let objects = format!(
        "{} {}",
        count(section.objects),
        plural(language, section.objects)
    );
    let tracks = match section.tracks {
        Some(tracks) => format!(" · {} {}", count(tracks), plural_track(language, tracks)),
        None => String::new(),
    };
    let _ = write!(
        page,
        "<section class=\"card\"><div class=\"head\"><h2>{}</h2><span class=\"chip\">{}</span><span class=\"chip\">{}</span></div>\n<p class=\"meta\">{}{}</p>\n",
        escape(section.name),
        escape(&kind(language, section.kind)),
        escape(section.origin),
        objects,
        tracks
    );
    if let Some(column) = primary(section.table) {
        page.push_str("<div class=\"charts\">\n");
        page.push_str(&plot(
            Panel {
                table: section.table,
                column,
                view: MeasureView::Histogram,
                namespace: index,
            },
            language,
        )?);
        if frames(section.table) >= TREND_FRAMES {
            page.push_str(&plot(
                Panel {
                    table: section.table,
                    column,
                    view: MeasureView::Trend,
                    namespace: index + 1000,
                },
                language,
            )?);
        }
        page.push_str("</div>\n");
    }
    statistics(page, section.table, section.name, language);
    let file = escape(section.file);
    let link = format!("<a href=\"{file}\">{file}</a>");
    let _ = writeln!(
        page,
        "<p class=\"note\">{}</p></section>",
        report::every_object(language, &link)
    );
    Ok(())
}

fn kind(language: Language, name: &str) -> String {
    match name {
        "Spots" => object::spots(language),
        "Surfaces" => object::surfaces(language),
        "Filaments" => object::filaments(language),
        "Cells" => object::cells(language),
        other => other,
    }
    .to_string()
}

struct Panel<'a> {
    table: &'a Table,
    column: usize,
    view: MeasureView,
    namespace: usize,
}

fn plot(panel: Panel<'_>, language: Language) -> Result<String, String> {
    let gated = Mask::all(panel.table.rows());
    let Some(plot) = panel.table.plot(
        panel.view,
        [panel.column, panel.column],
        &gated,
        window(panel.table),
        None,
    ) else {
        return Ok(String::new());
    };
    let description = describe::plot(language, &plot, panel.table, None);
    let built = Chart {
        heading: Heading::new(description.title, description.y, description.x)
            .with_summary(description.summary)
            .with_empty(description.empty)
            .with_language(language),
        plot,
        gate: Gates::default(),
        highlight: None,
        distribution: DistributionStyle::Box,
    };
    let page = Page::Plot(Box::new(built));
    chart_html(&page, &format!("{CHART_NAMESPACE}{}-", panel.namespace))
}

fn statistics(page: &mut String, table: &Table, name: &str, language: Language) {
    let aggregates = aggregates(language);
    table.materialize_many(&(0..table.columns().len()).collect::<Vec<_>>());
    let columns = table
        .columns()
        .iter()
        .enumerate()
        .skip(table.identity_columns())
        .filter(|(_, column)| !position_key(column))
        .filter_map(|(index, column)| {
            let values = table.materialize(index);
            let present = values
                .iter()
                .filter_map(|value| value.present())
                .collect::<Vec<_>>();
            (!present.is_empty()).then_some((column, present, values.len()))
        })
        .collect::<Vec<_>>();
    if columns.is_empty() {
        return;
    }
    let _ = write!(
        page,
        "<details class=\"statistics\"><summary>{}</summary>\n<table>\n<thead><tr><th>{}</th>",
        escape(&report::statistics_of(language, name)),
        escape(report::measurement(language))
    );
    let _ = write!(page, "<th>{}</th>", escape(report::unit(language)));
    for (label, _) in &aggregates {
        let _ = write!(page, "<th>{label}</th>");
    }
    let _ = write!(
        page,
        "<th>{}</th></tr></thead>\n<tbody>\n",
        escape(report::support_label(language))
    );
    for (column, values, rows) in columns {
        let decimals = column.decimals();
        let _ = write!(
            page,
            "<tr><td>{}</td>",
            escape(&measure::column(language, column.label()))
        );
        let _ = write!(
            page,
            "<td class=\"unit\">{}</td>",
            escape(column.unit().suffix())
        );
        for (_, aggregate) in &aggregates {
            let measured = aggregate.apply(&values);
            let _ = write!(
                page,
                "<td>{}</td>",
                number(measured.present().unwrap_or(f64::NAN), decimals)
            );
        }
        let _ = writeln!(
            page,
            "<td>{}</td></tr>",
            support(values.len(), rows, language)
        );
    }
    let _ = write!(
        page,
        "</tbody>\n</table>\n</details>\n<p class=\"note\">{}</p>\n",
        escape(&report::statistics_note(language, name))
    );
}

fn support(present: usize, rows: usize, language: Language) -> String {
    if present == rows {
        rows.to_string()
    } else {
        report::support(language, present, rows)
    }
}

fn aggregates(language: Language) -> [(&'static str, Aggregate); STATISTICS] {
    [
        (measure::aggregate_mean(language), Aggregate::MEAN),
        (measure::aggregate_deviation(language), Aggregate::DEVIATION),
        (
            measure::aggregate_median(language),
            Aggregate::quantile(50).expect("the median is a catalog quantile"),
        ),
        (measure::aggregate_minimum(language), Aggregate::MINIMUM),
        (measure::aggregate_maximum(language), Aggregate::MAXIMUM),
    ]
}

fn primary(table: &Table) -> Option<usize> {
    let columns = table.columns();
    let preferred = [
        grana_measure::volume_key("volume"),
        grana_measure::length_key("length"),
        grana_measure::length_key("diameter"),
        grana_measure::area_key("area"),
        grana_measure::length_key("max_diameter"),
        grana_measure::volume_key("hull_volume"),
        grana_measure::volume_key("nucleus_volume"),
        grana_measure::volume_key("cytoplasm_volume"),
        "sphericity".to_string(),
        "nucleus_sphericity".to_string(),
        "contrast".to_string(),
        "nuclear_ratio".to_string(),
    ];
    for key in preferred {
        if let Some(index) = table.column(&key)
            && spread(table, index)
        {
            return Some(index);
        }
    }
    let intensity = (table.identity_columns()..columns.len())
        .find(|index| columns[*index].key().ends_with("_mean") && spread(table, *index));
    intensity.or_else(|| {
        (table.identity_columns()..columns.len())
            .find(|index| !positional(columns, *index) && spread(table, *index))
    })
}

fn positional(columns: &[Column], index: usize) -> bool {
    AXES.contains(&columns[index].key())
}

fn position_key(column: &Column) -> bool {
    AXES.iter()
        .any(|axis| column.key() == grana_measure::length_key(axis))
}

fn spread(table: &Table, column: usize) -> bool {
    table.extent(column).is_some_and(|(low, high)| high > low)
}

fn window(table: &Table) -> Window {
    let mut low = [f32::INFINITY; 3];
    let mut high = [f32::NEG_INFINITY; 3];
    for (axis, name) in AXES.iter().enumerate() {
        let Some(column) = table
            .column(&grana_measure::length_key(name))
            .and_then(|column| table.extent(column))
        else {
            continue;
        };
        low[axis] = column.0 as f32;
        high[axis] = column.1 as f32;
    }
    if low.iter().chain(&high).all(|value| value.is_finite())
        && let Some(window) = Window::new(low, high)
    {
        return window;
    }
    Window::new([-1.0; 3], [1.0; 3]).expect("the fallback window spans a unit box")
}

fn frames(table: &Table) -> usize {
    let mut times = (0..table.rows())
        .filter_map(|row| table.observation(row).time())
        .collect::<Vec<_>>();
    times.sort_unstable();
    times.dedup();
    times.len()
}

fn count(value: usize) -> String {
    grana_measure::count(value)
}

fn plural(language: Language, value: usize) -> &'static str {
    if value == 1 {
        report::object_one(language)
    } else {
        report::object_many(language)
    }
}

fn plural_track(language: Language, value: usize) -> String {
    if value == 1 {
        report::track_one(language)
    } else {
        report::track_many(language)
    }
    .to_string()
}

pub(super) fn number(value: f64, decimals: u8) -> String {
    if !value.is_finite() {
        return "—".to_string();
    }
    let magnitude = value.abs();
    if magnitude != 0.0 && !(0.001..100_000.0).contains(&magnitude) {
        return grana_measure::scientific(value);
    }
    grana_measure::number(value, usize::from(decimals))
}

pub(super) fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            _ => escaped.push(character),
        }
    }
    escaped
}

fn hex(color: Color) -> String {
    let channel = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!(
        "#{:02x}{:02x}{:02x}",
        channel(color.red),
        channel(color.green),
        channel(color.blue)
    )
}

fn style(palette: grana_canvas::Palette) -> String {
    format!(
        ":root{{color-scheme:dark;--surface:{surface};--surface-low:{surface_low};--surface-high:{surface_high};--on-surface:{on_surface};--variant:{on_surface_variant};--outline-variant:{outline_variant};--primary:{primary};--primary-container:{primary_container};--on-primary-container:{on_primary_container};--tertiary:{tertiary}}}\n\
*{{box-sizing:border-box}}\n\
html,body{{margin:0;padding:0}}\n\
body{{background:var(--surface);color:var(--on-surface);font-family:Geist,'Segoe UI Variable Text','Segoe UI',system-ui,sans-serif;font-size:15px;line-height:1.55;-webkit-font-smoothing:antialiased;max-width:1680px;margin:auto}}\n\
.masthead{{display:flex;align-items:center;gap:12px;padding:20px clamp(20px,5vw,72px) 8px;color:var(--variant);font-size:13px;letter-spacing:.08em;text-transform:uppercase}}\n\
.mark{{width:22px;height:22px;position:relative}}\n\
.mark::after{{content:'';position:absolute;left:6px;top:2px;width:14px;height:9px;border-radius:2px;background:var(--primary);box-shadow:0 0 0 1px var(--surface),-3px 4px var(--on-surface),-3px 4px 0 1px var(--surface),-6px 8px var(--variant)}}\n\
.wordmark{{color:var(--on-surface);font-weight:600;letter-spacing:.16em}}\n\
.tag{{margin-left:auto}}\n\
main{{padding:8px clamp(20px,5vw,72px) 56px;display:flex;flex-direction:column;gap:20px}}\n\
.hero{{display:grid;grid-template-columns:minmax(0,1.35fr) minmax(0,1fr);gap:24px;align-items:stretch}}\n\
.hero.single{{grid-template-columns:minmax(0,1fr)}}\n\
@media (max-width:820px){{.hero{{grid-template-columns:1fr}}}}\n\
.preview{{margin:0;border-radius:8px;overflow:hidden;background:#000;min-height:220px;display:flex;align-items:center;justify-content:center}}\n\
.preview img{{display:block;width:100%;height:100%;object-fit:contain}}\n\
.preview.empty{{color:var(--variant);font-size:13px}}\n\
.lede{{display:flex;flex-direction:column;justify-content:center;gap:14px}}\n\
h1{{margin:0;font:normal clamp(32px,4vw,60px)/1.05 Georgia,'Times New Roman',serif;letter-spacing:-.035em;overflow-wrap:anywhere}}\n\
h2{{margin:0;font-size:20px;font-weight:550;letter-spacing:-.02em}}\n\
.facts{{margin:0;display:flex;flex-direction:column;gap:2px;font-size:14px}}\n\
.facts div{{display:flex;justify-content:space-between;gap:16px;padding:5px 0;border-bottom:1px solid var(--outline-variant)}}\n\
.facts div:last-child{{border-bottom:0}}\n\
.facts dt{{color:var(--variant)}}\n\
.facts dd{{margin:0;text-align:right;font-variant-numeric:tabular-nums;overflow-wrap:anywhere}}\n\
.card{{background:var(--surface-low);border-radius:10px;padding:26px clamp(18px,3vw,30px);display:flex;flex-direction:column;gap:18px}}\n\
.head{{display:flex;align-items:center;gap:10px;flex-wrap:wrap}}\n\
.chip{{padding:3px 8px;border-radius:3px;background:var(--surface-high);color:var(--variant);font-size:12px;letter-spacing:.03em}}\n\
.facts dd,td:not(:first-child),.chip{{font-family:'Geist Mono',Consolas,monospace}}\n\
.head .chip:first-of-type{{background:var(--primary-container);color:var(--on-primary-container)}}\n\
.meta{{margin:0;color:var(--variant);font-size:13.5px}}\n\
.charts{{display:grid;grid-template-columns:repeat(auto-fit,minmax(min(100%,320px),1fr));gap:16px}}\n\
.chart{{border-radius:6px;overflow:hidden;background:var(--surface);min-width:0}}\n\
.chart svg{{display:block;width:100%;height:auto}}\n\
.statistics{{border-top:1px solid var(--outline-variant);padding-top:12px}}\n\
.statistics summary{{cursor:pointer;color:var(--primary);font-size:13.5px;letter-spacing:.02em}}\n\
table{{width:100%;border-collapse:collapse;margin-top:10px;font-size:13px;font-variant-numeric:tabular-nums}}\n\
th,td{{text-align:right;padding:6px 8px;border-bottom:1px solid var(--outline-variant);white-space:nowrap}}\n\
th{{color:var(--variant);font-weight:500;font-size:12px;letter-spacing:.04em;text-transform:uppercase}}\n\
th:first-child,td:first-child{{text-align:left;white-space:normal}}\n\
td.unit{{color:var(--variant);text-align:left;width:1%}}\n\
tbody tr:last-child td{{border-bottom:0}}\n\
.note{{margin:0;color:var(--variant);font-size:13px}}\n\
a{{color:var(--tertiary);text-decoration:none;border-bottom:1px solid var(--outline-variant)}}\n\
a:hover{{border-bottom-color:var(--tertiary)}}\n\
.steps,.files{{margin:0;padding-left:22px;color:var(--on-surface);font-size:14px}}\n\
.steps li,.files li{{padding:3px 0}}\n\
.files{{column-count:2;column-gap:28px;padding-left:20px}}\n\
@media (max-width:720px){{.files{{column-count:1}}}}\n\
.datasets{{display:grid;grid-template-columns:repeat(auto-fill,minmax(240px,1fr));gap:14px}}\n\
.dataset{{border-radius:6px;background:var(--surface);overflow:hidden;display:flex;flex-direction:column}}\n\
.dataset figure{{margin:0;aspect-ratio:16/10;background:var(--surface-high);display:flex;align-items:center;justify-content:center;color:var(--variant);font-size:12.5px}}\n\
.dataset figure img{{display:block;width:100%;height:100%;object-fit:contain;background:#000}}\n\
.dataset .body{{padding:12px 14px 14px;display:flex;flex-direction:column;gap:8px}}\n\
.dataset h3{{margin:0;font-size:15px;font-weight:600;overflow-wrap:anywhere}}\n\
.dataset .facts{{font-size:12.5px;gap:0}}\n\
.dataset .facts div{{padding:3px 0}}\n\
.dataset .facts div:last-child{{border-bottom:0}}\n\
.scroll{{overflow-x:auto}}\n\
details.tests{{border-top:1px solid var(--outline-variant);padding-top:12px}}\n\
details.tests summary{{cursor:pointer;color:var(--primary);font-size:13.5px;letter-spacing:.02em}}\n\
footer{{padding:0 clamp(20px,5vw,72px) 48px;color:var(--variant);font-size:12.5px;line-height:1.7;max-width:1100px}}\n",
        surface = hex(palette.surface()),
        surface_low = hex(palette.surface_container_low()),
        surface_high = hex(palette.surface_container_high()),
        on_surface = hex(palette.on_surface()),
        on_surface_variant = hex(palette.on_surface_variant()),
        outline_variant = hex(palette.outline_variant()),
        primary = hex(palette.primary()),
        primary_container = hex(palette.primary_container()),
        on_primary_container = hex(palette.on_primary_container()),
        tertiary = hex(palette.tertiary()),
    )
}
