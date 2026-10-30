# Benchmarks

Every performance claim, with the commit and the conditions it was measured
under. A number without conditions is not a number.

Record for each entry: date, commit SHA, what was measured, the result
(throughput, p99), the hardware and whether it was Docker on macOS or a Linux
box, and the replay multiplier used.

Published figures must come from Linux, not Docker on macOS — the VM layer
distorts disk I/O and makes numbers non-comparable.

Target metric is **throughput per core per euro**, not absolute volume.

---

_The phase 2 throughput baseline is still due, when an event reaches
ClickHouse. The entry below is not that — it is a single measurement taken to
settle a deferred decision._

---

## 2026-10-30 — Inline zstd compression costs well under a second per hourly file

**Commit.** `7f82c85`. The code path has not changed since the compression work
landed: `compress_archive` in `rust/ingest/src/main.rs`, `Encoder::new(destination, 0)`
— level 0 is zstd's default, which is level 3.

**Conditions.** M4 Pro, 12 cores, 48 GB. **Native macOS, not Docker**, measured
with the `zstd` CLI at level 3 rather than through the Rust code, so this is the
compressor's throughput and not an end-to-end measurement of
`compress_archive`. No replay multiplier — a single real archive file,
`data/readings/logs_2026-10-02T17.jsonl`. The file was almost certainly in the
page cache, so this is CPU time rather than cold-disk time.

**What was measured.** The two halves of the inline compression step: compress,
and the verification pass that decompresses the result to check the byte count.

| | |
|---|---|
Source | 14,076,395 bytes |
Compressed | 3,342,073 bytes |
Ratio | **4.21x** |
Compress | **0.041 s** |
Verify (decompress to `/dev/null`) | **0.010 s** |
Implied throughput | ~340 MB/s |

**What it means.** At the measured ~2,100 events/min and ~1 KB per event, an
hourly archive is roughly 126 MB, so compress plus verify extrapolates to well
under a second — a few hundred milliseconds more if the read is cold. That is
small enough that the inline compression on the message loop is not a
backpressure risk at this throughput.

**Ratio is higher than previously recorded** — 4.21x here against 3.61x and
3.86-3.88x in `docs/tasks/done/compression-sweep.md`. Different corpus, not a
change in behaviour; that file is a 13 MB capture from 2026-10-02 and the
earlier figures came from much smaller files.

**Not measured, and worth knowing before this number is leaned on:** the
end-to-end cost of `compress_archive` itself, which also does `sync_all`, a
rename and a delete; the cold-cache case; and anything on Linux. Published
figures must come from Linux per the note above, so this is a local
decision-making number rather than a publishable one.

**Corrects an earlier claim.** A ~4 second figure was asserted on 2026-10-27
from the gap between the `.zst` appearing and the new archive file's mtime.
That reading was wrong: `create_file` runs *before* `compress_archive`, so the
new file's mtime is when the next event was written, not when compression
finished. The gap was mostly waiting for an event.
