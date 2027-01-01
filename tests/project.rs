//! The documents, the website details, the version and the list of tests agree with the
//! files.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::path::Path;

use regex::Regex;
use serde_json::Value;
use toml::Table;
use xorez_hint::VERSION;
use xorez_hint::utils::config::{SECTIONS, Settings, check};

use crate::support::{ROOT, Sandbox};

const DOCS: [&str; 8] = [
    "README.md",
    "ARCHITECTURE.md",
    "CONTRIBUTING.md",
    "TESTING.md",
    "CHANGELOG.md",
    "docs/shell-integration.md",
    "docs/protocol.md",
    "docs/security.md",
];

fn read(name: &str) -> String {
    fs::read_to_string(Path::new(ROOT).join(name)).unwrap()
}

fn found(pattern: &str, text: &str) -> Vec<String> {
    let pattern = Regex::new(pattern).unwrap();
    pattern.captures_iter(text).map(|found| found[1].to_owned()).collect()
}

#[test]
fn every_picture_and_file_link_exists() {
    for name in DOCS {
        let text = read(name);
        for link in found(r#"(?:src|href)="([^"]+)""#, &text)
            .into_iter()
            .chain(found(r"\]\(([^)]+)\)", &text))
            .filter(|link| !link.starts_with("http") && !link.starts_with('#'))
        {
            let file = link.split('#').next().unwrap();
            let path = Path::new(ROOT).join(name).parent().unwrap().join(file);
            assert!(path.exists(), "{name}: {link}");
        }
    }
}

#[test]
fn every_link_inside_a_page_has_its_heading() {
    // The anchor GitHub gives a heading.
    let odd = Regex::new(r"[^\w\- ]").unwrap();
    let slug =
        |heading: &str| odd.replace_all(&heading.trim().to_lowercase(), "").replace(' ', "-");
    let code = Regex::new(r"(?s)```.*?```").unwrap();
    for name in DOCS {
        let text = code.replace_all(&read(name), "").into_owned();
        let anchors: HashSet<_> = found(r"(?m)^#+ (.+)$", &text).iter().map(|h| slug(h)).collect();
        for link in found(r##"(?:\]\(|href=")#([^)"]+)"##, &text) {
            assert!(anchors.contains(&link), "{name}: {link}");
        }
    }
}

#[test]
fn the_changelog_starts_with_this_version() {
    assert_eq!(found(r"(?m)^## (\S+)", &read("CHANGELOG.md"))[0], VERSION);
}

#[test]
fn the_website_details_point_at_real_files() {
    let data: Value = serde_json::from_str(&read("project-store.json")).unwrap();
    let pictures = data["screenshots"].as_array().unwrap().iter().chain([&data["icon"]]);
    for path in pictures {
        assert!(Path::new(ROOT).join(path.as_str().unwrap()).is_file(), "{path}");
    }
    assert_eq!(data["description"].as_str().unwrap(), read(".github/about.md").trim());
    for entry in fs::read_dir(Path::new(ROOT).join("docs/screenshots")).unwrap().flatten() {
        let same = Path::new(ROOT).join(".github/app").join(entry.file_name());
        assert!(fs::read(entry.path()).unwrap() == fs::read(same).unwrap(), "{entry:?}");
    }
}

#[test]
fn every_download_is_a_file_that_is_released() {
    let release = read(".github/workflows/release.yml");
    let published = found(r"dist/(xorez-hint_\w+\.deb)", &release);
    assert_eq!(published, ["xorez-hint_amd64.deb", "xorez-hint_arm64.deb"]);
    for name in ["README.md", "project-store.json"] {
        let links = found(r"releases/latest/download/([\w.-]+)", &read(name));
        assert_eq!(links, published, "{name}");
    }
}

#[test]
fn every_command_is_in_the_readme() {
    let text = read("README.md");
    let commands = found(r"(?m)^    ([a-z]+) ", &Sandbox::new().run(&["help"]).out);
    assert!(commands.len() > 10);
    for command in commands.iter().filter(|command| *command != "help") {
        let pattern = Regex::new(&format!("`{command}[` ]")).unwrap();
        assert!(pattern.is_match(&text), "{command}");
    }
}

#[test]
fn every_setting_is_in_the_readme() {
    let example = found(r"(?s)```toml\n(.*?)```", &read("README.md")).remove(0);
    let example: Table = example.parse().unwrap();
    let (settings, problems) = check(&example);
    assert_eq!(problems, [""; 0]);
    let shown: BTreeMap<_, BTreeSet<_>> = example
        .iter()
        .map(|(name, values)| {
            (name.as_str(), values.as_table().unwrap().keys().map(String::as_str).collect())
        })
        .collect();
    let known = SECTIONS.map(|(name, keys)| (name, keys.iter().copied().collect()));
    assert_eq!(shown, BTreeMap::from(known));
    // Everything but the exclusions is shown with its default.
    let plain = |settings: Settings| format!("{:?}", Settings { exclude: Vec::new(), ..settings });
    assert_eq!(plain(settings), plain(Settings::default()));
}

// --- the list in TESTING.md ------------------------------------------------------------------

/// The tests by area: the file, the title and what it covers.
const AREAS: [(&str, &str, &str); 16] = [
    (
        "tokenizer",
        "Splitting the line",
        "Quotes, escapes, pipes and redirections, as each shell reads them",
    ),
    ("context", "What is being typed", "Which command, which word, and what belongs there"),
    ("ranking", "Ranking", "What comes first, and when to show nothing"),
    ("corrections", "Typos", "What is put right and what is left alone"),
    ("filesystem", "Files and programs", "Paths, quoting, links, permissions and caches"),
    (
        "history",
        "History and secrets",
        "The three file formats, the filter for secrets and the database",
    ),
    ("sources", "Other sources", "Git, ssh, services, projects and the shells' own completions"),
    ("protocol", "Protocol", "Bad messages, other users, many shells and crashes"),
    ("daemon", "Daemon", "Reloading, full and hanging disks, slow sources and closed shells"),
    ("commands", "Commands", "Every xorez-hint command and every check of doctor"),
    ("popup", "The list", "Keys, mouse, small terminals and a daemon that leaves"),
    (
        "window",
        "The window",
        "Its place, the mouse, scrolling, and xterm from the first key to the last",
    ),
    ("shells", "Real shells", "Typing into fish, zsh and bash and looking at the screen"),
    ("migrate", "The old name", "Settings and shell lines from before the rename"),
    ("speed", "Speed", "Large histories, large folders and many programs"),
    ("project", "Documentation", "Links, pictures, the version and the list of commands"),
];
const START: &str = "<!-- generated: tests -->";
const END: &str = "<!-- end generated -->";

/// Each test, and in how many shells it runs.
fn tests(file: &str) -> Vec<(String, usize)> {
    let text = read(&format!("tests/{file}.rs"));
    let name = Regex::new(r"^ *fn (\w+)\(").unwrap();
    let (mut out, mut times) = (Vec::new(), 0);
    for line in text.lines() {
        match line.trim() {
            "#[test]" => times = 1,
            "inline! {" => times = 2,
            "every! {" => times = 3,
            // The macros themselves.
            line if line.starts_with("macro_rules!") => times = 0,
            _ => {}
        }
        if let Some(found) = name.captures(line).filter(|_| times > 0) {
            if !["bash", "fish", "zsh"].contains(&&found[1]) {
                out.push((found[1].replace('_', " "), times));
            }
            times = 0;
        }
    }
    out
}

fn list() -> String {
    let areas = AREAS.map(|(file, title, about)| (file, title, about, tests(file)));
    let mut out = format!("{START}\n\n| Area | What it covers | Tests |\n|---|---|---:|\n");
    let count = |tests: &[(String, usize)]| tests.iter().map(|(_, times)| times).sum::<usize>();
    for (_, title, about, tests) in &areas {
        out += &format!("| **{title}** | {about} | {} |\n", count(tests));
    }
    let all: usize = areas.iter().map(|area| count(&area.3)).sum();
    out += &format!(
        "| | **Total** | **{all}** |\n\n<details>\n<summary>Every test, by name</summary>\n"
    );
    for (file, title, _, tests) in &areas {
        out += &format!("\n#### {title}\n\n`tests/{file}.rs`\n\n");
        for (name, times) in tests {
            let (first, rest) = name.split_at(1);
            let shells = match times {
                1 => "",
                2 => " (fish, zsh)",
                _ => " (fish, zsh, bash)",
            };
            out += &format!("- {}{rest}{shells}\n", first.to_uppercase());
        }
    }
    out + "\n</details>\n\n" + END
}

/// "UPDATE=1 cargo test the_list_of_tests" writes the list. Only the part between the two
/// markers is changed.
#[test]
fn the_list_of_tests_is_up_to_date() {
    let files = fs::read_dir(Path::new(ROOT).join("tests")).unwrap().flatten();
    let files: BTreeSet<_> = files
        .map(|file| file.file_name().into_string().unwrap().replace(".rs", ""))
        .filter(|name| name != "main" && name != "support")
        .collect();
    assert_eq!(files, AREAS.map(|area| area.0.to_owned()).into());
    let text = read("TESTING.md");
    let (head, rest) = text.split_once(START).unwrap();
    let wanted = format!("{head}{}{}", list(), rest.split_once(END).unwrap().1);
    if std::env::var("UPDATE").is_ok() {
        fs::write(Path::new(ROOT).join("TESTING.md"), &wanted).unwrap();
    }
    let same = read("TESTING.md") == wanted;
    assert!(same, "run: UPDATE=1 cargo test the_list_of_tests");
}
