//! The search for terminals and scripts.

use spotlight::model::config::Config;
use spotlight::model::engine::{Asked, Engine};
use spotlight::model::format::count;
use spotlight::model::query::{Scope, Target};
use std::sync::Arc;
use std::time::{Duration, Instant};

const HELP: &str = "\
Finds apps, files, folders, open windows and settings, best first.

  vsp <words>             what the window would show
  vsp --files <words>     only files. Also --apps, --folders, --windows, --settings
  vsp --paths <words>     only the paths of files and folders, one per line, for scripts
  vsp --time <words>      also how long it took
  vsp --index             read all drives now, and say how many files there are

It uses the index that vocs-spotlight keeps. Without one, the first search reads all drives.";

fn main() {
    let mut scope = Scope::All;
    let (mut paths, mut time, mut index) = (false, false, false);
    let mut words = Vec::new();
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--files" => scope = Scope::Files,
            "--folders" => scope = Scope::Folders,
            "--apps" => scope = Scope::Apps,
            "--windows" => scope = Scope::Windows,
            "--settings" => scope = Scope::Settings,
            "--paths" => paths = true,
            "--time" => time = true,
            "--index" => index = true,
            "-h" | "--help" | "/?" => return println!("{HELP}"),
            other if other.starts_with("--") => {
                eprintln!("{other} is not an option. vsp --help lists them.");
                std::process::exit(2);
            }
            _ => words.push(arg),
        }
    }
    let text = words.join(" ");
    if text.is_empty() && !index {
        return println!("{HELP}");
    }
    let config = Config::path().map(|p| Config::load(&p)).unwrap_or_default();
    let begin = Instant::now();
    let engine = Engine::start(&config, true, Arc::new(|| {}));
    if index {
        wait(&engine, |e| e.status().scanning.is_some());
        wait(&engine, |e| e.status().scanning.is_none());
        println!("{} files and folders in {:.1?}", count(engine.status().count), begin.elapsed());
        engine.close();
        return;
    }
    // Either from disk, which is quick, or from the drives.
    wait(&engine, |e| e.status().scanning.is_some());
    if engine.status().first {
        eprintln!("Reading all drives for the first time…");
        wait(&engine, |e| e.status().scanning.is_none());
        engine.close();
    }
    engine.refresh_now();
    let answer = engine.answer_now(Asked { text, scope });
    for hit in &answer.hits {
        match &hit.target {
            Target::File { path, .. } if paths => println!("{path}"),
            _ if paths => {}
            target => println!("{:<12} {}  {}", target.kind(), hit.title, hit.detail),
        }
    }
    if time {
        eprintln!("{:.2?} in {} files", answer.took, count(engine.status().count));
    }
}

fn wait(engine: &Engine, until: impl Fn(&Engine) -> bool) {
    while !until(engine) {
        std::thread::sleep(Duration::from_millis(5));
    }
}
