//! Settings, learned commands and shell lines from before the rename.

use std::fs;
use std::path::Path;

use xorez_hint::migrate::run;
use xorez_hint::utils::env::Env;

fn put(home: &Path, file: &str, text: &str) {
    let path = home.join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn get(home: &Path, file: &str) -> String {
    fs::read_to_string(home.join(file)).unwrap()
}

fn env(home: &Path) -> Env {
    Env::new([("HOME", home.to_str().unwrap())], &home.join("bin/xorez-hint"))
}

#[test]
fn what_was_kept_under_the_old_name_is_carried_over() {
    let folder = tempfile::tempdir().unwrap();
    let home = folder.path();
    // Nothing of the old name: nothing happens.
    run(&env(home));
    assert!(!home.join(".config").exists());

    for (file, text) in [
        (".config/slash-hint/config.toml", "old"),
        (".local/state/slash-hint/slash-hint.db", "learned"),
        (".local/share/slash-hint/app/bin/slash-hint", ""),
        (".local/share/slash-hint/kept", "data"),
        (".config/systemd/user/slash-hint.service", ""),
        (".local/bin/slash-hint", ""),
        (".config/fish/conf.d/slash-hint.fish", ""),
        (".bashrc", "a\n# >>> slash-hint >>>\nx blesh; fi\n# <<< slash-hint <<<\nb\n"),
        (".zshrc", "# >>> slash-hint >>>\nx\n"),
    ] {
        put(home, file, text);
    }
    run(&env(home));

    assert_eq!(get(home, ".config/xorez-hint/config.toml"), "old");
    assert_eq!(get(home, ".local/state/xorez-hint/xorez-hint.db"), "learned");
    assert_eq!(get(home, ".local/share/xorez-hint/kept"), "data");
    assert!(!home.join(".config/systemd/user/slash-hint.service").exists());
    assert!(!home.join(".local/bin/slash-hint").exists());
    assert!(home.join(".config/fish/conf.d/xorez-hint.fish").exists());
    let bashrc = get(home, ".bashrc");
    assert!(bashrc.contains("a\nb\n") && !bashrc.contains("slash-hint"));
    assert!(bashrc.contains("# >>> xorez-hint >>>") && bashrc.contains(" blesh; fi"));
    // Half a block is left for the person to look at.
    assert_eq!(get(home, ".zshrc"), "# >>> slash-hint >>>\nx\n");
}

#[test]
fn newer_files_are_not_overwritten() {
    let folder = tempfile::tempdir().unwrap();
    let home = folder.path();
    put(home, ".config/slash-hint/config.toml", "old");
    put(home, ".config/xorez-hint/config.toml", "new");
    // Already set up under the new name: the old lines go, no second block.
    put(
        home,
        ".zshrc",
        "# >>> slash-hint >>>\nx\n# <<< slash-hint <<<\n# >>> xorez-hint >>>\ny\n# <<< xorez-hint <<<\n",
    );
    run(&env(home));
    assert_eq!(get(home, ".config/xorez-hint/config.toml"), "new");
    assert_eq!(get(home, ".config/slash-hint/config.toml"), "old");
    assert_eq!(get(home, ".zshrc"), "# >>> xorez-hint >>>\ny\n# <<< xorez-hint <<<\n");
}
