//! The search for terminals and scripts.

use spotlight::model::config::Config;
use spotlight::model::engine::{Asked, Engine};
use spotlight::model::format::count;
use spotlight::model::query::{Hit, Scope, Target};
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
    // Normal searches can use the saved index immediately. --index always waits for this scan.
    if let Err(error) = engine.wait_ready(index, Duration::from_secs(15 * 60)) {
        eprintln!("vsp: {error}");
        std::process::exit(1);
    }
    if index {
        println!("{} files and folders in {:.1?}", count(engine.status().count), begin.elapsed());
        engine.close();
        return;
    }
    if engine.status().first {
        engine.close();
    }
    engine.refresh_now();
    let answer = engine.terminal_answer(Asked { text, scope });
    if paths {
        for path in file_paths(&answer.hits) {
            println!("{path}");
        }
    } else {
        for hit in &answer.hits {
            println!("{:<12} {}  {}", hit.target.kind(), hit.title, hit.detail);
        }
    }
    if time {
        eprintln!("{:.2?} in {} files", answer.took, count(engine.status().count));
    }
}

fn file_paths(hits: &[Hit]) -> impl Iterator<Item = &str> {
    hits.iter().filter_map(|hit| match &hit.target {
        Target::File { path, .. } => Some(path.as_str()),
        _ => None,
    })
}

#[test]
fn paths_mode_respects_scope_while_browsing() {
    let root = std::env::temp_dir().join(format!("vsp-cli-scope-{}", std::process::id()));
    let folder = root.join("subfolder");
    let file = root.join("notes.txt");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(&file, b"sample").unwrap();
    let engine = Engine::still(Vec::new(), Default::default(), Default::default(), Arc::new(|| {}));
    let paths = |scope| {
        let answer = engine.answer_now(Asked { text: format!("{}\\", root.display()), scope });
        file_paths(&answer.hits).map(std::path::PathBuf::from).collect::<Vec<_>>()
    };
    assert_eq!(paths(Scope::Files), [file]);
    assert_eq!(paths(Scope::Folders), [root.clone(), folder]);
    assert!(paths(Scope::Apps).is_empty());
    std::fs::remove_dir_all(root).unwrap();
}
