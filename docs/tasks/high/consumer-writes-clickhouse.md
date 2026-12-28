# Task — the consumer writes events to ClickHouse

**Status: IMPLEMENTED 2026-12-27, not yet verified on the real stack** (opened 2026-10-27)

Slice 6 of `docs/tasks/pipeline-thin-slice.md`. Slice 7
(`docs/tasks/high/one-true-sentence.md`) depends on this and is small; the two
together finish phase 2.

---

## How this fits the project, in plain terms

murmur watches everything posted to Bluesky as it happens so that later it can
answer questions about a slice of it. Today it can **listen, remember and read
back**: `ingest` holds the firehose connection, writes every event to a file and
hands every event to Kafka, and the consumer takes them out again and prints
them.

What it cannot do is **answer a question**. A file of JSON lines and a log of
printed events are both records; neither is queryable. You cannot ask "how many
posts mentioned X in the last hour" of a `.jsonl` file without writing a program
to scan it, which is what a database is for.

This slice puts the events somewhere a question can be asked. That matters for
three reasons.

**It is the first time the data is stored in a shape built for reading.** The
archive is append-only and optimised for writing — perfect for replay, useless
for aggregation. ClickHouse is the opposite: columnar, so `count()` over a day
reads one column rather than every byte of every row.

**It is the point of the whole pipeline.** Everything so far moves bytes.
Nothing yet produces an answer. Slice 7 is the answer, and it is two lines of
SQL once this exists.

**It is where "at-least-once delivery" stops being a slogan.** Kafka can hand
you the same event twice. Up to now that cost nothing — you printed it twice.
Once rows are being written, a duplicate is a wrong number unless something
deals with it. The schema already does (see Gotchas), but only if the rows you
write are shaped the way it expects.

---

## What exists now

**The consumer reads and prints, and that is all.**
`rust/ingestion-consumer/src/main.rs` logs each message's key, topic, partition,
offset and timestamp at `debug!`, logs the payload at `trace!`, and commits the
offset. It does not parse the payload — `serde_json` is not in its manifest and
`murmur_common::jetstream` is not imported.

**The table exists and has been written to exactly once, by hand.**
`clickhouse/schema.sql` defines `murmur.events` with thirteen columns, verified
in slice 2 by inserting one row and selecting it back. Nothing has written to it
since.

**ClickHouse is stopped.** `docker compose ps` shows only `kafka`. The container
and its named volume `clickhouse-data` both survive, so the table is still
there.

**The consumer's config has no ClickHouse anything.**
`rust/ingestion-consumer/src/config.rs` has `log_level`, `kafka_brokers`,
`kafka_events_topic` and `group_id`.

## What that prevents

**Phase 2 cannot be finished.** `docs/ROADMAP.md` defines it as *"an event you
can name goes into the socket and comes back out of a SQL query"*. Every part of
that sentence exists except the last four words.

**No question can be asked of the data at all.** Not "how many events in the
last hour", not "which collections", not "is the stream still advancing". The
only way to count anything today is to `wc -l` an archive file, which answers a
different question (what reached disk) than the one you want (what reached the
pipeline).

**Duplicate handling is untested.** `DECISIONS.md` decided duplicates are
deduplicated in ClickHouse rather than in the pipeline, with the sorting key
`(jetstream_event_at, uri)` doing the work. That has never run against a real
duplicate, and a reconnect produces them routinely.

**The batching and commit-ordering decisions stay theoretical.** Both are listed
as open in the story document and both become consequential here.

## Why now

Slice 5 closed on 2026-10-26 with both of its claims observed. The consumer
exists, boots, holds a group, commits offsets and resumes correctly across
restarts. The next thing it can do is the thing it was built for.

Also: the open tasks (`cursor-resume.md`, `graceful-shutdown.md`,
`orphaned-archives.md`) are phase-3 prerequisites by the roadmap's own
sequencing, and none of them blocks this. Two of them get *better specified*
afterwards — graceful shutdown gains "flush the pending batch" to its list of
things shutdown must do.

## Done when

```bash
docker compose up -d clickhouse

# note the starting count, which is NOT zero - slice 2 left one row
docker compose exec clickhouse clickhouse-client \
  --query "SELECT count() FROM murmur.events"

cd rust
cargo run -p ingest                      # terminal 1
cargo run -p ingestion-consumer          # terminal 2

# then, repeatedly
docker compose exec clickhouse clickhouse-client \
  --query "SELECT count() FROM murmur.events"
```

Two observable claims:

1. **The count grows while the consumer runs**, and stops growing when you stop
   it.
2. **An event you can name is in there.** Take a `uri` from the consumer's
   `debug!` output and find that exact row:
   ```bash
   docker compose exec clickhouse clickhouse-client --query \
     "SELECT uri, seq, operation, text FROM murmur.events WHERE uri = 'at://…' FORMAT Vertical"
   ```

Claim 2 is the one worth doing deliberately. A growing count only proves rows
are arriving; it does not prove the *columns* are right. A `seq` written into
the wrong column, or a timestamp off by a factor of 1000, produces a perfectly
healthy-looking count.

## The new material

Four things, none of which have appeared in this project yet.

- **A Rust ClickHouse client.** The `clickhouse` crate. Rows are described by a
  struct with `#[derive(Row)]` plus serde, and the column names come from the
  field names.
- **`RowBinary`**, the wire format the crate uses. Values are written as raw
  typed bytes with no names and no self-description, in column order. This is
  why the struct must match the table exactly and why a mismatch produces
  nonsense rather than an error.
- **Batching inserts.** ClickHouse is built for few large inserts, not many
  small ones — every insert creates a *part* on disk that must later be merged,
  so one-row inserts at 53 events/sec is the classic way to make it miserable.
- **Offset commit ordering.** Where you commit the Kafka offset relative to the
  insert decides which failure you get. This is the decision the story document
  has been deferring to this slice.

## Decisions you own

### 1. Commit ordering — the one that matters

Today's consumer config commits offsets for messages it has merely *received*:
`enable.auto.commit=true` and `enable.auto.offset.store` left at its default of
true, so an offset is marked committable the moment `recv()` hands the message
over, before your code has looked at it. A background timer flushes it.

That was harmless when "handled" meant "printed". It is not harmless when
"handled" means "in ClickHouse", because a crash between receive and insert
loses those rows permanently with the offset already past them.

The two orderings:

- **Commit after inserting.** A crash before the commit means those messages are
  redelivered and inserted twice. The schema is built for this — see Gotchas.
- **Commit before inserting.** A crash means those messages are never
  redelivered and the rows are gone. Nothing can recover them.

Delivery is already at-least-once and the schema already deduplicates, so one of
these loses data and the other does not. Decide it explicitly and write it in
`DECISIONS.md`, because the current setting chose the lossy one by accident.

Doing this means turning off what is on now. `posthog/rust/kafka-deduplicator/src/kafka/config.rs:25-41`
sets both `enable.auto.commit=false` and `enable.auto.offset.store=false`, which
is the configuration that makes the choice yours rather than librdkafka's.

### 2. Batching — and the crate may have already decided it for you

`clickhouse::Inserter` has size *and* time thresholds built in:
`with_max_rows(n)`, `with_max_bytes(n)`, `with_period(Some(duration))`. Its
`commit()` is a no-op that returns `Quantities::ZERO` unless a threshold has
been reached, so the intended shape is "write every row, call `commit()` every
row, and let it decide when to flush".

So the decision is narrower than "build batching": it is **whether to use
`Inserter` or `Insert`**.

- **`Inserter`** — thresholds for free, and `time_left()` to integrate with a
  select loop. Less to get wrong, less to learn.
- **`Insert`** — one batch, `write()` per row, `end()` to finish. You own the
  counting and the timer. More to get wrong, and you would understand batching
  rather than configure it.

That trade is the actual choice, and this project's goal argues differently from
a production project's would.

Whichever you pick, two numbers are yours: how many rows, and how long before a
partial batch is flushed anyway. A size-only trigger means a quiet stream never
flushes.

### 3. What a partial batch does when the process stops

Ctrl-C today kills the consumer mid-loop. Any rows written to an `Inserter` but
not yet committed are lost, and — depending on decision 1 — their offsets may or
may not already be committed. This is the same question
`docs/tasks/medium/graceful-shutdown.md` asks for the archive writer, now with a
second buffer. Deciding it here is fine; discovering it later is not.

### 4. Where the ClickHouse URL comes from

A new config field, following the convention in `murmur/CLAUDE.md`: environment
only, `envconfig`, and no default for anything correctness-critical. Note the
same trap as `KAFKA_BROKERS` — the address differs depending on where the client
runs, `localhost:8123` from the host and `clickhouse:8123` from inside the
Compose network.

### 5. What a row that fails to parse does

The payload comes from Bluesky and `ingest` now archives events it cannot parse
rather than panicking. The consumer will meet the same events. A consumer that
panics on one bad message cannot make progress past it, ever — the same argument
as slice 5, now with a row half-written.

## The column mapping, in full

`clickhouse/schema.sql` against `murmur_common::jetstream`:

| Column | ClickHouse type | Source | Note |
|---|---|---|---|
`uri` | `String` | `parsed.payload.uri()` | or the Kafka message key — they are the same string |
`did` | `String` | `payload.did` | |
`collection` | `LowCardinality(String)` | `payload.collection` | behaves as `String` on the wire |
`rkey` | `String` | `payload.rkey` | |
`seq` | `UInt64` | `payload.seq` | already `u64` |
`operation` | `Enum8('create'=1,'update'=2,'delete'=3)` | `payload.operation` | **see the gotcha below** |
`cid` | `Nullable(String)` | `payload.cid` | `Option<String>`, `None` on a delete |
`rev` | `String` | `payload.rev` | |
`jetstream_event_at` | `DateTime64(6,'UTC')` | `payload.time` | `DateTime<Utc>`; needs microsecond serde, see below |
`murmur_ingested_at` | `DateTime64(3,'UTC') DEFAULT now64(3)` | **omit from the struct** | let the database stamp it |
`client_created_at` | `Nullable(DateTime64(3,'UTC'))` | `payload.record.created_at` | **a `String` that must be parsed**, see below |
`text` | `Nullable(String)` | `payload.record.text` | `None` for a delete, and for any non-post collection |

Three of these are traps.

**`murmur_ingested_at` must not be in the struct.** The `Row` derive produces the
column list from the field names, so omitting the field omits the column from
the `INSERT` and the table's `DEFAULT now64(3)` applies. Include it and you
overwrite the database's own idea of when it received the row — which is also the
`ReplacingMergeTree` version column, so you would be deciding which duplicate
wins.

**`jetstream_event_at` needs the right serde helper.** The column is
`DateTime64(6)`, i.e. microseconds, and `schema-notes.md` records why: Jetstream
timestamps carry microseconds and milliseconds would silently truncate. chrono's
default serialisation is a string. The answer key is
`posthog/rust/capture-logs/src/log_record.rs:28` —
`#[serde(with = "ts_microseconds")]` on a `DateTime<Utc>` field. For
`client_created_at` the column is `(3)`, so milliseconds.

**`client_created_at` is where an old decision comes due.**
`murmur_common::jetstream::Record::created_at` is deliberately a `String`, and
the doc comment says why: *"this value is supplied by the client and cannot be
trusted. Wrong clocks, wrong timezones and deliberate backdating are all
common, and a value that fails to parse would abort deserialisation of the whole
event. Parsing belongs wherever the value is used, where a failure can be
handled."*

This slice is that place. You have to parse it, and you have to decide what a
failure does — `None` and carry on is the obvious answer, but it is a decision,
and a counter or a log line for how often it happens is worth having, because it
is a fact about the real world nobody has measured.

## Pointers

| What | Where |
|---|---|
Crate | `clickhouse = "0.13.2"`, `posthog/rust/Cargo.toml:263` (0.13.3 is current) |
A `Row` struct with timestamp serde | `posthog/rust/capture-logs/src/log_record.rs:23-45` |
Reading rows back | `posthog/rust/cohort-seeder/src/clickhouse/scanner.rs:108`, `.query(...)` and `RowCursor` |
Consumer config that owns its commits | `posthog/rust/kafka-deduplicator/src/kafka/config.rs:25-41` |
A real consumer loop, including a message that fails to deserialise | `posthog/rust/kafka-deduplicator/src/kafka/batch_consumer.rs:356-390` |
Explicit commit | same file, `:312` — `consumer.commit(&list, CommitMode::Sync)` |
The schema | `clickhouse/schema.sql` |
Why the schema is that shape | `clickhouse/schema-notes.md` — read the engine section before writing any query |
The types to parse into | `rust/common/src/jetstream.rs` |
What is on the wire, and the rejected alternatives | `docs/tasks/pipeline-thin-slice.md`, slice 6 |

The crate's API, from the local source (`clickhouse-0.13.3`):

```
Client::default().with_url(..).with_database(..).with_user(..).with_password(..)

client.insert::<Row>("murmur.events")?     -> Insert:    .write(&row).await?,  .end().await?
client.inserter::<Row>("murmur.events")?   -> Inserter:  .write(&row)?  (sync), .commit().await?, .end().await?
client.query("SELECT …")                   -> Query:     .fetch_all(), .fetch_one(), RowCursor
```

Note `Insert::write` is async and `Inserter::write` is not. Nothing is sent to
the server until `end()` (for `Insert`) or a threshold-triggered `commit()` (for
`Inserter`).

## Gotchas, as of 2026-10-27

- **ClickHouse is stopped.** `docker compose up -d clickhouse`. The `kafka`
  service is already running and has been for weeks.
- **The table is not empty.** Slice 2 inserted one row by hand. `count()` starts
  at 1, so "the count grew" needs a before and after, not just an after.
- **`SELECT count()` on a `ReplacingMergeTree` counts duplicates.**
  Deduplication happens during background merges, whenever ClickHouse decides —
  it is **not** a unique constraint and nothing is rejected at insert. So a
  count taken straight after inserting a duplicate sees both rows. `SELECT …
  FINAL` forces deduplication at query time, correctly and slowly, and has to be
  remembered in every query. `schema-notes.md` says this explicitly and it is
  the single easiest way to produce a wrong number in slice 7.
- **`Enum8` in `RowBinary` is one byte carrying the integer**, not the name. But
  `murmur_common::jetstream::Operation` derives `Serialize` with
  `#[serde(rename_all = "lowercase")]`, so it serialises to the *string*
  `"create"`. Expect this not to work as-is, and verify it on the very first
  row rather than after a thousand — a type mismatch in `RowBinary` is not
  always an error, it can be silently misread bytes.
- **One partition, one consumer.** Nothing here needs to handle rebalancing, and
  the commented-out `CustomContext` block removed in `0b66fd3` is in the git
  history if you want the `commit_callback` back for commit visibility.
- **`CommitMode::Async` does not report broker failures.** `commit_message`
  returns once the commit is *enqueued*; the broker's answer arrives on a commit
  callback that nothing currently provides. If decision 1 makes commits
  load-bearing, this matters — `CommitMode::Sync` or a context with
  `commit_callback` are the two ways to see them.
- **`serde_json` was removed from the consumer's manifest** in `0b66fd3` as
  unused. It was in the original scaffold for this slice; it needs adding back,
  along with `clickhouse`.
- **The archive is a superset of the topic.** Since 2026-10-27, `ingest`
  archives events it cannot parse but does not produce them, because the Kafka
  key needs `parsed.payload.uri()`. So archive counts and table counts will not
  match, by design.

## Out of scope

Batching strategy tuning against a measured number (that is phase 4), the
post-shaped second table deferred in `schema-notes.md`, materialized views,
dictionaries, retention and TTL, more than one partition, Prometheus metrics,
and the dashboard. Slice 7 is the query, and it is a separate document.
