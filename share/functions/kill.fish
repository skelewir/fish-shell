# localization: tier1
# On Windows, the kill builtin is used: it knows our process and job IDs, external commands do not.
if command -q kill; and not builtin -q kill
    # Only define this if something to wrap exists
    # this allows a nice "command not found" error to be triggered.
    function kill
        set -l args (__fish_expand_pid_args $argv)
        and command kill $args
    end
end
