//! JSON Canonicalization Scheme and the environment redaction in core IPC §2.8.

use serde_json::{Number, Value};
use sha2::{Digest, Sha256};

use super::{JsonObject, StoreError};

/// SHA-256 of validated operation arguments, canonicalized after redacting
/// environment values (§2.8).
pub fn hash_arguments(args: &JsonObject) -> Result<[u8; 32], StoreError> {
    let mut args = args.clone();
    if let Some(Value::Array(entries)) = args.get_mut("env") {
        for entry in entries {
            if let Some(value) = entry.get_mut("value") {
                *value = Value::String(String::new());
            }
        }
    }
    let mut canonical = String::new();
    write_value(&mut canonical, &Value::Object(args))?;
    Ok(Sha256::digest(canonical.as_bytes()).into())
}

fn write_value(output: &mut String, value: &Value) -> Result<(), StoreError> {
    match value {
        Value::Null => output.push_str("null"),
        Value::Bool(true) => output.push_str("true"),
        Value::Bool(false) => output.push_str("false"),
        Value::String(text) => output.push_str(&serde_json::to_string(text)?),
        Value::Number(number) => write_number(output, number)?,
        Value::Array(items) => {
            output.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    output.push(',');
                }
                write_value(output, item)?;
            }
            output.push(']');
        }
        Value::Object(fields) => {
            let mut fields: Vec<_> = fields.iter().collect();
            fields.sort_unstable_by(|(left, _), (right, _)| {
                left.encode_utf16().cmp(right.encode_utf16())
            });
            output.push('{');
            for (index, (key, value)) in fields.into_iter().enumerate() {
                if index > 0 {
                    output.push(',');
                }
                output.push_str(&serde_json::to_string(key)?);
                output.push(':');
                write_value(output, value)?;
            }
            output.push('}');
        }
    }
    Ok(())
}

fn write_number(output: &mut String, number: &Number) -> Result<(), StoreError> {
    const ERROR: StoreError = StoreError::InvalidData("number is outside the JCS domain");
    let number = number.as_f64().ok_or(ERROR)?;
    if number == 0.0 {
        output.push('0');
        return Ok(());
    }
    if number.is_sign_negative() {
        output.push('-');
    }

    // serde_json supplies the shortest round-tripping digits. JCS uses
    // ECMAScript's decimal/exponent thresholds independent of that format.
    let shortest = Number::from_f64(number.abs()).ok_or(ERROR)?.to_string();
    let (mantissa, exponent) = match shortest.split_once(['e', 'E']) {
        Some((mantissa, exponent)) => (mantissa, exponent.parse::<i32>().map_err(|_| ERROR)?),
        None => (shortest.as_str(), 0),
    };
    let point = mantissa.find('.').unwrap_or(mantissa.len()) as i32;
    let digits = mantissa.replace('.', "");
    let trimmed = digits.trim_start_matches('0');
    let point = point + exponent - (digits.len() - trimmed.len()) as i32;
    let digits = trimmed.trim_end_matches('0');

    match point {
        1..=21 => {
            let point = point as usize;
            if point < digits.len() {
                output.push_str(&digits[..point]);
                output.push('.');
                output.push_str(&digits[point..]);
            } else {
                output.push_str(digits);
                output.extend(std::iter::repeat_n('0', point - digits.len()));
            }
        }
        -5..=0 => {
            output.push_str("0.");
            output.extend(std::iter::repeat_n('0', (-point) as usize));
            output.push_str(digits);
        }
        _ => {
            output.push_str(&digits[..1]);
            if digits.len() > 1 {
                output.push('.');
                output.push_str(&digits[1..]);
            }
            output.push('e');
            if point > 0 {
                output.push('+');
            }
            output.push_str(&(point - 1).to_string());
        }
    }
    Ok(())
}
