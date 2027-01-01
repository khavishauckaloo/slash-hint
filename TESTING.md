# How Xorez Hint is tested

- [Running the tests yourself](#running-the-tests-yourself)
- [What is covered](#what-is-covered)
- [What the tests replace](#what-the-tests-replace)
- [How this page stays true](#how-this-page-stays-true)

## Running the tests yourself

```bash
sudo apt install fish zsh bash-completion zsh-autosuggestions zsh-syntax-highlighting \
    libgtk-4-dev libadwaita-1-dev librsvg2-common xvfb xauth openbox xterm xdotool \
    vim-tiny nano
bash tools/test.sh                    # everything, about a minute
bash tools/test.sh fish typo          # only those with one of these words in the name
bash tools/test.sh --quick            # without the shells and the window
bash tools/test.sh --speed            # how fast it is
bash tools/test.sh --coverage         # with coverage
```

A test for a program you do not have is skipped. Coverage needs
`rustup component add llvm-tools` and `cargo install cargo-llvm-cov`.

They use temporary home folders and daemons of their own, so your history, settings
and shells are not touched.

CI runs them on Ubuntu 26.04, on amd64 and on arm64, for every push to `main`. It fails if a single line of
the Rust code is not run by any test. The daemon, the list and the window are separate
programs, and they are measured too. The scripts for the shells cannot be measured that
way. They are covered by typing.

## What is covered

<!-- generated: tests -->

| Area | What it covers | Tests |
|---|---|---:|
| **Splitting the line** | Quotes, escapes, pipes and redirections, as each shell reads them | 8 |
| **What is being typed** | Which command, which word, and what belongs there | 7 |
| **Ranking** | What comes first, and when to show nothing | 23 |
| **Typos** | What is put right and what is left alone | 9 |
| **Files and programs** | Paths, quoting, links, permissions and caches | 16 |
| **History and secrets** | The three file formats, the filter for secrets and the database | 16 |
| **Other sources** | Git, ssh, services, projects and the shells' own completions | 19 |
| **Protocol** | Bad messages, other users, many shells and crashes | 14 |
| **Daemon** | Reloading, full and hanging disks, slow sources and closed shells | 29 |
| **Commands** | Every xorez-hint command and every check of doctor | 31 |
| **The list** | Keys, mouse, small terminals and a daemon that leaves | 28 |
| **The window** | Its place, the mouse, scrolling, and xterm from the first key to the last | 5 |
| **Real shells** | Typing into fish, zsh and bash and looking at the screen | 97 |
| **The old name** | Settings and shell lines from before the rename | 2 |
| **Speed** | Large histories, large folders and many programs | 4 |
| **Documentation** | Links, pictures, the version and the list of commands | 8 |
| | **Total** | **316** |

<details>
<summary>Every test, by name</summary>

#### Splitting the line

`tests/tokenizer.rs`

- Words and quotes
- A backslash in quotes depends on the shell
- Open quotes are reported
- Redirections are not words
- A command inside a word starts a new one
- Positions cover the text
- Escaping survives a round trip
- Control characters are noticed

#### What is being typed

`tests/context.rs`

- What is typed
- The cursor can be in the middle
- A cursor outside the line is pulled in
- What belongs there
- Every command file is well formed
- A command file with a mistake
- Shells have names

#### Ranking

`tests/ranking.rs`

- Often beats seldom and new beats old
- Scores stay between 0 and 1
- Weights can be tuned
- Feedback
- Invalid commands sink
- Duplicates are merged
- One shared letter is not a match
- Confidence falls with rivals and short input
- Every kind has a name
- Git
- Apt
- Systemctl docker and python
- Files are described
- Low confidence shows nothing
- A folder that does not exist is not suggested
- The folder and the previous command matter
- A line run before is shown for commands it has no file for
- Dismissed suggestions stay away
- Text that could disguise itself is never suggested
- The popup is not flooded with history
- Inline text only ever adds to the line
- Bad settings are reported and defaults used
- Settings that cannot work

#### Typos

`tests/corrections.rs`

- Letters between two words
- Two equally likely names are no answer
- Typos
- What is left alone
- Your own names are not typos
- A git alias in the repository
- Old typos are not suggested
- It can be turned off
- A correction that was turned down stays away

#### Files and programs

`tests/filesystem.rs`

- Prefixes and folders
- Folders only after cd
- Hidden files only when asked for
- Quoting is kept
- Paths
- Home
- A value after an equals sign
- A leading dash is not taken for an option
- Names that could move the cursor are left out
- A name that is not text is left out
- A file you may not read
- Links sizes and special files
- A folder is read again only when it changed
- Nothing from a folder that is not there
- Folders too large to read whole and many of them
- Programs are found and changes are noticed

#### History and secrets

`tests/history.rs`

- Fish history
- Zsh history
- Bash history
- History files
- Secrets are recognised
- Ordinary commands are kept
- Other things that are not stored
- Messages are cut before storing
- Only the last command of a line is completed
- Counts folders and sequences
- The most used and the newest are both offered
- The index keeps its size
- The database gives back what it was given
- An older database is brought up to date
- Clearing leaves nothing in the file
- Nothing is half saved

#### Other sources

`tests/sources.rs`

- Choices
- A used option is not offered again
- Branches are read without running git
- Git remotes and worktrees
- A repository with very many branches
- Npm make and python
- Services and users
- Packages
- Without apt there are no packages
- Ssh hosts without any other setting
- The distribution and the shells
- Words given before to an unknown command
- Lines without a command
- Programs builtins and aliases
- Only plain words are handed to the shells
- Shells that fail or take too long
- A question nobody waits for any more is stopped
- What the shells say
- Bash is asked when there is no fish

#### Protocol

`tests/protocol.rs`

- Bad messages are refused
- Percent encoding and unknown fields
- Cursors count characters outside
- Only this user can reach anything
- Another user is refused
- An unsafe folder is refused
- The daemon survives bad input
- Answers carry the id and old requests are dropped
- A plain answer
- Many shells at once
- A second daemon does not start
- It starts again after a crash
- A damaged database is put aside
- Learning privacy and clearing

#### Daemon

`tests/daemon.rs`

- Reloading refreshing and forgetting
- A signal reads the settings again
- A typo only goes to shells that can replace the line
- A failed typo is not learned
- A slow answer is not waited for
- A question that takes too long gets an empty answer
- Closed shells are noticed and an idle daemon leaves
- Files of closed shells are cleaned up at the start
- A disk that is full
- A disk that hangs
- History that is not imported
- Choices are not kept in private
- History that cannot be read
- Import takes only what is new
- Many dismissals do not pile up
- A shell that does not read its answers is dropped
- A daemon waits for one that is stopping
- A database of a newer version is left alone
- A database without its tables
- Nonsense in the mailfolderis skipped
- An answer by mail
- A folder that cannot be watched
- Names of mail
- Answering bash
- Waking a program that is not fish
- Who is on the other side
- Why there is no answer
- Connecting never waits
- A folder somebody else made

#### Commands

`tests/commands.rs`

- Help and mistakes
- Closing its output and interrupting it
- Setup asks for each shell
- No answer means no
- Setup says what is in the way
- Setup twice and back
- Setup offers ble sh for bash
- Ble sh without questions
- Removing gives back the same file
- A link stays a link and a quote is no problem
- What each shell can do
- Start stop and restart
- Start uses systemd
- A daemon that does not start or stop
- A new version that does not start
- Status reload refresh and import
- Privacy
- Clear
- Explain
- Uninstall from the home folder
- Uninstall a package with everything
- A good report
- The last line of the report
- Nothing is installed
- What can be wrong with the daemon
- What systemd says
- What can be wrong with a shell
- What it says about the terminal
- What it says about settings and data
- The environment
- An idle daemon started by hand

#### The list

`tests/popup.rs`

- Moving by pages and by wheel
- The part of the list that is shown
- Clicks that hit nothing
- Keys it does not know close it
- Backspace at the start of the line
- Editing in the middle of a line
- A letter that arrives in two parts
- Letters of every size
- An answer of the terminal that makes no sense
- Typing until nothing fits
- A line that reaches the edge is left to the shell
- Nothing to offer and no daemon
- An old answer is skipped
- The only match is taken even if the daemon left
- The choice is reported
- Later rows go below
- A daemon that leaves while it is open
- Terminals it cannot draw in
- A small terminal with few colours
- The prompt that bash took away
- Being closed with its terminal
- A folder that was deleted and a line that is not text
- Which rows are visible
- A terminal without any room
- Long wide and combining text
- Without a window the terminal draws
- The terminal takes over when the window fails
- Pointing and clicking in the window

#### The window

`tests/window.rs`

- The window program without a display
- A window program that is missing
- Only one window program runs
- Where it opens and what the mouse does
- From the keyboard to the window

#### Real shells

`tests/shells.rs`

- Ghost text follows the typing (fish, zsh)
- Accepting all or one word (fish, zsh)
- Accepting word by word leaves a clean line (fish, zsh)
- Escape dismisses until the shell closes (fish, zsh)
- A late wake up does not bring back a dismissed suggestion
- Nothing is shown with the cursor inside the line (fish, zsh)
- Running a line leaves the ghost behind (fish, zsh)
- A line as wide as the terminal (fish, zsh)
- New commands are learned at once (fish, zsh)
- A typo is shown put right (fish, zsh)
- Tab puts a typo right (fish, zsh, bash)
- Choosing from the popup (fish, zsh, bash)
- Typing narrows the popup (fish, zsh, bash)
- Escape puts everything back (fish, zsh, bash)
- The popup makes room at the bottom (fish, zsh, bash)
- Mouse (fish, zsh, bash)
- A single match is filled in (fish, zsh, bash)
- Completing inside a line with wide characters (fish, zsh, bash)
- A command xorez hint does not know (fish, zsh, bash)
- The shell goes on without the daemon (fish, zsh, bash)
- Suggestions come back with the daemon (fish, zsh)
- A daemon that hangs does not hold up typing (fish, zsh, bash)
- The shell starts after xorez hint was deleted (fish, zsh, bash)
- Closing the terminal leaves nothing running (fish, zsh, bash)
- Interrupting and suspending (fish, zsh, bash)
- Interrupting right after a key (fish, zsh, bash)
- Vim gets every key (fish, zsh, bash)
- Nano gets every key (fish, zsh, bash)
- A program that reads a line (fish, zsh, bash)
- The history of the shell is not changed by suggestions (fish, zsh, bash)
- Nothing offered is ever run (fish, zsh, bash)
- Rapid typing and moving (fish, zsh, bash)
- Turning it off in one shell (fish, zsh, bash)
- Fish keys and vi mode
- Fish right prompt several lines and private mode
- Fish 3 keeps its own suggestions
- Zsh plugins
- Zsh vi mode
- Bash prompt command and status
- Bash with the included blesh
- Bash with the included blesh in vi mode
- Bash with a blesh of your own
- The daemon carries on as the new version after an update

#### The old name

`tests/migrate.rs`

- What was kept under the old name is carried over
- Newer files are not overwritten

#### Speed

`tests/speed.rs`

- A large history
- A large folder and many programs
- A known command
- A tab from start to end

#### Documentation

`tests/project.rs`

- Every picture and file link exists
- Every link inside a page has its heading
- The changelog starts with this version
- The website details point at real files
- Every download is a file that is released
- Every command is in the readme
- Every setting is in the readme
- The list of tests is up to date

</details>

<!-- end generated -->

## What the tests replace

The shell tests use real shells and a real daemon, in the terminal engine of Alacritty.
The window is tested on a virtual X11 screen with a real xterm, keys and mouse. These parts
have a stand-in, because a test machine does not have them or should not be
changed:

- systemd for the user
- the list of packages, and the services of the system
- a full or failing disk
- a terminal that does not say where its cursor is

Another version of fish is tested by putting it first in `PATH`. Full coverage needs fish 4:
some of the code is only for that version.

## How this page stays true

A test compares the list above with the tests and fails if it is out of date. This
writes it again:

```bash
UPDATE=1 cargo test the_list_of_tests
```
