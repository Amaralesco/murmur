use envconfig::Envconfig;
use murmur_common::telemetry::HasLogLevel;
use std::num::{NonZeroU64, NonZeroUsize};
use tracing::Level;

#[derive(Envconfig)]
pub struct Config {
    #[envconfig(default = "info")]
    pub log_level: Level,

    pub kafka_brokers: String,

    pub kafka_events_topic: String,

    #[envconfig(default = "murmur-ingestion-consumer")]
    pub group_id: String,

    /// ClickHouse HTTP address. No default, like the other addresses:
    /// `http://localhost:8123` from the host, `http://clickhouse:8123` from
    /// inside the Compose network.
    pub clickhouse_url: String,

    /// A batch is inserted when it reaches this many rows...
    #[envconfig(default = "100")]
    pub batch_max_rows: NonZeroUsize,

    /// ...or when its first row has waited this long.
    #[envconfig(default = "5")]
    pub batch_max_secs: NonZeroU64,
}

impl HasLogLevel for Config {
    fn log_level(&self) -> Level {
        self.log_level
    }
}
