use xorez_hint::core::quoting::{escape, printable};
use xorez_hint::core::tokenizer::{Kind, Shell, tokenize};

fn words(text: &str, shell: Shell) -> Vec<String> {
    let tokens = tokenize(text, shell).into_iter();
    tokens.filter(|token| token.kind == Kind::Word).map(|token| token.value).collect()
}

#[test]
fn words_and_quotes() {
    for (text, expected) in [
        ("git status", &["git", "status"][..]),
        ("  git   status  ", &["git", "status"]),
        ("cat 'my file.txt'", &["cat", "my file.txt"]),
        ("cat \"my file.txt\"", &["cat", "my file.txt"]),
        (r"cat my\ file.txt", &["cat", "my file.txt"]),
        (r#"echo "a \"b\" c""#, &["echo", "a \"b\" c"]),
        ("echo a'b c'd", &["echo", "ab cd"]),
        ("echo ''", &["echo", ""]),
        ("a|b&&c;d", &["a", "b", "c", "d"]),
        ("cat a#b # not this", &["cat", "a#b"]),
        ("cat é日本", &["cat", "é日本"]),
        ("echo a\\\nb", &["echo", "ab"]),
    ] {
        assert_eq!(words(text, Shell::Bash), expected, "{text}");
    }
}

#[test]
fn a_backslash_in_quotes_depends_on_the_shell() {
    assert_eq!(words(r"echo 'a\'", Shell::Bash), ["echo", "a\\"]);
    assert_eq!(words(r"echo 'a\'b'", Shell::Fish), ["echo", "a'b"]);
    assert_eq!(words(r#"echo "\`""#, Shell::Bash), ["echo", "`"]);
    assert_eq!(words(r#"echo "\`""#, Shell::Fish), ["echo", "\\`"]);
}

#[test]
fn open_quotes_are_reported() {
    let last = |text| tokenize(text, Shell::Bash).pop().unwrap();
    assert_eq!(
        (last("cat \"my fi").value.as_str(), last("cat \"my fi").quote),
        ("my fi", Some('"'))
    );
    assert!(last("cat my\\").dangling && last("cat \"my\\").dangling);
}

#[test]
fn redirections_are_not_words() {
    let tokens = tokenize("make 2>&1 >out", Shell::Bash);
    let kinds: Vec<_> = tokens.iter().map(|token| (token.kind, token.raw)).collect();
    assert_eq!(
        kinds,
        [
            (Kind::Word, "make"),
            (Kind::Redirect, "2>&"),
            (Kind::Word, "1"),
            (Kind::Redirect, ">"),
            (Kind::Word, "out")
        ]
    );
}

#[test]
fn a_command_inside_a_word_starts_a_new_one() {
    let raw: Vec<_> = tokenize("a$(b)", Shell::Bash).iter().map(|token| token.raw).collect();
    assert_eq!(raw, ["a", "$(", "b", ")"]);
}

#[test]
fn positions_cover_the_text() {
    let text = "sudo  apt 'in stall' && é x";
    for token in tokenize(text, Shell::Bash) {
        assert_eq!(&text[token.start..token.end], token.raw);
    }
}

#[test]
fn escaping_survives_a_round_trip() {
    let names = [
        "my file.txt",
        "it's",
        "say \"hi\"",
        "$HOME",
        "a;rm -rf b",
        "back\\slash",
        "x`id`",
        "$(id)",
        "é ü",
        "a&b|c",
        "*?[x]",
        "~a~",
        "wow!",
    ];
    for name in names {
        for shell in Shell::ALL {
            for quote in [None, Some('\''), Some('"')] {
                let around = quote.map_or(String::new(), String::from);
                let typed = format!("cat {around}{}{around}", escape(name, shell, quote));
                assert_eq!(words(&typed, shell), ["cat", name], "{typed} in {shell:?}");
            }
        }
    }
    // History expansion reaches inside double quotes.
    assert_eq!(escape("hi!", Shell::Bash, Some('"')), "hi\"'!'\"");
}

#[test]
fn control_characters_are_noticed() {
    assert!(printable("héllo wörld"));
    assert!(!printable("a\x1b[2Jb") && !printable("a\u{202e}b"));
}
