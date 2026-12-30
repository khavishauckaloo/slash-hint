# Slash Hint for zsh.
#
# zsh can open the daemon's socket itself and be told when an answer arrives, so
# nothing is started while you type and nothing is waited for. Suggestions are
# shown with POSTDISPLAY, which zsh draws after the line and never runs.

[[ -o interactive && -z ${_slash_hint_loaded-} ]] || return 0
zmodload zsh/net/socket 2>/dev/null || return 0
autoload -Uz add-zle-hook-widget add-zsh-hook || return 0

typeset -g _slash_hint_loaded=1 _slash_hint_fd= _slash_hint_ghost= _slash_hint_fix= _slash_hint_for= _slash_hint_command=
typeset -g _slash_hint_cwd= _slash_hint_dir=/tmp/slash-hint-$UID
typeset -gi _slash_hint_id=0 _slash_hint_open=0
typeset -g _slash_hint_run=${${(%):-%x}:A:h:h:h}/bin/slash-hint
typeset -gA _slash_hint_before
[[ -d ${XDG_RUNTIME_DIR-} ]] && _slash_hint_dir=$XDG_RUNTIME_DIR/slash-hint

# --- the connection ---

# Sets REPLY to text in JSON form. Fails on control characters, which no command
# line worth completing has.
_slash_hint_json() {
    emulate -L zsh
    REPLY=${${1//\\/\\\\}//\"/\\\"}
    REPLY=${${REPLY//$'\n'/\\n}//$'\t'/\\t}
    [[ $REPLY != *[[:cntrl:]]* ]]
}

_slash_hint_connect() {
    emulate -L zsh
    [[ -n $_slash_hint_fd ]] && return 0
    [[ -S $_slash_hint_dir/daemon.sock && -O $_slash_hint_dir ]] || return 1
    local REPLY
    zsocket $_slash_hint_dir/daemon.sock 2>/dev/null || return 1
    _slash_hint_fd=$REPLY _slash_hint_open=0
    zle -F -w $_slash_hint_fd _slash_hint_answer
    local path_ names
    _slash_hint_json "$PATH" && path_=$REPLY
    _slash_hint_json "${(kj: :)aliases} ${(j: :)${(@k)functions:#_*}}" && names=$REPLY
    _slash_hint_send '"type":"hello","path":"'$path_'","names":"'$names'"'
}

_slash_hint_disconnect() {
    emulate -L zsh
    [[ -n $_slash_hint_fd ]] || return 0
    zle -F $_slash_hint_fd 2>/dev/null
    exec {_slash_hint_fd}>&- 2>/dev/null
    _slash_hint_fd=
}

_slash_hint_send() {
    emulate -L zsh
    setopt local_options no_monitor
    [[ -n $_slash_hint_fd ]] || return 1
    # A daemon that stopped answering must not fill the socket and block the shell.
    (( _slash_hint_open > 40 )) && { _slash_hint_disconnect; return 1 }
    { print -r -u $_slash_hint_fd -- '{"v":1,"shell":"zsh","session":'$$','$1'}' } 2>/dev/null \
        || { _slash_hint_disconnect; return 1 }
}

# --- inline suggestions ---

_slash_hint_paint() {
    emulate -L zsh
    region_highlight=(${region_highlight:#*memo=slash-hint})
    POSTDISPLAY=$_slash_hint_ghost
    [[ -n $_slash_hint_ghost ]] &&
        region_highlight+=("$#BUFFER $(( $#BUFFER + $#POSTDISPLAY )) fg=#808080 memo=slash-hint")
    return 0
}

# Ctrl+C that arrives while a function of ours runs would only end the function.
# Remember it, and do what it was meant for right after.
_slash_hint_whole() {
    emulate -L zsh
    local -i interrupted=0
    trap 'interrupted=1' INT
    "$@"
    (( interrupted )) && zle send-break
    return 0
}

# Runs before every redraw of the line, whatever key or plugin caused it.
_slash_hint_redraw() { _slash_hint_whole _slash_hint_update }
_slash_hint_answer() { _slash_hint_whole _slash_hint_receive "$@" }

_slash_hint_update() {
    emulate -L zsh
    # Without a daemon this place on the screen belongs to other plugins.
    [[ -n $_slash_hint_fd ]] || return 0
    if [[ $CURSOR -ne $#BUFFER || -z $BUFFER || $CONTEXT != start ]]; then
        [[ -n $_slash_hint_ghost ]] && { _slash_hint_ghost= ; _slash_hint_paint }
        _slash_hint_for=
        return 0
    fi
    [[ $BUFFER == "$_slash_hint_for" ]] && { _slash_hint_paint; return 0 }
    if [[ -n $_slash_hint_ghost && -z $_slash_hint_fix && $_slash_hint_for$_slash_hint_ghost == "$BUFFER"?* ]]; then
        _slash_hint_ghost=${${:-$_slash_hint_for$_slash_hint_ghost}#"$BUFFER"}
    else
        _slash_hint_ghost= _slash_hint_fix=
    fi
    _slash_hint_for=$BUFFER
    _slash_hint_paint
    local REPLY line
    _slash_hint_json "$BUFFER" || return 0
    line=$REPLY
    _slash_hint_json "$PWD" || return 0
    (( ++_slash_hint_id, ++_slash_hint_open ))
    _slash_hint_send '"type":"suggest","fixes":true,"reply":"plain","request_id":"'$_slash_hint_id'","cursor":'$CURSOR',"buffer":"'$line'","cwd":"'$REPLY'"'
    return 0
}

_slash_hint_receive() {
    emulate -L zsh
    local line
    if ! IFS= read -r -t 0.05 -u $1 line; then
        _slash_hint_disconnect
        _slash_hint_ghost=
        _slash_hint_paint
        zle -R
        return 0
    fi
    _slash_hint_open=0
    # Answers to other messages, and to an older line, are ignored.
    [[ $line == $_slash_hint_id$'\t'* && $BUFFER == "$_slash_hint_for" && $CURSOR -eq $#BUFFER ]] || return 0
    line=${line#*$'\t'}
    # A third field is the whole line put right, for a typo.
    _slash_hint_fix=
    [[ $line == *$'\t'* ]] && { _slash_hint_fix=${line#*$'\t'}; line="  → $_slash_hint_fix" }
    [[ $line == "$_slash_hint_ghost" ]] && return 0
    _slash_hint_ghost=$line
    _slash_hint_paint
    zle -R
}

_slash_hint_verdict() {
    emulate -L zsh
    local REPLY
    _slash_hint_json "$2" && _slash_hint_send '"type":"feedback","accepted":'$1',"text":"'$REPLY'"'
}

# The key's own widget, for when there is nothing to accept.
_slash_hint_original() {
    local name=${_slash_hint_before[$KEYMAP:$KEYS]:-${_slash_hint_before[main:$KEYS]:-$1}}
    zle $name -w 2>/dev/null || zle $name
}

_slash_hint_right() {
    if [[ -n $_slash_hint_ghost && $CURSOR -eq $#BUFFER ]]; then
        local whole=${_slash_hint_fix:-$BUFFER$_slash_hint_ghost}
        _slash_hint_ghost= _slash_hint_fix= POSTDISPLAY=
        BUFFER=$whole CURSOR=$#whole
        _slash_hint_verdict true "$whole"
    else
        _slash_hint_original forward-char
    fi
}

_slash_hint_word() {
    [[ -n $_slash_hint_fix ]] && { _slash_hint_right; return }
    if [[ -n $_slash_hint_ghost && $CURSOR -eq $#BUFFER ]]; then
        setopt local_options extended_glob
        local part=${(M)_slash_hint_ghost##[[:space:]]#([^[:space:]/]##(/|)|/)( |)}
        BUFFER+=${part:-$_slash_hint_ghost}
        CURSOR=$#BUFFER
    else
        _slash_hint_original forward-word
    fi
}

_slash_hint_escape() {
    if [[ -n $_slash_hint_ghost ]]; then
        _slash_hint_verdict false "${_slash_hint_fix:-$BUFFER$_slash_hint_ghost}"
        _slash_hint_ghost= _slash_hint_fix=
        _slash_hint_paint
    fi
    # In vi mode Escape still leaves insert mode.
    [[ -n ${_slash_hint_before[$KEYMAP:$KEYS]-} ]] && zle ${_slash_hint_before[$KEYMAP:$KEYS]}
    return 0
}

# --- the popup ---

_slash_hint_tab() {
    if [[ ! -S $_slash_hint_dir/daemon.sock || ! -x $_slash_hint_run || $CONTEXT != start ]]; then
        _slash_hint_original expand-or-complete
        return
    fi
    _slash_hint_ghost=
    _slash_hint_paint
    zle -R
    local out code
    out=$($_slash_hint_run popup --shell zsh --session $$ --cursor $CURSOR -- "$BUFFER" 2>/dev/null)
    code=$?
    case $code in
        0) BUFFER=${out#*$'\n'} CURSOR=${out%%$'\n'*} _slash_hint_for= ;;
        1) _slash_hint_for= ;;
        *) _slash_hint_original expand-or-complete ;;
    esac
}

# --- learning ---

_slash_hint_preexec() { _slash_hint_command=$1 _slash_hint_cwd=$PWD }

_slash_hint_precmd() {
    local -i code=$?
    _slash_hint_ghost= _slash_hint_fix= _slash_hint_for=
    # Reconnect after the daemon was restarted.
    _slash_hint_connect
    # zsh-autosuggestions draws in the same place, so only one can be on.
    if [[ -n $_slash_hint_fd ]] && (( ${+functions[_zsh_autosuggest_disable]} )); then
        typeset -g _ZSH_AUTOSUGGEST_DISABLED=1 _slash_hint_quiet=1
    elif [[ -n ${_slash_hint_quiet-} ]]; then
        unset _ZSH_AUTOSUGGEST_DISABLED _slash_hint_quiet
    fi
    if [[ -n $_slash_hint_command ]]; then
        local REPLY text=$_slash_hint_command
        _slash_hint_command=
        if _slash_hint_json "$text"; then
            text=$REPLY
            _slash_hint_json "$_slash_hint_cwd" &&
                _slash_hint_send '"type":"ran","command":"'$text'","cwd":"'$REPLY'","status":'$code
        fi
    fi
    return 0
}

_slash_hint_finish() {
    # Take the suggestion off the screen before the command runs.
    [[ -n $POSTDISPLAY && -n $_slash_hint_ghost ]] && { _slash_hint_ghost= ; _slash_hint_paint }
    _slash_hint_for=
    return 0
}

# --- keys ---

_slash_hint_bind() {
    emulate -L zsh
    local widget=$1 map key was
    # "main" is another name for one of the other two, usually "emacs".
    local same=${${(z)$(bindkey -lL main)}[3]}
    shift
    zle -N $widget
    for map in emacs viins main; do
        for key in $@; do
            [[ -n $key ]] || continue
            was=${${(z)$(bindkey -M $map -- $key 2>/dev/null)}[-1]}
            if [[ $was == $widget ]]; then
                [[ $map == main ]] && _slash_hint_before[main:$key]=${_slash_hint_before[$same:$key]-}
                continue
            fi
            [[ $was == undefined-key ]] && was=
            _slash_hint_before[$map:$key]=$was
            bindkey -M $map -- $key $widget
        done
    done
}

_slash_hint_first() {
    emulate -L zsh
    add-zsh-hook -d precmd _slash_hint_first
    zmodload zsh/terminfo 2>/dev/null
    # As real characters, not "^[", because that is what $KEYS has later.
    _slash_hint_bind _slash_hint_right $'\e[C' $'\eOC' $'\C-f' $'\C-e' "${terminfo[kcuf1]-}"
    _slash_hint_bind _slash_hint_word $'\e[1;5C' $'\e[5C' $'\ef'
    _slash_hint_bind _slash_hint_escape $'\e'
    _slash_hint_bind _slash_hint_tab $'\t'
}

slash_hint_off() {
    emulate -L zsh
    local entry was
    for entry was in ${(kv)_slash_hint_before}; do
        if [[ -n $was ]]; then bindkey -M ${entry%%:*} -- ${entry#*:} $was
        else bindkey -M ${entry%%:*} -r -- ${entry#*:}; fi
    done
    add-zle-hook-widget -d line-pre-redraw _slash_hint_redraw
    add-zle-hook-widget -d line-finish _slash_hint_finish
    add-zsh-hook -d precmd _slash_hint_precmd
    add-zsh-hook -d preexec _slash_hint_preexec
    [[ -n ${_slash_hint_quiet-} ]] && unset _ZSH_AUTOSUGGEST_DISABLED _slash_hint_quiet
    _slash_hint_disconnect
    unset _slash_hint_loaded
    unfunction -m '_slash_hint_*' slash_hint_off
}

zle -N _slash_hint_answer
zle -N _slash_hint_redraw
zle -N _slash_hint_finish
add-zle-hook-widget line-pre-redraw _slash_hint_redraw
add-zle-hook-widget line-finish _slash_hint_finish
add-zsh-hook precmd _slash_hint_precmd
add-zsh-hook preexec _slash_hint_preexec
# Keys are set at the first prompt, after every plugin has set its own.
add-zsh-hook precmd _slash_hint_first
