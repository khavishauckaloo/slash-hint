# Without its settings, fish 3 does not know where its own completions are.
set -l data (path resolve (status fish-path)/../../share/fish)
for name in completions vendor_completions.d
    test -d $data/$name; and set -a fish_complete_path $data/$name
end
test -d $data/functions; and set -a fish_function_path $data/functions
for dir in $argv[3..]
    test -d $dir; and set -p fish_complete_path $dir
end
cd $argv[2]; or exit
complete -C $argv[1]
