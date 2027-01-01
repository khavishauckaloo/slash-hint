# Xorez Hint for bash.
#
# Readline cannot show text after the cursor, so plain bash gets the popup and
# learning. ble.sh (https://github.com/akinomyoga/ble.sh) can, and with it Xorez Hint is
# added to its suggestions. A copy comes with Xorez Hint, and is loaded here when this
# file is read as "source adapter.bash blesh" and there is no other one.

[[ $- == *i* && -z ${_xorez_hint_loaded-} ]] || return 0
((BASH_VERSINFO[0] * 100 + BASH_VERSINFO[1] >= 404)) || return 0
_xorez_hint_loaded=1

_xorez_hint_dir=/tmp/xorez-hint-$UID
[[ -d ${XDG_RUNTIME_DIR-} ]] && _xorez_hint_dir=$XDG_RUNTIME_DIR/xorez-hint
_xorez_hint_box=$_xorez_hint_dir/sessions/$$
_xorez_hint_run=$(cd -- "${BASH_SOURCE[0]%/*}/../.." && pwd)/bin/xorez-hint
_xorez_hint_last=$(HISTTIMEFORMAT='' builtin history 1)
_xorez_hint_cwd=$PWD
_xorez_hint_again=
if [[ ${1-} == blesh && -z ${BLE_VERSION-} && -r ${BASH_SOURCE[0]%/*}/blesh/ble.sh ]]; then
    # It does not start without this folder, which a new account does not have.
    _xorez_hint_cache=${XDG_CACHE_HOME:-$HOME/.cache}
    [[ -d $_xorez_hint_cache ]] || mkdir -p -m 700 -- "$_xorez_hint_cache"
    unset _xorez_hint_cache
    source -- "${BASH_SOURCE[0]%/*}/blesh/ble.sh" --attach=prompt && _xorez_hint_blesh=1
    # Only the grey text was asked for. In ~/.blerc everything can be set as you like.
    if [[ -n ${_xorez_hint_blesh-} && ! -e ~/.blerc &&
        ! -e ${XDG_CONFIG_HOME:-$HOME/.config}/blesh/init.sh ]]; then
        bleopt highlight_syntax= highlight_filename= highlight_variable= \
            exec_errexit_mark= exec_elapsed_mark= exec_exit_mark= prompt_eol_mark=
        # Enter runs several pasted lines too, and goes on to a new line only when a
        # command is not finished. ble.sh would want Ctrl+J for the first. An Enter typed
        # while a command still runs arrives as Ctrl+J, so that is the same.
        _xorez_hint_enter() {
            local key
            for key in RET C-m C-j; do ble-bind -m "$1" -f "$key" 'accept-line syntax'; done
        }
        blehook/eval-after-load keymap_emacs \
            'bleopt keymap_emacs_mode_string_multiline=; _xorez_hint_enter emacs'
        blehook/eval-after-load keymap_vi 'bleopt keymap_vi_mode_show=; _xorez_hint_enter vi_imap'
    fi
fi
_xorez_hint_unit=bytes         # what Readline counts the cursor in; ble.sh counts characters
[[ -n ${BLE_VERSION-} ]] && _xorez_hint_unit=characters

_xorez_hint_ready() { [[ -d $_xorez_hint_dir/sessions && -O $_xorez_hint_dir/sessions ]]; }

# Sets REPLY to text in JSON form; fails on control characters.
_xorez_hint_json() {
    REPLY=${1//\\/\\\\}
    REPLY=${REPLY//\"/\\\"}
    REPLY=${REPLY//$'\t'/\\t}
    REPLY=${REPLY//$'\n'/\\n}
    [[ $REPLY != *[[:cntrl:]]* ]]
}

_xorez_hint_hello() {
    _xorez_hint_ready || return 0
    local path
    _xorez_hint_json "$PATH" && path=$REPLY || return 0
    _xorez_hint_json "$(compgen -A alias -A function | grep -v '^_' | tr '\n' ' ')" || REPLY=
    printf '{"v":1,"type":"hello","shell":"bash","path":"%s","names":"%s"}\n' \
        "$path" "$REPLY" 2>/dev/null >"$_xorez_hint_box.hello"
}

# Runs before every prompt: what was the last command, and did it work?
_xorez_hint_prompt() {
    local code=$? entry text folder=$_xorez_hint_cwd REPLY
    _xorez_hint_cwd=$PWD
    entry=$(HISTTIMEFORMAT='' builtin history 1)
    if [[ $entry != "$_xorez_hint_last" ]]; then
        _xorez_hint_last=$entry
        if _xorez_hint_ready && [[ $entry =~ ^\ *[0-9]+\*?\ \ (.*)$ ]] && _xorez_hint_json "${BASH_REMATCH[1]}"; then
            text=$REPLY
            [[ -e $_xorez_hint_box.hello ]] || _xorez_hint_hello
            _xorez_hint_json "$folder" &&
                printf '{"v":1,"type":"ran","shell":"bash","command":"%s","cwd":"%s","status":%d}\n' \
                    "$text" "$REPLY" "$code" 2>/dev/null >>"$_xorez_hint_box.log"
        fi
    fi
    return $code
}

# Tab is two keys in one: the first shows the popup, the second is Readline's own
# completion, switched on only when the popup had nothing to offer.
_xorez_hint_tab() {
    local out code
    [[ -n ${BLE_VERSION-} ]] || bind '"\C-x\C-_2": ""'
    # Readline has taken the prompt off the screen by now, so the popup shows it.
    if [[ -S $_xorez_hint_dir/daemon.sock && -x $_xorez_hint_run ]]; then
        out=$("$_xorez_hint_run" popup --shell bash --unit "$_xorez_hint_unit" --session $$ \
            --prompt "${PS1@P}" --cursor "$READLINE_POINT" -- "$READLINE_LINE" 2>/dev/null)
        code=$?
        case $code in
            0)  READLINE_LINE=${out#*$'\n'} READLINE_POINT=${out%%$'\n'*}
                return ;;
            1)  return ;;
        esac
    fi
    [[ -n ${BLE_VERSION-} ]] && { _xorez_hint_native=1; return; }
    # Readline lists the choices on a second Tab, but it would not notice that
    # this is the second one.
    if [[ $_xorez_hint_again == "$READLINE_POINT:$READLINE_LINE" ]]; then
        bind '"\C-x\C-_2": possible-completions'
    else
        bind '"\C-x\C-_2": complete'
    fi
    _xorez_hint_again=$READLINE_POINT:$READLINE_LINE
}

_xorez_hint_bye() { rm -f "$_xorez_hint_box".{hello,req,log,fifo}; }

xorez_hint_off() {
    if [[ -n ${_xorez_hint_ble-} ]]; then
        _ble_complete_auto_source=("${_ble_complete_auto_source[@]/#xorez-hint/}")
        exec {_xorez_hint_fifo}>&-
    fi
    if [[ -n ${BLE_VERSION-} ]]; then
        ble-bind -m emacs -f TAB complete; ble-bind -m emacs -f C-i complete
    else
        bind -m emacs-standard '"\t": complete'
        bind -m vi-insert '"\t": complete'
    fi
    if [[ ${PROMPT_COMMAND@a} == *a* ]]; then
        local index
        for index in "${!PROMPT_COMMAND[@]}"; do
            [[ ${PROMPT_COMMAND[index]} == _xorez_hint_prompt ]] && unset "PROMPT_COMMAND[$index]"
        done
    else
        PROMPT_COMMAND=${PROMPT_COMMAND/#_xorez_hint_prompt;/}
        PROMPT_COMMAND=${PROMPT_COMMAND/#_xorez_hint_prompt/}
    fi
    _xorez_hint_bye
    # Leaving ble.sh itself in the middle of a session upsets the terminal.
    [[ -n ${_xorez_hint_blesh-} ]] && bleopt complete_auto_complete=
    unset _xorez_hint_loaded _xorez_hint_blesh
    _xorez_hint_prompt() { return $?; }
}

# --- ble.sh ---

_xorez_hint_ble_setup() {
    [[ -n ${_xorez_hint_ble-} ]] && return 0
    _xorez_hint_ready || return 0
    rm -f "$_xorez_hint_box.fifo"
    mkfifo -m 600 "$_xorez_hint_box.fifo" 2>/dev/null || return 0
    # Open for reading and writing, so that opening it never waits.
    exec {_xorez_hint_fifo}<>"$_xorez_hint_box.fifo" || return 0
    _xorez_hint_ble=1 _xorez_hint_id=0
    _ble_complete_auto_source=(xorez-hint "${_ble_complete_auto_source[@]}")
    ble/complete/auto-complete/source:xorez-hint() {
        ((_ble_edit_ind == ${#_ble_edit_str})) && _xorez_hint_ready || return 1
        [[ -S $_xorez_hint_dir/daemon.sock ]] || return 1
        local REPLY line id text
        _xorez_hint_json "$_ble_edit_str" && line=$REPLY && _xorez_hint_json "$PWD" || return 1
        ((++_xorez_hint_id))
        printf '{"v":1,"type":"suggest","shell":"bash","request_id":"%d","cursor":%d,"buffer":"%s","cwd":"%s"}\n' \
            "$_xorez_hint_id" "$_ble_edit_ind" "$line" "$REPLY" 2>/dev/null >"$_xorez_hint_box.req"
        while IFS=$'\t' read -r -t 0.06 -u "$_xorez_hint_fifo" id text; do
            [[ $id == "$_xorez_hint_id" ]] && break
        done
        [[ $id == "$_xorez_hint_id" && -n $text ]] || return 1
        ble/complete/auto-complete/enter h 0 "$text" '' "$_ble_edit_str$text"
    }
}

# ble.sh reads the keys itself, so Tab is one of its widgets here.
ble/widget/xorez-hint-tab() {
    _xorez_hint_native=
    ble/widget/.EDIT_COMMAND _xorez_hint_tab
    [[ -n $_xorez_hint_native ]] && ble/widget/complete
    return 0
}

if [[ -n ${BLE_VERSION-} ]]; then
    ble-import -d core-complete -C _xorez_hint_ble_setup 2>/dev/null ||
        blehook/eval-after-load complete _xorez_hint_ble_setup
    blehook/eval-after-load keymap_emacs 'ble-bind -m emacs -f TAB xorez-hint-tab; ble-bind -m emacs -f C-i xorez-hint-tab'
    blehook/eval-after-load keymap_vi 'ble-bind -m vi_imap -f TAB xorez-hint-tab; ble-bind -m vi_imap -f C-i xorez-hint-tab'
fi

# --- start ---

if [[ ${PROMPT_COMMAND@a} == *a* ]]; then
    PROMPT_COMMAND=(_xorez_hint_prompt "${PROMPT_COMMAND[@]}")
else
    PROMPT_COMMAND=_xorez_hint_prompt${PROMPT_COMMAND:+;$PROMPT_COMMAND}
fi
[[ -n ${BLE_VERSION-} ]] || for _xorez_hint_map in emacs-standard vi-insert; do
    bind -m $_xorez_hint_map -x '"\C-x\C-_1": _xorez_hint_tab'
    bind -m $_xorez_hint_map '"\C-x\C-_2": ""'
    bind -m $_xorez_hint_map '"\t": "\C-x\C-_1\C-x\C-_2"'
done
unset _xorez_hint_map
trap -p EXIT | grep -q . || trap _xorez_hint_bye EXIT
_xorez_hint_hello
