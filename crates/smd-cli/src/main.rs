use anyhow::{ensure, Result};
use clap::{Parser, Subcommand};
use disk_core::{
    models::*,
    reclaim::executor::execute,
    recognizers::{browsers, replace_browsers, report, Planner},
    scanner::walker::*,
    store::ReportStore,
    volume,
};
use serde_json::{json, Value};
#[derive(Parser)]
#[command(name = "smd", version, about = "Windows disk usage and safe cleanup")]
struct Args {
    #[arg(long, global = true)]
    json: bool,
    #[arg(long, global = true)]
    demo: bool,
    #[command(subcommand)]
    command: Cmd,
}
#[derive(Subcommand)]
enum Cmd {
    Helper {
        #[command(subcommand)]
        command: Helper,
    },
    Volumes,
    Scan {
        #[arg(long)]
        path: Option<String>,
    },
    Status,
    Things {
        #[arg(long)]
        kind: Option<String>,
        /// Read browser record counts for this invocation only.
        #[arg(long)]
        browser_privacy: bool,
    },
    Clean {
        #[arg(long,num_args=1..)]
        id: Vec<String>,
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        yes: bool,
    },
    History {
        #[arg(long, default_value_t = 30)]
        days: u32,
    },
}
#[derive(Subcommand)]
enum Helper {
    Status,
}
fn scan(p: &str, force: bool) -> Result<Report> {
    let path = if p.is_empty() {
        volume::current("")?.mount_point
    } else {
        std::path::absolute(p)?.to_string_lossy().into_owned()
    };
    let v = volume::current(&path)?;
    let t = if force {
        disk_core::scanner::scan_best(&path, &v.id, &CancelToken::default(), &|_, _| {})?
    } else {
        scan_tree(&path, &v.id)?
    };
    let current = volume::current(&path)?;
    ensure!(v.id == current.id, "Volume changed");
    let r = report(&t, current);
    ReportStore::open()?.save(&r, &t)?;
    Ok(r)
}
fn scan_tree(p: &str, id: &str) -> Result<disk_core::tree::ScanTree> {
    disk_core::scanner::resume(p, id, &CancelToken::default(), &|_, _| {})
}
fn run(args: Args) -> Result<Value> {
    let demo = args.demo;
    let latest = || {
        if demo {
            Ok(DemoData::report())
        } else {
            let db = ReportStore::open()?;
            let mut r = db.latest()?;
            // Older saved reports can contain private rows.
            r.things.retain_mut(|x| {
                if x.kind != ThingKind::Browser {
                    return true;
                }
                x.items.retain(|i| i.tier == Tier::Regenerable);
                x.bytes = x.items.iter().map(|i| i.bytes).sum();
                !x.items.is_empty()
            });
            if r.engine != Engine::Walker
                && volume::current(&r.root).is_ok_and(|v| v.id == r.volume_id)
            {
                scan(&r.root, false)
            } else {
                Ok(r)
            }
        }
    };
    Ok(match args.command {
        Cmd::Helper { .. } => disk_core::helper_proto::HelperClient::status(),
        Cmd::Volumes => json!(if demo {
            vec![DemoData::report().volume]
        } else {
            volume::list()
        }),
        Cmd::Scan { path } => json!(if demo {
            DemoData::report()
        } else {
            scan(&path.unwrap_or_default(), false)?
        }),
        Cmd::Status => {
            let r = latest().ok();
            let volumes = if demo {
                vec![DemoData::report().volume]
            } else {
                volume::list()
            };
            json!({"volumes":volumes,"last":r.map(|r|json!({"engine":r.engine,"root":r.root,"createdAt":r.created_at,"files":r.scanned_files,"things":r.things.len(),"bytes":r.scanned_bytes}))})
        }
        Cmd::Things {
            kind,
            browser_privacy,
        } => {
            let mut r = latest()?;
            if browser_privacy && !demo {
                ensure!(
                    volume::current(&r.root)?.id == r.volume_id,
                    "Volume changed"
                );
                let t = ReportStore::open()?.snapshot(&r.volume_id)?;
                ensure!(t.path(0) == r.root, "Scan changed");
                replace_browsers(&mut r, browsers::scan_privacy(&t));
            }
            json!(r
                .things
                .into_iter()
                .filter(|x| kind.as_ref().is_none_or(|k| json!(x.kind) == *k))
                .collect::<Vec<_>>())
        }
        Cmd::History { days } => {
            if demo {
                json!([])
            } else {
                let id = latest()
                    .map(|r| r.volume_id)
                    .unwrap_or(volume::current("")?.id);
                json!(ReportStore::open()?.history(&id, days)?)
            }
        }
        Cmd::Clean { id, dry_run, yes } => {
            let r = latest()?;
            let selected = if id.is_empty() {
                r.things
                    .iter()
                    .flat_map(|x| &x.items)
                    .filter(|i| i.preselected)
                    .map(|i| i.id.clone())
                    .collect()
            } else {
                id.into_iter().collect()
            };
            let plan = Planner::plan(&r.things, &selected);
            if yes && !dry_run {
                if !demo {
                    let fresh = scan(&r.root, true)?;
                    ensure!(
                        fresh.volume_id == r.volume_id
                            && Planner::plan(&fresh.things, &selected) == plan,
                        "Plan changed. Preview again."
                    )
                }
                let result = execute(plan, &CancelToken::default(), demo, |_| {});
                if !demo {
                    scan(&r.root, true)?;
                }
                json!(result)
            } else {
                json!(plan)
            }
        }
    })
}
fn main() -> Result<()> {
    let a = Args::parse();
    let compact = a.json;
    let v = run(a)?;
    if compact {
        println!("{v}")
    } else {
        println!("{v:#}")
    }
    Ok(())
}
