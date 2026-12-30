//! What Slash Hint knows about commands, read from the files in data/commands.
//!
//! To teach it a command, add a file. No code has to change.
//!
//!     description = "Install and remove software"
//!     args = ["package*"]             # what each argument is; * means and the rest
//!     options = ["-t, --target <text> | What it does"]
//!     [sub]
//!     install = "Install packages"
//!     [in.install]                    # args, options and sub of a subcommand
//!     args = ["package*"]

use std::collections::HashMap;
use std::sync::Arc;

use toml::{Table, Value};

use crate::core::candidate::{Candidate, Kind, Source, fit, replace};
use crate::core::context::{Context, Kind as Place};

const FILES: &[(&str, &str)] = include!(concat!(env!("OUT_DIR"), "/commands.rs"));

#[derive(Clone, Debug, Default)]
pub struct Opt {
    pub names: Vec<String>,
    /// The type of its value, or nothing for one without a value.
    pub value: String,
    pub about: String,
}

/// A command or subcommand.
#[derive(Clone, Debug, Default)]
pub struct Node {
    pub description: String,
    pub args: Vec<String>,
    pub options: Vec<Opt>,
    pub sub: Vec<(String, Node)>,
    /// Its options only work before the subcommand.
    pub options_first: bool,
}

/// What belongs where the cursor is.
#[derive(Clone, Debug, Default)]
pub struct Position<'a> {
    pub node: Option<&'a Node>,
    /// subcommand, option, executable, unknown, or the type of a value such as path.
    pub wants: &'a str,
    /// The value comes after "--option=" in the same word.
    pub joined: bool,
    pub parents: Vec<&'a Node>,
    /// The command and subcommands so far.
    pub words: Vec<String>,
}

impl Node {
    pub fn child(&self, name: &str) -> Option<&Node> {
        self.sub.iter().find(|(known, _)| known == name).map(|(_, node)| node)
    }

    fn read(data: &Table) -> Result<Node, String> {
        let mut node = Node {
            description: text(data.get("description")),
            args: strings(data.get("args")),
            options: Vec::new(),
            sub: Vec::new(),
            options_first: data.get("options_first").and_then(Value::as_bool).unwrap_or(false),
        };
        for line in strings(data.get("options")) {
            node.options.push(option(&line).ok_or(format!("cannot read option {line:?}"))?);
        }
        for (name, about) in table(data.get("sub")) {
            node.sub
                .push((name.clone(), Node { description: text(Some(about)), ..Node::default() }));
        }
        for (path, inner) in table(data.get("in")) {
            let mut target = &mut node;
            for part in path.split(' ') {
                let found = target.sub.iter_mut().find(|(name, _)| name == part);
                target = &mut found.ok_or(format!("{part:?} is not in [sub]"))?.1;
            }
            let read = Node::read(inner.as_table().ok_or(format!("{path:?} is not a table"))?)?;
            target.args = read.args;
            target.options = read.options;
            if !read.sub.is_empty() {
                target.sub = read.sub;
            }
        }
        Ok(node)
    }

    /// The type of argument number `index`, counting from 0.
    fn argument(&self, index: usize) -> &str {
        let last = self.args.last().filter(|last| last.ends_with('*'));
        self.args.get(index).or(last).map_or("", |kind| kind.trim_end_matches('*'))
    }
}

fn text(value: Option<&Value>) -> String {
    value.and_then(Value::as_str).unwrap_or_default().into()
}

fn strings(value: Option<&Value>) -> Vec<String> {
    let rows = value.and_then(Value::as_array).into_iter().flatten();
    rows.map(|row| text(Some(row))).collect()
}

fn table(value: Option<&Value>) -> impl Iterator<Item = (&String, &Value)> {
    value.and_then(Value::as_table).into_iter().flatten()
}

/// "-t, --target <text> | What it does"
fn option(line: &str) -> Option<Opt> {
    let (names, about) = line.split_once('|')?;
    let (names, value) = match names.split_once('<') {
        Some((names, value)) => (names, value.trim_end().strip_suffix('>')?),
        None => (names, ""),
    };
    let names = names.split(',').map(|name| name.trim().to_owned()).collect();
    Some(Opt { names, value: value.into(), about: about.trim().into() })
}

pub struct Registry {
    pub commands: HashMap<String, Arc<Node>>,
}

impl Registry {
    /// The commands that are built in.
    pub fn load() -> Registry {
        Registry::read(FILES).expect("a test reads every command file")
    }

    pub fn read(files: &[(&str, &str)]) -> Result<Registry, String> {
        let mut commands = HashMap::new();
        for (name, content) in files {
            let data: Table = content.parse().map_err(|error| format!("{name}: {error}"))?;
            // One file can hold one command or, under [commands], many small ones.
            let many = data.get("commands").and_then(Value::as_table);
            let all: Vec<(&str, &Table)> = match many {
                Some(many) => many
                    .iter()
                    .filter_map(|(name, value)| Some((name.as_str(), value.as_table()?)))
                    .collect(),
                None => vec![(*name, &data)],
            };
            for (command, details) in all {
                let node = Node::read(details).map_err(|error| format!("{command}: {error}"))?;
                let node = Arc::new(node);
                for alias in strings(details.get("aliases")) {
                    commands.insert(alias, node.clone());
                }
                commands.insert(command.to_owned(), node);
            }
        }
        Ok(Registry { commands })
    }

    /// python3.12 and pip3 are as good as python and pip.
    pub fn get(&self, command: &str) -> Option<&Node> {
        let known = self.commands.get(command).or_else(|| {
            let name = ["python", "pip"].into_iter().find(|name| command.starts_with(name))?;
            let version = &command[name.len()..];
            let number = |c: char| c.is_ascii_digit() || c == '.';
            version.chars().all(number).then(|| self.commands.get(name))?
        });
        known.map(Arc::as_ref)
    }

    /// Follow the finished words down to the place being typed.
    pub fn locate(&self, ctx: &Context) -> Position<'_> {
        let wants = |wants| Position { wants, ..Position::default() };
        match ctx.kind {
            Place::Redirection => return wants("path"),
            Place::Command => return wants("executable"),
            Place::Nothing => return wants(""),
            Place::Option | Place::Argument => {}
        }
        let optional = ctx.kind == Place::Option;
        let mut at = Position { words: vec![ctx.command().to_owned()], ..Position::default() };
        let Some(mut node) = self.get(ctx.command()) else {
            at.wants = if optional { "option" } else { "unknown" };
            return at;
        };
        let (mut seen, mut pending, mut plain) = (0, "", false);
        for word in &ctx.words[1..] {
            if !pending.is_empty() {
                pending = "";
            } else if word == "--" {
                plain = true;
            } else if word.starts_with('-') && !plain {
                let option = find_option(node, &at.parents, word);
                pending = option.filter(|_| !word.contains('=')).map_or("", |found| &found.value);
            } else if let Some(child) = node.child(word).filter(|_| seen == 0) {
                at.parents.insert(0, node);
                node = child;
                at.words.push(word.clone());
            } else {
                seen += 1;
            }
        }
        at.node = Some(node);
        at.wants = if !pending.is_empty() {
            pending
        } else if optional && ctx.prefix.contains('=') {
            at.joined = true;
            find_option(node, &at.parents, &ctx.prefix).map_or("", |found| &found.value)
        } else if optional {
            "option"
        } else if !node.sub.is_empty() && seen == 0 {
            "subcommand"
        } else if !node.sub.is_empty() && node.args.is_empty() {
            "unknown" // a subcommand nobody described
        } else {
            node.argument(seen)
        };
        at
    }
}

fn find_option<'a>(node: &'a Node, parents: &[&'a Node], word: &str) -> Option<&'a Opt> {
    let name = word.split('=').next()?;
    let mut options = std::iter::once(node).chain(parents.iter().copied()).flat_map(|n| &n.options);
    options.find(|option| option.names.iter().any(|known| known == name))
}

/// Subcommands, options and fixed choices.
pub fn candidates(ctx: &Context, position: &Position, out: &mut Vec<Candidate>) {
    let Some(node) = position.node else { return };
    if position.joined || position.wants.starts_with("choice:") {
        if let Some(values) = position.wants.strip_prefix("choice:") {
            choices(ctx, position.joined, values, out);
        }
    } else if position.wants == "subcommand" {
        subcommands(ctx, node, out);
    } else if position.wants == "option" {
        options(ctx, position, 1.0, 0.7, out);
    }
}

fn subcommands(ctx: &Context, node: &Node, out: &mut Vec<Candidate>) {
    let total = node.sub.len() as f64;
    for (index, (name, sub)) in node.sub.iter().enumerate() {
        let Some(fits) = fit(&ctx.prefix, name) else { continue };
        out.push(Candidate {
            description: sub.description.clone(),
            fits,
            context: 1.0,
            // The files list the everyday ones first.
            quality: 1.0 - 0.5 * index as f64 / total,
            ..Candidate::new(name, replace(ctx, name), Kind::Subcommand, Source::Metadata)
        });
    }
}

/// `own` and `inherited` say how well options of this command and of the ones above
/// it fit here.
pub fn options(
    ctx: &Context,
    position: &Position,
    own: f64,
    inherited: f64,
    out: &mut Vec<Candidate>,
) {
    let parents = position.parents.iter().copied().filter(|node| !node.options_first);
    for (depth, node) in position.node.into_iter().chain(parents).enumerate() {
        for (index, option) in node.options.iter().enumerate() {
            if option.names.iter().any(|name| ctx.words.contains(name)) {
                continue;
            }
            let long = ctx.prefix.starts_with("--");
            let first = option.names.iter().take(if long { usize::MAX } else { 1 });
            for name in first.filter(|name| !long || name.starts_with("--")) {
                let Some(fits) = fit(&ctx.prefix, name) else { continue };
                if !ctx.prefix.is_empty() && fits < 0.8 {
                    continue;
                }
                let text = option.names.join(", ");
                out.push(Candidate {
                    description: option.about.clone(),
                    fits,
                    context: if depth == 0 { own } else { inherited },
                    quality: 0.9 - 0.4 * index as f64 / node.options.len() as f64,
                    ..Candidate::new(&text, replace(ctx, name), Kind::Option, Source::Metadata)
                });
            }
        }
    }
}

fn choices(ctx: &Context, joined: bool, values: &str, out: &mut Vec<Candidate>) {
    let (lead, typed) = split_joined(ctx, joined);
    let values: Vec<&str> = values.split(',').collect();
    for (index, value) in values.iter().enumerate() {
        let Some(fits) = fit(typed, value) else { continue };
        let line = replace(ctx, &format!("{lead}{value}"));
        out.push(Candidate {
            fits,
            context: 1.0,
            quality: 0.8 - 0.3 * index as f64 / values.len() as f64,
            ..Candidate::new(value, line, Kind::Argument, Source::Metadata)
        });
    }
}

/// The current word as "--option=" and what comes after it.
pub fn split_joined(ctx: &Context, joined: bool) -> (&str, &str) {
    let at = ctx.prefix.find('=').filter(|_| joined).map_or(0, |at| at + 1);
    ctx.prefix.split_at(at)
}
