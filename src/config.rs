use crate::Error;

use serde::Deserialize;
use std::collections::HashMap;

#[derive(Debug, Deserialize)]
pub struct ScrapeConfigs {
    #[serde(default = "ScrapeConfigs::default_connect_timeout_seconds")]
    pub connect_timeout_seconds: u64,
    #[serde(default = "ScrapeConfigs::default_scrape_timeout_seconds")]
    pub scrape_timeout_seconds: u64,
}

impl ScrapeConfigs {
    fn default_scrape_timeout_seconds() -> u64 {
        10
    }

    fn default_connect_timeout_seconds() -> u64 {
        2
    }
}

#[derive(Clone, Deserialize)]
pub struct SnmpAuth {
    pub community: String,
}

#[derive(Clone, Deserialize)]
pub struct SnmpConfig {
    #[serde(default = "SnmpConfig::default_timeout_seconds")]
    pub timeout_seconds: u64,
    #[serde(default = "SnmpConfig::default_port")]
    pub port: u16,
    pub auths: HashMap<String, SnmpAuth>,
}

impl SnmpConfig {
    fn default_timeout_seconds() -> u64 {
        10
    }

    fn default_port() -> u16 {
        161
    }
}

#[derive(Deserialize)]
pub struct Config {
    #[serde(default = "Config::default_scrape_configs")]
    pub scrape_configs: ScrapeConfigs,
    #[serde(default = "Config::default_basic_auth_users")]
    pub basic_auth_users: HashMap<String, String>,
    #[serde(default)]
    pub base_path: String,
    #[serde(default)]
    pub snmp: Option<SnmpConfig>,
}

impl Config {
    fn default_basic_auth_users() -> HashMap<String, String> {
        HashMap::new()
    }

    fn default_scrape_configs() -> ScrapeConfigs {
        ScrapeConfigs {
            scrape_timeout_seconds: ScrapeConfigs::default_scrape_timeout_seconds(),
            connect_timeout_seconds: ScrapeConfigs::default_connect_timeout_seconds(),
        }
    }
}

impl Config {
    pub fn get_config() -> Result<Self, Error> {
        let config_file = std::env::var("CONFIG_FILE")
            .map_err(|e| {
                let error = format!("Environment variable `CONFIG_FILE` not found {}", e);
                tracing::error!("{}", error);
                error
            })?;

        let file = std::fs::File::open(config_file)
            .map_err(|e| {
                tracing::error!("failed to open config file: {}", e);
                e
            })?;

        let config: Config = yaml_serde::from_reader(file)?;

        Ok(config)
    }
}