mod config;
mod row;

use crate::config::Config;
use crate::row::EventRow;

use anyhow::Context;
use clickhouse::Client;
use murmur_common::jetstream::JetstreamMessage;
use murmur_common::shutdown::Shutdown;
use rdkafka::config::{ClientConfig, RDKafkaLogLevel};
use rdkafka::consumer::stream_consumer::StreamConsumer;
use rdkafka::consumer::{CommitMode, Consumer};
use rdkafka::message::Message;
use rdkafka::{Offset, TopicPartitionList};
use std::collections::HashMap;
use std::time::Duration;
use tokio::time::{sleep_until, Instant};
use tracing::{debug, info, trace, warn};

const TABLE: &str = "murmur.events";

/// A hung ClickHouse must become an error, not a consumer that waits forever.
const INSERT_TIMEOUT: Duration = Duration::from_secs(30);

/// What has been read from Kafka and not yet committed.
#[derive(Default)]
struct Batch {
    rows: Vec<EventRow>,
    /// Per partition, the offset to resume from once this batch has landed.
    next_offsets: HashMap<i32, i64>,
    /// Set by the first message, so a quiet stream still flushes.
    deadline: Option<Instant>,
}

/// Inserts the batch, then commits its offsets. The order is the point: a
/// failed insert returns before the commit, so Kafka redelivers the batch.
async fn flush(
    batch: &mut Batch,
    client: &Client,
    consumer: &StreamConsumer,
    topic: &str,
) -> anyhow::Result<()> {
    if !batch.rows.is_empty() {
        let mut insert = client
            .insert(TABLE)?
            .with_timeouts(Some(INSERT_TIMEOUT), Some(INSERT_TIMEOUT));
        for row in &batch.rows {
            insert.write(row).await.context("could not encode a row")?;
        }
        insert
            .end()
            .await
            .context("insert failed, offsets not committed")?;
        debug!("inserted {} rows", batch.rows.len());
    }

    if !batch.next_offsets.is_empty() {
        let mut offsets = TopicPartitionList::new();
        for (&partition, &next) in &batch.next_offsets {
            offsets.add_partition_offset(topic, partition, Offset::Offset(next))?;
        }
        // A lost commit only costs duplicates, which the table absorbs.
        if let Err(e) = consumer.commit(&offsets, CommitMode::Sync) {
            warn!("could not commit offsets: {e}");
        }
    }

    *batch = Batch::default();
    Ok(())
}

async fn consume(config: &Config) -> anyhow::Result<()> {
    let consumer: StreamConsumer = ClientConfig::new()
        .set("group.id", &config.group_id)
        .set("bootstrap.servers", &config.kafka_brokers)
        .set("enable.partition.eof", "false")
        .set("session.timeout.ms", "6000")
        .set("enable.auto.commit", "false")
        .set("enable.auto.offset.store", "false")
        .set("auto.offset.reset", "earliest")
        .set_log_level(RDKafkaLogLevel::Debug)
        .create()
        .with_context(|| {
            format!(
                "could not create a Kafka consumer for {}",
                config.kafka_brokers
            )
        })?;
    consumer
        .subscribe(&[config.kafka_events_topic.as_str()])
        .with_context(|| format!("could not subscribe to {}", config.kafka_events_topic))?;

    let client = Client::default().with_url(&config.clickhouse_url);
    let mut shutdown = Shutdown::new().context("could not listen for shutdown signals")?;
    let mut batch = Batch::default();
    let max_wait = Duration::from_secs(config.batch_max_secs.get());

    loop {
        let deadline = batch.deadline;
        tokio::select! {
            _ = shutdown.recv() => break,
            _ = sleep_until(deadline.unwrap_or_else(Instant::now)), if deadline.is_some() => {
                flush(&mut batch, &client, &consumer, &config.kafka_events_topic).await?;
            }
            received = consumer.recv() => {
                let message = match received {
                    Ok(message) => message,
                    Err(e) => {
                        warn!("Kafka error: {e}");
                        continue;
                    }
                };
                trace!(
                    "partition {} offset {} key {:?}",
                    message.partition(),
                    message.offset(),
                    message.key_view::<str>()
                );

                // A message that cannot be parsed never will be: skip it, but
                // let its offset move on with the batch.
                let payload = message.payload().unwrap_or_default();
                match serde_json::from_slice::<JetstreamMessage>(payload) {
                    Ok(parsed) => batch.rows.push(parsed.into()),
                    Err(e) => warn!(
                        "skipping unparseable message at partition {} offset {}: {e}",
                        message.partition(),
                        message.offset()
                    ),
                }
                batch.next_offsets.insert(message.partition(), message.offset() + 1);
                batch.deadline.get_or_insert_with(|| Instant::now() + max_wait);

                if batch.rows.len() >= config.batch_max_rows.get() {
                    flush(&mut batch, &client, &consumer, &config.kafka_events_topic).await?;
                }
            }
        }
    }

    info!("shutting down, flushing {} rows", batch.rows.len());
    flush(&mut batch, &client, &consumer, &config.kafka_events_topic).await?;
    info!("stopped cleanly");
    Ok(())
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let config: Config = murmur_common::telemetry::bootstrap()?;

    consume(&config).await
}
