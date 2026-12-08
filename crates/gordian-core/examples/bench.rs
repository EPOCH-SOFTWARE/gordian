//! Benchmark harness: generate realistic large files, then measure Gordian's
//! index against the conventional approach (parse into a DOM with serde_json).
//!
//! ```text
//! cargo run --release --example bench -- gen <records|geo|ndjson> <MB> <out>
//! cargo run --release --example bench -- pretty <in> <out>
//! cargo run --release --example bench -- gordian <file> [threshold_bytes]
//! cargo run --release --example bench -- serde <file>
//! ```
//!
//! Memory is measured with a counting allocator, so the numbers are peak
//! *heap* bytes: what the process itself allocated. The memory-mapped file
//! is excluded on purpose. Its pages are clean, file-backed, and evictable
//! by the OS, unlike heap, which must stay resident or be swapped.

use std::alloc::{GlobalAlloc, Layout, System};
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Instant;

use gordian_core::search::{search, SearchOptions};
use gordian_core::session::Session;
use gordian_core::{Document, IndexOptions};

struct Counting;

static CURRENT: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            let now = CURRENT.fetch_add(layout.size(), Ordering::Relaxed) + layout.size();
            PEAK.fetch_max(now, Ordering::Relaxed);
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        unsafe { System.dealloc(p, layout) };
        CURRENT.fetch_sub(layout.size(), Ordering::Relaxed);
    }
    unsafe fn realloc(&self, p: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let q = unsafe { System.realloc(p, layout, new_size) };
        if !q.is_null() {
            if new_size > layout.size() {
                let now = CURRENT.fetch_add(new_size - layout.size(), Ordering::Relaxed) + new_size
                    - layout.size();
                PEAK.fetch_max(now, Ordering::Relaxed);
            } else {
                CURRENT.fetch_sub(layout.size() - new_size, Ordering::Relaxed);
            }
        }
        q
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

fn reset_peak() {
    PEAK.store(CURRENT.load(Ordering::Relaxed), Ordering::Relaxed);
}

fn mb(bytes: usize) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}

/// xorshift64*: deterministic, so generated files are identical across runs.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545F4914F6CDD1D)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn pick<'a>(&mut self, xs: &[&'a str]) -> &'a str {
        xs[self.below(xs.len() as u64) as usize]
    }
}

const FIRST: &[&str] = &[
    "Ada", "Grace", "Alan", "Edsger", "Barbara", "Donald", "Frances", "Ken", "Radia", "Linus",
    "Margaret", "Dennis",
];
const LAST: &[&str] = &[
    "Lovelace", "Hopper", "Turing", "Dijkstra", "Liskov", "Knuth", "Allen", "Thompson", "Perlman",
    "Torvalds", "Hamilton", "Ritchie",
];
const CITY: &[&str] = &[
    "Lisbon",
    "Osaka",
    "Nairobi",
    "Toronto",
    "Pune",
    "Bogotá",
    "Reykjavík",
    "Zürich",
    "Austin",
    "Seoul",
];
const WORDS: &[&str] = &[
    "lorem",
    "ipsum",
    "dolor",
    "sit",
    "amet",
    "consectetur",
    "adipiscing",
    "elit",
    "sed",
    "do",
    "eiusmod",
    "tempor",
];
const LEVEL: &[&str] = &["debug", "info", "info", "info", "warn", "error"];
const SERVICE: &[&str] = &["api", "auth", "billing", "search", "worker"];

fn sentence(r: &mut Rng, words: u64) -> String {
    (0..words)
        .map(|_| r.pick(WORDS))
        .collect::<Vec<_>>()
        .join(" ")
}

fn record(r: &mut Rng, id: u64) -> String {
    let friends: Vec<String> = (0..r.below(4))
        .map(|i| {
            format!(
                r#"{{"id":{},"name":"{} {}"}}"#,
                i,
                r.pick(FIRST),
                r.pick(LAST)
            )
        })
        .collect();
    let tags: Vec<String> = (0..1 + r.below(4))
        .map(|_| format!("\"{}\"", r.pick(WORDS)))
        .collect();
    let n = 8 + r.below(20);
    let bio = sentence(r, n);
    format!(
        r#"{{"id":{id},"guid":"{:016x}-{:08x}","name":"{} {}","email":"user{id}@example.com","age":{},"active":{},"balance":{}.{:02},"tags":[{}],"address":{{"street":"{} {} St","city":"{}","zip":"{:05}","geo":{{"lat":{:.6},"lng":{:.6}}}}},"friends":[{}],"bio":"{}"}}"#,
        r.next(),
        r.next() as u32,
        r.pick(FIRST),
        r.pick(LAST),
        18 + r.below(70),
        r.below(2) == 0,
        r.below(100_000),
        r.below(100),
        tags.join(","),
        r.below(9999),
        r.pick(WORDS),
        r.pick(CITY),
        r.below(100_000),
        r.below(180_000_000) as f64 / 1e6 - 90.0,
        r.below(360_000_000) as f64 / 1e6 - 180.0,
        friends.join(","),
        bio,
    )
}

fn feature(r: &mut Rng, id: u64) -> String {
    let (cx, cy) = (
        r.below(360_000) as f64 / 1e3 - 180.0,
        r.below(180_000) as f64 / 1e3 - 90.0,
    );
    let pts: Vec<String> = (0..50 + r.below(300))
        .map(|_| {
            format!(
                "[{:.6},{:.6}]",
                cx + r.below(10_000) as f64 / 1e5,
                cy + r.below(10_000) as f64 / 1e5
            )
        })
        .collect();
    format!(
        r#"{{"type":"Feature","id":{id},"properties":{{"name":"{} {}","population":{},"area_km2":{}}},"geometry":{{"type":"Polygon","coordinates":[[{}]]}}}}"#,
        r.pick(CITY),
        id,
        r.below(5_000_000),
        r.below(10_000),
        pts.join(",")
    )
}

fn log_line(r: &mut Rng, id: u64) -> String {
    let n = 4 + r.below(10);
    let msg = sentence(r, n);
    format!(
        r#"{{"ts":"2026-12-{:02}T{:02}:{:02}:{:02}.{:03}Z","level":"{}","service":"{}","msg":"{}","latency_ms":{},"req":{{"id":"{:016x}","path":"/v1/{}/{}","status":{}}},"user":{{"id":{},"ip":"10.{}.{}.{}"}}}}"#,
        1 + id % 28,
        r.below(24),
        r.below(60),
        r.below(60),
        r.below(1000),
        r.pick(LEVEL),
        r.pick(SERVICE),
        msg,
        r.below(2000),
        r.next(),
        r.pick(WORDS),
        r.below(100_000),
        [200, 200, 200, 201, 404, 500][r.below(6) as usize],
        r.below(1_000_000),
        r.below(256),
        r.below(256),
        r.below(256)
    )
}

fn gen(shape: &str, target_mb: u64, out: &Path) -> std::io::Result<()> {
    let target = target_mb * 1024 * 1024;
    let mut w = BufWriter::with_capacity(1 << 20, File::create(out)?);
    let mut r = Rng(0x5EED_1234_ABCD_0001);
    let mut written = 0u64;
    let mut id = 0u64;
    let (open, sep, close): (&str, &str, &str) = match shape {
        "records" => ("[", ",", ",{\"id\":-1,\"marker\":\"zzneedle\"}]"),
        "geo" => (
            r#"{"type":"FeatureCollection","features":["#,
            ",",
            "],\"marker\":\"zzneedle\"}",
        ),
        "ndjson" => ("", "\n", "\n{\"marker\":\"zzneedle\"}\n"),
        _ => panic!("unknown shape {shape}"),
    };
    w.write_all(open.as_bytes())?;
    while written < target {
        let item = match shape {
            "records" => record(&mut r, id),
            "geo" => feature(&mut r, id),
            _ => log_line(&mut r, id),
        };
        if id > 0 {
            w.write_all(sep.as_bytes())?;
        }
        w.write_all(item.as_bytes())?;
        written += item.len() as u64 + 1;
        id += 1;
    }
    // A unique token at the very end, so search benchmarks scan everything.
    w.write_all(close.as_bytes())?;
    w.flush()?;
    println!(
        "wrote {} items, {:.0} MB to {}",
        id,
        mb(written as usize),
        out.display()
    );
    Ok(())
}

fn pretty(input: &Path, out: &Path) -> std::io::Result<()> {
    let doc = Document::open(input, IndexOptions::default(), &mut |_| true).expect("valid input");
    let mut w = BufWriter::with_capacity(1 << 20, File::create(out)?);
    let mut err = None;
    gordian_core::text::pretty(doc.bytes(), 2, &mut |chunk| match w.write_all(chunk) {
        Ok(()) => true,
        Err(e) => {
            err = Some(e);
            false
        }
    });
    if let Some(e) = err {
        return Err(e);
    }
    w.flush()
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    sorted[((sorted.len() - 1) as f64 * p) as usize]
}

fn bench_gordian(path: &Path, threshold: Option<u64>) {
    let size = std::fs::metadata(path).expect("file").len() as usize;
    let auto = IndexOptions::for_file_size(size as u64);
    let opts = IndexOptions {
        small_container_bytes: threshold.unwrap_or(auto.small_container_bytes),
        ..auto
    };

    // Warm the page cache first, so we time indexing rather than the disk.
    let _ = std::fs::read(path).map(|v| v.len());
    reset_peak();
    let t = Instant::now();
    let doc = Arc::new(Document::open(path, opts, &mut |_| true).expect("valid JSON"));
    let index_s = t.elapsed().as_secs_f64();
    let peak_index = PEAK.load(Ordering::Relaxed);

    let ix = &doc.index;
    println!("file            {:>10.1} MB", mb(size));
    println!(
        "index time      {:>10.3} s   ({:.0} MB/s)",
        index_s,
        mb(size) / index_s
    );
    println!("values          {:>10}", ix.values);
    println!(
        "threads         {:>10}   ({} pieces; checkpoint every {})",
        if ix.parallel_chunks > 0 {
            std::thread::available_parallelism().map_or(1, |n| n.get())
        } else {
            1
        },
        ix.parallel_chunks,
        opts.checkpoint_every
    );
    println!(
        "indexed conts   {:>10}   (threshold {} B)",
        ix.containers.len(),
        opts.small_container_bytes
    );
    println!(
        "index heap      {:>10.1} MB  ({:.2}% of file)",
        mb(ix.heap_bytes()),
        100.0 * ix.heap_bytes() as f64 / size as f64
    );
    println!("peak heap       {:>10.1} MB", mb(peak_index));

    // Navigation latency: fetch a page of 60 rows at random positions after
    // expanding the largest top-level container, which is what scrolling does.
    let mut s = Session::new(doc.clone());
    if doc.index.is_multi_document() {
        // JSON Lines records start collapsed; open the first few like a user would.
        for i in 0..20 {
            s.toggle(
                gordian_core::NodeRef {
                    parent: None,
                    idx: i,
                },
                Some(true),
            );
        }
    } else {
        // Open the root's largest child and its first 20 items, so pages land
        // inside a big array of nested records (worst case for re-parsing).
        let rows = s.rows(0, 50).rows;
        if let Some(big) = rows
            .iter()
            .filter(|r| r.depth == 1)
            .max_by_key(|r| r.len.unwrap_or(0))
        {
            let node = gordian_core::NodeRef {
                parent: big.parent,
                idx: big.idx,
            };
            s.toggle(node, Some(true));
            for i in 0..20 {
                s.toggle(
                    gordian_core::NodeRef {
                        parent: Some(big.id),
                        idx: i,
                    },
                    Some(true),
                );
            }
        }
    }
    let total = s.total();
    let mut r = Rng(42);
    let mut lat = Vec::new();
    for _ in 0..2000 {
        let row = r.below(total.max(1));
        let t = Instant::now();
        let page = s.rows(row, 60);
        lat.push(t.elapsed().as_secs_f64() * 1e6);
        std::hint::black_box(page);
    }
    lat.sort_by(|a, b| a.partial_cmp(b).unwrap());
    println!("visible rows    {:>10}", total);
    println!(
        "page of 60 rows p50 {:.0} µs, p99 {:.0} µs, max {:.0} µs",
        percentile(&lat, 0.5),
        percentile(&lat, 0.99),
        lat[lat.len() - 1]
    );

    // Expanding something in the middle and jumping to the end of the tree.
    let t = Instant::now();
    let row = s.reveal(doc.path_to(doc.len() - 30).last().expect("node").1.start);
    println!(
        "reveal last node {:>9.0} µs  (row {:?})",
        t.elapsed().as_secs_f64() * 1e6,
        row
    );

    for (q, regex) in [
        ("zzneedle", false),
        ("Hopper", false),
        (r#"latency_ms":19\d\d"#, true),
    ] {
        let opts = SearchOptions {
            query: q.into(),
            case_sensitive: false,
            regex,
            keys: true,
            values: true,
            limit: 10_000,
            range: None,
        };
        let t = Instant::now();
        let mut hits = 0;
        let summary = search(&doc, &opts, &mut |b, _| {
            hits += b.len();
            true
        })
        .expect("search");
        let secs = t.elapsed().as_secs_f64();
        println!(
            "search {:<22} {:>7.3} s  {} hits{}  ({:.1} GB/s)",
            format!("{q:?}"),
            secs,
            hits,
            if summary.truncated { " (limit)" } else { "" },
            mb(size) / 1024.0 / secs
        );
    }
}

fn bench_serde(path: &Path) {
    let _ = std::fs::read(path).map(|v| v.len());
    reset_peak();
    let t = Instant::now();
    let bytes = std::fs::read(path).expect("file");
    let read_s = t.elapsed().as_secs_f64();
    let t = Instant::now();
    // JSON Lines is parsed value by value, exactly as a viewer would have to.
    let values: Vec<serde_json::Value> = serde_json::Deserializer::from_slice(&bytes)
        .into_iter()
        .collect::<Result<_, _>>()
        .expect("valid JSON");
    let parse_s = t.elapsed().as_secs_f64();
    let peak = PEAK.load(Ordering::Relaxed);
    println!("serde_json DOM baseline");
    println!(
        "read + parse    {:>10.3} s   (read {:.3} s, parse {:.3} s)",
        read_s + parse_s,
        read_s,
        parse_s
    );
    println!(
        "peak heap       {:>10.1} MB  ({:.1}x file; file buffer {:.1} MB + DOM)",
        mb(peak),
        peak as f64 / bytes.len() as f64,
        mb(bytes.len())
    );
    std::hint::black_box(values);
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let a = |i: usize| {
        args.get(i)
            .map(String::as_str)
            .unwrap_or_else(|| panic!("missing argument {i}; see the file header"))
    };
    match a(0) {
        "gen" => gen(a(1), a(2).parse().expect("MB"), Path::new(a(3))).expect("write"),
        "pretty" => pretty(Path::new(a(1)), Path::new(a(2))).expect("write"),
        "gordian" => bench_gordian(
            Path::new(a(1)),
            args.get(2).map(|t| t.parse().expect("threshold")),
        ),
        "serde" => bench_serde(Path::new(a(1))),
        "query" => {
            let path = Path::new(a(1));
            let size = std::fs::metadata(path).expect("file").len();
            let doc = Document::open(path, IndexOptions::for_file_size(size), &mut |_| true)
                .expect("valid JSON");
            let never = std::sync::atomic::AtomicBool::new(false);
            for q in [
                "$[*].name",
                "$[?(@.age > 80)].name",
                "$..email",
                "$[?(@.age > 200)]",
                "$[500000].address.city",
            ] {
                let t = Instant::now();
                let (ids, more) = gordian_core::query::Query::parse(q)
                    .expect("query")
                    .run(&doc, 10_000, &never)
                    .expect("run");
                println!(
                    "{q:<28} {:>6} results{} in {:.3} s",
                    ids.len(),
                    if more { "+" } else { "" },
                    t.elapsed().as_secs_f64()
                );
            }
        }
        "table" => {
            use gordian_core::table;
            let path = Path::new(a(1));
            let size = std::fs::metadata(path).expect("file").len();
            let doc = Document::open(path, IndexOptions::for_file_size(size), &mut |_| true)
                .expect("valid JSON");
            let cont = doc
                .child_at(doc.root(), 0)
                .and_then(|c| c.cont)
                .expect("top-level array");
            let t = Instant::now();
            let (cols, sampled) = table::columns(&doc, cont);
            println!(
                "columns: {} from {sampled} sampled rows in {:.1} ms",
                cols.len(),
                t.elapsed().as_secs_f64() * 1e3
            );
            let ids: Vec<_> = cols.iter().map(|c| c.id.clone()).collect();
            let t = Instant::now();
            let page = table::rows(&doc, cont, 500_000, 60, &ids, None);
            println!(
                "page of {} rows (middle of the array): {:.2} ms",
                page.len(),
                t.elapsed().as_secs_f64() * 1e3
            );
            let never = std::sync::atomic::AtomicBool::new(false);
            for col in ["name", "age"] {
                let t = Instant::now();
                let order =
                    table::sort_order(&doc, cont, &table::ColumnId::Key(col.into()), false, &never)
                        .expect("sort");
                println!(
                    "sort {} rows by {col}: {:.2} s",
                    order.len(),
                    t.elapsed().as_secs_f64()
                );
                let t = Instant::now();
                table::rows(&doc, cont, 700_000, 60, &ids, Some(&order));
                println!("  sorted page: {:.2} ms", t.elapsed().as_secs_f64() * 1e3);
            }
            let t = Instant::now();
            let mut sink = std::io::sink();
            let n = table::write_csv(&doc, cont, &cols, None, &mut sink).expect("csv");
            println!("csv of {n} rows: {:.2} s", t.elapsed().as_secs_f64());
            let order = table::sort_order(
                &doc,
                cont,
                &table::ColumnId::Key("age".into()),
                false,
                &never,
            )
            .expect("sort");
            let t = Instant::now();
            let n = table::write_csv(&doc, cont, &cols, Some(&order), &mut sink).expect("csv");
            println!(
                "csv of {n} rows sorted by age: {:.2} s",
                t.elapsed().as_secs_f64()
            );
        }
        // Diagnostics: index only, or index then one full-file search, so
        // memory and timing of each phase can be measured in isolation.
        "index-only" | "search-only" => {
            let path = Path::new(a(1));
            let size = std::fs::metadata(path).expect("file").len();
            let t = Instant::now();
            let doc = Document::open(path, IndexOptions::for_file_size(size), &mut |_| true)
                .expect("valid JSON");
            println!(
                "index {:.3} s, heap {:.1} MB",
                t.elapsed().as_secs_f64(),
                mb(PEAK.load(Ordering::Relaxed))
            );
            if a(0) == "search-only" {
                let opts = SearchOptions {
                    query: "zzneedle".into(),
                    case_sensitive: false,
                    regex: false,
                    keys: true,
                    values: true,
                    limit: 10,
                    range: None,
                };
                let t = Instant::now();
                search(&doc, &opts, &mut |_, _| true).expect("search");
                let s = t.elapsed().as_secs_f64();
                println!("search {s:.3} s ({:.2} GB/s)", size as f64 / s / 1e9);
            }
        }
        other => panic!("unknown command {other}"),
    }
}
