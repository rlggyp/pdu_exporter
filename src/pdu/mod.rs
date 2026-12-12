pub mod client;
pub mod handler;
pub mod metrics;

const RAW_DATA_LENGTH: usize = 2016;
const METRIC_STEP: usize = 63;

// Field offsets inside one METRIC_STEP-sized block of status.cgi.
const NAME: usize = 1;
const CURRENT: usize = 10;
const VOLTAGE: usize = 11;
const POWER: usize = 12;
const POWER_FACTOR: usize = 13;
const ENERGY: usize = 14;
// Per channel: [marker, temperature, humidity].
const SENSORS: usize = 15;
const SENSOR_CHANNELS: usize = 16;

const _: () = assert!(SENSORS + SENSOR_CHANNELS * 3 <= METRIC_STEP);

/// One slice per PDU address. Fields past RAW_DATA_LENGTH are ignored.
fn blocks(data: &[Box<str>]) -> impl Iterator<Item = &[Box<str>; METRIC_STEP]> {
    data.as_chunks::<METRIC_STEP>().0.iter().take(RAW_DATA_LENGTH / METRIC_STEP)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_cover_exactly_the_raw_data() {
        let data: Vec<Box<str>> = (0..RAW_DATA_LENGTH + 100).map(|i| i.to_string().into()).collect();
        let all: Vec<_> = blocks(&data).collect();
        assert_eq!(all.len(), 32);
        assert!(all.iter().all(|b| b.len() == METRIC_STEP));
        assert_eq!(&*all[31][NAME], (31 * METRIC_STEP + NAME).to_string());
    }
}
