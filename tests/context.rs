use xorez_hint::core::context::{Context, Kind, Place, analyse};
use xorez_hint::core::tokenizer::Shell;
use xorez_hint::sources::commands::{Node, Registry};

/// The context at the ¦ in the text, or at its end.
fn at(text: &str) -> Context {
    let cursor = text.find('¦').unwrap_or(text.len());
    let place = Place { cwd: "/tmp".into(), path: "/usr/bin".into(), ..Place::default() };
    analyse(&text.replace('¦', ""), cursor, place)
}

#[test]
fn what_is_typed() {
    for (text, kind, words, prefix) in [
        ("gi", Kind::Command, &[][..], "gi"),
        ("git st", Kind::Argument, &["git"], "st"),
        ("git ", Kind::Argument, &["git"], ""),
        ("git --ver", Kind::Option, &["git"], "--ver"),
        ("sudo apt ins", Kind::Argument, &["apt"], "ins"),
        ("sudo -u root apt ins", Kind::Argument, &["apt"], "ins"),
        ("sudo -u ro", Kind::Argument, &["sudo", "-u"], "ro"),
        ("sudo -u -", Kind::Option, &["sudo", "-u"], "-"),
        ("sudo -E apt ins", Kind::Argument, &["apt"], "ins"),
        ("sudo ap", Kind::Command, &[], "ap"),
        ("A=1 B=2 git ch", Kind::Argument, &["git"], "ch"),
        ("env A=1 git ch", Kind::Argument, &["git"], "ch"),
        ("if git ch", Kind::Argument, &["git"], "ch"),
        ("ls | gr", Kind::Command, &[], "gr"),
        ("cd x && git pu", Kind::Argument, &["git"], "pu"),
        ("echo $(git st", Kind::Argument, &["git"], "st"),
        ("echo hi > ou", Kind::Redirection, &["echo", "hi"], "ou"),
        ("cat a > b c", Kind::Argument, &["cat", "a"], "c"),
        ("cat \"my fi", Kind::Argument, &["cat"], "my fi"),
        ("rm -- -f", Kind::Argument, &["rm", "--"], "-f"),
        ("ls # comm", Kind::Nothing, &[], ""),
        ("A=", Kind::Nothing, &[], "A="),
        ("1=", Kind::Command, &[], "1="),
        ("cat my\\", Kind::Nothing, &[], "my"),
    ] {
        let ctx = at(text);
        assert_eq!((ctx.kind, ctx.prefix.as_str()), (kind, prefix), "{text}");
        assert_eq!(ctx.words, words, "{text}");
    }
}

#[test]
fn the_cursor_can_be_in_the_middle() {
    let ctx = at("git ch¦eckout main");
    assert_eq!((ctx.prefix.as_str(), ctx.start, ctx.end), ("ch", 4, 12));
    assert!(!ctx.at_end());
    assert_eq!(at("cat \"a¦ b").end, 6); // an open quote does not swallow the rest
    assert_eq!(at("echo 2¦>x").end, 6); // "2" was a word until ">" followed
}

#[test]
fn a_cursor_outside_the_line_is_pulled_in() {
    assert_eq!(analyse("ls", 99, Place::default()).cursor, 2);
    assert_eq!(analyse("é", 1, Place::default()).cursor, 0);
}

#[test]
fn what_belongs_there() {
    let registry = Registry::load();
    for (text, wants) in [
        ("git ch", "subcommand"),
        ("git checkout ma", "branch"),
        ("git -C ", "dir"),
        ("git -C /tmp ch", "subcommand"),
        ("git --nonsense ch", "subcommand"),
        ("git commit -m ", "text"),
        ("git commit --am", "option"),
        ("git push origin ma", "branch"),
        ("git add -- fi", "path"),
        ("git frobnicate fi", "unknown"),
        ("cd ", "dir"),
        ("python scr", "file:py,pyw,pyz"),
        ("python3.12 scr", "file:py,pyw,pyz"),
        ("python script.py da", "path"),
        ("python -m ht", "module"),
        ("ssh -i ", "file"),
        ("ssh ho", "host"),
        ("systemctl restart ng", "unit"),
        ("sudo apt remove vl", "installed"),
        ("docker compose up -", "option"),
        ("cat a > b", "path"),
        ("curl --output=x", "path"),
        ("curl --nonsense=x", ""),
        ("unheardof x", "unknown"),
        ("unheardof -x", "option"),
        ("docker ps x", ""),
        ("A=", ""),
    ] {
        let ctx = at(text);
        let position = registry.locate(&ctx);
        assert_eq!(position.wants, wants, "{text}");
        assert_eq!(position.joined, text.contains("--") && text.ends_with("=x"), "{text}");
    }
}

#[test]
fn every_command_file_is_well_formed() {
    const KNOWN: [&str; 17] = [
        "path",
        "dir",
        "file",
        "text",
        "branch",
        "remote",
        "host",
        "unit",
        "package",
        "installed",
        "npm-script",
        "make-target",
        "module",
        "user",
        "executable",
        "none",
        "choice",
    ];
    fn check(name: &str, node: &Node) {
        assert!(!node.description.is_empty() || name.contains(' '), "{name}");
        let values = node.options.iter().map(|o| &o.value).filter(|value| !value.is_empty());
        for kind in node.args.iter().chain(values) {
            let kind = kind.trim_end_matches('*').split(':').next().unwrap();
            assert!(KNOWN.contains(&kind), "{name}: {kind}");
        }
        for option in &node.options {
            assert!(option.names.iter().all(|n| n.starts_with('-')), "{name}: {:?}", option.names);
        }
        node.sub.iter().for_each(|(sub, inner)| check(&format!("{name} {sub}"), inner));
    }
    let registry = Registry::load();
    let wanted = "git apt apt-get cd ls mkdir rm cp mv python pip ssh systemctl journalctl docker \
                  podman npm node curl wget chmod chown";
    for command in wanted.split_whitespace() {
        assert!(registry.get(command).is_some(), "{command}");
    }
    registry.commands.iter().for_each(|(name, node)| check(name, node));
}

#[test]
fn a_command_file_with_a_mistake() {
    let mistake = |text: &str| Registry::read(&[("x", text)]).err().unwrap();
    assert!(mistake("options = [\"no bar here\"]").contains("no bar here"));
    assert!(mistake("options = [\"-a <open | b\"]").contains("cannot read option"));
    assert!(mistake("[in.gone]\nargs = []").contains("\"gone\" is not in [sub]"));
    assert!(mistake("in = {a = 1}\n[sub]\na = \"b\"").contains("not a table"));
    assert!(mistake("[sub").contains("x: "));
}

#[test]
fn shells_have_names() {
    for shell in Shell::ALL {
        assert_eq!(Shell::from_name(shell.name()), Some(shell));
    }
    assert_eq!(Shell::from_name("tcsh"), None);
}
