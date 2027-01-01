//! How fast it is, with room for a slow test machine.
//!
//! The figures printed with "tools/test.sh --speed" are the interesting part.

use std::fs;
use std::path::Path;
use std::time::Instant;

use xorez_hint::core::context::{Place, analyse};
use xorez_hint::core::engine::{Engine, now};
use xorez_hint::core::tokenizer::Shell;
use xorez_hint::sources::history::Rows;

use crate::ranking::engine;
use crate::support::{Sandbox, make_program};

/// Milliseconds a few runs take: the middle one, and the slowest of nineteen in twenty.
fn measure(name: &str, target: f64, times: usize, mut run: impl FnMut()) {
    run(); // the first one fills the caches
    let mut taken: Vec<f64> = (0..times)
        .map(|_| {
            let began = Instant::now();
            run();
            began.elapsed().as_secs_f64() * 1000.0
        })
        .collect();
    taken.sort_by(f64::total_cmp);
    let (middle, most) = (taken[times / 2], taken[times * 19 / 20]);
    println!("  {name}: {middle:.2} ms, 95% within {most:.2} ms");
    // Without the optimiser, with coverage and next to other tests it takes far longer.
    let slack = if cfg!(debug_assertions) { 40.0 } else { 1.0 };
    assert!(middle < target * slack, "{name} took {middle} ms");
}

/// 20,000 commands.
fn big() -> Engine {
    let made = engine(Path::new("/nonexistent"), &[]);
    let tools = ["git", "docker", "make", "kubectl", "python", "ssh", "npm", "cargo"];
    let verbs = ["run", "build", "test", "push", "status"];
    let commands = (0..20_000).map(|n| {
        let text = format!("{} {} item{n} --flag{}", tools[n / 5 % 8], verbs[n % 5], n % 7);
        (text, (n % 9 + 1) as f64, now() - n as f64, 0.0)
    });
    made.index.load(Rows { commands: commands.collect(), ..Rows::default() });
    assert_eq!(made.index.len(), 20_000);
    made
}

fn place(cwd: &Path, path: &str) -> Place {
    let cwd = cwd.to_str().unwrap().into();
    Place { shell: Shell::Fish, cwd, path: path.into(), ..Place::default() }
}

#[test]
fn a_large_history() {
    let made = big();
    let place = place(Path::new("/"), "/usr/bin:/bin");
    for text in ["git", "git status it"] {
        let ctx = analyse(text, text.len(), place.clone());
        measure(&format!("inline, 20,000 commands, \"{text}\""), 5.0, 60, || {
            made.suggest(&ctx, &[]);
        });
    }
    let ctx = analyse("docker ", 7, place);
    measure("popup, 20,000 commands, \"docker \"", 10.0, 60, || {
        made.complete(&ctx, Vec::new(), 100);
    });
}

#[test]
fn a_large_folder_and_many_programs() {
    let folder = tempfile::tempdir().unwrap();
    let made = engine(Path::new("/nonexistent"), &[]);
    let (files, bin) = (folder.path().join("files"), folder.path().join("bin"));
    fs::create_dir(&files).unwrap();
    fs::create_dir(&bin).unwrap();
    for number in 0..5000 {
        fs::write(files.join(format!("file-{number:05}.txt")), "").unwrap();
    }
    for number in 0..3000 {
        make_program(&bin.join(format!("tool{number}")), "");
    }
    std::thread::sleep(std::time::Duration::from_millis(100));
    let ctx = analyse("cat file-00", 11, place(&files, "/usr/bin"));
    measure("popup, folder of 5,000 files", 10.0, 60, || {
        made.complete(&ctx, Vec::new(), 100);
    });
    measure("the same, not read before", 30.0, 10, || {
        made.listing.clear();
        made.complete(&ctx, Vec::new(), 100);
    });
    let ctx = analyse("tool1", 5, place(Path::new("/"), bin.to_str().unwrap()));
    measure("popup, 3,000 programs in PATH", 10.0, 60, || {
        made.complete(&ctx, Vec::new(), 100);
    });
}

#[test]
fn a_known_command() {
    let made = engine(Path::new("/nonexistent"), &[]);
    let ctx = analyse("systemctl sta", 13, place(Path::new("/"), "/usr/bin"));
    measure("popup, a command Xorez Hint knows", 5.0, 60, || {
        made.complete(&ctx, Vec::new(), 100);
    });
}

/// From starting the program to having the answer, which is what a Tab costs.
#[test]
fn a_tab_from_start_to_end() {
    let sandbox = Sandbox::started();
    measure("Tab with one match, start to end", 15.0, 40, || {
        let popup = ["popup", "--shell", "fish", "--cursor", "8", "--", "git stat"];
        sandbox.run(&popup).says(0, &["11\ngit status \n"]);
    });
}
