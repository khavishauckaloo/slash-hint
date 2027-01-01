//! Real shells in a real terminal, judged by what is on the screen.

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use nix::sys::signal::Signal;
use serde_json::Value;
use xorez_hint::core::tokenizer::Shell;
use xorez_hint::utils::platform::shell_version;

use crate::support::{
    CLEAR, DOWN, ENTER, ESCAPE, LEFT, RIGHT, Sandbox, TAB, Terminal, UP, WORD_RIGHT, wait,
    wait_until, which,
};

/// One test for each shell.
macro_rules! every {
    ($(#[$note:meta])* fn $name:ident($shell:ident) $body:block) => {
        $(#[$note])*
        mod $name {
            use super::*;

            fn check($shell: Shell) $body

            #[test]
            fn bash() {
                if has(Shell::Bash) { check(Shell::Bash) }
            }

            #[test]
            fn fish() {
                if has(Shell::Fish) { check(Shell::Fish) }
            }

            #[test]
            fn zsh() {
                if has(Shell::Zsh) { check(Shell::Zsh) }
            }
        }
    };
}

/// One for each shell that can show text after the cursor.
macro_rules! inline {
    ($(#[$note:meta])* fn $name:ident($shell:ident) $body:block) => {
        $(#[$note])*
        mod $name {
            use super::*;

            fn check($shell: Shell) $body

            #[test]
            fn fish() {
                if modern_fish() { check(Shell::Fish) }
            }

            #[test]
            fn zsh() {
                if has(Shell::Zsh) { check(Shell::Zsh) }
            }
        }
    };
}

fn has(shell: Shell) -> bool {
    let found = which(shell.name()).is_some();
    if !found {
        eprintln!("{} is not installed, so this is not tested", shell.name());
    }
    found
}

fn modern_fish() -> bool {
    shell_version(&Sandbox::new().env(), "fish").is_some_and(|version| version >= (4, 0))
}

fn started() -> Sandbox {
    let sandbox = Sandbox::new();
    for name in ["script.py", "scraper.py", "my file.txt", "notes.md"] {
        sandbox.write(&format!("work/{name}"), &format!("inside {name}\n"));
    }
    let mut sandbox = sandbox;
    sandbox.start();
    sandbox
}

/// The file with the settings of a shell, in the home folder.
fn settings(shell: Shell) -> &'static str {
    match shell {
        Shell::Fish => ".config/fish/config.fish",
        Shell::Zsh => ".zshrc",
        Shell::Bash => ".bashrc",
    }
}

/// A quiet shell with a short prompt, some lines of its own, and Xorez Hint.
fn prepare(sandbox: &Sandbox, shell: Shell, extra: &str) {
    let start = match shell {
        Shell::Fish => "function fish_prompt; echo -n 'P> '; end\nset -g fish_greeting\n",
        Shell::Zsh => "PS1='P> '\nHISTFILE=~/.zsh_history HISTSIZE=100 SAVEHIST=100\n",
        Shell::Bash => "PS1='P> '\nbind 'set enable-bracketed-paste off'\n",
    };
    sandbox.write(settings(shell), &format!("{start}{extra}\n"));
    sandbox.run(&["setup", "--shell", shell.name()]).says(0, &["on"]);
}

fn begin(sandbox: &Sandbox, shell: Shell) -> Terminal {
    begin_with(sandbox, shell, "")
}

fn begin_with(sandbox: &Sandbox, shell: Shell, extra: &str) -> Terminal {
    prepare(sandbox, shell, extra);
    Terminal::shell(sandbox, shell, 24, 90)
}

// --- inline suggestions ----------------------------------------------------------------

inline! {
    fn ghost_text_follows_the_typing(shell) {
        let sandbox = started();
        let mut t = begin(&sandbox, shell);
        t.press("git st");
        t.see_line("git st", "atus");
        t.press("a");
        t.see_line("git sta", "tus");
        t.press("x");
        t.see_line("git stax", "");
        t.press("\x7f");
        t.see_line("git sta", "tus");
        t.press(CLEAR);
        t.see_line("", "");
    }
}

inline! {
    fn accepting_all_or_one_word(shell) {
        let sandbox = started();
        let mut t = begin(&sandbox, shell);
        t.press("sudo apt ins");
        t.see_line("sudo apt ins", "tall firefox");
        t.key(WORD_RIGHT);
        t.see_line("sudo apt install ", "firefox");
        t.key(RIGHT);
        t.see_line("sudo apt install firefox", "");
        assert_eq!(t.lines().len(), 1); // accepted, not run
    }
}

inline! {
    /// The next suggestion can be there before the shell has drawn the accepted word.
    fn accepting_word_by_word_leaves_a_clean_line(shell) {
        let sandbox = started();
        let mut t = begin(&sandbox, shell);
        for _ in 0..20 {
            t.press("sudo apt ins");
            t.see_line("sudo apt ins", "tall firefox");
            t.send(WORD_RIGHT);
            t.see_line("sudo apt install ", "firefox");
            t.send(WORD_RIGHT);
            t.see_line("sudo apt install firefox", "");
            t.key(CLEAR);
        }
    }
}

inline! {
    fn escape_dismisses_until_the_shell_closes(shell) {
        let sandbox = started();
        let mut t = begin(&sandbox, shell);
        t.press("echo hel");
        t.see_line("echo hel", "lo world");
        t.key(ESCAPE);
        t.see_line("echo hel", "");
        t.settle_for(600);
        t.key(CLEAR);
        t.press("echo hel");
        t.settle_for(400);
        assert_eq!((t.line(), t.ghost()), ("echo hel".into(), String::new()));
    }
}

/// fish is woken once for every answer, and a late wake-up reads the last one again.
#[test]
fn a_late_wake_up_does_not_bring_back_a_dismissed_suggestion() {
    if !modern_fish() {
        return;
    }
    let sandbox = started();
    let mut t = begin(&sandbox, Shell::Fish);
    t.press("echo hel");
    t.see_line("echo hel", "lo world");
    t.key(ESCAPE);
    t.see_line("echo hel", "");
    for entry in fs::read_dir(sandbox.runtime("sessions")).unwrap() {
        let name = entry.unwrap().file_name().into_string().unwrap();
        if let Some(pid) = name.strip_suffix(".req") {
            let pid = nix::unistd::Pid::from_raw(pid.parse().unwrap());
            nix::sys::signal::kill(pid, Signal::SIGURG).unwrap();
        }
    }
    t.settle_for(400);
    assert_eq!((t.line(), t.ghost()), ("echo hel".into(), String::new()));
}

inline! {
    fn nothing_is_shown_with_the_cursor_inside_the_line(shell) {
        let sandbox = started();
        let mut t = begin(&sandbox, shell);
        t.press("git st");
        t.see_line("git st", "atus");
        t.key(LEFT);
        t.see_line("git s", "");
        assert_eq!(t.line(), "git st");
        t.key(RIGHT);
        t.see_line("git st", "atus");
    }
}

inline! {
    fn running_a_line_leaves_the_ghost_behind(shell) {
        let sandbox = started();
        let mut t = begin(&sandbox, shell);
        t.press("echo hel");
        t.see_line("echo hel", "lo world");
        t.key(ENTER);
        t.see("the result", |t| t.lines().len() >= 3);
        assert_eq!(t.lines()[..2], ["P> echo hel", "hel"]);
    }
}

inline! {
    fn a_line_as_wide_as_the_terminal(shell) {
        let sandbox = started();
        prepare(&sandbox, shell, "");
        let mut t = Terminal::shell(&sandbox, shell, 6, 40);
        for _ in 0..8 {
            t.key(ENTER); // down to the last line of the screen
        }
        t.press("echo aaaaaaaaaa bbbbbbbbbb cccccccccc dddddddddd eeeeeeeeee");
        t.key(ENTER);
        t.settle();
        t.press("echo aaa");
        t.see("the start of the ghost", |t| {
            t.typed() == "echo aaa" && t.ghost().starts_with("aaaaaaa bbb")
        });
        t.key(RIGHT);
        t.key(ENTER);
        t.settle();
        assert!(t.text().matches("aaaaaaaaaa").count() >= 2, "{}", t.text());
    }
}

inline! {
    fn new_commands_are_learned_at_once(shell) {
        let sandbox = started();
        let mut t = begin(&sandbox, shell);
        t.press("echo brand new line");
        t.key(ENTER);
        t.press("echo bra");
        t.see_line("echo bra", "nd new line");
    }
}

inline! {
    fn a_typo_is_shown_put_right(shell) {
        let sandbox = started();
        let mut t = begin(&sandbox, shell);
        t.press("gti stauts");
        t.see_line("gti stauts", "  → git status");
        t.key(RIGHT);
        t.see("the right line", |t| t.typed() == "git status");
        assert_eq!(t.lines().len(), 1);
        t.key(CLEAR);
        t.press("gti stauts");
        t.see_line("gti stauts", "  → git status");
        t.key(ESCAPE);
        t.settle_for(600);
        t.see_line("gti stauts", "");
        t.press(" x"); // typing on takes the hint away cleanly
        t.key(CLEAR);
        t.press("git comit");
        t.see_line("git comit", "  → git commit");
        t.key(ENTER);
        t.settle();
        assert!(!t.text().contains('→'), "{}", t.text());
    }
}

every! {
    fn tab_puts_a_typo_right(shell) {
        let sandbox = started();
        let mut t = begin(&sandbox, shell);
        t.press("git stauts");
        t.key(TAB);
        t.see("the right line", |t| t.typed() == "git status" && t.popup().is_empty());
    }
}

// --- the popup ---------------------------------------------------------------------------

/// Open the popup and wait for its first row.
fn tab(t: &mut Terminal, first: &str) {
    t.send(TAB);
    t.see(&format!("{first} in the popup"), |t| t.names().first().is_some_and(|n| n == first));
    t.settle();
}

fn closed(t: &mut Terminal, line: &str) {
    t.see(&format!("{line:?} alone"), |t| t.typed() == line && t.popup().is_empty());
}

every! {
    fn choosing_from_the_popup(shell) {
        let sandbox = started();
        let mut t = begin(&sandbox, shell);
        t.press("git ch");
        tab(&mut t, "checkout");
        assert_eq!(t.names()[..3], ["checkout", "cherry-pick", "check-ignore"]);
        assert!(t.selected() == "checkout" && t.popup()[0].contains("SUBCOMMAND"));
        assert_eq!(t.line(), "git ch");
        t.key(DOWN);
        assert_eq!(t.selected(), "cherry-pick");
        t.key(UP);
        t.key(UP); // round to the last one
        assert_eq!(Some(&t.selected()), t.names().last());
        t.key(DOWN);
        t.key(DOWN);
        t.key(ENTER);
        closed(&mut t, "git cherry-pick ");
        assert_eq!(t.lines().len(), 1); // nothing ran, nothing left behind
    }
}

every! {
    fn typing_narrows_the_popup(shell) {
        let sandbox = started();
        let mut t = begin(&sandbox, shell);
        t.press("git ");
        t.send(TAB);
        t.see("eight rows", |t| t.popup().len() == 8);
        t.press("res");
        t.see("only what fits", |t| {
            let names = t.names();
            names.contains(&"restore".into()) && names.iter().all(|name| name.contains("re"))
        });
        t.key("\x7f");
        assert_eq!(t.line(), "git re");
        t.key(ESCAPE);
        closed(&mut t, "git re");
    }
}

every! {
    fn escape_puts_everything_back(shell) {
        let sandbox = started();
        let mut t = begin(&sandbox, shell);
        t.press("git ch");
        t.settle_for(400);
        let before = t.text();
        tab(&mut t, "checkout");
        t.key(ESCAPE);
        t.see("everything as before", |t| t.text() == before && t.typed() == "git ch");
    }
}

every! {
    fn the_popup_makes_room_at_the_bottom(shell) {
        let sandbox = started();
        prepare(&sandbox, shell, "");
        let mut t = Terminal::shell(&sandbox, shell, 14, 90);
        for _ in 0..20 {
            t.send(ENTER);
            t.pump(Duration::from_millis(20));
        }
        t.settle();
        t.press("git ch");
        tab(&mut t, "checkout");
        assert!(t.popup().len() >= 3 && t.line() == "git ch", "{}", t.text());
        t.key(ENTER);
        closed(&mut t, "git checkout ");
    }
}

every! {
    fn mouse(shell) {
        let sandbox = started();
        let mut t = begin(&sandbox, shell);
        t.press("git ch");
        tab(&mut t, "checkout");
        let top = t.rows().iter().position(|row| row.contains("checkout")).unwrap();
        t.key(&format!("\x1b[<35;20;{}M", top + 3)); // over the third row
        assert_eq!(t.selected(), "check-ignore");
        t.key(&format!("\x1b[<0;20;{}M", top + 2)); // click the second
        closed(&mut t, "git cherry-pick ");
    }
}

every! {
    fn a_single_match_is_filled_in(shell) {
        let sandbox = started();
        let mut t = begin(&sandbox, shell);
        t.press("cat \"my");
        t.key(TAB);
        closed(&mut t, "cat \"my file.txt\" ");
        t.key(ENTER);
        t.see_text("inside my file.txt");
    }
}

every! {
    fn completing_inside_a_line_with_wide_characters(shell) {
        let sandbox = started();
        let mut t = begin(&sandbox, shell);
        t.press("ls é scr x");
        t.key(LEFT);
        t.key(LEFT);
        tab(&mut t, "script.py");
        assert_eq!(t.popup().len(), 2);
        t.key(ENTER);
        t.see("the name inside the line", |t| t.line() == "ls é script.py x");
    }
}

every! {
    /// Its options come from the completions installed with the shells.
    fn a_command_xorez_hint_does_not_know(shell) {
        let sandbox = started();
        let mut t = begin(&sandbox, shell);
        t.press("gzip --");
        t.send(TAB);
        t.see("options", |t| t.popup().iter().any(|row| row.starts_with("--")));
        t.key(ESCAPE);
        closed(&mut t, "gzip --");
    }
}

// --- when things go wrong ------------------------------------------------------------------

every! {
    fn the_shell_goes_on_without_the_daemon(shell) {
        for how in [Signal::SIGTERM, Signal::SIGKILL] {
            let mut sandbox = started();
            let mut t = begin(&sandbox, shell);
            t.press("git st");
            sandbox.stop(how);
            t.key(CLEAR);
            t.press("echo still here");
            t.key(ENTER);
            t.see_text("\nstill here");
            t.press("cat not");
            t.key(TAB);
            // The shell's own completion.
            t.see("the whole name", |t| t.typed().trim_end() == "cat notes.md");
            t.key(ENTER);
            t.see_text("inside notes.md");
        }
    }
}

inline! {
    fn suggestions_come_back_with_the_daemon(shell) {
        let mut sandbox = started();
        let mut t = begin(&sandbox, shell);
        sandbox.stop(Signal::SIGKILL);
        t.key(ENTER);
        t.press("git st");
        t.key(CLEAR);
        sandbox.start();
        t.key(ENTER);
        t.press("git st");
        t.see_line("git st", "atus");
    }
}

every! {
    fn a_daemon_that_hangs_does_not_hold_up_typing(shell) {
        let sandbox = started();
        let mut t = begin(&sandbox, shell);
        sandbox.signal(Signal::SIGSTOP);
        let began = Instant::now();
        t.press(&format!("echo {}", "x".repeat(60)));
        t.send(ENTER);
        t.see_text(&format!("\n{}", "x".repeat(60)));
        assert!(began.elapsed() < Duration::from_secs(4));
        t.press("cat not");
        t.send(TAB);
        // It gives up on the daemon, then completes by itself.
        t.see("the whole name", |t| t.typed().trim_end() == "cat notes.md");
        sandbox.signal(Signal::SIGCONT);
    }
}

every! {
    fn the_shell_starts_after_xorez_hint_was_deleted(shell) {
        let sandbox = started();
        drop(begin(&sandbox, shell));
        let file = if shell == Shell::Fish {
            ".config/fish/conf.d/xorez-hint.fish"
        } else {
            settings(shell)
        };
        sandbox.write(file, &sandbox.read(file).replace("adapter.", "gone."));
        let mut t = Terminal::shell(&sandbox, shell, 24, 90);
        t.press("echo fine");
        t.key(ENTER);
        t.see("the result alone", |t| t.lines() == ["P> echo fine", "fine", "P>"]);
    }
}

every! {
    fn closing_the_terminal_leaves_nothing_running(shell) {
        let sandbox = started();
        let mut t = begin(&sandbox, shell);
        t.press("git ch");
        tab(&mut t, "checkout");
        let popups = || {
            let mine = sandbox.base().to_str().unwrap();
            let processes = fs::read_dir("/proc").unwrap().flatten();
            processes
                .filter(|entry| {
                    let read = |name| fs::read_to_string(entry.path().join(name)).unwrap_or_default();
                    read("cmdline").contains("popup\0--shell") && read("environ").contains(mine)
                })
                .count()
        };
        assert_eq!(popups(), 1);
        t.hang_up();
        wait_until("the popup to end", || popups() == 0);
        t.wait();
    }
}

// --- what must keep working ------------------------------------------------------------------

/// Run a program and wait until it is there.
fn launch(t: &mut Terminal, line: &str) {
    t.press(line);
    t.send(ENTER);
    let wanted = line.replace(' ', "\0") + "\0";
    wait_until(line, || {
        t.pump(Duration::from_millis(5));
        let processes = fs::read_dir("/proc").unwrap().flatten();
        processes
            .map(|entry| fs::read_to_string(entry.path().join("cmdline")).unwrap_or_default())
            .any(|words| words == wanted)
    });
    t.settle();
}

every! {
    fn interrupting_and_suspending(shell) {
        let sandbox = started();
        let mut t = begin(&sandbox, shell);
        t.press("git st");
        t.settle();
        t.key("\x03");
        t.see("an empty line", |t| t.typed().is_empty());
        // A number of its own, because the other shells do the same at this moment.
        let one = format!("sleep 50.{}", t.child.id());
        launch(&mut t, &one);
        t.key("\x03");
        t.see("an empty line", |t| t.typed().is_empty());
        let two = format!("sleep 60.{}", t.child.id());
        launch(&mut t, &two);
        t.key("\x1a");
        t.see("the prompt", |t| t.typed().is_empty());
        t.press("jobs");
        t.key(ENTER);
        t.see("the job", |t| t.text().rsplit("jobs").next().unwrap().contains(&two));
        t.press("kill %1");
        t.key(ENTER);
    }
}

every! {
    /// Ctrl+C also counts in the very moment in which a suggestion arrives. (Below 2 ms
    /// fish loses it without Xorez Hint too.)
    fn interrupting_right_after_a_key(shell) {
        let sandbox = started();
        let mut t = begin(&sandbox, shell);
        let mut lost = 0;
        for delay in (2..14).chain(2..14) {
            t.press("git st");
            t.pump(Duration::from_millis(1));
            std::thread::sleep(Duration::from_millis(delay));
            t.key("\x03");
            if !t.typed().is_empty() {
                t.settle_for(300);
            }
            if !t.typed().is_empty() {
                lost += 1;
                t.key(CLEAR);
            }
        }
        // Once in a while a very busy machine loses one in the shell itself.
        assert!(lost < 3, "{lost} of 24 were lost");
    }
}

fn edit(shell: Shell, editor: &str) {
    if which(editor).is_none() {
        eprintln!("{editor} is not installed, so this is not tested");
        return;
    }
    let sandbox = started();
    let mut t = begin(&sandbox, shell);
    t.press(&format!("{editor} new.txt"));
    t.key(ENTER);
    t.see("the editor", |t| !t.text().contains("P> "));
    t.settle_for(500);
    if editor == "vim" {
        t.key("i");
    }
    t.press("git st");
    t.key(TAB);
    t.press("x");
    t.settle();
    assert!(t.popup().is_empty());
    if editor == "vim" {
        t.key(ESCAPE);
        t.settle_for(600);
        t.press(":wq");
        t.key(ENTER);
    } else {
        t.key("\x0f");
        t.key(ENTER);
        t.key("\x18");
    }
    t.see("the prompt", |t| t.line().is_empty() || t.typed().is_empty() && t.text().contains("P>"));
    wait_until("the file", || sandbox.path("work/new.txt").exists());
    assert!(sandbox.read("work/new.txt").starts_with("git st"));
    t.press("echo back");
    t.key(ENTER);
    t.see_text("\nback");
}

every! {
    fn vim_gets_every_key(shell) {
        edit(shell, "vim");
    }
}

every! {
    fn nano_gets_every_key(shell) {
        edit(shell, "nano");
    }
}

every! {
    fn a_program_that_reads_a_line(shell) {
        let sandbox = started();
        let mut t = begin(&sandbox, shell);
        t.press("cat");
        t.key(ENTER);
        t.press("git st");
        t.settle_for(400);
        assert_eq!((t.line(), t.ghost()), ("git st".into(), String::new()));
        t.key("\x04");
        t.key("\x04");
    }
}

every! {
    fn the_history_of_the_shell_is_not_changed_by_suggestions(shell) {
        let sandbox = started();
        let mut t = begin(&sandbox, shell);
        t.press("git ch");
        tab(&mut t, "checkout");
        t.key(ENTER);
        closed(&mut t, "git checkout ");
        t.key(CLEAR);
        t.press("history");
        t.key(ENTER);
        t.settle();
        assert!(!t.text().rsplit("history").next().unwrap().contains("checkout"));
    }
}

every! {
    /// Every suggestion here would leave a file behind if it were run.
    fn nothing_offered_is_ever_run(shell) {
        let mut sandbox = Sandbox::new();
        let line = |n| format!("touch {}\n", sandbox.path(&format!("ran{n}")).display());
        sandbox.write(".bash_history", &(0..5).map(line).collect::<String>().repeat(3));
        sandbox.write("work/$(touch ..%2Fran9)", "x");
        sandbox.write("work/`touch ran8`", "x");
        sandbox.start();
        let mut t = begin(&sandbox, shell);
        t.press(&format!("touch {}", &sandbox.path("").display().to_string()[..10]));
        t.key(TAB);
        t.settle_for(400);
        for key in [DOWN, ENTER, RIGHT, CLEAR] {
            t.key(key);
        }
        t.press("cat ");
        t.key(TAB);
        t.settle_for(400);
        t.key(ESCAPE);
        t.key(CLEAR);
        for folder in [sandbox.path(""), sandbox.path("work")] {
            let names = fs::read_dir(folder).unwrap().flatten().map(|entry| entry.file_name());
            assert_eq!(names.filter(|name| name.to_str().unwrap().starts_with("ran")).count(), 0);
        }
    }
}

every! {
    fn rapid_typing_and_moving(shell) {
        let sandbox = started();
        let mut t = begin(&sandbox, shell);
        for _ in 0..12 {
            t.send("git status");
            t.send(&(LEFT.repeat(6) + &RIGHT.repeat(3)));
            t.send(if shell == Shell::Zsh { CLEAR } else { "\x05\x15" });
        }
        t.send("echo done-typing");
        t.see("only the last line", |t| t.line() == "echo done-typing");
        t.settle_for(500);
        assert_eq!(t.line(), "echo done-typing");
    }
}

every! {
    fn turning_it_off_in_one_shell(shell) {
        let sandbox = started();
        let mut t = begin(&sandbox, shell);
        t.press("xorez_hint_off");
        t.key(ENTER);
        t.press("cat not");
        t.settle_for(400);
        // The suggestions of fish itself are back.
        assert!(t.ghost().is_empty() || shell == Shell::Fish);
        t.key(TAB);
        t.see("the whole name", |t| t.typed().trim_end() == "cat notes.md");
        assert!(t.popup().is_empty());
        t.key(CLEAR);
        // Nothing of ours is left in the shell.
        t.press(match shell {
            Shell::Fish => "functions -a -n | string match '*xorez_hint*' | count",
            Shell::Zsh => "print -l ${(k)functions[(I)*xorez_hint*]} | grep -c xorez",
            Shell::Bash => "bind -p | grep -c xorez",
        });
        t.key(ENTER);
        t.see("no functions", |t| t.lines().iter().any(|line| line == "0"));
    }
}

// --- one shell only ---------------------------------------------------------------------------

#[test]
fn fish_keys_and_vi_mode() {
    if !modern_fish() {
        return;
    }
    let sandbox = started();
    let keys = "function fish_user_key_bindings\n  bind ctrl-g 'commandline -i MINE'\n  \
                bind ctrl-k 'commandline -i KEPT'\nend\n";
    let mut t = begin_with(&sandbox, Shell::Fish, keys);
    t.key("\x07");
    t.see("a key of the user", |t| t.line() == "MINE");
    t.key(CLEAR);
    t.key("\x0b");
    t.see("a key that was ours", |t| t.line() == "KEPT");
    t.key(CLEAR);
    t.press("fish_vi_key_bindings");
    t.key(ENTER);
    t.press("git st");
    t.see("the ghost", |t| t.ghost().trim_end() == "atus");
    t.key(ESCAPE);
    t.settle_for(600);
    t.press("0x");
    t.see("vi mode", |t| t.line().ends_with("it st"));
}

#[test]
fn fish_right_prompt_several_lines_and_private_mode() {
    if !modern_fish() {
        return;
    }
    let sandbox = started();
    let right = "function fish_right_prompt; echo RIGHT; end\n";
    let mut t = begin_with(&sandbox, Shell::Fish, right);
    t.press("git st");
    t.see("both", |t| t.line().ends_with("RIGHT") && t.ghost().trim_end() == "atus");
    t.press("x");
    t.see("the prompt alone", |t| t.line().ends_with("RIGHT") && t.ghost().is_empty());
    t.key(CLEAR);
    t.press("begin");
    t.key(ENTER);
    t.press("echo inside; end");
    t.key(ENTER);
    t.see_text("\ninside");
    t.press("fish --private");
    t.key(ENTER);
    t.settle_for(600);
    t.press("echo private-line");
    t.key(ENTER);
    t.press("echo priv");
    t.settle_for(400);
    assert!(!t.line().contains("private-line"));
}

#[test]
fn fish_3_keeps_its_own_suggestions() {
    if !has(Shell::Fish) || modern_fish() {
        return;
    }
    let sandbox = started();
    let mut t = begin(&sandbox, Shell::Fish);
    t.press("echo from-fish-itself");
    t.key(ENTER);
    t.press("echo from");
    t.see("fish's own", |t| t.line() == "echo from-fish-itself");
}

#[test]
fn zsh_plugins() {
    let plugins = ["zsh-autosuggestions", "zsh-syntax-highlighting"]
        .map(|name| format!("/usr/share/{name}/{name}.zsh"));
    if !has(Shell::Zsh) || !plugins.iter().all(|plugin| Path::new(plugin).exists()) {
        return;
    }
    let mut sandbox = started();
    let extra = format!(
        "source {}\nsource {}\nautoload -Uz compinit; compinit -D\n\
         zle_mine() {{ LBUFFER+=MINE }}; zle -N zle_mine; bindkey '^G' zle_mine\n",
        plugins[0], plugins[1]
    );
    let mut t = begin_with(&sandbox, Shell::Zsh, &extra);
    t.press("git st");
    t.see_line("git st", "atus");
    // Still coloured by the other plugin.
    let row = t.rows().iter().position(|row| row.contains("git st")).unwrap();
    assert_ne!(t.cell(row, 3).fg, t.cell(row, 0).fg);
    t.key(RIGHT);
    t.see_line("git status ", "");
    t.key(CLEAR);
    t.key("\x07");
    t.see("a key of the user", |t| t.line() == "MINE");
    t.key(CLEAR);
    sandbox.stop(Signal::SIGTERM);
    t.press("echo hello again");
    t.key(ENTER);
    t.press("echo hel");
    t.see("zsh-autosuggestions is back", |t| t.line() == "echo hello again");
}

#[test]
fn zsh_vi_mode() {
    if !has(Shell::Zsh) {
        return;
    }
    let sandbox = started();
    let mut t = begin_with(&sandbox, Shell::Zsh, "bindkey -v\nKEYTIMEOUT=10");
    t.press("git st");
    t.see_line("git st", "atus");
    t.key(ESCAPE);
    t.settle_for(600);
    t.press("0x");
    t.see("vi mode", |t| t.line() == "it st");
}

#[test]
fn bash_prompt_command_and_status() {
    let mut sandbox = started();
    let mut t = begin_with(&sandbox, Shell::Bash, "PROMPT_COMMAND='seen=$?'\n");
    t.press("false");
    t.key(ENTER);
    t.press("echo status=$seen");
    t.key(ENTER);
    t.see_text("\nstatus=1");
    sandbox.stop(Signal::SIGTERM);
    t.press("cat scr");
    t.key(TAB);
    t.key(TAB); // Readline lists after a second press
    t.see_text("scraper.py  script.py");
}

/// Grey text, choosing and Tab in bash, all through ble.sh.
fn use_blesh(sandbox: &Sandbox) -> Terminal {
    let mut t = Terminal::shell(sandbox, Shell::Bash, 24, 90);
    t.settle_for(2000);
    t.press("git st");
    t.see("the ghost", |t| t.line() == "git status" && t.typed() == "git st");
    t.key(RIGHT);
    t.see("the whole line", |t| t.typed().starts_with("git status"));
    t.key(CLEAR);
    t.press("ls é scr");
    t.settle_for(800);
    t.send(TAB);
    t.see("two rows", |t| t.popup().len() == 2);
    t.key(ENTER);
    t.see("the choice", |t| t.line() == "ls é script.py");
    t.key(CLEAR);
    t
}

#[test]
fn bash_with_the_included_blesh() {
    let sandbox = started();
    prepare(&sandbox, Shell::Bash, "");
    sandbox.run(&["setup", "--blesh"]).says(0, &["bash: on"]);
    let mut t = use_blesh(&sandbox);
    // What it saves goes into your home folder, also when that has no .cache yet.
    assert!(sandbox.path(".cache/blesh").is_dir());
    assert!(!sandbox.env().root().join("share/xorez-hint/blesh/cache.d").exists());
    // Nothing but the grey text is added: no marks after a command that fails.
    t.press("false\r");
    t.settle_for(500);
    t.press("echo ${BLE_VERSION:+loaded}\r");
    t.see("the answer", |t| t.text().contains("\nloaded"));
    assert!(!t.text().contains("[ble:"), "{}", t.text());
    // Enter runs several pasted lines, as in plain bash, with or without one at the end.
    for (end, word) in [("", "one"), ("\n", "two")] {
        let lines = format!("echo {word}-a\ntrue\necho {word}-b{end}");
        t.send(&format!("\x1b[200~{lines}\x1b[201~"));
        t.settle_for(500);
        assert!(!t.text().contains("MULTILINE"), "{}", t.text());
        t.press("\r");
        t.see("both answers", |t| t.text().contains(&format!("\n{word}-a\n{word}-b")));
    }
    // But a command that is not finished goes on, also when it is typed ahead.
    for (wait, end) in [(800, "c"), (0, "d")] {
        t.settle_for(wait);
        t.press("for x in three four; do\r");
        t.press(&format!("echo $x-{end}\r"));
        t.settle_for(300);
        assert!(!t.text().contains(&format!("\nthree-{end}")), "{}", t.text());
        t.press("done\r");
        t.see("both answers", |t| {
            t.text().contains(&format!("\nthree-{end}\nfour-{end}"))
                && !t.text().contains("syntax error")
        });
    }
    // Without the daemon the shell goes on.
    sandbox.run(&["stop"]).says(0, &["Stopped."]);
    t.press("echo still here\r");
    t.see("the answer", |t| t.text().contains("\nstill here"));
    // And off is off, without a word.
    t.press("xorez_hint_off\r");
    t.settle_for(500);
    t.press("git st");
    t.settle_for(800);
    assert_eq!(t.line(), "git st");
    assert!(!t.text().contains("[ble:"), "{}", t.text());
}

#[test]
fn bash_with_the_included_blesh_in_vi_mode() {
    let sandbox = started();
    prepare(&sandbox, Shell::Bash, "set -o vi");
    sandbox.run(&["setup", "--blesh"]).says(0, &["bash: on"]);
    let mut t = use_blesh(&sandbox);
    t.send("\x1b[200~echo one-a\necho one-b\x1b[201~");
    t.settle_for(500);
    t.press("\r");
    t.see("both answers", |t| t.text().contains("\none-a\none-b"));
    assert!(!t.text().contains("INSERT"), "{}", t.text());
}

#[test]
fn bash_with_a_blesh_of_your_own() {
    let sandbox = started();
    let blesh = sandbox.env().root().join("share/xorez-hint/blesh/ble.sh");
    std::fs::create_dir_all(sandbox.path(".cache")).unwrap(); // or it writes next to itself
    prepare(&sandbox, Shell::Bash, &format!("source '{}' --noattach\nmine=1", blesh.display()));
    let settings = sandbox.read(".bashrc") + "\n[[ ${BLE_VERSION-} ]] && ble-attach\n";
    // Also when the included one was chosen before.
    sandbox.write(".bashrc", &settings.replace("bash'; fi", "bash' blesh; fi"));
    let mut t = use_blesh(&sandbox);
    t.press("echo ${_xorez_hint_blesh:-yours}\r");
    t.see("the answer", |t| t.text().contains("\nyours"));
}

#[test]
fn the_daemon_carries_on_as_the_new_version_after_an_update() {
    let sandbox = started();
    let before = sandbox.ask(Value::Null).unwrap()["pid"].clone();
    // As when a package replaces the program.
    sandbox.signal(Signal::SIGUSR1);
    wait_until("it to start again", || {
        let log = sandbox.log();
        log.contains("stopped") && log.rsplit("stopped").next().unwrap().contains("ready")
    });
    let after = wait("an answer", || sandbox.ask(Value::Null).ok());
    assert_eq!(after["pid"], before);
}
