# localization: skip(private)
function __fish_posix_shell
    # NOTE: this is currently duplicated with PATH_BSHELL
    if status build-info | string match -rq '^Target( \(and host\))?: .*-android(eabi)?$'
        echo /system/bin/sh
    else if status build-info | string match -rq '^Target( \(and host\))?: .*-windows-'
        # There is no standard location, and maybe no shell at all.
        command -q sh
        and echo sh
    else
        echo /bin/sh
    end
end
