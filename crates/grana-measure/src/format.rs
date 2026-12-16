use crate::Unit;

pub fn number(value: f64, decimals: usize) -> String {
    format!("{value:.decimals$}")
}

pub fn significant(value: f64, digits: usize) -> String {
    assert!(
        (1..=9).contains(&digits),
        "a significant readout holds one to nine digits"
    );
    if !value.is_finite() {
        return value.to_string();
    }
    if value == 0.0 {
        return "0".to_string();
    }
    let magnitude = value.abs().log10().floor() as i32;
    if !(-6..=12).contains(&magnitude) {
        return scientific(value);
    }
    let decimals = (digits as i32 - 1 - magnitude).clamp(0, 12) as usize;
    let text = format!("{value:.decimals$}");
    let trimmed = if decimals > 0 {
        text.trim_end_matches('0').trim_end_matches('.')
    } else {
        text.as_str()
    };
    match trimmed {
        "-0" => "0".to_string(),
        other => other.to_string(),
    }
}

pub fn optional(value: Option<f64>, decimals: usize) -> String {
    match value {
        Some(value) => number(value, decimals),
        None => String::new(),
    }
}

pub fn with_unit(value: f64, unit: Unit, decimals: usize) -> String {
    let number = number(value, decimals);
    match unit.suffix() {
        "" => number,
        suffix => format!("{number} {suffix}"),
    }
}

pub fn scientific(value: f64) -> String {
    let text = format!("{value:.3e}");
    let Some((mantissa, exponent)) = text.split_once('e') else {
        return text;
    };
    let exponent = exponent
        .parse::<i32>()
        .expect("a formatted exponent is an integer");
    format!("{mantissa}e{exponent:+03}")
}

pub fn count(value: usize) -> String {
    let digits = value.to_string();
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}
