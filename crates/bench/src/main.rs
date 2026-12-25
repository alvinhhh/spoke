//! spoke-bench: release benchmark of the mail engine on 50,000 synthetic
//! messages. docs/benchmark.md explains the method and the receipts.
mod args;
mod cell;
mod client;
mod cold;
mod oracle;
mod place;
mod report;
mod sources;
mod stats;
mod sys;

use args::Args;
use cell::{Cell, Load, Pace, Plan};
use client::{Ask, Client, KEY, Layer};
use oracle::Expect;
use place::{Receipts, Scratch, databases};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use spoke_bench::fixture;
use spoke_store::Store;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    pub per_account: usize,
    pub rounds: u64,
    /// Samples of every operation in each cell.
    pub samples: usize,
    /// Cold starts for each state of the file cache.
    pub cold_runs: usize,
    pub pace: Pace,
}
/// The benchmark. Any other workload gives numbers that do not compare.
const STANDARD: Settings = Settings {
    per_account: fixture::ACCOUNT_MESSAGES,
    rounds: 3,
    samples: 100,
    cold_runs: 10,
    pace: Pace {
        think: 20,
        gap: (50, 150),
    },
};
/// Exercises the same code in little time.
const SMOKE: Settings = Settings {
    per_account: 2_500,
    rounds: 1,
    samples: 4,
    cold_runs: 1,
    pace: Pace {
        think: 2,
        gap: (5, 15),
    },
};
impl Settings {
    fn read(args: &Args, default: Self) -> Result<Self, String> {
        let settings = Self {
            per_account: per_account(args, default.per_account)?,
            rounds: args.number("rounds", default.rounds)?,
            samples: args.number("samples", default.samples)?,
            cold_runs: args.number("cold-runs", default.cold_runs)?,
            pace: pace(args, default.pace)?,
        };
        if settings.rounds == 0 || settings.samples == 0 {
            return Err("--rounds and --samples start at 1".into());
        }
        Ok(settings)
    }
    fn is_standard(&self) -> bool {
        self.per_account == STANDARD.per_account
            && self.pace == STANDARD.pace
            && self.rounds >= STANDARD.rounds
            && self.samples >= STANDARD.samples
            && self.cold_runs >= STANDARD.cold_runs
    }
}
/// Fewer than 400 would leave too few conversations to act on.
fn per_account(args: &Args, default: usize) -> Result<usize, String> {
    let most = fixture::ACCOUNT_MESSAGES;
    Some(args.number("per-account", default)?)
        .filter(|count| (400..=most).contains(count))
        .ok_or_else(|| format!("--per-account is between 400 and {most}"))
}
fn pace(args: &Args, default: Pace) -> Result<Pace, String> {
    Ok(Pace {
        think: args.number("think-ms", default.think)?,
        gap: args.range("gap-ms", default.gap)?,
    })
}

fn usage() -> String {
    let Settings {
        rounds,
        samples,
        cold_runs,
        pace,
        ..
    } = STANDARD;
    let (think, gap) = (pace.think, pace.gap);
    let few = SMOKE.per_account;
    format!(
        "spoke-bench: release benchmark of the Spoke mail engine

  spoke-bench run [options]    measure 50,000 messages and write receipts
  spoke-bench smoke [options]  the same steps on a small mailbox, not a benchmark
  spoke-bench ids [--json]     accounts, conversations and searches of the fixture
  spoke-bench report --out O   print the report of the receipts in O

Options of run and smoke
  --dir D          mail stores go here (default: a new temporary directory)
  --out O          receipts go here (default: target/benchmark/receipts/<time>)
  --rounds N       repetitions of every cell ({rounds})
  --samples N      samples of every operation in a cell ({samples})
  --cold-runs N    cold starts for each state of the file cache ({cold_runs})
  --think-ms N     mean pause before a request ({think})
  --gap-ms A-B     pause after a sync page ({}-{})
  --keep           leave the mail stores in place
  --force          run only: measure although something spoils the numbers
  --per-account N  smoke and ids only: messages per account ({few} for smoke)

Both directories must be new or empty.
",
        gap.0, gap.1
    )
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Build {
    pub rustc: String,
    pub target: String,
    pub profile: String,
    pub opt_level: String,
    /// `[profile.release]` of the workspace.
    pub release: String,
    /// `CARGO_PROFILE_RELEASE_*` variables, which change it.
    pub overrides: String,
    pub rustflags: String,
    /// Digest of the sources this binary was built from.
    pub sources: String,
    /// `git describe` of the checkout when the run started.
    pub commit: String,
}

/// The mail store every cell starts from.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Seed {
    pub ns: u64,
    pub files: usize,
    pub bytes: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ColdRun {
    /// State of the store's files in the file cache: `warm` or `evicted`.
    pub cache: String,
    /// Largest share of a file that stayed cached after its eviction.
    pub still_cached: Option<f64>,
    pub cold: cold::Cold,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Receipt {
    pub schema: u32,
    pub started: String,
    pub finished: String,
    /// True for the standard workload, a release build and a quiet host.
    pub benchmark: bool,
    /// Why it is not a benchmark.
    pub problems: Vec<String>,
    /// Conditions this platform does not reveal.
    pub unchecked: Vec<String>,
    pub host: sys::Host,
    pub memory_kind: String,
    pub build: Build,
    pub settings: Settings,
    pub seed: Seed,
    /// Files with the cells, in the order they ran.
    pub cells: Vec<String>,
    pub cold: Vec<ColdRun>,
}

/// What is wrong with a run, one entry for each kind of trouble.
#[derive(Default)]
struct Findings {
    problems: BTreeMap<&'static str, String>,
    unchecked: BTreeSet<&'static str>,
}
impl Findings {
    fn problem(&mut self, kind: &'static str, text: String) {
        self.problems.entry(kind).or_insert(text);
    }
    fn unchecked(&mut self, what: &'static str) {
        self.unchecked.insert(what);
    }
    fn build(&mut self, build: &Build, checkout: &Path) {
        if cfg!(debug_assertions) || build.profile != "release" || build.opt_level != "3" {
            self.problem("build", "not a release build".into());
        }
        if !build.overrides.is_empty() {
            let text = format!("the release profile was changed: {}", build.overrides);
            self.problem("profile", text);
        }
        if !build.rustflags.is_empty() {
            self.problem("flags", format!("built with RUSTFLAGS {}", build.rustflags));
        }
        if !checkout.join("Cargo.lock").exists() {
            self.unchecked("whether this binary matches the sources");
        } else if sources::digest(checkout) != build.sources {
            let text = "the sources changed after this binary was built";
            self.problem("sources", text.into());
        }
    }
    /// The runner itself keeps up to two processors busy once it has started.
    fn host(&mut self, conditions: &sys::Conditions, own_load: f64, when: &str) {
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
        match conditions.load {
            Some(load) if load > cores as f64 / 2.0 + own_load => {
                let text = format!("load average {load:.1} on {cores} processors {when}");
                self.problem("load", text);
            }
            Some(_) => {}
            None => self.unchecked("load average"),
        }
        match conditions.on_battery {
            Some(true) => self.problem("battery", format!("on battery power {when}")),
            Some(false) => {}
            None => self.unchecked("power source"),
        }
        match conditions.low_power {
            Some(true) => self.problem("low power", format!("low-power mode {when}")),
            Some(false) => {}
            None => self.unchecked("low-power mode"),
        }
        match conditions.thermal {
            Some(0) => {}
            Some(level) => {
                self.problem("thermal", format!("thermal pressure level {level} {when}"))
            }
            None => self.unchecked("thermal pressure"),
        }
    }
}

/// The checkout this binary was built from.
fn checkout() -> &'static Path {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    manifest.ancestors().nth(2).unwrap_or(manifest)
}

fn build() -> Build {
    let commit = Command::new("git")
        .arg("-C")
        .arg(checkout())
        .args(["--no-optional-locks", "describe", "--always", "--dirty"])
        .output();
    Build {
        rustc: env!("SPOKE_BENCH_RUSTC").into(),
        target: env!("SPOKE_BENCH_TARGET").into(),
        profile: env!("SPOKE_BENCH_PROFILE").into(),
        opt_level: env!("SPOKE_BENCH_OPT").into(),
        release: env!("SPOKE_BENCH_RELEASE").into(),
        overrides: env!("SPOKE_BENCH_OVERRIDES").into(),
        rustflags: env!("SPOKE_BENCH_FLAGS").into(),
        sources: env!("SPOKE_BENCH_SOURCES").into(),
        commit: commit
            .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
            .unwrap_or_default(),
    }
}

fn unix_time() -> Duration {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
}
/// Now in UTC, such as `20261224T080910Z`.
fn stamp() -> String {
    let now = unix_time().as_secs() as i64;
    let (year, month, day) = fixture::civil(now);
    let (hour, minute, second) = (now / 3600 % 24, now / 60 % 60, now % 60);
    format!("{year:04}{month:02}{day:02}T{hour:02}{minute:02}{second:02}Z")
}

fn json(value: &impl Serialize) -> Result<Vec<u8>, String> {
    serde_json::to_vec_pretty(value).map_err(|e| e.to_string())
}
fn read<T: DeserializeOwned>(path: &Path) -> Result<T, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", path.display()))
}

/// Runs one step in a new process of this program and returns its output.
fn child<T: DeserializeOwned>(command: &str, options: &[(&str, String)]) -> Result<T, String> {
    let program = std::env::current_exe().map_err(|e| format!("this program: {e}"))?;
    let mut process = Command::new(program);
    process.arg(command);
    for (name, value) in options {
        process.arg(format!("--{name}")).arg(value);
    }
    let output = process
        .stdin(Stdio::null())
        .stderr(Stdio::inherit())
        .output()
        .map_err(|e| format!("start {command}: {e}"))?;
    if !output.status.success() {
        return Err(format!("the {command} process failed: {}", output.status));
    }
    serde_json::from_slice(&output.stdout).map_err(|e| format!("output of {command}: {e}"))
}

/// Imports the fixture as sync would, page by page, and checks the result.
fn seed(store: &Path, expect: &Expect) -> Result<Seed, String> {
    let per_account = expect.per_account;
    let (client, _) = Client::open(Layer::Direct, store);
    let ask = Ask::BenchmarkSeed { per_account };
    let (_, timing) = client.call::<serde_json::Value>(&ask);
    client.close();
    cell::check_store(store, expect, &BTreeMap::new());
    let mut seed = Seed {
        ns: timing.total,
        ..Default::default()
    };
    for file in databases(store)? {
        let bytes = std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
        if bytes.starts_with(b"SQLite format 3") {
            return Err(format!("{} is not encrypted", file.display()));
        }
        seed.files += 1;
        seed.bytes += bytes.len() as u64;
    }
    Ok(seed)
}

fn text(path: &Path) -> Result<String, String> {
    path.to_str()
        .map(String::from)
        .ok_or_else(|| format!("{} is not UTF-8", path.display()))
}

fn run(args: &Args, smoke: bool) -> Result<(), String> {
    let settings = Settings::read(args, if smoke { SMOKE } else { STANDARD })?;
    let build = build();
    let mut findings = Findings::default();
    if !settings.is_standard() {
        findings.problem("workload", "not the standard workload".into());
    }
    findings.build(&build, checkout());
    findings.host(&sys::conditions(), 0.0, "at the start");
    let refuse = |findings: &Findings| -> Result<(), String> {
        if smoke || args.flag("force") || findings.problems.is_empty() {
            return Ok(());
        }
        let problems: Vec<&str> = findings.problems.values().map(String::as_str).collect();
        Err(format!(
            "this would not be a benchmark: {}. Use --force to measure anyway. The report then says why the numbers do not count.",
            problems.join("; ")
        ))
    };
    refuse(&findings)?;

    let started = stamp();
    let dir = args.path("dir").unwrap_or_else(|| {
        let name = format!("spoke-bench-{started}-{}", std::process::id());
        std::env::temp_dir().join(name)
    });
    let mut scratch = Scratch::claim(&dir, args.flag("keep"))?;
    let host = sys::host(scratch.path());
    if ["tmpfs", "ramfs"].contains(&host.file_system.as_str()) {
        let text = "the mail stores are in memory. Use --dir for a real disk";
        findings.problem("storage", text.into());
    }
    refuse(&findings)?;
    let out = match args.path("out") {
        Some(out) => out,
        None if checkout().join("Cargo.lock").exists() => {
            checkout().join("target/benchmark/receipts").join(&started)
        }
        None => return Err("the checkout of this binary is gone: give --out".into()),
    };
    let receipts = Receipts::claim(&out)?;
    eprintln!(
        "mail stores in {}\nreceipts in {}",
        scratch.path().display(),
        receipts.path().display()
    );

    eprintln!(
        "expected results for {} messages per account",
        settings.per_account
    );
    let expect = oracle::expect(settings.per_account);
    let model = receipts.path().join("fixture.json");
    receipts.write("fixture.json", &json(&expect)?)?;
    eprintln!("importing the fixture");
    let golden = scratch.folder("golden")?;
    let seed = seed(&golden, &expect)?;

    let mut kinds = vec![];
    for layer in Layer::ALL {
        kinds.extend(Load::ALL.map(|load| (layer, load)));
    }
    let mut cells: Vec<(String, Cell)> = vec![];
    for round in 1..=settings.rounds {
        // Every kind takes every position, so a slow drift hits all alike.
        kinds.rotate_left(1);
        for (layer, load) in &kinds {
            let name = format!("r{round}-{}-{}", layer.name(), load.name());
            eprintln!("cell {name}");
            let store = scratch.copy(&golden, &name)?;
            let (low, high) = settings.pace.gap;
            let cell: Cell = child(
                "cell",
                &[
                    ("store", text(&store)?),
                    ("model", text(&model)?),
                    ("layer", layer.name().into()),
                    ("load", load.name().into()),
                    ("round", round.to_string()),
                    ("samples", settings.samples.to_string()),
                    ("think-ms", settings.pace.think.to_string()),
                    ("gap-ms", format!("{low}-{high}")),
                ],
            )?;
            scratch.remove(&store)?;
            for conditions in [&cell.before, &cell.after] {
                findings.host(conditions, 2.0, &format!("in cell {name}"));
            }
            let file = format!("cell-{name}.json");
            let bytes = serde_json::to_vec(&cell).map_err(|e| e.to_string())?;
            receipts.write(&file, &bytes)?;
            cells.push((file, cell));
        }
    }

    let store = scratch.copy(&golden, "cold")?;
    let mut cold = vec![];
    for number in 1..=settings.cold_runs {
        for cache in ["warm", "evicted"] {
            eprintln!("cold start {number}, {cache} file cache");
            let mut still_cached = None;
            for file in databases(&store)? {
                if cache == "warm" {
                    File::open(&file)
                        .and_then(|mut file| std::io::copy(&mut file, &mut std::io::sink()))
                        .map_err(|e| format!("{}: {e}", file.display()))?;
                } else if let Some(share) = sys::evict(&file) {
                    still_cached = Some(share.max(still_cached.unwrap_or(0.0)));
                }
            }
            if cache == "evicted" && still_cached.is_none() {
                findings.unchecked("cold starts with an empty file cache");
                continue;
            }
            let options = [
                ("store", text(&store)?),
                ("model", text(&model)?),
                ("spawned", unix_time().as_nanos().to_string()),
            ];
            cold.push(ColdRun {
                cache: cache.into(),
                still_cached,
                cold: child("cold", &options)?,
            });
        }
    }
    findings.host(&sys::conditions(), 2.0, "at the end");

    // Last, because a failed attempt may leave marks.
    let mut wrong = KEY;
    wrong[0] ^= 1;
    if Store::open(&golden, &wrong).is_ok() {
        return Err("the store opened with a wrong key".into());
    }

    let receipt = Receipt {
        schema: 1,
        started,
        finished: stamp(),
        benchmark: findings.problems.is_empty(),
        problems: findings.problems.into_values().collect(),
        unchecked: findings
            .unchecked
            .iter()
            .map(|what| (*what).into())
            .collect(),
        host,
        memory_kind: sys::MEMORY.into(),
        build,
        settings,
        seed,
        cells: cells.iter().map(|(file, _)| file.clone()).collect(),
        cold,
    };
    let cells: Vec<Cell> = cells.into_iter().map(|(_, cell)| cell).collect();
    let report = report::render(&receipt, &expect, &cells);
    receipts.write("report.md", report.as_bytes())?;
    receipts.write("receipt.json", &json(&receipt)?)?;
    println!("{report}");
    eprintln!("receipts in {}", receipts.path().display());
    Ok(())
}

fn report(out: &Path) -> Result<(), String> {
    let receipt: Receipt = read(&out.join("receipt.json"))?;
    let expect: Expect = read(&out.join("fixture.json"))?;
    let cells = receipt.cells.iter().map(|name| read(&out.join(name)));
    let cells: Vec<Cell> = cells.collect::<Result<_, _>>()?;
    println!("{}", report::render(&receipt, &expect, &cells));
    Ok(())
}

fn plan(args: &Args) -> Result<Plan, String> {
    let (layer, load) = (args.required("layer")?, args.required("load")?);
    Ok(Plan {
        layer: Layer::ALL
            .into_iter()
            .find(|known| known.name() == layer)
            .ok_or("unknown layer")?,
        load: Load::ALL
            .into_iter()
            .find(|known| known.name() == load)
            .ok_or("unknown load")?,
        round: args.number("round", 1)?,
        samples: args.number("samples", SMOKE.samples)?,
        pace: pace(args, SMOKE.pace)?,
    })
}

fn execute(started: (Duration, Instant)) -> Result<(), String> {
    let arguments: Result<Vec<String>, _> = std::env::args_os()
        .skip(1)
        .map(|a| a.into_string())
        .collect();
    let args = Args::parse(arguments.map_err(|a| format!("{a:?} is not UTF-8"))?)?;
    match args.command.as_str() {
        "run" => run(&args, false),
        "smoke" => run(&args, true),
        "report" => report(Path::new(args.required("out")?)),
        "ids" => {
            let expect = oracle::expect(per_account(&args, fixture::ACCOUNT_MESSAGES)?);
            if args.flag("json") {
                println!("{}", String::from_utf8_lossy(&json(&expect)?));
            } else {
                println!("{}", report::contract(&expect));
            }
            Ok(())
        }
        "cell" => {
            let store = PathBuf::from(args.required("store")?);
            let expect: Expect = read(Path::new(args.required("model")?))?;
            let cell = cell::run(&store, &expect, plan(&args)?);
            println!(
                "{}",
                serde_json::to_string(&cell).map_err(|e| e.to_string())?
            );
            Ok(())
        }
        "cold" => {
            let spawned = args.required("spawned")?.parse();
            let spawned = Duration::from_nanos(spawned.map_err(|_| "--spawned needs a time")?);
            let launch = started.0.saturating_sub(spawned);
            let store = PathBuf::from(args.required("store")?);
            let model = args.required("model")?;
            let cold = cold::run(&store, launch, started.1, || read(Path::new(model)))?;
            println!(
                "{}",
                serde_json::to_string(&cold).map_err(|e| e.to_string())?
            );
            Ok(())
        }
        _ => {
            print!("{}", usage());
            Ok(())
        }
    }
}

fn main() -> ExitCode {
    let started = (unix_time(), Instant::now());
    match execute(started) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("spoke-bench: {message}");
            ExitCode::from(2)
        }
    }
}
