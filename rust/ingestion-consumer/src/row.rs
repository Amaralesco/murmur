//! One row of `murmur.events`, and how a Jetstream message becomes one.

use chrono::{DateTime, Datelike, Utc};
use clickhouse::Row;
use murmur_common::jetstream::{JetstreamMessage, Operation};
use serde::Serialize;

/// Field names are the column names, and `RowBinary` carries no type
/// information, so every type here must match `clickhouse/schema.sql`.
/// `murmur_ingested_at` is left out so the table's `DEFAULT` applies.
#[derive(Row, Serialize, Debug)]
pub struct EventRow {
    pub uri: String,
    pub did: String,
    pub collection: String,
    pub rkey: String,
    pub seq: u64,
    /// `Enum8` on the wire is its integer value, not its name.
    pub operation: i8,
    pub cid: Option<String>,
    pub rev: String,
    #[serde(with = "clickhouse::serde::chrono::datetime64::micros")]
    pub jetstream_event_at: DateTime<Utc>,
    #[serde(with = "clickhouse::serde::chrono::datetime64::millis::option")]
    pub client_created_at: Option<DateTime<Utc>>,
    pub text: Option<String>,
}

impl From<JetstreamMessage> for EventRow {
    fn from(message: JetstreamMessage) -> Self {
        let commit = message.payload;
        let uri = commit.uri();
        let (text, created_at) = match commit.record {
            Some(record) => (record.text, record.created_at),
            None => (None, None),
        };

        Self {
            uri,
            did: commit.did,
            collection: commit.collection,
            rkey: commit.rkey,
            seq: commit.seq,
            // Must match the Enum8 in schema.sql.
            operation: match commit.operation {
                Operation::Create => 1,
                Operation::Update => 2,
                Operation::Delete => 3,
            },
            cid: commit.cid,
            rev: commit.rev,
            jetstream_event_at: commit.time,
            client_created_at: created_at.as_deref().and_then(parse_client_time),
            text,
        }
    }
}

/// `createdAt` comes from the user's device. One that does not parse, or falls
/// outside what the column can hold, is stored as NULL rather than failing the
/// row (and with it the whole batch).
fn parse_client_time(value: &str) -> Option<DateTime<Utc>> {
    let parsed = DateTime::parse_from_rfc3339(value)
        .ok()?
        .with_timezone(&Utc);
    // DateTime64 covers 1900-01-01 to 2299-12-31.
    (1900..=2299).contains(&parsed.year()).then_some(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(payload: &str) -> EventRow {
        let message: JetstreamMessage =
            serde_json::from_str(&format!("{{\"payload\":{payload}}}")).unwrap();
        message.into()
    }

    const HEAD: &str = r#""did":"did:plc:a","collection":"app.bsky.feed.post","rkey":"k","rev":"r","seq":7,"time":"2026-10-02T17:00:00.123456Z""#;

    #[test]
    fn a_create_fills_every_column() {
        let r = row(&format!(
            r#"{{{HEAD},"operation":"create","cid":"c","record":{{"text":"olá","createdAt":"2026-10-02T18:00:00.5+01:00"}}}}"#
        ));
        assert_eq!(r.uri, "at://did:plc:a/app.bsky.feed.post/k");
        assert_eq!(r.operation, 1);
        assert_eq!(r.jetstream_event_at.timestamp_subsec_micros(), 123_456);
        assert_eq!(
            r.client_created_at.unwrap().to_rfc3339(),
            "2026-10-02T17:00:00.500+00:00"
        );
        assert_eq!(r.text.as_deref(), Some("olá"));
    }

    #[test]
    fn a_delete_has_nulls() {
        let r = row(&format!(r#"{{{HEAD},"operation":"delete"}}"#));
        assert_eq!(r.operation, 3);
        assert!(r.cid.is_none() && r.text.is_none() && r.client_created_at.is_none());
    }

    #[test]
    fn a_bad_client_time_is_null() {
        for bad in ["yesterday", "0001-01-01T00:00:00Z", ""] {
            assert!(parse_client_time(bad).is_none(), "{bad}");
        }
    }
}
