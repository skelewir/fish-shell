function windows_native --description \
    "Return 0 if fish is a native Windows build, return 1 otherwise"

    status buildinfo | string match -q 'Target*-windows-*'
end
