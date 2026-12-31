use crate::config::SnmpConfig;

use super::{CURRENT, ENERGY, METRIC_STEP, POWER, POWER_FACTOR, RAW_DATA_LENGTH, SENSORS, VOLTAGE};

use snmp2::{AsyncSession, Oid, Value};
use std::time::Duration;
use tokio::time::timeout;

const ENTERPRISES: [u64; 2] = [59782, 42578];
const ELECTRICAL: [(usize, f64); 5] = [
    (VOLTAGE, 10.0),
    (CURRENT, 100.0),
    (POWER, 1.0),
    (POWER_FACTOR, 1000.0),
    (ENERGY, 1.0),
];
const SENSOR_SCALE: f64 = 10.0;
const ATTEMPT_TIMEOUT: Duration = Duration::from_secs(2);
const ATTEMPTS: usize = 2;

pub async fn fetch(host: &str, config: &SnmpConfig, community: &str) -> Result<Box<[Box<str>]>, String> {
    let mut agent = Agent { host, port: config.port, community, session: None };
    timeout(Duration::from_secs(config.timeout_seconds), agent.fetch_all())
        .await
        .unwrap_or_else(|_| Err(format!("not finished within {} seconds", config.timeout_seconds)))
}

struct Agent<'a> {
    host: &'a str,
    port: u16,
    community: &'a str,
    session: Option<AsyncSession>,
}

impl Agent<'_> {
    async fn fetch_all(&mut self) -> Result<Box<[Box<str>]>, String> {
        let mut data = vec![Box::<str>::default(); RAW_DATA_LENGTH].into_boxed_slice();
        let (enterprise, first) = self.detect().await?;
        fill_block(&mut data[..METRIC_STEP], &first).map_err(|e| format!("unit 1: {e}"))?;

        for (index, block) in data.as_chunks_mut::<METRIC_STEP>().0.iter_mut().enumerate().skip(1) {
            let unit = index as u64 + 1;
            let values = self.get_unit(enterprise, unit).await?;
            fill_block(block, &values).map_err(|e| format!("unit {unit}: {e}"))?;
        }
        Ok(data)
    }

    async fn detect(&mut self) -> Result<(u64, Vec<Option<i64>>), String> {
        for enterprise in ENTERPRISES {
            let values = self.get_unit(enterprise, 1).await?;
            if values[0].is_some() {
                return Ok((enterprise, values));
            }
        }
        Err("agent answered but knows none of the supported MIB versions".to_string())
    }

    async fn get_unit(&mut self, enterprise: u64, unit: u64) -> Result<Vec<Option<i64>>, String> {
        let mut error = String::new();
        for _ in 0..ATTEMPTS {
            error = match timeout(ATTEMPT_TIMEOUT, self.try_unit(enterprise, unit)).await {
                Ok(Ok(values)) => return Ok(values),
                Ok(Err(e)) => e,
                Err(_) => "no response".to_string(),
            };
            self.session = None;
        }
        Err(format!("unit {unit}: {error}"))
    }

    async fn try_unit(&mut self, enterprise: u64, unit: u64) -> Result<Vec<Option<i64>>, String> {
        let session = match &mut self.session {
            Some(session) => session,
            empty => empty.insert(
                AsyncSession::new_v2c((self.host, self.port), self.community.as_bytes(), 1)
                    .await
                    .map_err(|e| e.to_string())?,
            ),
        };

        let oids = unit_oids(enterprise, unit)?;
        let response = session
            .get_many(&oids.iter().collect::<Vec<_>>())
            .await
            .map_err(|e| e.to_string())?;
        if response.error_status != 0 {
            return Err(format!("agent returned error status {}", response.error_status));
        }

        let varbinds: Vec<_> = response.varbinds.collect();
        if !varbinds.iter().map(|(oid, _)| oid).eq(&oids) {
            return Err("response does not match the requested OIDs".to_string());
        }
        Ok(varbinds
            .into_iter()
            .map(|(_, value)| match value {
                Value::Integer(number) => Some(number),
                _ => None,
            })
            .collect())
    }
}

fn unit_oids(enterprise: u64, unit: u64) -> Result<Vec<Oid<'static>>, String> {
    (1..=5)
        .chain(15..=28)
        .map(|field| {
            Oid::from(&[1, 3, 6, 1, 4, 1, enterprise, 20, unit, field, 0]).map_err(|e| format!("{e:?}"))
        })
        .collect()
}

fn fill_block(block: &mut [Box<str>], values: &[Option<i64>]) -> Result<(), String> {
    let scaled = |number: i64, scale: f64| (number as f64 / scale).to_string().into_boxed_str();
    let (electrical, sensors) = values.split_at(ELECTRICAL.len());

    for ((index, scale), value) in ELECTRICAL.into_iter().zip(electrical) {
        block[index] = scaled(value.ok_or("electrical value missing")?, scale);
    }
    for (channel, pair) in sensors.as_chunks::<2>().0.iter().enumerate() {
        if let [Some(temperature), Some(humidity)] = *pair
            && (temperature, humidity) != (0, 0)
        {
            let index = SENSORS + channel * 3;
            block[index] = "1".into();
            block[index + 1] = scaled(temperature, SENSOR_SCALE);
            block[index + 2] = scaled(humidity, SENSOR_SCALE);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use snmp2::Pdu;
    use tokio::net::UdpSocket;

    const COMMUNITY: &str = "test-community";

    fn tlv(tag: u8, content: &[u8]) -> Vec<u8> {
        let [high, low] = (content.len() as u16).to_be_bytes();
        [&[tag, 0x82, high, low], content].concat()
    }

    async fn spawn_agent(answer: impl Fn(u64, u64, u64) -> Option<i64> + Send + 'static, mut drops: usize) -> SnmpConfig {
        let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let port = socket.local_addr().unwrap().port();
        tokio::spawn(async move {
            let mut packet = [0; 2048];
            loop {
                let (length, peer) = socket.recv_from(&mut packet).await.unwrap();
                if drops > 0 {
                    drops -= 1;
                    continue;
                }
                let request = Pdu::from_bytes(&packet[..length]).unwrap();
                let mut varbinds = Vec::new();
                for (oid, _) in request.varbinds.clone() {
                    let ids: Vec<u64> = oid.iter().unwrap().collect();
                    let value = match answer(ids[6], ids[8], ids[9]) {
                        Some(number) => tlv(0x02, &number.to_be_bytes()),
                        None => tlv(0x80, &[]),
                    };
                    varbinds.extend(tlv(0x30, &[tlv(0x06, oid.as_bytes()), value].concat()));
                }
                let zero = tlv(0x02, &[0]);
                let id = tlv(0x02, &request.req_id.to_be_bytes());
                let body = tlv(0xa2, &[id, zero.clone(), zero, tlv(0x30, &varbinds)].concat());
                let reply = tlv(0x30, &[tlv(0x02, &[1]), tlv(0x04, request.community), body].concat());
                socket.send_to(&reply, peer).await.unwrap();
            }
        });
        SnmpConfig { port, timeout_seconds: 10, auths: Default::default() }
    }

    fn reading(unit: u64, field: u64) -> Option<i64> {
        Some(match field {
            1 => 2305,
            2 => 125,
            3 => 280,
            4 => 975,
            5 => 1000 + unit as i64,
            27 if unit == 32 => 215,
            28 if unit == 32 => 480,
            _ => 0,
        })
    }

    #[tokio::test]
    async fn reads_every_unit_from_both_mib_versions() {
        for enterprise in ENTERPRISES {
            let config = spawn_agent(move |e, unit, field| (e == enterprise).then(|| reading(unit, field)).flatten(), 0).await;
            let data = fetch("127.0.0.1", &config, COMMUNITY).await.unwrap();
            assert_eq!(data.len(), RAW_DATA_LENGTH);

            let last = &data[31 * METRIC_STEP..];
            let electrical = [VOLTAGE, CURRENT, POWER, POWER_FACTOR, ENERGY].map(|index| &*last[index]);
            assert_eq!(electrical, ["230.5", "1.25", "280", "0.975", "1032"]);
            assert_eq!(last[SENSORS..SENSORS + 18].iter().filter(|field| !field.is_empty()).count(), 0);
            assert_eq!(last[SENSORS + 18..SENSORS + 21].iter().map(|field| &**field).collect::<Vec<_>>(), ["1", "21.5", "48"]);
            assert_eq!(&*data[ENERGY], "1001");
        }
    }

    #[tokio::test]
    async fn retries_after_a_lost_packet() {
        let config = spawn_agent(|_, unit, field| reading(unit, field), 1).await;
        assert!(fetch("127.0.0.1", &config, COMMUNITY).await.is_ok());
    }

    #[tokio::test]
    async fn fails_instead_of_reporting_zero_for_missing_data() {
        let unknown = spawn_agent(|_, _, _| None, 0).await;
        assert!(fetch("127.0.0.1", &unknown, COMMUNITY).await.unwrap_err().contains("MIB versions"));

        let missing_energy = spawn_agent(|_, unit, field| if (unit, field) == (7, 5) { None } else { reading(unit, field) }, 0).await;
        assert!(fetch("127.0.0.1", &missing_energy, COMMUNITY).await.unwrap_err().contains("unit 7"));
    }

    #[tokio::test]
    async fn silent_agent_fails_within_the_total_timeout() {
        let mut config = spawn_agent(|_, _, _| None, usize::MAX).await;
        config.timeout_seconds = 1;
        assert!(fetch("127.0.0.1", &config, COMMUNITY).await.unwrap_err().contains("1 seconds"));
    }
}
