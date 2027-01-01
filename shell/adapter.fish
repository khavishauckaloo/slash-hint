# Xorez Hint for fish.
#
# fish 4 can run code after an editing key, so every key that changes the line
# also tells Xorez Hint. The daemon wakes fish with SIGURG when it has an answer, and
# the suggestion is drawn by fish itself, so it can never land in the wrong place.
# Nothing here waits for the daemon. Without it, the keys work as they always did.

status is-interactive; or return
set -q __xorez_hint_loaded; and return
set -g __xorez_hint_loaded 1

if set -q XDG_RUNTIME_DIR; and test -d "$XDG_RUNTIME_DIR"
    set -g __xorez_hint_dir $XDG_RUNTIME_DIR/xorez-hint
else
    set -g __xorez_hint_dir /tmp/xorez-hint-(id -u)
end
set -g __xorez_hint_box $__xorez_hint_dir/sessions/$fish_pid
set -g __xorez_hint_run (path resolve (status dirname)/../../bin/xorez-hint)
set -g __xorez_hint_id 0
set -g __xorez_hint_ghost ''
set -g __xorez_hint_for ''
set -g __xorez_hint_fix ''        # the whole line put right, when there is a typo in it
set -g __xorez_hint_editing 0
set -g __xorez_hint_inline 0
set -g __xorez_hint_keys

if contains -- "$COLORTERM" truecolor 24bit
    set -g __xorez_hint_ink '\e[38;2;128;128;128m'
else
    set -g __xorez_hint_ink '\e[38;5;244m'
end

# --- telling the daemon ---

function __xorez_hint_ready
    test -d $__xorez_hint_dir/sessions -a -O $__xorez_hint_dir/sessions
end

function __xorez_hint_hello --on-variable PATH
    __xorez_hint_ready; or return
    set -l names (functions -n | string match -v '*,*'; abbr --list 2>/dev/null)
    printf '{"v":1,"type":"hello","shell":"fish","encoding":"percent","path":"%s","names":"%s"}\n' \
        (string escape --style=url -- (string join : -- $PATH)) \
        (string escape --style=url -- (string join ' ' -- $names)) >$__xorez_hint_box.hello 2>/dev/null
end

function __xorez_hint_ran --on-event fish_preexec
    set -g __xorez_hint_editing 0
    set -g __xorez_hint_ghost ''
    set -g __xorez_hint_cwd $PWD
end

function __xorez_hint_done --on-event fish_postexec
    set -l code $status
    set -q fish_private_mode; and test -n "$fish_private_mode"; and return
    test -n "$argv[1]"; and __xorez_hint_ready; or return
    printf '{"v":1,"type":"ran","shell":"fish","encoding":"percent","command":"%s","cwd":"%s","status":%d}\n' \
        (string escape --style=url -- "$argv[1]") (string escape --style=url -- $__xorez_hint_cwd) \
        $code >>$__xorez_hint_box.log 2>/dev/null
end

function __xorez_hint_verdict -a accepted text
    __xorez_hint_ready; or return
    printf '{"v":1,"type":"feedback","shell":"fish","encoding":"percent","text":"%s","accepted":%s}\n' \
        (string escape --style=url -- $text) $accepted >>$__xorez_hint_box.log 2>/dev/null
end

function __xorez_hint_bye --on-event fish_exit
    command rm -f $__xorez_hint_box.hello $__xorez_hint_box.req $__xorez_hint_box.log $__xorez_hint_box.reply
end

# --- inline suggestions ---

function __xorez_hint_clear
    test -n "$__xorez_hint_ghost"; or return
    # Only the cells that were drawn, so that a right prompt survives.
    printf '\e[%dX' (string length --visible -- $__xorez_hint_ghost)
    set -g __xorez_hint_ghost ''
    set -g __xorez_hint_fix ''
end

function __xorez_hint_draw -a text
    # Save the cursor, stop at the edge of the screen instead of wrapping, restore.
    printf '\e7\e[?7l'$__xorez_hint_ink'%s\e[0m\e[?7h\e8' $text
    set -g __xorez_hint_ghost $text
end

# fish can run __xorez_hint_answer in the middle of any function. With a new number
# first, an answer to the line as it was cannot be taken for one to the line as it is.
function __xorez_hint_forget
    set -g __xorez_hint_id (math $__xorez_hint_id + 1)
end

function __xorez_hint_changed
    test $__xorez_hint_inline = 1; or return
    __xorez_hint_forget
    set -l line (commandline -b)
    if test (count $line) -ne 1 -o -z "$line"
        __xorez_hint_clear
        set -g __xorez_hint_for ''
        return
    end
    set -l at (commandline -C)
    if test $at -ne (string length -- $line); or commandline --paging-mode; or commandline --search-mode
        __xorez_hint_clear
        set -g __xorez_hint_for ''
        return
    end
    test "$line" = "$__xorez_hint_for"; and test -n "$__xorez_hint_ghost"; and return
    if test -n "$__xorez_hint_ghost"
        # Typing what was suggested leaves the rest where it belongs.
        set -l left (string sub -s (math $at - (string length -- $__xorez_hint_for) + 1) -- $__xorez_hint_ghost 2>/dev/null)
        if test -n "$left" -a -z "$__xorez_hint_fix"; and test "$line$left" = "$__xorez_hint_for$__xorez_hint_ghost"
            __xorez_hint_clear
            set -g __xorez_hint_for $line
            __xorez_hint_draw $left
        else
            __xorez_hint_clear
        end
    end
    set -g __xorez_hint_for $line
    __xorez_hint_ready; or return
    printf '{"v":1,"type":"suggest","fixes":true,"shell":"fish","encoding":"percent","request_id":"%d","cursor":%d,"buffer":"%s","cwd":"%s"}\n' \
        $__xorez_hint_id $at (string escape --style=url -- $line) (string escape --style=url -- $PWD) \
        >$__xorez_hint_box.req 2>/dev/null
end

function __xorez_hint_answer --on-signal URG
    test $__xorez_hint_editing = 1 -a -r $__xorez_hint_box.reply; or return
    read -l -d \t id text fix <$__xorez_hint_box.reply
    test -n "$fix"; and set text "  → $fix"
    # An answer to an older line is of no use.
    test "$id" = $__xorez_hint_id; or return
    test "$(commandline -b)" = "$__xorez_hint_for"; or return
    test (commandline -C) -eq (string length -- "$__xorez_hint_for"); or return
    test "$text" = "$__xorez_hint_ghost"; and return
    __xorez_hint_clear
    test -n "$text"; and __xorez_hint_draw $text
    set -g __xorez_hint_fix "$fix"
end

# fish drops Ctrl+C when it arrives while a function of ours runs, so do its work.
function __xorez_hint_interrupted --on-signal INT
    test $__xorez_hint_editing = 1 -a $__xorez_hint_inline = 1; or return
    __xorez_hint_clear
    commandline -f cancel-commandline
end

# Take the suggestion, or its next word. Fails when there is none to take, and
# the key then does what it did before. The next suggestion is asked for by a
# command of its own after this one: the answer can be so quick that fish would
# draw the accepted text over it.
function __xorez_hint_take -a part
    __xorez_hint_forget
    test -n "$__xorez_hint_ghost"; or return 1
    test "$(commandline -b)" = "$__xorez_hint_for"; or return 1
    test (commandline -C) -eq (string length -- "$__xorez_hint_for"); or return 1
    if test -n "$__xorez_hint_fix"
        set -l line $__xorez_hint_fix
        __xorez_hint_clear
        commandline -r -- $line
        commandline -C (string length -- $line)
        __xorez_hint_verdict true $line
        return 0
    end
    set -l text $__xorez_hint_ghost
    set -l whole $__xorez_hint_for$text
    if test "$part" = word
        set text (string match -r '^\s*(?:[^\s/]+/?|/)\s?' -- $text)
    end
    __xorez_hint_clear
    commandline -i -- $text
    test "$(commandline -b)" = "$whole"; and __xorez_hint_verdict true $whole
    return 0
end

function __xorez_hint_dismiss
    __xorez_hint_forget
    test -n "$__xorez_hint_ghost"; or return 1
    if test -n "$__xorez_hint_fix"
        __xorez_hint_verdict false $__xorez_hint_fix
    else
        __xorez_hint_verdict false $__xorez_hint_for$__xorez_hint_ghost
    end
    __xorez_hint_clear
end

# --- the popup ---

function __xorez_hint_tab
    if commandline --paging-mode; or not test -S $__xorez_hint_dir/daemon.sock -a -x $__xorez_hint_run
        commandline -f complete
        return
    end
    set -l line "$(commandline -b)"
    __xorez_hint_clear
    test $__xorez_hint_inline = 1; or printf '\e[K'     # what fish itself suggested
    set -g __xorez_hint_for ''
    set -l out ($__xorez_hint_run popup --shell fish --session $fish_pid --cursor (commandline -C) -- "$line")
    switch $status
        case 0
            commandline -r -- (string join \n -- $out[2..])
            commandline -C -- $out[1]
            commandline -f repaint
        case 1
            commandline -f repaint
        case '*'
            commandline -f complete
    end
end

# --- keys ---

function __xorez_hint_bind_all
    __xorez_hint_unbind
    set -l taken (bind --user 2>/dev/null | string replace -rf '^bind ((?:-M \S+ )?(?:-m \S+ )?(?:\'\'|\S+)) .*$' '$1')
    # Every key of fish itself that edits the line or moves the cursor. Keys you
    # set yourself are left alone.
    for row in (bind --preset 2>/dev/null)
        set -l part (string match -rg '^bind --preset ((?:-M \S+ )?(?:-m \S+ )?)(\'\'|\S+) (.+)$' -- $row)
        test (count $part) -eq 3; or continue
        set -l where $part[1]
        set -l key $part[2]
        set -l does $part[3]
        contains -- "$where$key" $taken; and continue
        # fish lists its paste key in a form that it cannot read back itself, and
        # one unreadable line would undo all the others.
        string match -q '*\\u*' -- $key; and continue
        switch $does
            case complete
                echo "bind $where$key __xorez_hint_tab __xorez_hint_changed"
            case execute 'execute *'
                test $__xorez_hint_inline = 1; or continue
                echo "bind $where$key __xorez_hint_clear $does"
            case 'self-insert*'
                test $__xorez_hint_inline = 1; or continue
                echo "bind $where$key $does __xorez_hint_changed"
            case forward-char end-of-line
                test $__xorez_hint_inline = 1; or continue
                echo "bind $where$key '__xorez_hint_take; or begin; __xorez_hint_clear; commandline -f $does; end' __xorez_hint_changed"
            case forward-word forward-bigword forward-token nextd-or-forward-word nextd-or-forward-token
                test $__xorez_hint_inline = 1; or continue
                echo "bind $where$key '__xorez_hint_take word; or begin; __xorez_hint_clear; commandline -f $does; end' __xorez_hint_changed"
            case cancel 'cancel *'
                test $__xorez_hint_inline = 1; or continue
                if test "$key" = escape -a -z "$where"
                    echo "bind $key '__xorez_hint_dismiss; or commandline -f $does'"
                else
                    echo "bind $where$key __xorez_hint_clear $does"
                end
            case '*'
                test $__xorez_hint_inline = 1; or continue
                echo "bind $where$key __xorez_hint_clear $does __xorez_hint_changed"
        end
        set -ga __xorez_hint_keys "$where$key"
    end | source
end

function __xorez_hint_unbind
    for key in $__xorez_hint_keys
        echo "bind --erase --user $key"
    end | source 2>/dev/null
    set -g __xorez_hint_keys
end

function __xorez_hint_prompt --on-event fish_prompt
    if not set -q __xorez_hint_bound
        # The first prompt: your own settings have been read by now.
        set -g __xorez_hint_bound 1
        if test (string split . -- $version)[1] -ge 4
            set -g __xorez_hint_inline 1
            set -g __xorez_hint_native (set -q fish_autosuggestion_enabled; and echo $fish_autosuggestion_enabled; or echo 1)
        end
        __xorez_hint_hello
    end
    # "fish_vi_key_bindings" and the like replace fish's keys; ours follow.
    set -l keys (bind --preset | count)
    if test "$keys" != "$__xorez_hint_preset"
        set -g __xorez_hint_preset $keys
        __xorez_hint_bind_all
    end
    set -g __xorez_hint_editing 1
    set -g __xorez_hint_for ''
    set -g __xorez_hint_ghost ''
    if test $__xorez_hint_inline = 1
        # One suggestion at a time: Xorez Hint's while it runs, fish's own otherwise.
        if test -S $__xorez_hint_dir/daemon.sock
            set -g fish_autosuggestion_enabled 0
            test -e $__xorez_hint_box.hello; or __xorez_hint_hello
        else
            set -g fish_autosuggestion_enabled $__xorez_hint_native
        end
    end
end

function xorez_hint_off --description 'Turn Xorez Hint off in this shell'
    __xorez_hint_clear
    __xorez_hint_unbind
    set -q __xorez_hint_native; and set -g fish_autosuggestion_enabled $__xorez_hint_native
    set -e __xorez_hint_bound __xorez_hint_preset
    __xorez_hint_bye
    for name in (functions -a -n | string match '__xorez_hint_*')
        functions --erase $name
    end
    set -e __xorez_hint_loaded
    functions --erase xorez_hint_off
end
