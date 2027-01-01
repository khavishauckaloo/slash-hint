//! Where every xorez-hint command starts.

use std::env::args_os;
use std::io::{Write, stdout};
use std::os::unix::process::CommandExt;
use std::process::{Command, exit};

use xorez_hint::cli;
use xorez_hint::communication::protocol::{to_bytes, to_characters};
use xorez_hint::core::tokenizer::Shell;
use xorez_hint::ui::controller::{self, End, Options};
use xorez_hint::ui::window;
use xorez_hint::utils::config;
use xorez_hint::utils::env::Env;
use xorez_hint::utils::paths::Paths;

fn main() {
    let env = Env::current();
    let words: Result<Vec<String>, _> = args_os().skip(1).map(|word| word.into_string()).collect();
    let code = match words {
        Ok(words) => match words.split_first() {
            Some((first, rest)) if first == "popup" => popup(&env, rest),
            Some((first, _)) if first == "ui" => ui(&env),
            _ => cli::main(&env, &words),
        },
        // A line that is not text is left to the shell.
        Err(_) => 4,
    };
    exit(code);
}

/// The window, for a look without the shells.
fn ui(env: &Env) -> i32 {
    #[cfg(coverage)]
    xorez_hint::keep_coverage();
    let error = Command::new(window::program(env)).exec();
    eprintln!("xorez-hint: the window does not start: {error}");
    1
}

/// Prints the cursor and the line below it, and returns 0 there is a result, 1 closed
/// without one, 3 the daemon did not answer, 4 nothing to suggest. The adapters call this
/// on every Tab, so it has its own way in.
fn popup(env: &Env, words: &[String]) -> i32 {
    let at = words.iter().position(|word| word == "--").unwrap_or(words.len());
    let (given, line) = words.split_at(at);
    let get = |name: &str| {
        given.as_chunks().0.iter().find(|[key, _]| key == name).map(|[_, value]| value.clone())
    };
    let number = |name: &str| get(name).and_then(|text| text.parse::<usize>().ok());
    let buffer = line.get(1).cloned().unwrap_or_default();
    // Readline counts bytes, the others count characters.
    let in_bytes = get("--unit").is_some_and(|unit| unit == "bytes");
    let cursor = number("--cursor").unwrap_or(usize::MAX);
    let cursor = if in_bytes {
        buffer.floor_char_boundary(cursor)
    } else {
        to_bytes(&buffer, cursor).unwrap_or(buffer.len())
    };
    let settings = config::load(&Paths::of(env).config_file).0;
    let end = controller::run(
        env,
        Options {
            shell: get("--shell").and_then(|name| Shell::from_name(&name)).unwrap_or_default(),
            session: number("--session").unwrap_or(0) as i32,
            buffer,
            cursor,
            cwd: cli::cwd(),
            prompt: get("--prompt"),
            rows: settings.rows,
            renderer: settings.renderer,
        },
    );
    match end {
        End::Accepted(line, cursor) => {
            let cursor = if in_bytes { cursor } else { to_characters(&line, cursor) };
            // The shell waits for this and nothing else.
            let _ = stdout().write_all(format!("{cursor}\n{line}\n").as_bytes());
            0
        }
        End::Closed => 1,
        End::NoDaemon => 3,
        End::Nothing => 4,
    }
}
