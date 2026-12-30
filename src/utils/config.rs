//! Settings from ~/.config/slash-hint/config.toml. Everything has a default.

use std::io::ErrorKind;
use std::path::Path;
use std::{fs, ops::RangeInclusive};

use regex::Regex;
use toml::{Table, Value};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Renderer {
    Terminal,
    Gtk,
    Auto,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Weights {
    pub prefix: f64,
    pub context: f64,
    pub frequency: f64,
    pub recency: f64,
    pub directory: f64,
    pub completion: f64,
    pub acceptance: f64,
}

impl Weights {
    pub fn total(&self) -> f64 {
        self.prefix
            + self.context
            + self.frequency
            + self.recency
            + self.directory
            + self.completion
            + self.acceptance
    }
}

impl Default for Weights {
    fn default() -> Weights {
        Weights {
            prefix: 0.25,
            context: 0.25,
            frequency: 0.15,
            recency: 0.10,
            directory: 0.10,
            completion: 0.15,
            acceptance: 0.10,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Settings {
    pub ghost: bool,
    pub min_chars: usize,
    pub min_confidence: f64,
    pub corrections: bool,
    pub renderer: Renderer,
    pub rows: usize,
    pub native: bool,
    pub timeout_ms: u64,
    pub max_entries: usize,
    pub import: bool,
    pub learn: bool,
    pub exclude: Vec<Regex>,
    pub ranking: Weights,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            ghost: true,
            min_chars: 2,
            min_confidence: 0.5,
            corrections: true,
            renderer: Renderer::Terminal,
            rows: 8,
            native: true,
            timeout_ms: 600,
            max_entries: 20000,
            import: true,
            learn: true,
            exclude: Vec::new(),
            ranking: Weights::default(),
        }
    }
}

/// The place one value goes to, and what is allowed there.
enum Slot<'a> {
    Switch(&'a mut bool),
    Number(&'a mut f64, RangeInclusive<f64>),
    Count(&'a mut usize, RangeInclusive<usize>),
    Time(&'a mut u64, RangeInclusive<u64>),
    Renderer(&'a mut Renderer),
    Patterns(&'a mut Vec<Regex>),
}

/// Every section with its settings, in the order the README lists them.
pub const SECTIONS: [(&str, &[&str]); 6] = [
    ("suggestions", &["ghost", "min_chars", "min_confidence", "corrections"]),
    ("popup", &["renderer", "rows"]),
    ("completion", &["native", "timeout_ms"]),
    ("history", &["max_entries", "import"]),
    ("privacy", &["learn", "exclude"]),
    (
        "ranking",
        &["prefix", "context", "frequency", "recency", "directory", "completion", "acceptance"],
    ),
];

fn slot<'a>(to: &'a mut Settings, section: &str, key: &str) -> Option<Slot<'a>> {
    let weights = &mut to.ranking;
    Some(match (section, key) {
        ("suggestions", "ghost") => Slot::Switch(&mut to.ghost),
        ("suggestions", "min_chars") => Slot::Count(&mut to.min_chars, 1..=20),
        ("suggestions", "min_confidence") => Slot::Number(&mut to.min_confidence, 0.0..=1.0),
        ("suggestions", "corrections") => Slot::Switch(&mut to.corrections),
        ("popup", "renderer") => Slot::Renderer(&mut to.renderer),
        ("popup", "rows") => Slot::Count(&mut to.rows, 3..=20),
        ("completion", "native") => Slot::Switch(&mut to.native),
        ("completion", "timeout_ms") => Slot::Time(&mut to.timeout_ms, 50..=5000),
        ("history", "max_entries") => Slot::Count(&mut to.max_entries, 100..=200_000),
        ("history", "import") => Slot::Switch(&mut to.import),
        ("privacy", "learn") => Slot::Switch(&mut to.learn),
        ("privacy", "exclude") => Slot::Patterns(&mut to.exclude),
        ("ranking", "prefix") => Slot::Number(&mut weights.prefix, 0.0..=100.0),
        ("ranking", "context") => Slot::Number(&mut weights.context, 0.0..=100.0),
        ("ranking", "frequency") => Slot::Number(&mut weights.frequency, 0.0..=100.0),
        ("ranking", "recency") => Slot::Number(&mut weights.recency, 0.0..=100.0),
        ("ranking", "directory") => Slot::Number(&mut weights.directory, 0.0..=100.0),
        ("ranking", "completion") => Slot::Number(&mut weights.completion, 0.0..=100.0),
        ("ranking", "acceptance") => Slot::Number(&mut weights.acceptance, 0.0..=100.0),
        _ => return None,
    })
}

/// Read settings over the defaults. A bad value is reported and its default used.
pub fn check(data: &Table) -> (Settings, Vec<String>) {
    let (mut settings, mut problems) = (Settings::default(), Vec::new());
    for (section, values) in data {
        let known = SECTIONS.iter().any(|(name, _)| name == section);
        let Some(values) = values.as_table().filter(|_| known) else {
            problems.push(format!("[{section}] is not a section Slash Hint knows"));
            continue;
        };
        for (key, value) in values {
            let done = match slot(&mut settings, section, key) {
                Some(slot) => fill(slot, value, &mut problems),
                None => Err("is not a setting Slash Hint knows".into()),
            };
            if let Err(why) = done {
                problems.push(format!("{section}.{key} {why}"));
            }
        }
    }
    if settings.ranking.total() <= 0.0 {
        problems.push("[ranking] needs at least one weight above 0".into());
        settings.ranking = Weights::default();
    }
    (settings, problems)
}

fn fill(slot: Slot, value: &Value, problems: &mut Vec<String>) -> Result<(), String> {
    match slot {
        Slot::Switch(to) => *to = value.as_bool().ok_or("should be a true or false")?,
        Slot::Number(to, range) => {
            let number = value.as_float().or(value.as_integer().map(|whole| whole as f64));
            *to = within(number.ok_or("should be a number")?, range)?;
        }
        Slot::Count(to, range) => {
            let number = value.as_integer().ok_or("should be a whole number")?;
            *to = within(number.max(0) as usize, range)?;
        }
        Slot::Time(to, range) => {
            let number = value.as_integer().ok_or("should be a whole number")?;
            *to = within(number.max(0) as u64, range)?;
        }
        Slot::Renderer(to) => {
            *to = match value.as_str().ok_or("should be a text")? {
                "terminal" => Renderer::Terminal,
                "gtk" => Renderer::Gtk,
                "auto" => Renderer::Auto,
                _ => return Err("should be one of: terminal, gtk, auto".into()),
            }
        }
        Slot::Patterns(to) => {
            for pattern in value.as_array().ok_or("should be a list")? {
                match pattern.as_str().map(Regex::new) {
                    Some(Ok(pattern)) => to.push(pattern),
                    _ => {
                        problems.push(format!("privacy.exclude: {pattern} is not a valid pattern"))
                    }
                }
            }
        }
    }
    Ok(())
}

fn within<T: PartialOrd + std::fmt::Display>(
    value: T,
    range: RangeInclusive<T>,
) -> Result<T, String> {
    if range.contains(&value) {
        return Ok(value);
    }
    Err(format!("should be between {} and {}", range.start(), range.end()))
}

pub fn load(path: &Path) -> (Settings, Vec<String>) {
    let unreadable = |why: String| {
        (Settings::default(), vec![format!("config.toml could not be read: {}", why.trim_end())])
    };
    match fs::read_to_string(path) {
        Ok(text) => match text.parse::<Table>() {
            Ok(data) => check(&data),
            Err(error) => unreadable(error.to_string()),
        },
        Err(error) if error.kind() == ErrorKind::NotFound => (Settings::default(), Vec::new()),
        Err(error) => unreadable(error.to_string()),
    }
}
