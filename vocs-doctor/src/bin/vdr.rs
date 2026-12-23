//! `vdr`: the same checks as the app, for terminals and scripts.

use doctor::model::checks;
use doctor::model::finding::Outcome;
use doctor::model::scan;

fn main() {
    let begin = std::time::Instant::now();
    let (facts, mut times) = scan::read(|_| {});
    let read = begin.elapsed();
    let checked = checks::run(&facts);
    println!("read in {read:.1?}, judged in {:.1?}\n", begin.elapsed() - read);
    for f in checks::findings(&checked) {
        println!("[{}] {} ({})", f.severity.label(), f.title, f.area.name());
        println!("    {}", f.detail);
        for c in &f.clues {
            println!("    - {c}");
        }
        for e in &f.evidence {
            println!(
                "      {}: {}{}",
                e.label,
                e.value,
                e.fix.as_ref().map(|x| format!("  [{}]", x.label())).unwrap_or_default()
            );
        }
        for (i, s) in f.steps.iter().enumerate() {
            println!("    {}. {s}", i + 1);
        }
        println!("    {:?}\n", f.fixes.iter().map(|x| x.label()).collect::<Vec<_>>());
    }
    for c in &checked {
        match &c.outcome {
            Outcome::Fine(t) => println!("ok    {}: {t}", c.name),
            Outcome::NeedsAdmin => println!("admin {}", c.name),
            Outcome::Unknown(t) => println!("?     {}: {t}", c.name),
            Outcome::Found(_) => {}
        }
    }
    times.sort_by_key(|t| std::cmp::Reverse(t.1));
    println!("\n{:?}", &times[..10]);
}
