# Task — one true sentence about the last hour

**Status: TODO** (opened 2026-10-27) — blocked on
`docs/tasks/high/consumer-writes-clickhouse.md`.

Slice 7 of `docs/tasks/pipeline-thin-slice.md`, and the last slice of phase 2.

---

## How this fits the project, in plain terms

Everything built so far moves bytes. This slice is the first time the system
says something.

It looks trivial — the slice is two lines in the story document and the SQL is
about four lines — and it is the hardest slice to do honestly. Running a query
takes a minute. Being able to **defend the number it returns** is the actual
task, and it is the one that will show you what the previous six slices
actually built.

The reason it is hard is that murmur's data is incomplete **by construction**,
in four separate ways that are all written down and none of which are visible
in the query output. A number that ignores them is not true, it is just a
number. The exercise is producing a sentence that survives someone asking "how
do you know?"

This is also the rehearsal for the architecture defence, which
`.kiro/steering/learning-protocol.md` calls the primary drill and which is due
when phase 2 ships.

---

## What exists now

**`murmur.events` fills while the consumer runs** (once slice 6 lands). Thirteen
columns, `ReplacingMergeTree` keyed on `(jetstream_event_at, uri)`, partitioned
by day.

**Nothing has ever been asked of it.** Slice 2 inserted one row and selected it
back. That is the entire query history of this project.

**Three different clocks are in the table**, deliberately:

| Column | Means | Set by |
|---|---|---|
`jetstream_event_at` | when the event happened on the network | Bluesky's relay, travels with the event |
`murmur_ingested_at` | when ClickHouse received the row | the database, `DEFAULT now64(3)` |
`client_created_at` | when the user's app *claims* the post was written | the user's device, untrusted |

## What that prevents

**Phase 2 is not done.** `docs/ROADMAP.md`: *"an event you can name goes into
the socket and comes back out of a SQL query."*

**Nothing has validated the schema's shape against a real question.** A sorting
key, a partition key and a `LowCardinality` column are all bets about how the
data will be read. Until something reads it, those bets are untested — and
`ORDER BY (jetstream_event_at, uri)` was chosen specifically to make "last
hour" fast.

**The data's known gaps have never been quantified.** Every one of them is
recorded in a decision or a task document. None has a number.

## Why now

It is the last slice, it is small, and it is the payoff. Slice 6 without slice 7
leaves a filling table and no answer, which is the shape this project exists to
avoid — *"code that runs, that I could not have written, and cannot change"*,
except here it would be data that accumulates and says nothing.

## Done when

You can **state a number and defend how it was produced**, in writing, including
what it does not cover.

A rough shape, not a prescription:

> In the hour to 14:00 UTC on 2026-10-28, murmur recorded N events across M
> distinct records, of which C were creates and D were deletes. This counts
> events murmur received, not events that happened: the connection reconnected
> R times in that window and each reconnect resubscribes from "now", so an
> unknown number of events in those gaps were never seen. The count is
> deduplicated with FINAL; without it the raw count is N′, the difference being
> redeliveries.

The test of the sentence is not its length. It is whether every number in it has
a traceable source and every limitation is stated rather than discovered later.

## The decisions you own

### 1. Which clock, and it changes both the answer and the speed

"The last hour" means nothing until you pick a column.

- **`jetstream_event_at`** — the last hour of *the network's* activity. Also the
  only choice that is fast: the table is `PARTITION BY toDate(jetstream_event_at)`
  and `ORDER BY (jetstream_event_at, uri)`, so a filter on it prunes partitions
  and uses the primary index.
- **`murmur_ingested_at`** — the last hour of *murmur's* activity. A different
  question, and a legitimate one — it is what you would use to ask "is the
  pipeline keeping up". But it is in neither key, so filtering on it reads
  every row in every partition.
- **`client_created_at`** — what users' devices claim. Interesting, untrustworthy
  and `Nullable`.

Pick one, know why, and notice the second-order point: the fast answer and the
operationally useful answer are different columns. That tension is worth a
paragraph in the defence.

### 2. `FINAL`, or `OPTIMIZE`, or living with approximation

`ReplacingMergeTree` is **not** a unique constraint. Duplicates sit in the table
until a background merge removes them, on ClickHouse's schedule, and
`schema-notes.md` says so explicitly. So:

- `SELECT count() FROM murmur.events` — counts duplicates. Fast, wrong.
- `SELECT count() FROM murmur.events FINAL` — deduplicates at query time.
  Correct, slower, and must be remembered in every single query.
- `OPTIMIZE TABLE murmur.events FINAL` then count — forces the merge first.
  Fine on a small local table, a bad habit on anything large, and still racy
  against a running consumer.

Reporting both the raw and the `FINAL` count is more informative than either
alone, because the difference *is* the redelivery rate — a number nobody has
measured and one that phase 3 and 4 will both want.

### 3. What the sentence is about

The honest constraint, and the point of the slice. Four known gaps:

1. **Reconnect gaps.** `ingest` resubscribes from "now" with no persisted
   cursor, so every reconnect drops its outage window —
   `docs/tasks/high/cursor-resume.md`. The 2026-10-27 run reconnected at least
   twice in 71 minutes. Since `3a2b788` each successful connect logs with a
   running count, so `grep -c "connected to Jetstream"` gives R.
2. **The subscription is filtered.** `JETSTREAM_COLLECTIONS=app.bsky.feed.post`
   and `kinds=commit` is hardcoded in `Config::jetstream_url`. So "events" means
   posts, not all Bluesky activity, and `seq` gaps are normal rather than
   evidence of loss — which is also why nothing reveals gap 1.
3. **Unparseable events are archived but not produced.** Since 2026-10-27 an
   event that fails `serde_json` is logged, written to the archive and skipped,
   because the Kafka key needs `parsed.payload.uri()`. The archive is a superset
   of the topic, so archive counts and table counts legitimately differ.
4. **The retention windows differ.** Kafka holds 7 days by default; the archive
   holds whatever is on disk; ClickHouse holds everything, with no TTL. Three
   different horizons, so "all the data" means three different things.

None of these makes the number useless. All of them have to be in the sentence.

### 4. Where the answer is written down

`murmur/CLAUDE.md` requires every architectural choice in `DECISIONS.md` and
every performance claim in `BENCHMARKS.md` with the commit and the conditions.
This is neither exactly — it is a data claim. Decide where it lives, because
*"you can state the number and defend how it was produced"* is not satisfied by
a terminal you have since closed.

## Candidate questions, with what each one teaches

Pick one as the headline. The first is the smallest thing that is genuinely
true; the others are more interesting and more exposed to the gaps above.

| Question | SQL shape | What it exercises |
|---|---|---|
Events recorded in the last hour | `count()` with a `WHERE` on `jetstream_event_at` | partition pruning, `FINAL`, the clock choice |
Events per minute over the last hour | `toStartOfMinute(…)`, `GROUP BY`, `ORDER BY` | whether throughput was steady — and reconnect gaps show up as empty minutes |
Creates versus deletes | `GROUP BY operation` | the `Enum8` round-tripped correctly, which slice 6's count cannot prove |
Most active DIDs | `GROUP BY did ORDER BY count() DESC LIMIT 10` | the hot-key problem phase 4 is about, visible for the first time |
Distinct records versus total events | `count()` vs `uniqExact(uri)` | how often a record is touched more than once, which is what the dedupe key assumes |

The second one is the best single choice if you want one query to carry the
defence: empty minutes are reconnect gaps made visible, which turns gap 1 from a
caveat into a measurement.

## Pointers

| What | Where |
|---|---|
The schema | `clickhouse/schema.sql` |
Why it is shaped that way — **read the engine section first** | `clickhouse/schema-notes.md` |
`FINAL` and why it is not a unique constraint | same file, "Engine and keys" |
Running a query by hand | `docker compose exec clickhouse clickhouse-client --query "…"` |
Readable output for one row | append `FORMAT Vertical` |
Reading rows from Rust, if you want the query in code | `posthog/rust/cohort-seeder/src/clickhouse/scanner.rs:108` |
DDL worth reading for comparison | `posthog/posthog/clickhouse/migrations/sql/`, `posthog/bin/clickhouse-logs.sql` |
The three questions the defence must answer | `.kiro/steering/learning-protocol.md`, "Architecture defence" |

## Gotchas

- **`SELECT count()` without `FINAL` is wrong on this table**, and wrong in a
  direction that looks fine. This is the single most likely way to produce a
  confidently incorrect number.
- **`now()` in ClickHouse is UTC here** and `jetstream_event_at` is
  `DateTime64(6,'UTC')`. Your terminal is local time. An hour boundary that
  looks wrong by exactly one or two hours is this.
- **Filtering on the wrong column is slow for a structural reason**, not a
  mysterious one: only `jetstream_event_at` is in the partition key and the
  sorting key. Worth running both and comparing, since the read time difference
  is the schema's entire justification.
- **The table contains one hand-inserted row from slice 2** with whatever values
  were typed then. It will appear in unfiltered counts.
- **A query against a running consumer is a moving target.** Either stop the
  consumer first or bound the window in the past, or the number will not
  reproduce — and `murmur/CLAUDE.md` requires every number to be reproducible.
- **`uniqExact` not `uniq`** if the number has to be exact; `uniq` is
  approximate by design.

## Out of scope

Grafana, Prometheus, any dashboard, queries from the API service, materialized
views, the post-shaped table deferred in `schema-notes.md`, and performance
tuning. Phases 3 and 4.
