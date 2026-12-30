cd -- "$1" || exit
line=$2; shift 2
for file in /usr/share/bash-completion/bash_completion /etc/bash_completion; do
    [[ -r $file ]] && { . "$file"; break; }
done
COMP_WORDS=("$@"); COMP_CWORD=$(($# - 1)); COMP_LINE=$line; COMP_POINT=${#line}
name=${1##*/}
if ! complete -p -- "$name" &>/dev/null; then
    if declare -F _comp_load >/dev/null; then _comp_load -- "$name"
    elif declare -F __load_completion >/dev/null; then __load_completion "$name"
    elif declare -F _completion_loader >/dev/null; then _completion_loader "$name"
    fi &>/dev/null
fi
spec=$(complete -p -- "$name" 2>/dev/null) || exit 0
[[ $spec =~ -F\ ([A-Za-z_][A-Za-z0-9_.:-]*) ]] || exit 0
previous=; ((COMP_CWORD)) && previous=${COMP_WORDS[COMP_CWORD-1]}
compopt() { :; }
"${BASH_REMATCH[1]}" "$name" "${COMP_WORDS[COMP_CWORD]}" "$previous" &>/dev/null
((${#COMPREPLY[@]})) && printf '%s\n' "${COMPREPLY[@]}"
