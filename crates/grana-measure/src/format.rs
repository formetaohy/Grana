use crate::Unit;

pub fn number(value: f64, decimals: usize) -> String {
    format!("{value:.decimals$}")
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
