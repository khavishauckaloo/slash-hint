//! The popup without a shell around it: odd answers, keys and terminals.

use std::sync::mpsc::Receiver;
use std::time::Duration;

use nix::sys::signal::{Signal, kill};
use nix::unistd::Pid;
use serde_json::{Value, json};
use slash_hint::ui::controller::Row;
use slash_hint::ui::terminal::{TerminalView, shorten, width, window};

use crate::support::{
    DOWN, Done, ENTER, ESCAPE, Reply, Sandbox, TAB, Terminal, make_program, pretend, wait,
    wait_until,
};

fn row(text: &str) -> Value {
    json!({"text": text, "buffer": format!("cat {text} "), "cursor": 5 + text.chars().count(),
           "kind": "FILE", "description": ""})
}

fn many() -> Reply {
    Reply::Rows((0..9).map(|n| row(&format!("file{n}"))).collect())
}

fn none() -> Reply {
    Reply::Rows(Vec::new())
}

/// A popup for "cat " with prepared answers, in a terminal that shows the line.
struct Play {
    told: Receiver<Value>,
    t: Terminal,
    _sandbox: Sandbox,
}

/// How it is started, where that differs from the usual.
struct Start<'a> {
    line: &'a str,
    /// Counted in bytes, as in bash.
    cursor: usize,
    more: &'a [&'a str],
    size: (u16, u16),
    /// What is on the screen: the line, and the cursor in it.
    screen: &'a str,
    answers: bool,
    colour: &'a str,
}

const START: Start = Start {
    line: "cat ",
    cursor: 4,
    more: &[],
    size: (24, 80),
    screen: "P> cat ",
    answers: true,
    colour: "truecolor",
};

fn play(replies: Vec<Reply>) -> Play {
    play_with(replies, START)
}

fn play_with(replies: Vec<Reply>, start: Start) -> Play {
    let mut sandbox = Sandbox::new();
    sandbox.vars.insert("COLORTERM".into(), start.colour.into());
    sandbox.write(".config/slash-hint/config.toml", "[popup]\nrows = 3\n");
    let told = pretend(&sandbox.paths().socket(), replies);
    let cursor = start.cursor.to_string();
    let words = [
        &["popup", "--shell", "bash", "--unit", "bytes", "--cursor", &cursor],
        start.more,
        &["--", start.line],
    ];
    let command = sandbox.command(&words.concat());
    let mut t = Terminal::open_sized(command, false, start.size, (0, 0));
    t.talks = start.answers;
    t.show(start.screen);
    Play { told, t, _sandbox: sandbox }
}

impl Play {
    /// Wait for the list and press some keys.
    fn press(&mut self, keys: &str) {
        self.t.see("the list", |t| !t.popup().is_empty());
        self.t.settle();
        self.t.send(keys);
    }

    /// The code and what it printed for the shell.
    fn end(&mut self) -> (i32, String) {
        let code = self.t.wait().unwrap_or(-1);
        let mut out = String::new();
        use std::io::Read;
        self.t.child.stdout.take().unwrap().read_to_string(&mut out).unwrap();
        (code, out)
    }

    #[track_caller]
    fn accepts(&mut self, keys: &str, line: &str) {
        self.press(keys);
        assert_eq!(self.end(), (0, format!("{}\n{line}\n", line.len())));
        self.is_clean();
    }

    #[track_caller]
    fn closes(&mut self, keys: &str) {
        self.press(keys);
        assert_eq!(self.end(), (1, String::new()));
        self.is_clean();
    }

    #[track_caller]
    fn is_clean(&self) {
        assert!(!self.t.text().contains(['│', '╭']), "{}", self.t.text());
        assert!(self.t.raw.ends_with("\x1b[?1003l\x1b[?1006l\x1b[0m"));
    }
}

// --- keys --------------------------------------------------------------------------------

#[test]
fn moving_by_pages_and_by_wheel() {
    let (down, up) = ("\x1b[6~", "\x1b[5~");
    for (keys, line) in [
        (format!("{down}{down}{up}\r"), "cat file3 "),
        (format!("{}\r", down.repeat(4)), "cat file8 "),
        ("\x1b[<65;9;9M\x1b[<65;9;9M\x1b[<64;9;9M\r".into(), "cat file1 "),
        ("\x1b[Z\t\x0e\x0e\x10\n".into(), "cat file1 "),
        ("\x1bOB\x1bOB\x1bOA\x1bOC".into(), "cat file1 "),
    ] {
        play(vec![many(), none()]).accepts(&keys, line);
    }
}

#[test]
fn the_part_of_the_list_that_is_shown() {
    let mut play = play(vec![many(), none()]);
    play.press(&DOWN.repeat(4));
    play.t.see("the fifth row", |t| t.selected() == "file4");
    assert_eq!(play.t.names(), ["file2", "file3", "file4"]);
    assert!(play.t.text().contains(" 5 of 9 "));
    play.closes(ESCAPE);
}

#[test]
fn clicks_that_hit_nothing() {
    let nothing = "\x1b[<0;9;3m\x1b[<2;9;3M\x1b[<35;70;20M\x1b[<1;2M\r";
    // The last one but Enter is not a mouse event at all, and closes it.
    play(vec![many(), none()]).closes(nothing);
    play(vec![many(), none()]).accepts("\x1b[<0;9;3m\x1b[<2;9;3M\x1b[<35;70;20M\r", "cat file0 ");
    play(vec![many(), none()]).closes("\x1b[<0;70;20M");
}

#[test]
fn keys_it_does_not_know_close_it() {
    play(vec![many(), none()]).closes("\x18");
    play(vec![many(), none(), many(), none()]).accepts("\x1b[Ia\x1b[15~", "cat a");
}

#[test]
fn backspace_at_the_start_of_the_line() {
    let start = Start { line: "", cursor: 0, screen: "P> ", ..START };
    play_with(vec![many(), none(), many(), none()], start).closes("\x7f\x1b");
}

#[test]
fn editing_in_the_middle_of_a_line() {
    let start = Start { line: "cat x", cursor: 4, screen: "P> cat x\x1b[D", ..START };
    let mut play = play_with((0..8).map(|_| many()).collect(), start);
    play.press("é");
    play.t.see("the letter", |t| t.line() == "cat éx" && t.typed() == "cat é");
    play.t.send("\x7f\x7f");
    play.t.see("the letters go", |t| t.line() == "catx" && t.typed() == "cat");
    play.t.send(ESCAPE);
    assert_eq!(play.end(), (0, "3\ncatx\n".into()));
    // The shell draws its line again from where the cursor was.
    assert_eq!(play.t.line(), "cat x");
}

#[test]
fn a_letter_that_arrives_in_two_parts() {
    let mut play = play(vec![many(), none(), many(), none()]);
    play.t.see("the list", |t| !t.popup().is_empty());
    use std::io::Write;
    let tty = play.t.tty.as_mut().unwrap();
    tty.write_all(b"\xc3").unwrap();
    std::thread::sleep(Duration::from_millis(5));
    tty.write_all(b"\xa9\x18").unwrap();
    assert_eq!(play.end(), (0, "6\ncat é\n".into()));
}

#[test]
fn letters_of_every_size() {
    let replies = (0..9).map(|_| many()).collect();
    play(replies).accepts("é日😀\x1bx", "cat é日😀");
}

#[test]
fn an_answer_of_the_terminal_that_makes_no_sense() {
    let mut play = play_with(vec![many(), none()], Start { answers: false, ..START });
    play.t.see("the question", |t| t.raw.contains("\x1b[6n"));
    play.t.send("\x1b[9R\x1b[1;8R");
    assert_eq!(play.end().0, 1); // what is left of it is a key it does not know
}

#[test]
fn typing_until_nothing_fits() {
    play(vec![many(), none(), none()]).accepts("q", "cat q");
}

#[test]
fn a_line_that_reaches_the_edge_is_left_to_the_shell() {
    let screen = format!("{}cat ", " ".repeat(34));
    let start = Start { size: (24, 40), screen: &screen, ..START };
    play_with(vec![many(), none(), many(), many()], start).accepts("ab", "cat a");
}

// --- answers -----------------------------------------------------------------------------

#[test]
fn nothing_to_offer_and_no_daemon() {
    for (replies, code) in [
        (vec![none(), none()], 4),
        (vec![none()], 4), // the second one never came
        (vec![Reply::Say(json!({"type": "error", "code": "x"}))], 3),
        (vec![Reply::Leave], 3),
    ] {
        assert_eq!(play(replies).end(), (code, String::new()));
    }
    let done = Sandbox::new().run(&["popup", "--shell", "fish", "--", "cat "]);
    assert_eq!((done.code, done.out.as_str()), (Some(3), ""));
}

#[test]
fn an_old_answer_is_skipped() {
    let old = json!({"type": "suggestions", "request_id": "77", "suggestions": [row("old")]});
    let sandbox = Sandbox::new();
    // Two answers to one question: the first belongs to another.
    let both = Reply::Say(old);
    let told = pretend(&sandbox.paths().socket(), vec![both, Reply::Rows(vec![row("one")])]);
    let done = sandbox.run(&["popup", "--shell", "fish", "--cursor", "4", "--", "cat "]);
    // The question it waits for was never answered.
    assert_eq!(done.code, Some(3));
    assert_eq!(told.recv().unwrap()["cursor"], 4);
}

#[test]
fn the_only_match_is_taken_even_if_the_daemon_left() {
    let mut play = play(vec![Reply::Rows(vec![row("é")]), Reply::Leave]);
    assert_eq!(play.end(), (0, "7\ncat é \n".into()));
}

#[test]
fn the_choice_is_reported() {
    let mut play = play(vec![many(), none()]);
    play.accepts(ENTER, "cat file0 ");
    wait_until("the report", || {
        let last = play.told.try_iter().last();
        last.is_some_and(|last| last["type"] == "feedback" && last["accepted"] == true)
    });
}

#[test]
fn later_rows_go_below() {
    let mut play = play(vec![many(), Reply::Rows(vec![row("file0"), row("extra")])]);
    play.press("\x1b[A");
    play.t.see("the last row", |t| t.selected() == "extra");
    assert!(play.t.text().contains(" 10 of 10 "));
    play.closes("\x07");
}

#[test]
fn a_daemon_that_leaves_while_it_is_open() {
    let mut play = play(vec![many(), Reply::Leave]);
    assert_eq!(play.end().0, 3);
    play.is_clean();
}

// --- terminals ---------------------------------------------------------------------------

#[test]
fn terminals_it_cannot_draw_in() {
    let quiet = Start { answers: false, ..START };
    assert_eq!(play_with(vec![many(), none()], quiet).end().0, 4);
    let small = Start { size: (4, 80), ..START };
    assert_eq!(play_with(vec![many(), none()], small).end().0, 4);
    // Without any terminal.
    let sandbox = Sandbox::new();
    let _told = pretend(&sandbox.paths().socket(), vec![many(), none()]);
    let mut command = sandbox.command(&["popup", "--shell", "fish", "--", "cat "]);
    slash_hint::utils::process::alone(&mut command);
    assert_eq!(Done::from(command.output().unwrap()).code, Some(4));
}

#[test]
fn a_small_terminal_with_few_colours() {
    let rows = [("a", "A description that has no room"), ("b", "Another one")];
    let rows = rows.map(|(text, about)| {
        let mut row = row(text);
        row["description"] = about.into();
        row
    });
    let start = Start { size: (6, 28), colour: "", screen: "\n\n\n\n\nP> cat ", ..START };
    let mut play = play_with(vec![Reply::Rows(rows.to_vec()), none()], start);
    play.press("");
    assert!(play.t.raw.contains("38;5;") && !play.t.text().contains("no room"));
    assert_eq!((play.t.names().len(), play.t.line()), (2, "cat".into())); // it scrolled
    play.closes("\x1b[<0;1;1M");
}

#[test]
fn the_prompt_that_bash_took_away() {
    let prompt = "top\n\x01\x1b]0;title\x07\x1b[32m\x02$\x1b(B\x1b]0;x\x1b\\ ";
    let more = &["--prompt", prompt][..];
    let start = Start { line: "cat x", cursor: 4, more, screen: "", ..START };
    let mut play = play_with(vec![many(), none()], start);
    play.press("");
    assert_eq!(play.t.text().lines().next().unwrap(), "$ cat x");
    play.t.send(ESCAPE);
    assert_eq!(play.end().0, 1);
    assert_eq!(play.t.text(), ""); // bash draws it again
    // Too long to show here, or with an end that is missing.
    for (line, prompt) in [("x".repeat(90).as_str(), "$ "), ("a\nb", "$ "), ("cat y", "\x1b")] {
        let start = Start { line, cursor: 0, more: &["--prompt", prompt], screen: "", ..START };
        let mut play = play_with(vec![many(), none()], start);
        play.press("");
        assert_eq!(play.t.text().contains(line), line == "cat y");
        play.t.send(ESCAPE);
        play.end();
    }
}

#[test]
fn being_closed_with_its_terminal() {
    let mut one = play(vec![many(), none()]);
    one.press("");
    kill(Pid::from_raw(one.t.child.id() as i32), Signal::SIGTERM).unwrap();
    assert_eq!(one.end().0, 1);
    one.is_clean();
    let mut two = play(vec![many(), none()]);
    two.press("");
    two.t.hang_up();
    assert_eq!(two.end().0, 1);
}

#[test]
fn a_folder_that_was_deleted_and_a_line_that_is_not_text() {
    let sandbox = Sandbox::new();
    let told = pretend(&sandbox.paths().socket(), vec![Reply::Rows(vec![row("a")]), none()]);
    let popup = format!("exec {} popup --cursor 9 -- 'ls é'", sandbox.program.display());
    let script = format!("mkdir gone; cd gone; rmdir ../gone; {popup}");
    make_program(&sandbox.base().join("bin/try"), &format!("#!/bin/sh\n{script}\n"));
    let mut command = std::process::Command::new(sandbox.base().join("bin/try"));
    command.env_clear().envs(&sandbox.vars).current_dir(sandbox.path("work"));
    assert_eq!(Done::from(command.output().unwrap()).out, "6\ncat a \n");
    let question = told.recv().unwrap();
    assert_eq!((&question["cwd"], &question["cursor"]), (&json!("/"), &json!(4)));
    use std::os::unix::ffi::OsStrExt;
    let mut command = sandbox.command(&["popup", "--"]);
    command.arg(std::ffi::OsStr::from_bytes(b"ls \xff"));
    assert_eq!(Done::from(command.output().unwrap()).code, Some(4));
}

// --- drawing -----------------------------------------------------------------------------

#[test]
fn which_rows_are_visible() {
    for (selected, top, first) in [(2, 5, 2), (8, 0, 6), (4, 3, 3), (0, 9, 0)] {
        assert_eq!(window(selected, top, 3, 9), first);
    }
}

#[test]
fn a_terminal_without_any_room() {
    let rows = [Row::read(&row("a")), Row::read(&json!({}))];
    let mut view = TerminalView::new((1, 1), 80, 3, true);
    assert_eq!(view.draw(&rows, 0, 0, 2), "\x1b[1;1H");
    let mut view = TerminalView::new((1, 1), 2, 9, true);
    view.draw(&rows, 0, 0, 2); // not pretty, but no harm
    assert_eq!(view.hit(1, 1), None);
}

#[test]
fn long_wide_and_combining_text() {
    assert_eq!((width("日本"), width("e\u{301}"), width("")), (4, 1, 0));
    assert_eq!(shorten("abcdef", 4), "abc…");
    assert_eq!(shorten("日本語", 4), "日… ");
    assert_eq!(shorten("ab", 4), "ab  ");
}

// --- the window, from the side of the terminal ------------------------------------------------

/// A terminal that says which window it is, and a popup that wants one.
fn windowed(pixels: (u16, u16)) -> (Sandbox, Terminal) {
    let mut sandbox = Sandbox::new();
    sandbox.vars.insert("DISPLAY".into(), ":nowhere".into());
    sandbox.vars.insert("WINDOWID".into(), "7".into());
    sandbox.write(".config/slash-hint/config.toml", "[popup]\nrenderer = \"gtk\"\n");
    std::mem::forget(pretend(&sandbox.paths().socket(), vec![many(), none()]));
    let command = sandbox.command(&["popup", "--shell", "fish", "--cursor", "4", "--", "cat "]);
    let mut t = Terminal::open_sized(command, false, (24, 80), pixels);
    t.show("P> cat ");
    (sandbox, t)
}

/// What the window was told, and a way to answer.
fn with_window(replies: Vec<Reply>) -> (Sandbox, Terminal, Receiver<Value>) {
    let sandbox = Sandbox::new();
    let told = pretend(&sandbox.paths().window_socket(), replies);
    let mut sandbox = sandbox;
    sandbox.vars.insert("DISPLAY".into(), ":nowhere".into());
    sandbox.vars.insert("WINDOWID".into(), "7".into());
    sandbox.write(".config/slash-hint/config.toml", "[popup]\nrenderer = \"auto\"\n");
    std::mem::forget(pretend(&sandbox.paths().socket(), vec![many(), none()]));
    let command = sandbox.command(&["popup", "--shell", "fish", "--cursor", "4", "--", "cat "]);
    let mut t = Terminal::open_sized(command, false, (24, 80), (720, 432));
    t.show("P> cat ");
    (sandbox, t, told)
}

/// The next message, while the terminal goes on.
fn hear(t: &mut Terminal, told: &Receiver<Value>) -> Value {
    wait("a message", || {
        t.pump(Duration::from_millis(5));
        told.try_recv().ok()
    })
}

#[test]
fn without_a_window_the_terminal_draws() {
    // The size of a letter is unknown, then known in both ways a terminal can say it.
    for (pixels, answer) in [((0, 0), ""), ((0, 0), "\x1b[6;18;9t"), ((720, 432), "")] {
        let (_sandbox, mut t) = windowed(pixels);
        if !answer.is_empty() {
            t.see("the question", |t| t.raw.contains("\x1b[16t"));
            t.send(answer);
        }
        t.see("the list", |t| !t.popup().is_empty());
        t.settle();
        t.send(TAB);
        t.see("the second row", |t| t.selected() == "file1");
        t.send(ENTER);
        assert_eq!(t.wait(), Some(0));
    }
}

#[test]
fn the_terminal_takes_over_when_the_window_fails() {
    for reply in [Reply::Say(json!({"type": "failed"})), Reply::Leave] {
        let (_sandbox, mut t, told) = with_window(vec![reply]);
        let shown = hear(&mut t, &told);
        assert_eq!((&shown["window"], &shown["cell"]), (&json!(7), &json!([9.0, 18.0])));
        assert_eq!((&shown["row"], &shown["column"]), (&json!(1), &json!(8)));
        t.see("the list", |t| t.names().contains(&"file1".into()));
        t.send(ENTER);
        assert_eq!(t.wait(), Some(0));
    }
}

#[test]
fn pointing_and_clicking_in_the_window() {
    let hover = Reply::Say(json!({"type": "hover", "index": 3}));
    let past = Reply::Say(json!({"type": "hover", "index": 99}));
    let click = Reply::Say(json!({"type": "click", "index": 4}));
    let (_sandbox, mut t, told) = with_window(vec![hover, past, click]);
    assert_eq!(hear(&mut t, &told)["selected"], 0);
    // Every change is shown, and the wheel does not need a place in the window.
    wait_until("the hover", || hear(&mut t, &told)["selected"] == 3);
    t.send("\x1b[<65;1;1M");
    wait_until("the wheel", || hear(&mut t, &told)["selected"] == 4);
    assert_eq!(t.wait(), Some(0));
    assert!(!t.raw.contains('╭'));
}
