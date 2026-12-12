use std::fmt::Write;

use super::{CURRENT, ENERGY, POWER, POWER_FACTOR, SENSORS, SENSOR_CHANNELS, VOLTAGE, blocks};
// The tests below reach RAW_DATA_LENGTH through `use super::*`.
#[cfg(test)]
use super::RAW_DATA_LENGTH;

/// One metric family: `# HELP`, `# TYPE` and its samples. Writes nothing when there are no samples.
fn family(out: &mut String, name: &str, kind: &str, help: &str, samples: &[(String, String)]) {
    if samples.is_empty() {
        return;
    }
    let _ = writeln!(out, "# HELP {name} {help}\n# TYPE {name} {kind}");
    for (labels, value) in samples {
        if labels.is_empty() {
            let _ = writeln!(out, "{name} {value}");
        } else {
            let _ = writeln!(out, "{name}{{{labels}}} {value}");
        }
    }
}

/// Non-finite values become 0, as before. `+ 0.0` turns -0 into 0.
fn format_value(number: f64) -> String {
    if number.is_finite() { (number + 0.0).to_string() } else { "0".to_string() }
}

/// Empty or unparsable fields become 0, as before.
fn format_number(number: &str) -> String {
    number.parse().map_or_else(|_| "0".to_string(), format_value)
}

pub fn process_metrics(data: &[Box<str>]) -> String {
    let mut current = Vec::new();
    let mut voltage = Vec::new();
    let mut power = Vec::new();
    let mut power_factor = Vec::new();
    let mut energy = Vec::new();
    let mut temperature = Vec::new();
    let mut humidity = Vec::new();
    let mut total_power: f64 = 0.0;
    let mut total_current: f64 = 0.0;

    for (index, block) in blocks(data).enumerate() {
        let address = index + 1;
        let labels = format!(r#"address="{address}""#);

        current.push((labels.clone(), format_number(&block[CURRENT])));
        voltage.push((labels.clone(), format_number(&block[VOLTAGE])));
        power.push((labels.clone(), format_number(&block[POWER])));
        power_factor.push((labels.clone(), format_number(&block[POWER_FACTOR])));
        energy.push((labels, format_number(&block[ENERGY])));

        total_power += block[POWER].parse::<f64>().unwrap_or(0.0);
        total_current += block[CURRENT].parse::<f64>().unwrap_or(0.0);

        for j in 0..SENSOR_CHANNELS {
            let index = SENSORS + (j * 3);
            if !block[index].is_empty() {
                let labels = format!(r#"address="{address}",channel="{}""#, j + 1);
                temperature.push((labels.clone(), format_number(&block[index + 1])));
                humidity.push((labels, format_number(&block[index + 2])));
            }
        }
    }

    let sensor_exists = vec![
        (r#"type="humidity""#.to_string(), (!humidity.is_empty() as u8).to_string()),
        (r#"type="temperature""#.to_string(), (!temperature.is_empty() as u8).to_string()),
    ];

    // Families in alphabetical order, as the old renderer sorted them.
    let mut out = String::new();
    family(&mut out, "current", "gauge", "Current in ampere", &current);
    family(&mut out, "energy_total", "counter", "Energy in kWh", &energy);
    family(&mut out, "humidity", "gauge", "Humidity in percent", &humidity);
    family(&mut out, "power", "gauge", "Power in watt", &power);
    family(&mut out, "power_factor", "gauge", "Power factor in ratio (0.0 - 1.0)", &power_factor);
    family(&mut out, "sensor_exists", "gauge", "Sensor exists (bool)", &sensor_exists);
    family(&mut out, "temperature", "gauge", "Temperature in celsius", &temperature);
    family(&mut out, "total_current", "gauge", "Total current in amperes", &[(String::new(), format_value(total_current))]);
    family(&mut out, "total_power", "gauge", "Total power consumption in watts", &[(String::new(), format_value(total_power))]);
    family(&mut out, "voltage", "gauge", "Voltage in volt", &voltage);

    tracing::debug!("Rendered {} bytes of metrics", out.len());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty_data() -> Vec<Box<str>> {
        vec!["".into(); RAW_DATA_LENGTH]
    }

    fn has_line(out: &str, line: &str) -> bool {
        out.lines().any(|l| l == line)
    }

    #[test]
    fn renders_known_fields() {
        let mut data = empty_data();
        data[10] = "1.5".into();
        data[11] = "220.1".into();
        data[12] = "330".into();
        data[13] = "0.95".into();
        data[14] = "12.25".into();
        data[15] = "1".into();
        data[16] = "24.5".into();
        data[17] = "60".into();
        data[63 + 10] = "2.5".into();
        data[63 + 12] = "550".into();
        let out = process_metrics(&data.into_boxed_slice());
        for line in [
            r#"current{address="1"} 1.5"#,
            r#"voltage{address="1"} 220.1"#,
            r#"power{address="1"} 330"#,
            r#"power_factor{address="1"} 0.95"#,
            r#"energy_total{address="1"} 12.25"#,
            "# TYPE energy_total counter",
            r#"current{address="2"} 2.5"#,
            r#"power{address="2"} 550"#,
            r#"current{address="32"} 0"#,
            r#"temperature{address="1",channel="1"} 24.5"#,
            r#"humidity{address="1",channel="1"} 60"#,
            r#"sensor_exists{type="temperature"} 1"#,
            r#"sensor_exists{type="humidity"} 1"#,
            "total_power 880",
            "total_current 4",
            "# TYPE current gauge",
        ] {
            assert!(has_line(&out, line), "missing {line}\n{out}");
        }
        assert_eq!(out.lines().filter(|l| l.starts_with("current{")).count(), 32);
        assert_eq!(out.lines().filter(|l| l.starts_with("temperature{")).count(), 1);
    }

    #[test]
    fn empty_fields_give_zeroes_and_no_sensors() {
        let out = process_metrics(&empty_data().into_boxed_slice());
        for line in [
            r#"current{address="1"} 0"#,
            r#"sensor_exists{type="temperature"} 0"#,
            r#"sensor_exists{type="humidity"} 0"#,
            "total_power 0",
            "total_current 0",
        ] {
            assert!(has_line(&out, line), "missing {line}\n{out}");
        }
        assert!(!out.contains("# HELP temperature"));
        assert!(!out.contains("# HELP humidity"));
    }

    #[test]
    fn non_numeric_and_non_finite_become_zero() {
        assert_eq!(format_number("abc"), "0");
        assert_eq!(format_number("NaN"), "0");
        assert_eq!(format_number("inf"), "0");
        assert_eq!(format_number("2.0"), "2");
        assert_eq!(format_number("0.5"), "0.5");
    }
}
