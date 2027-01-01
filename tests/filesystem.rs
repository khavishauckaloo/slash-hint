use std::collections::BTreeMap;
use std::fs::{self, File};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use tempfile::TempDir;
use xorez_hint::core::candidate::Candidate;
use xorez_hint::core::context::{Place, analyse};
use xorez_hint::sources::commands::Registry;
use xorez_hint::sources::filesystem::{Listing, candidates, inspect};
use xorez_hint::sources::programs::Programs;

use crate::support::{as_nobody, make_program};

/// The folder seems to have been changed a while ago, so that listings are kept.
fn long_ago(folder: &Path) {
    File::open(folder).unwrap().set_modified(SystemTime::now() - Duration::from_secs(100)).unwrap();
}

fn folder() -> TempDir {
    let made = tempfile::tempdir().unwrap();
    let base = made.path();
    for name in ["Documents", "Documentation", "Downloads", ".hidden", "my folder"] {
        fs::create_dir(base.join(name)).unwrap();
    }
    let files = "script.py scraper.py scores.txt -dash a\x1bb it's.txt Documents/inner.txt";
    for name in files.split(' ').chain(["my file.txt"]) {
        fs::write(base.join(name), "x").unwrap();
    }
    symlink("Documents", base.join("link")).unwrap();
    symlink("nowhere", base.join("broken")).unwrap();
    long_ago(base);
    made
}

fn complete(cwd: &Path, text: &str) -> BTreeMap<String, Candidate> {
    complete_from(&Listing::default(), cwd, text)
}

fn complete_from(listing: &Listing, cwd: &Path, text: &str) -> BTreeMap<String, Candidate> {
    let cwd = cwd.to_str().unwrap().to_owned();
    let home = cwd.clone();
    let place = Place { cwd, path: "/usr/bin".into(), ..Place::default() };
    let (ctx, registry) = (analyse(text, text.len(), place), Registry::load());
    let mut found = Vec::new();
    candidates(listing, Path::new(&home), &ctx, &registry.locate(&ctx), &mut found);
    found.into_iter().map(|candidate| (candidate.text.clone(), candidate)).collect()
}

fn names(found: &BTreeMap<String, Candidate>) -> Vec<&str> {
    found.keys().map(String::as_str).collect()
}

#[test]
fn prefixes_and_folders() {
    let folder = folder();
    let found = complete(folder.path(), "cd Doc");
    assert_eq!(names(&found), ["Documentation/", "Documents/"]);
    assert!(found["Documents/"].fits > found["Documentation/"].fits);
    assert_eq!(names(&complete(folder.path(), "python scr")), ["scraper.py", "script.py"]);
}

#[test]
fn folders_only_after_cd() {
    let folder = folder();
    let found = complete(folder.path(), "cd ");
    assert!(found.len() > 3 && found.keys().all(|name| name.ends_with('/')));
}

#[test]
fn hidden_files_only_when_asked_for() {
    let folder = folder();
    assert!(!complete(folder.path(), "cd ").contains_key(".hidden/"));
    assert!(complete(folder.path(), "cd .").contains_key(".hidden/"));
}

#[test]
fn quoting_is_kept() {
    let folder = folder();
    for (typed, result) in [
        ("cat my", r"cat my\ file.txt "),
        (r"cat my\ ", r"cat my\ file.txt "),
        ("cat \"my", "cat \"my file.txt\" "),
        ("cat 'my f", "cat 'my file.txt' "),
        ("cat it", r"cat it\'s.txt "),
        ("cat 'it", r"cat 'it'\''s.txt' "),
    ] {
        let found = complete(folder.path(), typed);
        assert!(found.values().any(|candidate| candidate.buffer == result), "{typed}");
    }
    assert!(complete(folder.path(), "cat m'y").is_empty()); // a quote in the middle
}

#[test]
fn paths() {
    let folder = folder();
    let found = complete(folder.path(), "cat Documents/in");
    assert_eq!(found["inner.txt"].buffer, "cat Documents/inner.txt ");
    let full = format!("cat {}/Documents/in", folder.path().display());
    assert_eq!(complete(Path::new("/"), &full)["inner.txt"].buffer, format!("{full}ner.txt "));
    assert_eq!(complete(folder.path(), "cat ./scr")["script.py"].buffer, "cat ./script.py ");
    assert_eq!(complete(folder.path(), "./scr")["script.py"].buffer, "./script.py ");
}

#[test]
fn home() {
    let folder = folder();
    assert_eq!(complete(folder.path(), "cd ~/Doc")["Documents/"].buffer, "cd ~/Documents/");
    assert_eq!(complete(folder.path(), "cd $HOME/Doc")["Documents/"].buffer, "cd $HOME/Documents/");
    assert!(complete(folder.path(), "cd $OTHER/Doc").is_empty());
}

#[test]
fn a_value_after_an_equals_sign() {
    let folder = folder();
    assert!(complete(folder.path(), "grep --file=sco").is_empty()); // not one we know
    let found = complete(folder.path(), "chmod --reference=sco");
    assert_eq!(found["scores.txt"].buffer, "chmod --reference=scores.txt ");
    let _ = complete(folder.path(), "chmod '--reference'="); // quotes in odd places
    assert!(complete(folder.path(), "python sco").is_empty()); // the wrong kind of file
}

#[test]
fn a_leading_dash_is_not_taken_for_an_option() {
    let folder = folder();
    assert_eq!(complete(folder.path(), "cat ")["-dash"].buffer, "cat ./-dash ");
}

#[test]
fn names_that_could_move_the_cursor_are_left_out() {
    let folder = folder();
    assert!(!complete(folder.path(), "cat ").keys().any(|name| name.contains('\x1b')));
}

#[test]
fn a_name_that_is_not_text_is_left_out() {
    let folder = folder();
    let name = std::ffi::OsStr::from_bytes(b"caf\xe9");
    fs::write(folder.path().join(name), "x").unwrap();
    assert!(complete(folder.path(), "cat caf").is_empty());
}

#[test]
fn a_file_you_may_not_read() {
    let folder = folder();
    fs::set_permissions(folder.path().join("scores.txt"), fs::Permissions::from_mode(0o000))
        .unwrap();
    fs::set_permissions(folder.path(), fs::Permissions::from_mode(0o755)).unwrap();
    let mut found = complete(folder.path(), "ls sco").remove("scores.txt").unwrap();
    as_nobody(|| inspect(&mut found));
    assert!(!found.valid && found.description == "No permission to open");
}

#[test]
fn links_sizes_and_special_files() {
    let folder = folder();
    let base = folder.path();
    let _socket = UnixListener::bind(base.join("socket")).unwrap();
    for (name, size) in [("small", 12), ("notes", 2500), ("big", 25_000), ("huge", 3_200_000)] {
        File::create(base.join(name)).unwrap().set_len(size).unwrap();
    }
    File::create(base.join("vast")).unwrap().set_len(4_000_000_000_000).unwrap();
    symlink("a\x1bb", base.join("odd")).unwrap();
    let mut found = complete(base, "ls ");
    found.values_mut().for_each(inspect);
    for (name, about) in [
        ("link/", "Link to Documents"),
        ("broken", "Broken link"),
        ("socket", "Special file"),
        ("small", "12 bytes"),
        ("notes", "2.5 KB"),
        ("big", "25 KB"),
        ("huge", "3.2 MB"),
        ("vast", "4000 GB"),
        ("Documents/", "Folder"),
        ("odd", "Link"),
    ] {
        assert_eq!(found[name].description, about, "{name}");
        assert_eq!(found[name].valid, name != "broken", "{name}");
    }
    // Deleted a moment ago: no harm.
    let mut gone = complete(base, "ls small").remove("small").unwrap();
    fs::remove_file(base.join("small")).unwrap();
    inspect(&mut gone);
    assert!(gone.valid && gone.description.is_empty());
}

#[test]
fn a_folder_is_read_again_only_when_it_changed() {
    let (folder, listing) = (folder(), Listing::default());
    let one = listing.read(folder.path());
    assert!(Arc::ptr_eq(&one, &listing.read(folder.path())));
    fs::write(folder.path().join("scheme.txt"), "x").unwrap();
    let found = complete_from(&listing, folder.path(), "cat sc");
    assert!(found.contains_key("scheme.txt"));
    listing.clear();
    assert!(listing.is_empty());
}

#[test]
fn nothing_from_a_folder_that_is_not_there() {
    let folder = folder();
    assert!(complete(folder.path(), "cat nowhere/x").is_empty());
    // One that is a file.
    assert!(Listing::default().read(&folder.path().join("script.py")).is_empty());
}

#[test]
fn folders_too_large_to_read_whole_and_many_of_them() {
    let folder = tempfile::tempdir().unwrap();
    for number in 0..30 {
        fs::create_dir(folder.path().join(number.to_string())).unwrap();
    }
    let mut listing = Listing::default();
    (listing.most, listing.keep) = (10, 3);
    assert_eq!(listing.read(folder.path()).len(), 10);
    for number in 0..5 {
        listing.read(&folder.path().join(number.to_string()));
    }
    assert_eq!(listing.len(), 3);
    let programs = Programs::default();
    assert!(programs.is_empty());
    for number in 0..20 {
        programs.names(folder.path().join(number.to_string()).to_str().unwrap());
    }
    assert!(programs.len() <= 16);
    programs.refresh();
    assert_eq!(programs.len(), 0);
}

#[test]
fn programs_are_found_and_changes_are_noticed() {
    let folder = tempfile::tempdir().unwrap();
    let (one, two) = (folder.path().join("one"), folder.path().join("two"));
    for path in [&one, &two] {
        fs::create_dir(path).unwrap();
    }
    make_program(&one.join("tool"), "");
    fs::write(one.join("notes"), "").unwrap();
    fs::set_permissions(one.join("notes"), fs::Permissions::from_mode(0o644)).unwrap();
    let mut programs = Programs::default();
    programs.check = Duration::ZERO;
    let path = format!("{}:{}:relative::/no/such/folder", one.display(), two.display());
    let names = programs.names(&path);
    assert_eq!(*names, ["tool"]);
    assert!(Arc::ptr_eq(&names, &programs.names(&path)));
    std::thread::sleep(Duration::from_millis(20));
    make_program(&two.join("other"), "");
    assert_eq!(*programs.names(&path), ["other", "tool"]);
    assert!(programs.has(&path, "tool") && !programs.has(&path, "notes"));
    // Not looked at again so soon.
    let programs = Programs::default();
    assert!(Arc::ptr_eq(&programs.names(&path), &programs.names(&path)));
}
